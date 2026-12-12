//! `ReferenceIndex` (QI §2.6, QE §6.4), ported from Oak 1.90.0 `oak-core`
//! `plugins/index/reference/ReferenceIndex.java` (Apache-2.0): the cost of
//! an equality on a `PROPERTY(…, 'Reference')` or `'WeakReference'`
//! operand, the mirror lookup of the referenced identifier under the fixed
//! `/oak:index/reference`, and the plan text.
//!
//! Nothing about the definition decides the cost: not its existence, its
//! `type`, `useIfExists` or tags. An absent `/oak:index/reference` answers
//! no rows.

use crate::content::NodeState;
use crate::java_number::double_to_string;
use crate::query::QueryError;
use crate::query::model::filter::{Filter, PropertyRestriction};
use crate::query::model::index_api::{Cursor, IndexPlan, OrderEntry, QueryContext, QueryIndex};
use crate::query::model::settings::Settings;
use crate::query::model::values::conversion::{NO_STORE, ValueError, text};
use crate::query::model::values::{JavaText, PropertyType, PropertyValue, Value};

use super::super::property::mirror::MirrorQuery;
use super::super::property::{
    ChainedPaths, ILLEGAL_ARGUMENT_EXCEPTION, IndexPaths, ListPaths, NO_SUCH_ELEMENT_EXCEPTION,
    NULL_POINTER_EXCEPTION, PathCursor, PathIterable, parent_path, unreadable,
};

/// `NodeReferenceConstants.NAME`: the index's name and its definition's.
pub(crate) const REFERENCE_INDEX_NAME: &str = "reference";

/// `ReferenceIndex.COST`, also its minimum cost.
pub(crate) const COST: f64 = 1.0;

/// `NodeReferenceConstants.REF_NAME`: the storage of `REFERENCE`s.
const REF_NAME: &str = ":references";

/// `NodeReferenceConstants.WEAK_REF_NAME`: the storage of
/// `WEAKREFERENCE`s.
const WEAK_REF_NAME: &str = ":weakreferences";

/// `IndexConstants.INDEX_DEFINITIONS_NAME`.
const INDEX_DEFINITIONS_NAME: &str = "oak:index";

/// The helpful `NullPointerException` text of `getPlan` on a typed
/// restriction without `first` (an `IS NOT NULL`, or a range with only an
/// upper bound): `getValue(STRING)` on the field `first` of the local `pr`.
/// Oak's classes keep their local variable names (QI §2.6.3). Owner of the
/// image probe: 1318, as for 1335's helpful texts.
const NO_FIRST_IN_PLAN: &str = "Cannot invoke \
     \"org.apache.jackrabbit.oak.api.PropertyValue.getValue(org.apache.jackrabbit.oak.api.Type)\" \
     because \"pr.first\" is null";

/// `ReferenceIndex` (QI §2.6, QE §6.4).
pub(crate) struct ReferenceIndex;

impl QueryIndex for ReferenceIndex {
    fn index_name(&self) -> &'static str {
        REFERENCE_INDEX_NAME
    }

    fn minimum_cost(&self) -> f64 {
        COST
    }

    fn plans(
        &self,
        filter: &Filter,
        _sort: &[OrderEntry],
        _cx: &QueryContext<'_>,
    ) -> Result<Vec<IndexPlan>, QueryError> {
        let mut plan = IndexPlan::new(REFERENCE_INDEX_NAME.to_owned(), filter.clone());
        plan.simple_cost = Some(cost(filter));
        Ok(vec![plan])
    }

    fn plan_description(
        &self,
        plan: &IndexPlan,
        _cx: &QueryContext<'_>,
    ) -> Result<crate::query::model::values::JavaText, QueryError> {
        plan_text(&plan.filter)
    }

    fn cost_info(&self, plan: &IndexPlan) -> String {
        double_to_string(plan.simple_cost.unwrap_or(f64::INFINITY))
    }

    fn query<'a>(
        &self,
        plan: &IndexPlan,
        cx: &QueryContext<'a>,
    ) -> Result<Box<dyn Cursor + 'a>, QueryError> {
        query(&plan.filter, &cx.root, cx.settings)
    }
}

/// Which storage an equality restriction looks in.
#[derive(Clone, Copy)]
enum Kind {
    /// `REFERENCE`, under `:references`.
    Reference,
    /// `WEAKREFERENCE`, under `:weakreferences`.
    WeakReference,
}

impl Kind {
    /// The restriction's kind when its `propertyType` is one of the two.
    fn of(restriction: &PropertyRestriction) -> Option<Self> {
        match restriction.property_type {
            Some(PropertyType::Reference) => Some(Self::Reference),
            Some(PropertyType::WeakReference) => Some(Self::WeakReference),
            _ => None,
        }
    }

