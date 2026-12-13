//! Join conditions: `evaluate()` for the current pair of rows (QE §8.1),
//! `restrict(FilterImpl)` — what a condition adds to the filter of the
//! side being executed or prepared (QE §8.2) — and `restrictPushDown`
//! (QE §4.4), from `oak-core` `query/ast/EquiJoinConditionImpl.java`,
//! `ChildNodeJoinConditionImpl.java`, `DescendantNodeJoinConditionImpl.java`,
//! `SameNodeJoinConditionImpl.java` and `JoinConditionImpl.java` (Apache
//! Jackrabbit Oak 1.90.0, read at the tag).
//!
//! The restrictions are returned as [`JoinRestriction`]s in the frozen
//! model's terms; `build-selector-filters` (task 1321) applies each with
//! its `restrictProperty`/`restrictPath`, in the order given.
//!
//! A side without a current row (an outer join's null side) reads its
//! path as `null`; where Oak then dereferences it, the
//! `NullPointerException` is raised with the helpful text of the image's
//! JVM (QE §1.4).

use crate::query::QueryError;
use crate::query::model::ast::{Constraint, JoinCondition, Operator};
use crate::query::model::filter::PathRestriction;
use crate::query::model::values::compare::matches;
use crate::query::model::values::conversion::{Origin, ValueError};
use crate::query::model::values::{PropertyType, PropertyValue, Value};

use super::operands::{Current, RowNodes, null_string, parent_path};
use super::{Evaluator, concat, is_ancestor};

/// `JoinConditionImpl.KNOWN_PATH`: the placeholder for a path known only
/// per row of the other side.
pub(crate) const KNOWN_PATH: &str = "//path/from/join";
/// `JoinConditionImpl.KNOWN_PARENT_PATH`.
pub(crate) const KNOWN_PARENT_PATH: &str = "//parent/of/join";
/// `JoinConditionImpl.KNOWN_VALUE`.
pub(crate) const KNOWN_VALUE: &str = "valueFromTheJoinSelector";

/// One `FilterImpl` call a join condition makes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum JoinRestriction {
    /// `restrictProperty(propertyName, operator, value)`: `NOT_EQUAL` with
    /// no value is "is not null", `EQUAL` with none the `IS NULL`-shaped
    /// restriction of QE §8.2.
    Property {
        /// The Oak property name.
        property_name: String,
        /// `EQUAL` or `NOT_EQUAL`.
        operator: Operator,
        /// The value, `None` for Oak's `null`.
        value: Option<PropertyValue>,
        /// The property state the value is: the other side's property as
        /// read, `Memory` for the placeholder.
        origin: Origin,
    },
    /// `restrictPath(path, restriction)`; a `//…` placeholder path only
    /// extends `pathPlan` (QE §4.3, §8.2).
    Path {
        /// The path.
        path: String,
        /// The restriction.
        restriction: PathRestriction,
    },
}

/// The filter a join condition restricts: its selector, whether it is
/// built for preparing (`isPreparing()`), and which selectors are already
/// prepared (`isPrepared(selector)`).
pub(crate) struct JoinFilter<'f> {
    /// `f.getSelector()`'s name.
    pub(crate) selector_name: &'f str,
    /// `f.isPreparing()`.
    pub(crate) preparing: bool,
    /// `f.isPrepared(selector)`, by selector name.
    pub(crate) prepared: &'f dyn Fn(&str) -> bool,
}

impl JoinFilter<'_> {
    /// `f.isPreparing() && f.isPrepared(selector)`.
    fn knows(&self, selector: &str) -> bool {
        self.preparing && (self.prepared)(selector)
    }
}

