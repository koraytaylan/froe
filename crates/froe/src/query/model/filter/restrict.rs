//! How conditions reach a filter: `FilterImpl.restrictProperty`,
//! `restrictPropertyAsList`, `addRestriction` with
//! `PropertyRestriction.equals`, `restrictPath`, the full-text setters
//! (QE §4.3), and the fake restrictions `SelectorImpl.createFilter` adds
//! for auxiliary columns and query options (QE §4.2 steps 2 and 5,
//! QI §6.1).
//!
//! Ported from Oak 1.90.0 `oak-core` `query/index/FilterImpl.java`,
//! `query/ast/SelectorImpl.java` and `oak-query-spi`
//! `spi/query/Filter.java` (Apache-2.0).

use crate::query::QueryError;
use crate::query::model::ast::{Column, FullTextExpression, Operator};
use crate::query::model::values::compare::equal;
use crate::query::model::values::conversion::{BinaryContent, NO_STORE, ValueError};
use crate::query::model::values::{JavaText, PropertyType, PropertyValue, Value};

use super::{Filter, PathRestriction, PropertyRestriction, is_ancestor, parent_path};

/// `JoinConditionImpl.SPECIAL_PATH_PREFIX`: a join's placeholder path,
/// known only at run time (QE §8.2).
const SPECIAL_PATH_PREFIX: &str = "//";

/// `QueryConstants.OAK_SCORE_EXPLANATION`.
const OAK_SCORE_EXPLANATION: &str = "oak:scoreExplanation";

/// `QueryConstants.REP_EXCERPT`.
const REP_EXCERPT: &str = "rep:excerpt";

/// `QueryConstants.REP_FACET`.
const REP_FACET: &str = "rep:facet";

/// `IndexConstants.INDEX_NAME_OPTION`: `OPTION(INDEX NAME x)`.
const INDEX_NAME_OPTION: &str = ":indexName";

/// `IndexConstants.INDEX_TAG_OPTION`: `OPTION(INDEX TAG x)`.
const INDEX_TAG_OPTION: &str = ":indexTag";

impl Filter {
    /// `restrictProperty(name, op, v, propertyType)`: one restriction from
    /// one operator (QE §4.3), added unless an `equals` one is already in
    /// the property's list. `value` `None` is Java's `null`;
    /// `property_type` `None` is `UNDEFINED` (the three-argument overload).
    ///
    /// # Errors
    ///
    /// A failed read of a stored binary `equals` compares.
    pub(crate) fn restrict_property(
        &mut self,
        property_name: impl Into<JavaText>,
        operator: Operator,
        value: Option<PropertyValue>,
        property_type: Option<PropertyType>,
        binaries: &dyn BinaryContent,
    ) -> Result<(), QueryError> {
        let restriction = build(property_name, operator, value, None, property_type);
        self.add_restriction(restriction, binaries)
    }

    /// [`restrict_property`](Self::restrict_property) of a value read
    /// from the property state `origin` (a join's, [`PropertyRestriction::origin`]).
    ///
    /// # Errors
    ///
    /// As [`restrict_property`](Self::restrict_property).
    pub(crate) fn restrict_property_from(
        &mut self,
        property_name: impl Into<JavaText>,
        operator: Operator,
        value: Option<PropertyValue>,
        origin: crate::query::model::values::conversion::Origin,
        binaries: &dyn BinaryContent,
    ) -> Result<(), QueryError> {
        let mut restriction = build(property_name, operator, value, None, None);
        restriction.origin = origin;
        self.add_restriction(restriction, binaries)
    }

    /// [`restrict_property`](Self::restrict_property) with
    /// `PropertyValues.newString(units)`: a STRING value given as Java's
    /// UTF-16 units, kept exactly when they hold a lone surrogate (a
    /// `LikePattern` bound, QL §8.4) in the restriction's `value_units`.
    ///
    /// # Errors
    ///
    /// As [`restrict_property`](Self::restrict_property).
    #[cfg(test)]
    pub(crate) fn restrict_property_units(
        &mut self,
        property_name: impl Into<JavaText>,
        operator: Operator,
        units: &[u16],
        property_type: Option<PropertyType>,
        binaries: &dyn BinaryContent,
    ) -> Result<(), QueryError> {
        let value = PropertyValue::single(PropertyType::String, Value::String(units.into()));
        let restriction = build(property_name, operator, Some(value), None, property_type);
        self.add_restriction(restriction, binaries)
    }