    /// The storage child of `/oak:index/reference`.
    fn storage(self) -> &'static str {
        match self {
            Self::Reference => REF_NAME,
            Self::WeakReference => WEAK_REF_NAME,
        }
    }

    /// The type name `getPlan` prints.
    fn type_name(self) -> &'static str {
        match self {
            Self::Reference => "Reference",
            Self::WeakReference => "WeakReference",
        }
    }
}

/// `isEqualityRestrictionOnType(pr, REFERENCE)` or `(pr, WEAKREFERENCE)`:
/// the type, and `pr.first != null && pr.first == pr.last` — Oak's
/// reference test, which only an `EQUAL` with a value passes, as it alone
/// sets both bounds (the filter model's type docs).
fn equality_kind(restriction: &PropertyRestriction) -> Option<Kind> {
    let kind = Kind::of(restriction)?;
    (restriction.first.is_some() && restriction.last.is_some()).then_some(kind)
}

/// `ReferenceIndex.getCost(filter, root)`: `+∞` for a full-text or native
/// constraint; 1 when any restriction is a typed equality; else `+∞`.
pub(crate) fn cost(filter: &Filter) -> f64 {
    if filter.full_text_constraint.is_some() || filter.contains_native_constraint() {
        return f64::INFINITY;
    }
    if filter
        .property_restrictions
        .values()
        .any(|restriction| equality_kind(restriction).is_some())
    {
        COST
    } else {
        f64::INFINITY
    }
}

/// `ReferenceIndex.query(filter, root)`: the first typed equality in
/// `getPropertyRestrictions()` order decides; without one, no rows.
fn query<'a>(
    filter: &Filter,
    root: &NodeState<'a>,
    settings: &'a Settings,
) -> Result<Box<dyn Cursor + 'a>, QueryError> {
    for restriction in filter.property_restrictions.values() {
        let Some(kind) = equality_kind(restriction) else {
            continue;
        };
        let first = restriction.first.as_ref().expect("an equality has a value");
        // A stored reference never holds an unpaired surrogate (Oak
        // writes `?` in its place), so such a value finds nothing.
        let Some(uuid) = string_value(restriction, first)?
            .as_str()
            .map(str::to_owned)
        else {
            return Ok(empty_cursor(settings));
        };
        // No stored name holds an unpaired surrogate either.
        let Some(property_name) = restriction.property_name.as_str() else {
            return Ok(empty_cursor(settings));
        };
        return lookup(
            root,
            &uuid,
            property_name,
            kind,
            filter,
            settings,
        );
    }
    Ok(empty_cursor(settings))
}

/// `newPathCursor(new ArrayList<String>(), limits)`.
fn empty_cursor<'a>(settings: &'a Settings) -> Box<dyn Cursor + 'a> {
    Box::new(PathCursor::new(
        Box::new(ListPaths::new(Vec::new())),
        settings,
    ))
}

/// `ReferenceIndex.lookup`: the mirror key `uuid` (raw, unencoded) under
/// `/oak:index/reference/<storage>`, its property paths kept when their
/// last element is `name` (all for `*`), each mapped to its parent, in a
/// distinct `PathCursor`. No rows without `/oak:index/reference`.
fn lookup<'a>(
    root: &NodeState<'a>,
    uuid: &str,
    name: &str,
    kind: Kind,
    filter: &Filter,
    settings: &'a Settings,
) -> Result<Box<dyn Cursor + 'a>, QueryError> {
    let index_root = match root
        .child_node(INDEX_DEFINITIONS_NAME)
        .map_err(|error| unreadable(&error))?
    {
        Some(definitions) => definitions
            .child_node(REFERENCE_INDEX_NAME)
            .map_err(|error| unreadable(&error))?,
        None => None,
    };
    let Some(index_root) = index_root else {
        return Ok(empty_cursor(settings));
    };
    let strategy = MirrorQuery::new(
        filter,
        &index_root,
        kind.storage(),
        Some(vec![uuid.to_owned()]),
        settings,
    )?;
    let key = KeyLookup {
        strategy,
        key: uuid.to_owned(),
    };
    let paths = ChainedPaths::new(vec![Box::new(key)]);
    let referrers = Referrers {
        paths: Box::new(paths),
        name: (name != "*").then(|| name.to_owned()),
        next: None,
    };
    Ok(Box::new(PathCursor::new(Box::new(referrers), settings)))
}