impl Evaluator<'_> {
    /// The current path of the selector `name` (`currentPath()`).
    fn path_of<'r>(
        &self,
        row: &'r dyn RowNodes,
        name: &str,
    ) -> Result<Option<&'r str>, QueryError> {
        Ok(row.selector_path(self.selector(name)?))
    }

    /// `selectorN.currentProperty(propertyName)`.
    fn property_of(
        &self,
        row: &dyn RowNodes,
        selector: &str,
        property: &str,
    ) -> Result<Option<Current>, QueryError> {
        let selector = self.selector(selector)?;
        self.current_named_property(row, selector, &property.into(), None)
    }

    /// `JoinConditionImpl.evaluate()` for the current rows (QE §8.1).
    ///
    /// # Errors
    ///
    /// A `NullPointerException` where Oak dereferences a null side's path,
    /// `Cannot append absolute path …` for an absolute `ISSAMENODE` path,
    /// a value read Oak cannot make, or a failed store read.
    pub(crate) fn evaluate_join(
        &self,
        condition: &JoinCondition,
        row: &dyn RowNodes,
    ) -> Result<bool, QueryError> {
        match condition {
            JoinCondition::Equi {
                selector1,
                property1,
                selector2,
                property2,
            } => {
                let Some(p1) = self.property_of(row, selector1, property1)? else {
                    return Ok(false);
                };
                let Some(p2) = self.property_of(row, selector2, property2)? else {
                    return Ok(false);
                };
                // Single against single: the second converted to the
                // first's type; an array against a single: the single
                // converted to the array's type; arrays as they are.
                let (p1, p2) = match (p1.value.is_array, p2.value.is_array) {
                    (true, true) => (p1, p2),
                    (false, true) => {
                        let p1 = self.convert_value_to_type(p1, p2.value.property_type)?;
                        (p1, p2)
                    }
                    (_, false) => {
                        let p2 = self.convert_value_to_type(p2, p1.value.property_type)?;
                        (p1, p2)
                    }
                };
                matches(&p1.value, &p2.value, self.binaries).map_err(ValueError::into_query_error)
            }
            JoinCondition::ChildNode { child, parent } => {
                let parent = self.path_of(row, parent)?;
                match self.path_of(row, child)? {
                    // `!denotesRoot(c) && getParentPath(c).equals(p)`.
                    None => Err(null_string("isEmpty()", "path")),
                    Some("/") => Ok(false),
                    Some(child) => Ok(Some(parent_path(child)) == parent),
                }
            }
            JoinCondition::DescendantNode {
                descendant,
                ancestor,
            } => {
                let descendant = self.path_of(row, descendant)?;
                // `isAncestor(a, d)`: `ancestor.isEmpty() || path.isEmpty()`.
                match (self.path_of(row, ancestor)?, descendant) {
                    (None, _) => Err(null_string("isEmpty()", "ancestor")),
                    (Some(""), _) => Ok(false),
                    (Some(_), None) => Err(null_string("isEmpty()", "path")),
                    (Some(ancestor), Some(descendant)) => Ok(is_ancestor(ancestor, descendant)),
                }
            }
            JoinCondition::SameNode {
                selector1,
                selector2,
                selector2_path,
            } => {
                let p1 = self.path_of(row, selector1)?;
                let p2 = self.path_of(row, selector2)?;
                if selector2_path == "." {
                    return match p1 {
                        None => Err(null_string("equals(Object)", "p1")),
                        Some(p1) => Ok(Some(p1) == p2),
                    };
                }
                let selector2_path = self.oak_path_str(selector2_path)?;
                let Some(p2) = p2 else {
                    return Err(null_string("isEmpty()", "parentPath"));
                };
                let path = concat(p2, &selector2_path)?;
                Ok(Some(path.as_str()) == p1)
            }
        }
    }

    /// `SameNodeJoinConditionImpl.evaluate()` bound to selectors of another
    /// query, which never run, so both `currentPath()`s are null (review
    /// finding E1): `p1.equals(p2)`'s `NullPointerException`, or, with a
    /// path, its normal form, then `PathUtils.concat(p2, …)`'s.
    ///
    /// # Errors
    ///
    /// Always: Oak's `NullPointerException`, or `getOakPath`'s
    /// `IllegalArgumentException` for a path that is none.
    pub(crate) fn evaluate_unbound_same_node(
        &self,
        selector2_path: &str,
    ) -> Result<bool, QueryError> {
        if selector2_path == "." {
            return Err(null_string("equals(Object)", "p1"));
        }
        self.oak_path_str(selector2_path)?;
        Err(null_string("isEmpty()", "parentPath"))
    }

    /// `JoinConditionImpl.restrict(f)`: what the condition adds to the
    /// filter of `filter.selector_name`, from the other side's current row
    /// (or a placeholder while preparing against a prepared side), in
    /// Oak's call order (QE §8.2).
    ///
    /// # Errors
    ///
    /// `Cannot append absolute path …` for an absolute `ISSAMENODE` path,
    /// an unknown selector, or a failed store read.
    pub(crate) fn join_restrictions(
        &self,
        condition: &JoinCondition,
        filter: &JoinFilter<'_>,
        row: &dyn RowNodes,
    ) -> Result<Vec<JoinRestriction>, QueryError> {
        let mut out = Vec::new();
        let on = |selector: &str| filter.selector_name == selector;
        let same = |path: &str| Ok(Some(path.to_owned()));
        match condition {
            JoinCondition::Equi {
                selector1,
                property1,
                selector2,
                property2,
            } => {
                if on(selector1) {
                    let (value, origin) = self.join_value(row, filter, selector2, property2)?;
                    // Unknown: always restricted, to "is not null".
                    out.push(JoinRestriction::Property {
                        origin,
                        property_name: self.oak_property_name_str(property1)?,
                        operator: if value.is_some() {
                            Operator::Equal
                        } else {
                            Operator::NotEqual
                        },
                        value,
                    });
                }
                if on(selector2) {
                    let (value, origin) = self.join_value(row, filter, selector1, property1)?;
                    out.push(JoinRestriction::Property {
                        origin,
                        property_name: self.oak_property_name_str(property2)?,
                        operator: Operator::Equal,
                        value,
                    });
                }
            }
            JoinCondition::ChildNode { child, parent } => {
                if on(parent) {
                    let side = (child.as_str(), KNOWN_PARENT_PATH, PathRestriction::Exact);
                    self.restrict_path(row, filter, side, &mut out, |child| {
                        Ok(Some(parent_path(child).to_owned()))
                    })?;
                }
                if on(child) {
                    let side = (parent.as_str(), KNOWN_PATH, PathRestriction::DirectChildren);
                    self.restrict_path(row, filter, side, &mut out, same)?;
                }
            }
            JoinCondition::DescendantNode {
                descendant,
                ancestor,
            } => {
                // The ancestor side would need "all parents": nothing.
                if on(descendant) {
                    let side = (ancestor.as_str(), KNOWN_PATH, PathRestriction::AllChildren);
                    self.restrict_path(row, filter, side, &mut out, same)?;
                }
            }
            JoinCondition::SameNode {
                selector1,
                selector2,
                selector2_path,
            } => {
                let dot = selector2_path == ".";
                if on(selector1) {
                    let side = (selector2.as_str(), KNOWN_PATH, PathRestriction::Exact);
                    self.restrict_path(row, filter, side, &mut out, |p2| {
                        if dot {
                            same(p2)
                        } else {
                            concat(p2, &self.oak_path_str(selector2_path)?).map(Some)
                        }
                    })?;
                }
                if on(selector2) {
                    let side = (selector1.as_str(), KNOWN_PATH, PathRestriction::Exact);
                    self.restrict_path(row, filter, side, &mut out, |p1| {
                        Ok(dot.then(|| p1.to_owned()))
                    })?;
                }
            }
        }
        Ok(out)
    }

    /// The common shape of the path restrictions: the other side's current
    /// path, mapped by `derive` (`None`: no call), or — with no current row
    /// while preparing against a prepared side — the placeholder.
    fn restrict_path(
        &self,
        row: &dyn RowNodes,
        filter: &JoinFilter<'_>,
        (other, placeholder, restriction): (&str, &str, PathRestriction),
        out: &mut Vec<JoinRestriction>,
        derive: impl FnOnce(&str) -> Result<Option<String>, QueryError>,
    ) -> Result<(), QueryError> {
        let path = match self.path_of(row, other)? {
            None if filter.knows(other) => Some(placeholder.to_owned()),
            None => None,
            Some(path) => derive(path)?,
        };
        if let Some(path) = path {
            out.push(JoinRestriction::Path { path, restriction });
        }
        Ok(())
    }

    /// The other side's value an equi-join restricts with: its current
    /// property, `'valueFromTheJoinSelector'` while preparing against a
    /// prepared side, and `null` for an array or an unknown value.
    fn join_value(
        &self,
        row: &dyn RowNodes,
        filter: &JoinFilter<'_>,
        selector: &str,
        property: &str,
    ) -> Result<(Option<PropertyValue>, Origin), QueryError> {
        let (value, origin) = match self.property_of(row, selector, property)? {
            Some(current) => (Some(current.value), current.origin),
            None if filter.knows(selector) => (
                Some(PropertyValue::single(
                    PropertyType::String,
                    Value::String(KNOWN_VALUE.into()),
                )),
                Origin::Memory,
            ),
            None => (None, Origin::Memory),
        };
        // A multi-valued property is not joined on: Oak's `null`.
        match value.filter(|value| !value.is_array) {
            Some(value) => Ok((Some(value), origin)),
            None => Ok((None, Origin::Memory)),
        }
    }
}