    /// `restrictPropertyAsList(name, list)`: an `IN` restriction, type
    /// `UNDEFINED`, added unless an `equals` one exists.
    ///
    /// # Errors
    ///
    /// As [`restrict_property`](Self::restrict_property).
    pub(crate) fn restrict_property_as_list(
        &mut self,
        property_name: impl Into<JavaText>,
        list: Vec<PropertyValue>,
        binaries: &dyn BinaryContent,
    ) -> Result<(), QueryError> {
        let mut restriction = PropertyRestriction::new(property_name.into());
        restriction.list = Some(list);
        self.add_restriction(restriction, binaries)
    }

    /// `addRestriction`: appended to the property's list (the key enters
    /// the `HashMap` with its first restriction) unless one already there
    /// `equals` it, compared in list order.
    fn add_restriction(
        &mut self,
        restriction: PropertyRestriction,
        binaries: &dyn BinaryContent,
    ) -> Result<(), QueryError> {
        for old in self.property_restrictions.get(&restriction.property_name) {
            if old.java_equals(&restriction, binaries)? {
                return Ok(());
            }
        }
        self.property_restrictions
            .put(restriction.property_name.clone(), restriction);
        Ok(())
    }

    /// `restrictPath(addedPath, addedPathRestriction)`: intersect with the
    /// current path restriction (the table of QE §4.3). `None` is `/` (a
    /// path unknown while preparing). A `//…` path, a join's placeholder,
    /// only extends `pathPlan` with `<path><restriction>`.
    ///
    /// Where the intersection is empty the filter is
    /// [`set_always_false`](Self::set_always_false), and Oak's assignments
    /// after that call still run: a `PARENT` or `EXACT` path then replaces
    /// the root `EXACT` it left.
    pub(crate) fn restrict_path(
        &mut self,
        added_path: Option<impl Into<JavaText>>,
        added: PathRestriction,
    ) {
        let added_path = &added_path.map_or_else(|| JavaText::from("/"), Into::into);
        if added_path.lossy().starts_with(SPECIAL_PATH_PREFIX) {
            // A join's placeholder, which froe writes as Rust text.
            let mut plan = match self.path_plan.take() {
                None => String::new(),
                Some(plan) => plan + " && ",
            };
            plan.push_str(added_path.lossy());
            plan.push_str(added.java_text());
            self.path_plan = Some(plan);
            return;
        }
        let current = self.path_restriction;
        let path = &self.path.clone();
        match added {
            PathRestriction::NoRestriction => {}
            PathRestriction::Parent => {
                // PARENT after PARENT is ignored (it is fast anyway).
                if matches!(
                    current,
                    PathRestriction::Exact
                        | PathRestriction::AllChildren
                        | PathRestriction::DirectChildren
                ) && !is_ancestor(path, added_path)
                {
                    self.set_always_false();
                }
                self.path_restriction = PathRestriction::Parent;
                self.path = added_path.clone();
            }
            PathRestriction::Exact => {
                let empty = match current {
                    PathRestriction::NoRestriction => false,
                    PathRestriction::Parent => !is_ancestor(added_path, path),
                    PathRestriction::Exact => added_path != path,
                    PathRestriction::AllChildren => !is_ancestor(path, added_path),
                    PathRestriction::DirectChildren => parent_path(added_path) != *path,
                };
                if empty {
                    self.set_always_false();
                }
                self.path = added_path.clone();
                self.path_restriction = PathRestriction::Exact;
            }
            PathRestriction::AllChildren => match current {
                PathRestriction::NoRestriction => {
                    self.path = added_path.clone();
                    self.path_restriction = PathRestriction::AllChildren;
                }
                PathRestriction::Parent | PathRestriction::Exact => {
                    if !is_ancestor(added_path, path) {
                        self.set_always_false();
                    }
                }
                PathRestriction::AllChildren => {
                    if is_ancestor(path, added_path) {
                        self.path = added_path.clone();
                    } else if path != added_path && !is_ancestor(added_path, path) {
                        self.set_always_false();
                    }
                }
                PathRestriction::DirectChildren => {
                    if path != added_path && !is_ancestor(added_path, path) {
                        self.set_always_false();
                    }
                }
            },
            PathRestriction::DirectChildren => match current {
                PathRestriction::NoRestriction => {
                    self.path = added_path.clone();
                    self.path_restriction = PathRestriction::DirectChildren;
                }
                PathRestriction::Parent => {
                    if !is_ancestor(added_path, path) {
                        self.set_always_false();
                    }
                }
                PathRestriction::Exact => {
                    if parent_path(path) != *added_path {
                        self.set_always_false();
                    }
                }
                PathRestriction::AllChildren => {
                    if path != added_path && !is_ancestor(path, added_path) {
                        self.set_always_false();
                    } else {
                        self.path = added_path.clone();
                        self.path_restriction = PathRestriction::DirectChildren;
                    }
                }
                PathRestriction::DirectChildren => {
                    if path != added_path {
                        self.set_always_false();
                    }
                }
            },
        }
    }