/// The mirror strategy's iterable over one key, with the
/// `IllegalArgumentException` `getChildNode` throws for a key that is not
/// a valid name (empty, or holding `/`): no node can have such a child, so
/// Oak's lookup of it always reaches `checkValidName`, when the iterator
/// is taken.
struct KeyLookup<'a> {
    strategy: MirrorQuery<'a>,
    key: String,
}

impl<'a> PathIterable<'a> for KeyLookup<'a> {
    fn iterator(&self) -> Result<Box<dyn IndexPaths + 'a>, QueryError> {
        if self.key.is_empty() || self.key.contains('/') {
            return Err(QueryError::new(
                ILLEGAL_ARGUMENT_EXCEPTION,
                format!("Invalid name: {}", self.key),
            )
            .while_iterating());
        }
        self.strategy.iterator()
    }
}

/// `IterableUtils.transform(IterableUtils.filter(paths, name.equals(getName(path))),
/// getParentPath)`: the property paths whose last element is the name
/// (every one for `*`), each as its node's path, lazily.
struct Referrers<'a> {
    paths: Box<dyn IndexPaths + 'a>,
    name: Option<String>,
    next: Option<String>,
}

impl Referrers<'_> {
    /// `FilterIterator.setNextObject()`.
    fn set_next_object(&mut self) -> Result<bool, QueryError> {
        while self.paths.has_next()? {
            let path = self.paths.next()?;
            if self
                .name
                .as_deref()
                .is_none_or(|name| last_element(&path) == name)
            {
                self.next = Some(path);
                return Ok(true);
            }
        }
        Ok(false)
    }
}

impl IndexPaths for Referrers<'_> {
    fn has_next(&mut self) -> Result<bool, QueryError> {
        Ok(self.next.is_some() || self.set_next_object()?)
    }

    fn next(&mut self) -> Result<String, QueryError> {
        if !self.has_next()? {
            return Err(QueryError::new(NO_SUCH_ELEMENT_EXCEPTION, String::new()).while_iterating());
        }
        let path = self.next.take().expect("has_next answered true");
        Ok(parent_path(&path).to_owned())
    }
}

/// `PathUtils.getName(path)`: `""` for `""` and `/`, else what follows the
/// last `/`.
fn last_element(path: &str) -> &str {
    if path.is_empty() || path == "/" {
        return "";
    }
    path.rfind('/')
        .map_or(path, |position| &path[position + 1..])
}

/// `ReferenceIndex.getPlan(filter, root)` (QI §2.6.3): `reference\n`, the
/// first restriction typed `REFERENCE` or `WEAKREFERENCE` — whatever its
/// operator — as `    on: property([<name>], '<type>') = <first>`, then
/// `\n`. A typed restriction without `first` is Oak's
/// `NullPointerException`.
pub(crate) fn plan_text(filter: &Filter) -> Result<JavaText, QueryError> {
    let mut plan = JavaText::from("reference\n");
    for restriction in filter.property_restrictions.values() {
        let Some(kind) = Kind::of(restriction) else {
            continue;
        };
        let Some(first) = &restriction.first else {
            return Err(QueryError::new(NULL_POINTER_EXCEPTION, NO_FIRST_IN_PLAN));
        };
        let value = string_value(restriction, first)?;
        plan.push_str("    on: property([");
        plan.push_text(&restriction.property_name);
        plan.push_str("], '");
        plan.push_str(kind.type_name());
        plan.push_str("') = ");
        plan.push_text(&escape_string_literal(&value));
        break;
    }
    plan.push_str("\n");
    Ok(plan)
}

/// `SQL2Parser.escapeStringLiteral`: quoted, each `'` doubled.
fn escape_string_literal(value: &JavaText) -> JavaText {
    let quote = u16::from(b'\'');
    let mut units = vec![quote];
    for &unit in value.units().iter() {
        units.push(unit);
        if unit == quote {
            units.push(quote);
        }
    }
    units.push(quote);
    JavaText::from_units(&units)
}

/// `value.getValue(Type.STRING)` of a restriction's `first`: the exact
/// units where the restriction keeps them, else the value read as a
/// STRING, an array being Oak's
/// `IllegalStateException`. Restriction values are in-memory states (a
/// literal, a bind, a conversion); a join's stored binary is read through
/// no store and refused.
pub(crate) fn string_value(
    restriction: &PropertyRestriction,
    value: &PropertyValue,
) -> Result<JavaText, QueryError> {
    if let Some(units) = &restriction.value_units {
        return Ok(JavaText::from_units(units));
    }
    match value
        .value_as(PropertyType::String, restriction.origin, NO_STORE)
        .map_err(ValueError::into_query_error)?
    {
        Value::String(read) => Ok(read),
        other => text(&other, NO_STORE).map_err(ValueError::into_query_error),
    }
}