/// `JoinConditionImpl.restrictPushDown(s)`: the selector constraint the
/// condition pushes onto the selector `selector_name` (QE §4.4) — an
/// equi-join's `[p] IS NOT NULL` on either side, nothing otherwise.
pub(crate) fn join_push_down(condition: &JoinCondition, selector_name: &str) -> Option<Constraint> {
    let JoinCondition::Equi {
        selector1,
        property1,
        selector2,
        property2,
    } = condition
    else {
        return None;
    };
    let property = if selector_name == selector1 {
        property1
    } else if selector_name == selector2 {
        property2
    } else {
        return None;
    };
    Some(Constraint::PropertyExistence {
        selector_name: selector_name.to_owned(),
        property_name: property.into(),
    })
}
/// An in-memory row over QL §14's store S1, for the evaluation tests.
#[cfg(test)]
pub(crate) mod test_row {
    use super::super::operands::{RowNodes, parent_path};
    use crate::java_hash::GenericJavaHashSet;
    use crate::query::QueryError;
    use crate::query::engine::evaluate::Evaluator;
    use crate::query::model::index_api::{NodeTypeInfo, RowView};
    use crate::query::model::settings::Settings;
    use crate::query::model::values::conversion::{NO_STORE, OakPathMapper};
    use crate::query::model::values::{PropertyType, PropertyValue, Value};