    /// `restrictFulltextCondition(condition)`: appends to the deprecated
    /// list.
    pub(crate) fn restrict_fulltext_condition(&mut self, condition: String) {
        self.fulltext_conditions.push(condition);
    }

    /// `setFullTextConstraint(constraint)`.
    pub(crate) fn set_full_text_constraint(&mut self, constraint: Option<FullTextExpression>) {
        self.full_text_constraint = constraint;
    }

    /// `createFilter` step 2 (QE §4.2, QI §6.1): for each of the query's
    /// columns on this selector, by column name, `oak:scoreExplanation`
    /// adds `oak:scoreExplanation IS NOT NULL`, a name starting with
    /// `rep:excerpt` adds `rep:excerpt = '<name>'` and one starting with
    /// `rep:facet` adds `rep:facet = '<name>'`.
    ///
    /// # Errors
    ///
    /// None in practice: the values are strings, which `equals` compares
    /// without reading a binary.
    pub(crate) fn restrict_columns(&mut self, columns: &[Column]) -> Result<(), QueryError> {
        for column in columns {
            if column.selector_name != self.selector_name {
                continue;
            }
            let name = &column.column_name;
            if *name == OAK_SCORE_EXPLANATION {
                self.restrict_property(name, Operator::NotEqual, None, None, NO_STORE)?;
            } else if name.lossy().starts_with(REP_EXCERPT) {
                self.restrict_property(
                    REP_EXCERPT,
                    Operator::Equal,
                    Some(string(name.clone())),
                    None,
                    NO_STORE,
                )?;
            } else if name.lossy().starts_with(REP_FACET) {
                self.restrict_property(
                    REP_FACET,
                    Operator::Equal,
                    Some(string(name.clone())),
                    None,
                    NO_STORE,
                )?;
            }
        }
        Ok(())
    }

    /// `createFilter` step 5 (QE §4.2): `OPTION(INDEX NAME x)` adds
    /// `:indexName = 'x'`, then `OPTION(INDEX TAG t)` adds
    /// `:indexTag = 't'`.
    ///
    /// # Errors
    ///
    /// As [`restrict_columns`](Self::restrict_columns).
    pub(crate) fn restrict_options(&mut self) -> Result<(), QueryError> {
        if let Some(name) = self.query_options.index_name.clone() {
            self.restrict_property(
                INDEX_NAME_OPTION,
                Operator::Equal,
                Some(string(name.into())),
                None,
                NO_STORE,
            )?;
        }
        if let Some(tag) = self.query_options.index_tag.clone() {
            self.restrict_property(
                INDEX_TAG_OPTION,
                Operator::Equal,
                Some(string(tag.into())),
                None,
                NO_STORE,
            )?;
        }
        Ok(())
    }
}

/// `PropertyValues.newString(text)`.
fn string(text: JavaText) -> PropertyValue {
    PropertyValue::single(PropertyType::String, Value::String(text))
}