#[cfg(test)]
mod tests {
    //! QI §8.1 #17 and QE §14 #26–#27 over a reference index shaped as
    //! Oak's `ReferenceEditor` writes it (`index-property-storage.md` §8):
    //! `:references/<uuid>/<path of the referencing property> {match}`.

    use super::{COST, cost, plan_text, query};
    use crate::content::NodeState;
    use crate::query::QueryError;
    use crate::query::indexes::property::parent_path;
    use crate::query::indexes::property::test_support::{
        at, depth_first, filter, mirror_key, with_root,
    };
    use crate::query::model::ast::Operator;
    use crate::query::model::filter::{Filter, PathRestriction, PropertyRestriction};
    use crate::query::model::settings::Settings;
    use crate::query::model::values::conversion::NO_STORE;
    use crate::query::model::values::{PropertyType, PropertyValue, Value};
    use crate::writer::content_edit::fixture::Node;

    const UUID: &str = "1b5a5f52-0c5e-4a5e-9f37-2d1d3c6a7e10";

    /// `/content/r/target` referenced by `ref1` and `ref2` on
    /// `/content/r/a`, `ref1` on `/content/r/b` and `ref` on the root, and
    /// weakly by `weak` on `/content/r/c`.
    fn store() -> Node {
        let references = Node::default().child(
            UUID,
            mirror_key(&[
                "content/r/a/ref1",
                "content/r/b/ref1",
                "content/r/a/ref2",
                "ref",
            ]),
        );
        let weak = Node::default().child(UUID, mirror_key(&["content/r/c/weak"]));
        let definition = Node::typed("oak:QueryIndexDefinition")
            .string("type", "reference")
            .child(":references", references)
            .child(":weakreferences", weak);
        Node::default().child(
            "oak:index",
            Node::typed("nt:unstructured").child("reference", definition),
        )
    }

    fn typed(name: &str, operator: Operator, kind: PropertyType, value: &str) -> Filter {
        let mut filter = filter(PathRestriction::NoRestriction, "/");
        restrict(&mut filter, name, operator, kind, value);
        filter
    }

    fn restrict(
        filter: &mut Filter,
        name: &str,
        operator: Operator,
        kind: PropertyType,
        value: &str,
    ) {
        let value = PropertyValue::single(kind, Value::String(value.into()));
        filter
            .restrict_property(name, operator, Some(value), Some(kind), NO_STORE)
            .expect("restricted");
    }

    fn rows(root: &NodeState<'_>, filter: &Filter) -> Result<Vec<String>, QueryError> {
        let settings = Settings::IMAGE;
        let mut cursor = query(filter, root, &settings)?;
        let mut rows = Vec::new();
        while let Some(row) = cursor.next_row()? {
            rows.push(row.path);
        }
        Ok(rows)
    }

    /// Oak's rows for the key under `storage`, worked out independently of
    /// the walk: the property paths depth-first in stored order, those
    /// named `name` (all for `None`), each as its parent, each once.
    fn expected(root: &NodeState<'_>, storage: &str, name: Option<&str>) -> Vec<String> {
        let mut paths = Vec::new();
        depth_first(
            &at(root, &format!("oak:index/reference/{storage}/{UUID}")),
            "",
            &mut paths,
        );
        let mut rows: Vec<String> = Vec::new();
        for path in paths {
            if name.is_some_and(|name| !path.ends_with(&format!("/{name}"))) {
                continue;
            }
            let parent = parent_path(&path).to_owned();
            if !rows.contains(&parent) {
                rows.push(parent);
            }
        }
        rows
    }

    /// QI §8.1 #17, QE §14 #26–#27: every referrer once; one property's
    /// referrers; the weak references; the root's own property is `/`.
    #[test]
    fn referrers_are_found_once_each_by_property_name() {
        with_root(&store(), |root| {
            let every = typed("*", Operator::Equal, PropertyType::Reference, UUID);
            let all = rows(root, &every).expect("rows");
            assert_eq!(all, expected(root, ":references", None));
            assert_eq!(all.len(), 3, "{all:?}");
            assert!(all.contains(&"/".to_owned()));

            let ref2 = typed("ref2", Operator::Equal, PropertyType::Reference, UUID);
            assert_eq!(rows(root, &ref2).expect("rows"), ["/content/r/a"]);
            let ref1 = typed("ref1", Operator::Equal, PropertyType::Reference, UUID);
            assert_eq!(
                rows(root, &ref1).expect("rows"),
                expected(root, ":references", Some("ref1"))
            );

            let weak = typed("*", Operator::Equal, PropertyType::WeakReference, UUID);
            assert_eq!(rows(root, &weak).expect("rows"), ["/content/r/c"]);
            let unknown = typed("*", Operator::Equal, PropertyType::Reference, "nope");
            assert!(rows(root, &unknown).expect("rows").is_empty());
        });
    }