    /// A STRING.
    pub(crate) fn string(text: &str) -> PropertyValue {
        PropertyValue::single(PropertyType::String, Value::String(text.into()))
    }

    /// A LONG.
    pub(crate) fn long(value: i64) -> PropertyValue {
        PropertyValue::single(PropertyType::Long, Value::Long(value))
    }

    /// A STRING array.
    pub(crate) fn strings(texts: &[&str]) -> PropertyValue {
        let values = texts.iter().map(|text| Value::String((*text).into()));
        PropertyValue::array(PropertyType::String, values.collect())
    }

    /// One row: each selector's path, the nodes of the tree in order and
    /// the index columns.
    pub(crate) struct TestRow {
        pub(crate) paths: Vec<Option<String>>,
        pub(crate) nodes: Vec<(String, Vec<(String, PropertyValue)>)>,
        pub(crate) columns: Vec<(usize, String, PropertyValue)>,
        pub(crate) full_text: bool,
        pub(crate) virtual_row: bool,
    }

    impl TestRow {
        /// S1 (QL §14), with selectors at `paths`.
        pub(crate) fn s1(paths: &[Option<&str>]) -> Self {
            let date = PropertyValue::single(
                PropertyType::Date,
                Value::Date("2020-01-01T00:00:00.000Z".into()),
            );
            let node = |path: &str, properties: Vec<(&str, PropertyValue)>| {
                let properties = properties.into_iter().map(|(n, v)| (n.to_owned(), v));
                (path.to_owned(), properties.collect())
            };
            Self {
                paths: paths.iter().map(|path| path.map(str::to_owned)).collect(),
                nodes: vec![
                    node("/", vec![]),
                    node("/content", vec![]),
                    node("/content/t", vec![]),
                    node(
                        "/content/t/a",
                        vec![("p", string("a")), ("n", long(1)), ("d", date)],
                    ),
                    node("/content/t/a/jcr:content", vec![("title", string("inner"))]),
                    node(
                        "/content/t/b",
                        vec![
                            ("p", string("b")),
                            ("n", long(2)),
                            ("tags", strings(&["x", "y"])),
                        ],
                    ),
                    node(
                        "/content/t/c",
                        vec![
                            ("p", string("c")),
                            ("n", long(10)),
                            ("title", string("Hello World")),
                        ],
                    ),
                    node("/content/t/d", vec![("p", strings(&["a", "c"]))]),
                    node("/content/t/e", vec![]),
                    node("/content/t/é", vec![("p", string("é"))]),
                ],
                columns: Vec::new(),
                full_text: false,
                virtual_row: false,
            }
        }