/// The units of a single STRING value that holds an unpaired surrogate,
/// which the restriction keeps in its `value_units`.
fn unpaired_units(value: Option<&PropertyValue>) -> Option<Vec<u16>> {
    match value?.values.as_slice() {
        [Value::String(text)] if text.has_unpaired_surrogate() => Some(text.units().into_owned()),
        _ => None,
    }
}

/// The restriction `restrictProperty` builds for `operator` (QE §4.3).
/// A STRING value holding an unpaired surrogate also sets `value_units`.
fn build(
    property_name: impl Into<JavaText>,
    operator: Operator,
    value: Option<PropertyValue>,
    value_units: Option<Vec<u16>>,
    property_type: Option<PropertyType>,
) -> PropertyRestriction {
    let value_units = value_units.or_else(|| unpaired_units(value.as_ref()));
    let mut restriction = PropertyRestriction::new(property_name.into());
    restriction.property_type = property_type;
    match operator {
        Operator::Equal => {
            restriction.first.clone_from(&value);
            restriction.last = value;
            restriction.first_including = true;
            restriction.last_including = true;
        }
        Operator::NotEqual => {
            // A null value leaves the "is not null" restriction.
            if value.is_some() {
                restriction.is_not = true;
                restriction.not = value;
            }
        }
        Operator::GreaterThan => restriction.first = value,
        Operator::GreaterOrEqual => {
            restriction.first = value;
            restriction.first_including = true;
        }
        Operator::LessThan => restriction.last = value,
        Operator::LessOrEqual => {
            restriction.last = value;
            restriction.last_including = true;
        }
        Operator::Like => {
            restriction.is_like = true;
            restriction.first = value;
        }
    }
    if restriction.first.is_some() || restriction.last.is_some() || restriction.not.is_some() {
        restriction.value_units = value_units;
    }
    restriction
}

impl PropertyRestriction {
    /// `equals` (Eclipse-generated): `first`, `firstIncluding`, `isLike`,
    /// `last`, `lastIncluding`, `isNot`, `not`, `list`, `propertyName` and
    /// `propertyType`, in that order, the first difference deciding. Values
    /// are equal when `compareTo` is 0 (`PropertyStateValue.equals`), so
    /// DECIMAL `1.0` equals `1.00`; a value carrying exact units compares
    /// them as `String.compareTo` would.
    ///
    /// # Errors
    ///
    /// A failed read of a stored binary compared.
    pub(crate) fn java_equals(
        &self,
        other: &Self,
        binaries: &dyn BinaryContent,
    ) -> Result<bool, QueryError> {
        let mine = self.value_units.as_deref();
        let theirs = other.value_units.as_deref();
        Ok(optional_equal(
            self.first.as_ref(),
            mine,
            other.first.as_ref(),
            theirs,
            binaries,
        )? && self.first_including == other.first_including
            && self.is_like == other.is_like
            && optional_equal(
                self.last.as_ref(),
                mine,
                other.last.as_ref(),
                theirs,
                binaries,
            )?
            && self.last_including == other.last_including
            && self.is_not == other.is_not
            && optional_equal(
                self.not.as_ref(),
                mine,
                other.not.as_ref(),
                theirs,
                binaries,
            )?
            && lists_equal(self.list.as_deref(), other.list.as_deref(), binaries)?
            && self.property_name == other.property_name
            && self.property_type == other.property_type)
    }
}

/// `a == null ? b == null : a.equals(b)`.
fn optional_equal(
    first: Option<&PropertyValue>,
    first_units: Option<&[u16]>,
    second: Option<&PropertyValue>,
    second_units: Option<&[u16]>,
    binaries: &dyn BinaryContent,
) -> Result<bool, QueryError> {
    match (first, second) {
        (None, None) => Ok(true),
        (Some(first), Some(second)) => {
            if first_units.is_none() && second_units.is_none() {
                return equal(first, second, binaries).map_err(ValueError::into_query_error);
            }
            // `compareTo` of two single STRING values compares their units;
            // any other shape differs from a STRING with exact units.
            Ok(
                match (
                    string_units(first, first_units),
                    string_units(second, second_units),
                ) {
                    (Some(first), Some(second)) => first == second,
                    _ => false,
                },
            )
        }
        _ => Ok(false),
    }
}