    /// QI §8.1 #17, QE §6.4: the plan text, exactly; a quote is doubled.
    #[test]
    fn the_plan_names_the_first_typed_restriction() {
        let every = typed("*", Operator::Equal, PropertyType::Reference, UUID);
        assert_eq!(
            plan_text(&every).expect("text"),
            format!("reference\n    on: property([*], 'Reference') = '{UUID}'\n")
        );
        let weak = typed("weak", Operator::Equal, PropertyType::WeakReference, "it's");
        assert_eq!(
            plan_text(&weak).expect("text"),
            "reference\n    on: property([weak], 'WeakReference') = 'it''s'\n"
        );
        // Whatever the operator.
        let range = typed("ref", Operator::GreaterThan, PropertyType::Reference, "a");
        assert_eq!(
            plan_text(&range).expect("text"),
            "reference\n    on: property([ref], 'Reference') = 'a'\n"
        );
        let untyped = filter(PathRestriction::NoRestriction, "/");
        assert_eq!(plan_text(&untyped).expect("text"), "reference\n\n");
        // A typed restriction without `first` fails as Oak's `getPlan`.
        let mut no_first = filter(PathRestriction::NoRestriction, "/");
        let mut restriction = PropertyRestriction::new("ref".to_owned());
        restriction.property_type = Some(PropertyType::Reference);
        no_first
            .property_restrictions
            .put("ref".into(), restriction);
        let error = plan_text(&no_first).expect_err("no first");
        assert_eq!(error.java_class, "java.lang.NullPointerException");
    }

    /// QI §2.6.1: 1 for a typed equality and nothing else; the definition
    /// is never read.
    #[test]
    fn only_a_typed_equality_costs_one() {
        let every = typed("*", Operator::Equal, PropertyType::Reference, UUID);
        assert_eq!(cost(&every).to_bits(), COST.to_bits());
        let weak = typed("w", Operator::Equal, PropertyType::WeakReference, UUID);
        assert_eq!(cost(&weak).to_bits(), 1.0f64.to_bits());
        let range = typed("ref", Operator::GreaterThan, PropertyType::Reference, UUID);
        assert!(cost(&range).is_infinite());
        let string = typed("ref", Operator::Equal, PropertyType::String, UUID);
        assert!(cost(&string).is_infinite());
        let mut native = typed("*", Operator::Equal, PropertyType::Reference, UUID);
        native.property_restrictions.put(
            "native*lucene".into(),
            PropertyRestriction::new("native*lucene".to_owned()),
        );
        assert!(cost(&native).is_infinite());
    }

    /// QI §2.6.2: no definition, no rows; a range or untyped restriction
    /// selects nothing either.
    #[test]
    fn without_the_definition_or_an_equality_there_are_no_rows() {
        with_root(&Node::default(), |root| {
            let every = typed("*", Operator::Equal, PropertyType::Reference, UUID);
            assert!(rows(root, &every).expect("rows").is_empty());
        });
        with_root(&store(), |root| {
            let range = typed("ref1", Operator::GreaterThan, PropertyType::Reference, "0");
            assert!(rows(root, &range).expect("rows").is_empty());
        });
    }

    /// `getChildNode` of a key that is no valid name throws when the
    /// strategy's iterator is taken, so while the rows are read.
    #[test]
    fn a_key_that_is_no_name_is_oak_s_illegal_argument() {
        with_root(&store(), |root| {
            for key in ["", "a/b"] {
                let filter = typed("*", Operator::Equal, PropertyType::Reference, key);
                let error = rows(root, &filter).expect_err("invalid");
                assert_eq!(error.java_class, "java.lang.IllegalArgumentException");
                assert_eq!(error.message, format!("Invalid name: {key}"));
                assert_eq!(error.phase, crate::query::ErrorPhase::WhileIterating);
            }
        });
    }

    /// QI §2.6.2: `ALL_CHILDREN` prunes the property paths before they are
    /// mapped to their parents.
    #[test]
    fn a_descendant_restriction_prunes_the_property_paths() {
        with_root(&store(), |root| {
            let mut below = typed("*", Operator::Equal, PropertyType::Reference, UUID);
            below.restrict_path(Some("/content/r/a"), PathRestriction::AllChildren);
            assert_eq!(rows(root, &below).expect("rows"), ["/content/r/a"]);
        });
    }
}