        fn node(&self, path: &str) -> Option<&Vec<(String, PropertyValue)>> {
            self.nodes
                .iter()
                .find(|(at, _)| at == path)
                .map(|(_, properties)| properties)
        }
    }

    /// A registry with no types.
    struct NoTypes;

    impl NodeTypeInfo for NoTypes {
        fn exists(&self, _: &str) -> bool {
            false
        }
        fn is_mixin(&self, _: &str) -> bool {
            false
        }
        fn supertypes(&self, _: &str) -> GenericJavaHashSet<String> {
            GenericJavaHashSet::new()
        }
        fn primary_subtypes(&self, _: &str) -> GenericJavaHashSet<String> {
            GenericJavaHashSet::new()
        }
        fn mixin_subtypes(&self, _: &str) -> GenericJavaHashSet<String> {
            GenericJavaHashSet::new()
        }
        fn named_single_valued_properties(&self, _: &str) -> Vec<String> {
            Vec::new()
        }
    }

    impl RowView for TestRow {
        fn selector_path(&self, selector: usize) -> Option<&str> {
            self.paths.get(selector).and_then(Option::as_deref)
        }
        fn property(&self, _: usize, _: &str) -> Result<Option<PropertyValue>, QueryError> {
            unreachable!("evaluation reads through RowNodes")
        }
        fn index_column(
            &self,
            selector: usize,
            column: &str,
        ) -> Result<Option<&PropertyValue>, QueryError> {
            Ok(self
                .columns
                .iter()
                .find(|(at, name, _)| *at == selector && name == column)
                .map(|(_, _, value)| value))
        }
        fn uses_full_text_index(&self, _: usize) -> bool {
            self.full_text
        }
        fn node_types(&self) -> &dyn NodeTypeInfo {
            &NoTypes
        }
    }

    impl RowNodes for TestRow {
        fn is_virtual_row(&self, _: usize) -> bool {
            self.virtual_row
        }
        fn node_exists(&self, path: &str) -> Result<bool, QueryError> {
            Ok(self.node(path).is_some())
        }
        fn node_property(
            &self,
            path: &str,
            name: &str,
        ) -> Result<Option<PropertyValue>, QueryError> {
            let properties = self.node(path).expect("an existing node");
            Ok(properties
                .iter()
                .find(|(at, _)| at == name)
                .map(|(_, value)| value.clone()))
        }
        fn node_properties(&self, path: &str) -> Result<Vec<PropertyValue>, QueryError> {
            let properties = self.node(path).expect("an existing node");
            Ok(properties.iter().map(|(_, value)| value.clone()).collect())
        }
        fn child_paths(&self, path: &str) -> Result<Vec<String>, QueryError> {
            Ok(self
                .nodes
                .iter()
                .filter(|(at, _)| at != "/" && parent_path(at) == path)
                .map(|(at, _)| at.clone())
                .collect())
        }
    }

    /// The identity mapper: every JCR path is valid and its own Oak path.
    struct Identity;

    impl OakPathMapper for Identity {
        fn oak_path(&self, jcr_path: &str) -> Option<String> {
            Some(jcr_path.to_owned())
        }
    }