/// The units of a single STRING value: `units` when it carries them.
fn string_units(value: &PropertyValue, units: Option<&[u16]>) -> Option<Vec<u16>> {
    if value.property_type != PropertyType::String || value.values.len() != 1 {
        return None;
    }
    if let Some(units) = units {
        return Some(units.to_vec());
    }
    match value.values.first() {
        Some(Value::String(text)) => Some(text.units().into_owned()),
        _ => None,
    }
}

/// `ArrayList.equals` under the null test: the same length and each pair
/// `equals`.
fn lists_equal(
    first: Option<&[PropertyValue]>,
    second: Option<&[PropertyValue]>,
    binaries: &dyn BinaryContent,
) -> Result<bool, QueryError> {
    match (first, second) {
        (None, None) => Ok(true),
        (Some(first), Some(second)) => {
            if first.len() != second.len() {
                return Ok(false);
            }
            for (a, b) in first.iter().zip(second) {
                if !equal(a, b, binaries).map_err(ValueError::into_query_error)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::java_hash::GenericJavaHashSet;
    use crate::query::model::ast::{QueryOptions, Selector};
    use crate::query::model::values::JavaBigDecimal;

    use PathRestriction::{AllChildren, DirectChildren, Exact, NoRestriction, Parent};

    fn filter() -> Filter {
        let selector = Selector {
            node_type: "nt:base".to_owned(),
            node_type_name: Some("nt:base".to_owned()),
            is_mixin: false,
            selector_name: "s".to_owned(),
            matches_all_types: true,
            supertypes: GenericJavaHashSet::new(),
            primary_types: GenericJavaHashSet::new(),
            mixin_types: GenericJavaHashSet::new(),
        };
        Filter::new(&selector, "q".to_owned(), QueryOptions::default())
    }

    fn at(restriction: PathRestriction, path: &str) -> Filter {
        let mut filter = filter();
        filter.path = path.into();
        filter.path_restriction = restriction;
        filter
    }

    /// `(current, current path, added, added path) → (restriction, path,
    /// always false)`: every cell of QE §4.3's table, each condition both
    /// ways.
    #[rustfmt::skip]
    const TABLE: &[(PathRestriction, &str, PathRestriction, &str, PathRestriction, &str, bool)] = &[
        // Added NO_RESTRICTION: unchanged.
        (NoRestriction, "/", NoRestriction, "/x", NoRestriction, "/", false),
        (Parent, "/a/b", NoRestriction, "/x", Parent, "/a/b", false),
        (Exact, "/a/b", NoRestriction, "/x", Exact, "/a/b", false),
        (AllChildren, "/a/b", NoRestriction, "/x", AllChildren, "/a/b", false),
        (DirectChildren, "/a/b", NoRestriction, "/x", DirectChildren, "/a/b", false),
        // Added PARENT p.
        (NoRestriction, "/", Parent, "/a", Parent, "/a", false),
        (Parent, "/a/b", Parent, "/x", Parent, "/x", false),
        (Exact, "/a/b", Parent, "/a/b/c", Parent, "/a/b/c", false),
        (Exact, "/a/b", Parent, "/x", Parent, "/x", true),
        (AllChildren, "/a/b", Parent, "/a/b/c/d", Parent, "/a/b/c/d", false),
        (AllChildren, "/a/b", Parent, "/a/b", Parent, "/a/b", true),
        (DirectChildren, "/a/b", Parent, "/a/b/c", Parent, "/a/b/c", false),
        (DirectChildren, "/a/b", Parent, "/a", Parent, "/a", true),
        // Added EXACT p.
        (NoRestriction, "/", Exact, "/a", Exact, "/a", false),
        (Parent, "/a/b", Exact, "/a", Exact, "/a", false),
        (Parent, "/a/b", Exact, "/", Exact, "/", false),
        (Parent, "/a/b", Exact, "/a/b", Exact, "/a/b", true),
        (Exact, "/a/b", Exact, "/a/b", Exact, "/a/b", false),
        (Exact, "/a/b", Exact, "/a/c", Exact, "/a/c", true),
        (AllChildren, "/a", Exact, "/a/b/c", Exact, "/a/b/c", false),
        (AllChildren, "/a", Exact, "/a", Exact, "/a", true),
        (DirectChildren, "/a", Exact, "/a/b", Exact, "/a/b", false),
        (DirectChildren, "/a", Exact, "/a/b/c", Exact, "/a/b/c", true),
        (DirectChildren, "/", Exact, "/a", Exact, "/a", false),
        // Added ALL_CHILDREN p.
        (NoRestriction, "/", AllChildren, "/a", AllChildren, "/a", false),
        (Parent, "/a/b", AllChildren, "/a", Parent, "/a/b", false),
        (Parent, "/a/b", AllChildren, "/a/b", Exact, "/", true),
        (Exact, "/a/b", AllChildren, "/", Exact, "/a/b", false),
        (Exact, "/a/b", AllChildren, "/x", Exact, "/", true),
        (AllChildren, "/a", AllChildren, "/a/b", AllChildren, "/a/b", false),
        (AllChildren, "/a/b", AllChildren, "/a/b", AllChildren, "/a/b", false),
        (AllChildren, "/a/b", AllChildren, "/a", AllChildren, "/a/b", false),
        (AllChildren, "/a/b", AllChildren, "/a/c", Exact, "/", true),
        (DirectChildren, "/a/b", AllChildren, "/a/b", DirectChildren, "/a/b", false),
        (DirectChildren, "/a/b", AllChildren, "/a", DirectChildren, "/a/b", false),
        (DirectChildren, "/a/b", AllChildren, "/a/b/c", Exact, "/", true),
        // Added DIRECT_CHILDREN p.
        (NoRestriction, "/", DirectChildren, "/a", DirectChildren, "/a", false),
        (Parent, "/a/b", DirectChildren, "/a", Parent, "/a/b", false),
        (Parent, "/a/b", DirectChildren, "/x", Exact, "/", true),
        (Exact, "/a/b", DirectChildren, "/a", Exact, "/a/b", false),
        (Exact, "/a/b", DirectChildren, "/", Exact, "/", true),
        (AllChildren, "/a", DirectChildren, "/a", DirectChildren, "/a", false),
        (AllChildren, "/a", DirectChildren, "/a/b", DirectChildren, "/a/b", false),
        (AllChildren, "/a/b", DirectChildren, "/a", Exact, "/", true),
        (DirectChildren, "/a", DirectChildren, "/a", DirectChildren, "/a", false),
        (DirectChildren, "/a", DirectChildren, "/a/b", Exact, "/", true),
    ];

    #[test]
    fn every_path_restriction_intersection_follows_qe_4_3() {
        for &(current, path, added, added_path, restriction, expected_path, always_false) in TABLE {
            let mut filter = at(current, path);
            filter.restrict_path(Some(added_path), added);
            let case = format!("{current:?} {path} + {added:?} {added_path}");
            assert_eq!(filter.path_restriction, restriction, "{case}");
            assert_eq!(filter.path, expected_path, "{case}");
            assert_eq!(filter.always_false, always_false, "{case}");
        }
    }

    #[test]
    fn every_cell_of_the_table_is_covered() {
        let all = [NoRestriction, Parent, Exact, AllChildren, DirectChildren];
        for current in all {
            for added in all {
                assert!(
                    TABLE.iter().any(|row| row.0 == current && row.2 == added),
                    "{current:?} + {added:?}"
                );
            }
        }
    }

    #[test]
    fn always_false_survives_later_restrictions() {
        let mut filter = at(Exact, "/a");
        filter.restrict_path(Some("/b"), Exact);
        assert!(filter.always_false);
        filter.restrict_path(Some("/b"), Exact);
        filter.restrict_path(Some("/b"), AllChildren);
        assert!(filter.always_false);
        // `/b//*` over `EXACT /b`: `/b` is not below itself, so false again.
        assert_eq!(
            (filter.path_restriction, filter.path.as_str()),
            (Exact, Some("/"))
        );
    }

    #[test]
    fn an_unknown_path_is_the_root_and_a_join_placeholder_only_extends_the_plan() {
        let mut filter = at(AllChildren, "/a");
        filter.restrict_path(None::<&str>, DirectChildren);
        assert!(filter.always_false, "/ is not /a nor below it");
        let mut filter = at(AllChildren, "/a");
        filter.restrict_path(Some("//s1"), DirectChildren);
        filter.restrict_path(Some("//s2"), AllChildren);
        assert_eq!(filter.path_plan.as_deref(), Some("//s1/* && //s2//*"));
        assert_eq!(
            (filter.path_restriction, filter.path.as_str()),
            (AllChildren, Some("/a"))
        );
        assert!(!filter.always_false);
    }

    fn string(text: &str) -> PropertyValue {
        super::string(crate::java_text::JavaText::from(text))
    }

    fn restricted(operator: Operator, value: Option<PropertyValue>) -> PropertyRestriction {
        let mut filter = filter();
        filter
            .restrict_property("p", operator, value, Some(PropertyType::Long), NO_STORE)
            .expect("in memory");
        filter.property_restrictions_of("p")[0].clone()
    }

    #[test]
    fn each_operator_sets_its_fields() {
        let v = Some(string("v"));
        let equal = restricted(Operator::Equal, v.clone());
        assert_eq!((&equal.first, &equal.last), (&v, &v));
        assert!(equal.first_including && equal.last_including);
        assert_eq!(equal.property_type, Some(PropertyType::Long));
        assert_eq!(equal.sort_order(), 10);
        let null = restricted(Operator::Equal, None);
        assert!(null.is_null_restriction());
        let not = restricted(Operator::NotEqual, v.clone());
        assert!(not.is_not && not.not == v && not.first.is_none());
        assert!(!not.is_not_null_restriction());
        let not_null = restricted(Operator::NotEqual, None);
        assert!(not_null.is_not_null_restriction() && !not_null.is_not);
        let greater = restricted(Operator::GreaterThan, v.clone());
        assert!(greater.first == v && !greater.first_including && greater.last.is_none());
        let at_least = restricted(Operator::GreaterOrEqual, v.clone());
        assert!(at_least.first == v && at_least.first_including);
        let less = restricted(Operator::LessThan, v.clone());
        assert!(less.last == v && !less.last_including && less.first.is_none());
        let at_most = restricted(Operator::LessOrEqual, v.clone());
        assert!(at_most.last == v && at_most.last_including);
        let like = restricted(Operator::Like, v.clone());
        assert!(like.is_like && like.first == v && like.last.is_none());
        assert!(!like.first_including);
    }

    #[test]
    fn restrictions_accumulate_without_intersecting_and_skip_equal_duplicates() {
        let mut filter = filter();
        let decimal = |text: &str| {
            PropertyValue::single(
                PropertyType::Decimal,
                Value::Decimal(JavaBigDecimal::parse(text).expect("decimal")),
            )
        };
        let mut add = |operator, value| {
            filter
                .restrict_property("p", operator, Some(value), None, NO_STORE)
                .expect("in memory");
        };
        add(Operator::GreaterThan, decimal("1"));
        add(Operator::GreaterThan, decimal("2"));
        add(Operator::Equal, decimal("1.0"));
        // `compareTo == 0`: 1.00 equals 1.0.
        add(Operator::Equal, decimal("1.00"));
        add(Operator::GreaterThan, decimal("1"));
        // A different type is a different restriction.
        filter
            .restrict_property(
                "p",
                Operator::Equal,
                Some(decimal("1.0")),
                Some(PropertyType::Decimal),
                NO_STORE,
            )
            .expect("in memory");
        let list = filter.property_restrictions_of("p");
        assert_eq!(list.len(), 4);
        assert_eq!(filter.property_restriction("p"), Some(&list[2]));
    }

    #[test]
    fn in_lists_compare_element_by_element() {
        let mut filter = filter();
        for list in [
            vec![string("a"), string("b")],
            vec![string("a"), string("b")],
            vec![string("a")],
            vec![string("b"), string("a")],
        ] {
            filter
                .restrict_property_as_list("p", list, NO_STORE)
                .expect("in memory");
        }
        let list = filter.property_restrictions_of("p");
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].sort_order(), 5);
        assert_eq!(list[0].property_type, None);
    }

    #[test]
    fn a_lone_surrogate_bound_is_kept_exactly() {
        let mut filter = filter();
        // `LIKE 'a\u{D7FF}%'`: the upper bound `a` + U+D800.
        let lone = [u16::from(b'a'), 0xD800];
        let replaced: Vec<u16> = "a\u{FFFD}".encode_utf16().collect();
        filter
            .restrict_property_units("p", Operator::LessThan, &lone, None, NO_STORE)
            .expect("in memory");
        // The same text with U+FFFD is another restriction in Oak.
        filter
            .restrict_property_units("p", Operator::LessThan, &replaced, None, NO_STORE)
            .expect("in memory");
        filter
            .restrict_property_units("p", Operator::LessThan, &lone, None, NO_STORE)
            .expect("in memory");
        let list = filter.property_restrictions_of("p");
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].value_units.as_deref(), Some(&lone[..]));
        // The value itself is the exact Java string too (the UTF-16
        // follow-up), not `a` + U+FFFD.
        assert_eq!(
            list[0].last.as_ref().map(|value| value.values.clone()),
            Some(vec![crate::query::model::values::Value::String(
                crate::java_text::JavaText::from_units(&lone)
            )])
        );
        assert_eq!(list[1].value_units, None);
        // Valid units carry no extension.
        filter
            .restrict_property_units("q", Operator::Equal, &replaced, None, NO_STORE)
            .expect("in memory");
        assert_eq!(filter.property_restrictions_of("q")[0].value_units, None);
    }

    fn column(selector: &str, name: &str) -> Column {
        Column {
            selector_name: selector.to_owned(),
            property_name: name.into(),
            column_name: name.into(),
            facet: name.starts_with(REP_FACET),
        }
    }

    #[test]
    fn auxiliary_columns_add_fake_restrictions() {
        let mut filter = filter();
        let columns = [
            column("s", "jcr:path"),
            column("s", "rep:excerpt"),
            column("s", "rep:excerpt(text)"),
            column("s", "rep:excerpt"),
            column("s", "rep:facet(tags)"),
            column("s", "oak:scoreExplanation"),
            column("other", "rep:facet(other)"),
        ];
        filter.restrict_columns(&columns).expect("strings");
        let excerpts = filter.property_restrictions_of(REP_EXCERPT);
        assert_eq!(excerpts.len(), 2);
        assert_eq!(excerpts[1].first, Some(string("rep:excerpt(text)")));
        assert_eq!(excerpts[1].sort_order(), 10);
        let facets = filter.property_restrictions_of(REP_FACET);
        assert_eq!(facets.len(), 1);
        assert_eq!(facets[0].first, Some(string("rep:facet(tags)")));
        let explanation = filter.property_restrictions_of(OAK_SCORE_EXPLANATION);
        assert!(explanation[0].is_not_null_restriction());
        assert_eq!(filter.property_restrictions_of("jcr:path"), []);
    }

    #[test]
    fn index_options_add_name_then_tag() {
        let mut filter = filter();
        filter.restrict_options().expect("strings");
        assert!(filter.property_restrictions.is_empty());
        filter.query_options.index_name = Some("lucene".to_owned());
        filter.query_options.index_tag = Some("fast".to_owned());
        filter.restrict_options().expect("strings");
        assert_eq!(
            filter
                .property_restriction(INDEX_NAME_OPTION)
                .and_then(|r| r.first.clone()),
            Some(string("lucene"))
        );
        assert_eq!(
            filter
                .property_restriction(INDEX_TAG_OPTION)
                .and_then(|r| r.first.clone()),
            Some(string("fast"))
        );
    }

    #[test]
    fn full_text_setters_store_what_they_are_given() {
        let mut filter = filter();
        filter.restrict_fulltext_condition("a".to_owned());
        filter.restrict_fulltext_condition("a".to_owned());
        assert_eq!(filter.fulltext_conditions, ["a", "a"]);
        let term = FullTextExpression::Term {
            property: None,
            text: "t".into(),
            not: false,
            escaped: false,
            boost: None,
        };
        filter.set_full_text_constraint(Some(term.clone()));
        assert_eq!(filter.full_text_constraint, Some(term));
        filter.set_full_text_constraint(None);
        assert_eq!(filter.full_text_constraint, None);
    }
}