    /// Runs `body` with an evaluator over `selectors`, `bindings` and
    /// `settings`.
    pub(crate) fn with<T>(
        selectors: &[&str],
        bindings: &[(String, PropertyValue)],
        settings: &Settings,
        body: impl FnOnce(&Evaluator<'_>) -> T,
    ) -> T {
        let selectors: Vec<String> = selectors.iter().map(|name| (*name).to_owned()).collect();
        let evaluator = Evaluator {
            selectors: &selectors,
            bindings,
            settings,
            binaries: NO_STORE,
            mapper: &Identity,
        };
        body(&evaluator)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{decimal, holds, on};
    use super::super::{SAME_NODE_NULL_PATH, operand_text};
    use super::test_row::{TestRow, long, string, with};
    use super::*;
    use crate::query::model::ast::StaticOperand;
    use crate::query::model::settings::Settings;

    /// `condition` with `s` at `s` and `t` at `t`, or `class: message`.
    fn join(s: Option<&str>, t: Option<&str>, condition: &JoinCondition) -> Result<bool, String> {
        let row = TestRow::s1(&[s, t]);
        with(&["s", "t"], &[], &Settings::IMAGE, |evaluator| {
            evaluator
                .evaluate_join(condition, &row)
                .map_err(|error| format!("{}: {}", error.java_class, error.message.lossy()))
        })
    }

    /// What `condition` adds to the filter of `selector`.
    fn restrictions(
        s: Option<&str>,
        t: Option<&str>,
        condition: &JoinCondition,
        selector: &str,
        preparing: bool,
    ) -> Vec<JoinRestriction> {
        let row = TestRow::s1(&[s, t]);
        let prepared = |_: &str| true;
        let filter = JoinFilter {
            selector_name: selector,
            preparing,
            prepared: &prepared,
        };
        with(&["s", "t"], &[], &Settings::IMAGE, |evaluator| {
            evaluator.join_restrictions(condition, &filter, &row)
        })
        .expect("restricts")
    }

    fn equi(property1: &str, property2: &str) -> JoinCondition {
        JoinCondition::Equi {
            selector1: "s".into(),
            property1: property1.into(),
            selector2: "t".into(),
            property2: property2.into(),
        }
    }

    fn path(path: &str, restriction: PathRestriction) -> JoinRestriction {
        JoinRestriction::Path {
            path: path.into(),
            restriction,
        }
    }

    const A: Option<&str> = Some("/content/t/a");
    const NPE: &str = "java.lang.NullPointerException: Cannot invoke \"String.";

    /// QE §8.1: the equi-join converts the second value to the first's
    /// type (an array's, against a single value) and matches.
    #[test]
    fn equi_joins_match_converted_values() {
        let d = Some("/content/t/d");
        assert_eq!(join(A, d, &equi("p", "p")), Ok(true));
        assert_eq!(join(A, Some("/content/t/b"), &equi("n", "n")), Ok(false));
        assert_eq!(join(A, A, &equi("n", "p")), Ok(false));
        assert_eq!(join(A, A, &equi("n", "n")), Ok(true));
        assert_eq!(join(A, Some("/content/t/e"), &equi("p", "p")), Ok(false));
        assert_eq!(join(A, None, &equi("p", "p")), Ok(false));
    }

    /// QE §8.1: the path conditions, and Oak's `NullPointerException`s on
    /// a null side.
    #[test]
    fn path_joins_and_null_sides() {
        let child = JoinCondition::ChildNode {
            child: "s".into(),
            parent: "t".into(),
        };
        assert_eq!(join(A, Some("/content/t"), &child), Ok(true));
        assert_eq!(join(Some("/"), Some("/"), &child), Ok(false));
        assert_eq!(join(A, None, &child), Ok(false));
        let null = |what: &str| Err(format!("{NPE}isEmpty()\" because \"{what}\" is null"));
        assert_eq!(join(None, A, &child), null("path"));
        let descendant = JoinCondition::DescendantNode {
            descendant: "s".into(),
            ancestor: "t".into(),
        };
        assert_eq!(join(A, Some("/"), &descendant), Ok(true));
        assert_eq!(join(A, A, &descendant), Ok(false));
        assert_eq!(join(A, None, &descendant), null("ancestor"));
        assert_eq!(join(None, A, &descendant), null("path"));
        let same = |path: &str| JoinCondition::SameNode {
            selector1: "s".into(),
            selector2: "t".into(),
            selector2_path: path.into(),
        };
        assert_eq!(join(A, A, &same(".")), Ok(true));
        assert_eq!(join(A, None, &same(".")), Ok(false));
        assert_eq!(
            join(None, A, &same(".")),
            Err(format!("{NPE}equals(Object)\" because \"p1\" is null"))
        );
        let content = Some("/content/t/a/jcr:content");
        assert_eq!(join(content, A, &same("jcr:content")), Ok(true));
        assert_eq!(join(A, None, &same("x")), null("parentPath"));
        assert_eq!(
            join(A, A, &same("/x")),
            Err("java.lang.IllegalArgumentException: Cannot append absolute path /x".into())
        );
    }

    /// QE §8.2: the restrictions each side's filter receives.
    #[test]
    fn conditions_restrict_the_other_side() {
        // A value read from the row is the stored property's segment
        // state; the placeholder and a null are in memory.
        let property = |name: &str, operator, value: Option<PropertyValue>| {
            let read = value
                .as_ref()
                .is_some_and(|value| *value != string(KNOWN_VALUE));
            vec![JoinRestriction::Property {
                property_name: name.into(),
                operator,
                value,
                origin: if read {
                    Origin::Segment
                } else {
                    Origin::Memory
                },
            }]
        };
        let r = restrictions;
        let condition = equi("p", "p");
        let a = Some(string("a"));
        assert_eq!(
            r(None, A, &condition, "s", false),
            property("p", Operator::Equal, a)
        );
        let not_null = property("p", Operator::NotEqual, None);
        assert_eq!(r(None, None, &condition, "s", false), not_null);
        let known = Some(string(KNOWN_VALUE));
        let equal_known = property("p", Operator::Equal, known);
        assert_eq!(r(None, None, &condition, "s", true), equal_known);
        let d = Some("/content/t/d");
        assert_eq!(r(None, d, &condition, "s", false), not_null);
        let null = property("p", Operator::Equal, None);
        assert_eq!(r(None, None, &condition, "t", false), null);
        assert_eq!(r(None, None, &condition, "u", false), Vec::new());
        let child = JoinCondition::ChildNode {
            child: "s".into(),
            parent: "t".into(),
        };
        let one = |at: &str, restriction| vec![path(at, restriction)];
        let exact = |at: &str| one(at, PathRestriction::Exact);
        assert_eq!(r(A, None, &child, "t", false), exact("/content/t"));
        assert_eq!(r(None, None, &child, "t", true), exact(KNOWN_PARENT_PATH));
        assert_eq!(r(None, None, &child, "t", false), Vec::new());
        let children = one("/content/t/a", PathRestriction::DirectChildren);
        assert_eq!(r(None, A, &child, "s", false), children);
        let descendant = JoinCondition::DescendantNode {
            descendant: "s".into(),
            ancestor: "t".into(),
        };
        assert_eq!(r(A, A, &descendant, "t", true), Vec::new());
        let all = one(KNOWN_PATH, PathRestriction::AllChildren);
        assert_eq!(r(None, None, &descendant, "s", true), all);
        let same = |path: &str| JoinCondition::SameNode {
            selector1: "s".into(),
            selector2: "t".into(),
            selector2_path: path.into(),
        };
        let content = exact("/content/t/a/jcr:content");
        assert_eq!(r(None, A, &same("jcr:content"), "s", false), content);
        assert_eq!(r(A, None, &same("."), "t", false), exact("/content/t/a"));
        assert_eq!(r(A, None, &same("x"), "t", false), Vec::new());
        assert_eq!(r(None, None, &same("x"), "t", true), exact(KNOWN_PATH));
    }

    /// QE §4.4: only an equi-join pushes a condition down.
    #[test]
    fn equi_joins_push_existence_down() {
        let condition = equi("p", "q");
        let exists = |selector: &str, property: &str| Constraint::PropertyExistence {
            selector_name: selector.into(),
            property_name: property.into(),
        };
        assert_eq!(join_push_down(&condition, "s"), Some(exists("s", "p")));
        assert_eq!(join_push_down(&condition, "t"), Some(exists("t", "q")));
        assert_eq!(join_push_down(&condition, "u"), None);
        let child = JoinCondition::ChildNode {
            child: "s".into(),
            parent: "t".into(),
        };
        assert_eq!(join_push_down(&child, "s"), None);
    }

    /// QL §4.7: the path constraints, and the index-only functions.
    #[test]
    fn path_and_index_constraints() {
        let same = |selector: &str| Constraint::SameNode {
            selector_name: selector.into(),
            path: "/content/t/a".into(),
        };
        assert!(holds("/content/t/a", &same("s")));
        let error =
            on("/content/t/a", &Settings::IMAGE, |_| {}, &same("o")).expect_err("null side");
        assert_eq!(
            error,
            format!("java.lang.NullPointerException: {SAME_NODE_NULL_PATH}")
        );
        let child = |path: &str| Constraint::ChildNode {
            selector_name: "s".into(),
            path: path.into(),
        };
        assert!(holds("/content/t/a", &child("/content/t")));
        assert!(!holds("/", &child("/")));
        let descendant = Constraint::DescendantNode {
            selector_name: "s".into(),
            path: "/content".into(),
        };
        assert!(holds("/content/t/a", &descendant));
        assert!(!holds("/content", &descendant));
        let virtual_row = |row: &mut TestRow| row.virtual_row = true;
        assert_eq!(
            on("/", &Settings::IMAGE, virtual_row, &descendant),
            Ok((true, false))
        );
        let spellcheck = Constraint::Spellcheck {
            selector_name: "s".into(),
            expression: StaticOperand::Literal(string("x")),
        };
        let native = Constraint::Native {
            selector_name: "s".into(),
            language: "lucene".into(),
            expression: StaticOperand::Literal(string("x")),
        };
        let similar = |path: &str, property: Option<&str>| Constraint::Similar {
            selector_name: "s".into(),
            property_name: (property.map(str::to_owned)).map(crate::java_text::JavaText::from),
            path_expression: StaticOperand::Literal(string(path)),
        };
        for constraint in [&spellcheck, &native, &similar("/content/t/c", None)] {
            assert!(!holds("/content/t/a", constraint));
            let index = |row: &mut TestRow| row.full_text = true;
            assert_eq!(
                on("/content/t/a", &Settings::IMAGE, index, constraint),
                Ok((true, false))
            );
        }
        let index = |row: &mut TestRow| row.full_text = true;
        let similar_on =
            |constraint: &Constraint| on("/content/t/a", &Settings::IMAGE, index, constraint);
        assert_eq!(similar_on(&similar("/:hidden", None)), Ok((false, false)));
        assert_eq!(
            similar_on(&similar("/x", Some("title"))),
            Ok((false, false))
        );
        assert_eq!(
            similar_on(&similar("x", None)),
            Err("java.lang.IllegalArgumentException: ".into())
        );
    }

    /// The path helpers of `PathUtils` the conditions use.
    #[test]
    fn ancestors_and_concatenation() {
        assert!(is_ancestor("/", "/a") && !is_ancestor("/", "/") && !is_ancestor("/a", "/ab"));
        assert!(is_ancestor("/a", "/a/b") && !is_ancestor("", "/a"));
        assert_eq!(concat("/", "a"), Ok("/a".to_owned()));
        assert_eq!(concat("/a", ""), Ok("/a".to_owned()));
        assert_eq!(
            concat("/a", "/b").expect_err("absolute").message,
            "Cannot append absolute path /b"
        );
        let literal = |value: PropertyValue| {
            operand_text(
                &StaticOperand::Literal(value.clone()),
                &value,
                crate::query::model::values::conversion::NO_STORE,
            )
        };
        assert_eq!(literal(string("it's")), "'it''s'");
        assert_eq!(literal(long(-3)), "-3");
        assert_eq!(literal(decimal("1.5")), "cast('1.5' as decimal)");
    }
}
