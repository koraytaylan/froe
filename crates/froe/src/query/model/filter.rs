//! A selector's filter: what Oak hands each query index to plan and answer
//! — `oak-core` `query/index/FilterImpl.java` over the `oak-query-spi`
//! `spi/query/Filter.java` types (QE §4.2, §4.3).
//!
//! `define-the-query-model` (task 1306) froze the data;
//! `build-selector-filters` (task 1321) adds the behaviour, ported from Oak
//! 1.90.0 (Apache-2.0, read at the `jackrabbit-oak-1.90.0` tag):
//!
//! * here — the constructors (`SelectorImpl`'s type sets, the copy
//!   constructor `AggregateIndex` uses), `setAlwaysFalse`,
//!   `getPropertyRestriction`'s `sortOrder` choice, `isNullRestriction`,
//!   `isNotNullRestriction`, `containsNativeConstraint`, and the native
//!   query text the Lucene features read;
//! * [`restrict`] — `restrictProperty`, `restrictPropertyAsList` and the
//!   `equals` that keeps a duplicate out, `restrictPath` (the intersection
//!   table of QE §4.3), the full-text setters, and the fake restrictions
//!   `SelectorImpl.createFilter` adds for auxiliary columns and options
//!   (QE §4.2, QI §6.1);
//! * [`text`] — the string forms: `PathRestriction.toString`,
//!   `getPathPlan`, `PropertyRestriction.toString` and
//!   `FilterImpl.toString`.
//!
//! **No range intersection.** Oak 1.90.0 keeps every restriction of a
//! property in its list (`addRestriction` drops only an `equals`
//! duplicate); `FilterImpl.maxValue`/`minValue` survive from the older
//! intersecting filter but nothing calls them, and neither does anything
//! call `testPath`, so froe ports none of the three. Indexes choose among a
//! property's restrictions with [`Filter::property_restriction`] or read
//! them all.
//!
//! **Values read from the store.** A join hands the filter a row's own
//! property (`EquiJoinConditionImpl.restrict`), which can be a stored
//! binary; Oak's `equals` and `toString` read it then, so the operations
//! that compare or print values take a
//! [`BinaryContent`](super::values::conversion::BinaryContent) and fail
//! where Oak's read does. The filter never converts a value; it records
//! where a restriction's value came from ([`PropertyRestriction::origin`]),
//! so the indexes that convert it read it as Oak reads that state.

pub(crate) mod restrict;
pub(crate) mod text;

use crate::java_hash::{GenericJavaHashSet, JavaListValuedHashMap};
#[cfg(test)]
use crate::query::QueryError;
#[cfg(test)]
use crate::query::indexes::property::unreadable;
#[cfg(test)]
use crate::query::indexes::type_registry::{SelectorTypeSets, TypeNode, selector_type_sets};
use crate::query::indexes::type_registry::{TypeSet, null_in};

use super::ast::{FullTextExpression, QueryOptions};
use super::values::conversion::{NO_STORE, Origin, text as value_text};
use super::values::{BinaryReference, JavaText, PropertyType, PropertyValue, Value};

/// `NativeFunctionImpl.NATIVE_PREFIX`: the start of the property name a
/// native function restricts (QI §6.1).
pub(crate) const NATIVE_PREFIX: &str = "native*";

/// `NodeTypeConstants.NT_BASE`: the type whose selector matches every node.
const NT_BASE: &str = "nt:base";

/// `Filter.PathRestriction`, in declaration order; `toString` is the text
/// each variant documents (QE §4.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PathRestriction {
    /// `NO_RESTRICTION`, `*`: every node.
    #[default]
    NoRestriction,
    /// `PARENT`, `/..`: the parent of the path.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "matched in production, constructed in tests")
    )]
    Parent,
    /// `EXACT`, the empty text: the node at the path.
    Exact,
    /// `DIRECT_CHILDREN`, `/*`: the path's children.
    DirectChildren,
    /// `ALL_CHILDREN`, `//*`: the path's descendants, the path excluded.
    AllChildren,
}

/// `Filter.PropertyRestriction`: one condition on one property (QE §4.3).
///
/// `restrictProperty` builds each restriction from one operator, so `first`
/// and `last` are both set only by `EQUAL`, which gives them one value —
/// Oak's `first == last` reference test in `sortOrder` (10) is therefore
/// "both are set" here.
///
/// Oak's `equals`/`hashCode` (Eclipse-generated) compare every field but
/// `isNot` and `not` enter only `equals`; `FilterImpl` uses `equals` to
/// skip a duplicate, never a hash collection. The derived `PartialEq` is
/// Rust's structural equality; Oak's is [`PropertyRestriction::java_equals`].
///
/// **Lone surrogates.** Oak's values are Java strings, and a `LIKE`
/// restriction's upper bound (`LikePattern.getUpperBound`, QL §8.4) can end
/// in a lone surrogate, which a [`Value::String`] cannot hold. Such a
/// restriction keeps the exact units in `value_units` (froe's extension,
/// task 1321): they are the text of every one of `first`, `last` and `not`
/// that is set, each of which holds the same text with U+FFFD in place of
/// the lone unit. [`Filter::restrict_property_units`] builds one;
/// `java_equals`, the string forms and [`Filter::native_value`] read the
/// units.
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors `PropertyRestriction`'s public fields one to one"
)]
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PropertyRestriction {
    /// `propertyName`, a Java string (a name an `XPath` escape made can
    /// hold an unpaired surrogate).
    pub(crate) property_name: JavaText,
    /// `first`: the lower bound, the `EQUAL` value or the `LIKE` pattern.
    pub(crate) first: Option<PropertyValue>,
    /// `firstIncluding`.
    pub(crate) first_including: bool,
    /// `last`: the upper bound or the `EQUAL` value.
    pub(crate) last: Option<PropertyValue>,
    /// `lastIncluding`.
    pub(crate) last_including: bool,
    /// `isNot`: a `NOT_EQUAL` with a value.
    pub(crate) is_not: bool,
    /// `not`: that value.
    pub(crate) not: Option<PropertyValue>,
    /// `isLike`: `first` is a `LIKE` pattern.
    pub(crate) is_like: bool,
    /// `list`: an `IN` list (`restrictPropertyAsList`).
    pub(crate) list: Option<Vec<PropertyValue>>,
    /// `propertyType`; `None` is `PropertyType.UNDEFINED`, the default.
    pub(crate) property_type: Option<PropertyType>,
    /// froe's extension: the exact UTF-16 units of the restriction's
    /// STRING value where they are not valid UTF-16 (see the type docs);
    /// `None` when the value's `String` is exact.
    pub(crate) value_units: Option<Vec<u16>>,
    /// froe's extension: the property state the restriction's values are,
    /// which an index's `getValue(Type)` reads them as — `Segment` for a
    /// join's value from the other side's stored property
    /// (`EquiJoinConditionImpl.restrict`), `Memory` for literals, bind
    /// values and their conversions.
    pub(crate) origin: Origin,
}

impl PropertyRestriction {
    /// `new PropertyRestriction()` with its name: every bound absent, both
    /// exclusive, type `UNDEFINED` — the "is not null" restriction.
    pub(crate) fn new(property_name: impl Into<JavaText>) -> Self {
        Self {
            property_name: property_name.into(),
            first: None,
            first_including: false,
            last: None,
            last_including: false,
            is_not: false,
            not: None,
            is_like: false,
            list: None,
            property_type: None,
            value_units: None,
            origin: Origin::Memory,
        }
    }

    /// `isNullRestriction()`: no bound and no list, both inclusive — an
    /// `EQUAL` with `null`.
    pub(crate) fn is_null_restriction(&self) -> bool {
        self.first.is_none()
            && self.last.is_none()
            && self.list.is_none()
            && self.last_including
            && self.first_including
    }

    /// `isNotNullRestriction()`: no bound and no list, both exclusive, and
    /// not a `NOT_EQUAL` with a value.
    pub(crate) fn is_not_null_restriction(&self) -> bool {
        self.first.is_none()
            && self.last.is_none()
            && self.list.is_none()
            && !self.last_including
            && !self.first_including
            && !self.is_not
    }

    /// `sortOrder()`: 0 with neither a bound nor a list, 5 with a list or a
    /// range, 10 when `first == last` — Oak's reference test, which only
    /// `EQUAL` with a value passes, as it alone sets both (type docs).
    pub(crate) fn sort_order(&self) -> i32 {
        match (&self.first, &self.last) {
            (None, None) if self.list.is_none() => 0,
            (Some(_), Some(_)) => 10,
            _ => 5,
        }
    }
}

/// `PathUtils.isAncestor(ancestor, path)`, by UTF-16 unit.
pub(crate) fn is_ancestor(ancestor: &JavaText, path: &JavaText) -> bool {
    let (ancestor, path) = (ancestor.units(), path.units());
    if ancestor.is_empty() || path.is_empty() {
        return false;
    }
    let slash = u16::from(b'/');
    if *ancestor == [slash] {
        return *path != [slash] && path[0] == slash;
    }
    path.len() > ancestor.len() && path.starts_with(&ancestor) && path[ancestor.len()] == slash
}

/// `PathUtils.getParentPath(path)`, by UTF-16 unit.
pub(crate) fn parent_path(path: &JavaText) -> JavaText {
    let units = path.units();
    let slash = u16::from(b'/');
    if units.is_empty() || *units == [slash] {
        return path.clone();
    }
    match units.iter().rposition(|&unit| unit == slash) {
        Some(0) => JavaText::from("/"),
        Some(position) => JavaText::from_units(&units[..position]),
        None => JavaText::default(),
    }
}

/// `FilterImpl`: the conditions of one selector an index may use
/// (QE §4.2, §4.3).
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors `FilterImpl`'s fields one to one"
)]
#[derive(Debug, Clone)]
pub(crate) struct Filter {
    /// The selector's name.
    pub(crate) selector_name: String,
    /// `getNodeType()`: the selector's `jcr:nodeTypeName`; `None` is
    /// Oak's `null` ([`SelectorTypeSets`]).
    pub(crate) node_type_name: Option<String>,
    /// `matchesAllTypes()`: copied from the selector (`nt:base`), and
    /// overwritable.
    pub(crate) matches_all_types: bool,
    /// The selector type's `isMixin()`: which set holds a `null` name
    /// ([`Filter::null_in`]).
    pub(crate) is_mixin: bool,
    /// `getSupertypes()`: the selector's set.
    pub(crate) supertypes: GenericJavaHashSet<String>,
    /// `getPrimaryTypes()`: the selector's set.
    pub(crate) primary_types: GenericJavaHashSet<String>,
    /// `getMixinTypes()`: the selector's set.
    pub(crate) mixin_types: GenericJavaHashSet<String>,
    /// `getPath()`: `/` until restricted. A Java string: a path an `XPath`
    /// escape made can hold an unpaired surrogate, and then names no
    /// stored node.
    pub(crate) path: JavaText,
    /// `getPathRestriction()`.
    pub(crate) path_restriction: PathRestriction,
    /// `pathPlan`: restrictions known only at run time (a join's `//…`
    /// placeholder paths), joined with ` && `.
    pub(crate) path_plan: Option<String>,
    /// `propertyRestrictions`: commons-collections
    /// `ArrayListValuedHashMap`, keys in Java `HashMap` order and each
    /// key's list in insertion order (QE §4.3, QI §1).
    pub(crate) property_restrictions: JavaListValuedHashMap<JavaText, PropertyRestriction>,
    /// Per-property deduplication side index for [`Filter::add_restriction`].
    pub(crate) restriction_index: restrict::RestrictionIndex,
    /// `fulltextConditions`: the deprecated list of full-text strings.
    pub(crate) fulltext_conditions: Vec<String>,
    /// `getFullTextConstraint()`.
    pub(crate) full_text_constraint: Option<FullTextExpression>,
    /// `isAlwaysFalse()`: no row can match.
    pub(crate) always_false: bool,
    /// `getQueryStatement()`: the statement of the query the filter is for.
    pub(crate) query_statement: JavaText,
    /// The query's options (`OPTION(INDEX NAME …)` and the rest).
    pub(crate) query_options: QueryOptions,
    /// `distinct`.
    pub(crate) distinct: bool,
    /// `isPreparing()`: built for costing and `EXPLAIN` rather than to
    /// execute (QE §4.2).
    pub(crate) preparing: bool,
}

/// `selector_type_sets` as a selector's filter needs it. A type node with
/// no single-`NAME` `jcr:nodeTypeName` gives Oak's `null` name, which the
/// filter carries ([`SelectorTypeSets`], task 1375's F7b).
///
/// # Errors
///
/// A registry read that misses a segment is Oak's
/// `SegmentNotFoundException`; any other failed read is refused as
/// `R-query-store-unreadable` (`property::unreadable`).
#[cfg(test)]
pub(crate) fn type_sets(info: &TypeNode<'_>) -> Result<SelectorTypeSets, QueryError> {
    selector_type_sets(info).map_err(|error| unreadable(&error))
}

impl Filter {
    /// `new FilterImpl(selector, statement, settings)`: the selector's type
    /// sets, path `/` with no restriction, nothing else restricted.
    pub(crate) fn new(
        selector: &super::ast::Selector,
        query_statement: impl Into<JavaText>,
        query_options: QueryOptions,
    ) -> Self {
        Self {
            selector_name: selector.selector_name.clone(),
            node_type_name: selector.node_type_name.clone(),
            matches_all_types: selector.matches_all_types,
            is_mixin: selector.is_mixin,
            supertypes: selector.supertypes.clone(),
            primary_types: selector.primary_types.clone(),
            mixin_types: selector.mixin_types.clone(),
            path: JavaText::from("/"),
            path_restriction: PathRestriction::NoRestriction,
            path_plan: None,
            property_restrictions: JavaListValuedHashMap::new(),
            restriction_index: restrict::RestrictionIndex::default(),
            fulltext_conditions: Vec::new(),
            full_text_constraint: None,
            always_false: false,
            query_statement: query_statement.into(),
            query_options,
            distinct: false,
            preparing: false,
        }
    }

    /// `new FilterImpl(selector, statement, settings)` for a selector named
    /// `selector_name` over the type node `info`, with the `SelectorImpl`
    /// constructor's sets ([`type_sets`]).
    ///
    /// # Errors
    ///
    /// [`type_sets`]' refusals.
    #[cfg(test)]
    pub(crate) fn for_type_node(
        selector_name: String,
        info: &TypeNode<'_>,
        query_statement: impl Into<JavaText>,
        query_options: QueryOptions,
    ) -> Result<Self, QueryError> {
        let sets = type_sets(info)?;
        Ok(Self {
            selector_name,
            node_type_name: sets.node_type_name,
            matches_all_types: sets.matches_all_types,
            is_mixin: sets.is_mixin,
            supertypes: sets.supertypes,
            primary_types: sets.primary_types,
            mixin_types: sets.mixin_types,
            path: JavaText::from("/"),
            path_restriction: PathRestriction::NoRestriction,
            path_plan: None,
            property_restrictions: JavaListValuedHashMap::new(),
            restriction_index: restrict::RestrictionIndex::default(),
            fulltext_conditions: Vec::new(),
            full_text_constraint: None,
            always_false: false,
            query_statement: query_statement.into(),
            query_options,
            distinct: false,
            preparing: false,
        })
    }

    /// `new FilterImpl(filter)`, the copy `AggregateIndex` makes. It keeps
    /// `alwaysFalse`, `distinct`, the full-text constraint, the path and
    /// its restriction, the statement and the selector, and puts the
    /// property restrictions again, mapping by mapping, into a new map. It
    /// drops `pathPlan`, the deprecated full-text conditions and
    /// `preparing`, and `matchesAllTypes` is the selector's again
    /// (`nt:base`), whatever the original's was set to.
    pub(crate) fn copy_of(filter: &Self) -> Self {
        let mut property_restrictions = JavaListValuedHashMap::new();
        for (name, restriction) in filter.property_restrictions.entries() {
            property_restrictions.put(name.clone(), restriction.clone());
        }
        Self {
            selector_name: filter.selector_name.clone(),
            node_type_name: filter.node_type_name.clone(),
            matches_all_types: filter.node_type_name.as_deref() == Some(NT_BASE),
            is_mixin: filter.is_mixin,
            supertypes: filter.supertypes.clone(),
            primary_types: filter.primary_types.clone(),
            mixin_types: filter.mixin_types.clone(),
            path: filter.path.clone(),
            path_restriction: filter.path_restriction,
            path_plan: None,
            property_restrictions,
            restriction_index: filter.restriction_index.clone(),
            fulltext_conditions: Vec::new(),
            full_text_constraint: filter.full_text_constraint.clone(),
            always_false: filter.always_false,
            query_statement: filter.query_statement.clone(),
            query_options: filter.query_options.clone(),
            distinct: filter.distinct,
            preparing: false,
        }
    }

    /// Whether Oak's `set` of this filter holds `null` (a selector type
    /// without a single-`NAME` `jcr:nodeTypeName`, [`SelectorTypeSets`]).
    pub(crate) fn null_in(&self, set: TypeSet) -> bool {
        null_in(self.node_type_name.as_deref(), self.is_mixin, set)
    }

    /// `setAlwaysFalse()`: the restrictions cleared (the map keeps its
    /// capacity, as Java's `HashMap.clear` does), the path `/` `EXACT`.
    /// Later restrictions still change that state; `alwaysFalse` stays.
    pub(crate) fn set_always_false(&mut self) {
        self.property_restrictions.clear();
        self.restriction_index.clear();
        self.path = JavaText::from("/");
        self.path_restriction = PathRestriction::Exact;
        self.always_false = true;
    }

    /// `getPropertyRestrictions(name)`: the property's restrictions in the
    /// order they were added.
    pub(crate) fn property_restrictions_of(&self, property_name: &str) -> &[PropertyRestriction] {
        self.property_restrictions
            .get(&JavaText::from(property_name))
    }

    /// `getPropertyRestriction(name)`: none, the only one, or the first
    /// with the highest [`PropertyRestriction::sort_order`].
    pub(crate) fn property_restriction(&self, property_name: &str) -> Option<&PropertyRestriction> {
        let list = self.property_restrictions_of(property_name);
        if list.len() <= 1 {
            return list.first();
        }
        let mut best: Option<(&PropertyRestriction, i32)> = None;
        for restriction in list {
            let order = restriction.sort_order();
            if best.is_none_or(|(_, highest)| order > highest) {
                best = Some((restriction, order));
            }
        }
        best.map(|(restriction, _)| restriction)
    }

    /// `containsNativeConstraint()`: a restricted property's name starts
    /// with `native*`.
    pub(crate) fn contains_native_constraint(&self) -> bool {
        self.property_restrictions
            .keys()
            .any(|name| name.lossy().starts_with(NATIVE_PREFIX))
    }

    /// `String.valueOf(pr.first.getValue(pr.first.getType()))` over the
    /// [`property_restriction`](Self::property_restriction) of
    /// `function_name` (`"native*" + functionName`): the native query text
    /// an index's function serves (QI §6.1), lone surrogates as U+FFFD.
    ///
    /// `None` without that restriction or its `first` (where Oak would
    /// throw a `NullPointerException`; only a join's `EQUAL null` on a
    /// property named `native*…` gets there), and for a value whose Java
    /// text froe does not reproduce: a stored or bound BINARY
    /// (`Blob.toString()`, a segment record id) and an array
    /// (`Iterable.toString()`). Neither starts with a prefix a caller tests
    /// (`mlt?`, `suggest?`, `spellcheck?`), and a native query is a single
    /// literal. A value CAST to BINARY ([`BinaryReference::Bytes`]) is a
    /// `StringBasedBlob`, whose `toString()` is its string: that string,
    /// so that `CAST('mlt?…' AS BINARY)` reaches the branch its prefix
    /// names.
    pub(crate) fn native_value(&self, function_name: &str) -> Option<JavaText> {
        let restriction = self.property_restriction(function_name)?;
        let first = restriction.first.as_ref()?;
        if first.is_array {
            return None;
        }
        if let Some(units) = &restriction.value_units {
            return Some(JavaText::from_units(units));
        }
        match first.values.as_slice() {
            [Value::Binary(BinaryReference::Bytes(bytes))] => {
                Some(String::from_utf8_lossy(bytes).into_owned().into())
            }
            [Value::Binary(_)] => None,
            [value] => value_text(value, NO_STORE).ok(),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::NodeState;
    use crate::content::property::PropertyType as StoredType;
    use crate::query::indexes::type_registry::TypeRegistry;
    use crate::query::model::ast::Selector;
    use crate::query::model::values::BinaryReference;
    use crate::writer::content_edit::fixture::{self, Node};

    fn selector(name: &str) -> Selector {
        Selector {
            node_type: name.to_owned(),
            node_type_name: Some(name.to_owned()),
            selector_name: "s".to_owned(),
            matches_all_types: name == NT_BASE,
            is_mixin: false,
            supertypes: GenericJavaHashSet::new(),
            primary_types: GenericJavaHashSet::new(),
            mixin_types: GenericJavaHashSet::new(),
        }
    }

    fn filter() -> Filter {
        Filter::new(&selector(NT_BASE), "q".to_owned(), QueryOptions::default())
    }

    fn string(text: &str) -> PropertyValue {
        PropertyValue::single(PropertyType::String, Value::String(text.into()))
    }

    fn restriction(name: &str, first: Option<&str>, last: Option<&str>) -> PropertyRestriction {
        let mut restriction = PropertyRestriction::new(name.to_owned());
        restriction.first = first.map(string);
        restriction.last = last.map(string);
        restriction
    }

    #[test]
    fn sort_order_ranks_equality_over_ranges_and_lists_over_nothing() {
        assert_eq!(restriction("p", None, None).sort_order(), 0);
        assert_eq!(restriction("p", Some("a"), None).sort_order(), 5);
        assert_eq!(restriction("p", None, Some("a")).sort_order(), 5);
        assert_eq!(restriction("p", Some("a"), Some("a")).sort_order(), 10);
        let mut list = restriction("p", None, None);
        list.list = Some(vec![string("a")]);
        assert_eq!(list.sort_order(), 5);
    }

    #[test]
    fn null_and_not_null_restrictions_follow_the_inclusive_flags() {
        let mut equal_null = restriction("p", None, None);
        equal_null.first_including = true;
        equal_null.last_including = true;
        assert!(equal_null.is_null_restriction());
        assert!(!equal_null.is_not_null_restriction());
        let not_null = restriction("p", None, None);
        assert!(not_null.is_not_null_restriction());
        assert!(!not_null.is_null_restriction());
        let mut not_equal = restriction("p", None, None);
        not_equal.is_not = true;
        not_equal.not = Some(string("x"));
        assert!(!not_equal.is_not_null_restriction());
        let mut listed = restriction("p", None, None);
        listed.list = Some(Vec::new());
        assert!(!listed.is_not_null_restriction());
    }

    #[test]
    fn the_best_restriction_is_the_first_with_the_highest_sort_order() {
        let mut filter = filter();
        assert!(filter.property_restriction("p").is_none());
        let only = restriction("p", None, Some("z"));
        filter.property_restrictions.put("p".into(), only.clone());
        assert_eq!(filter.property_restriction("p"), Some(&only));
        let first_range = restriction("p", Some("a"), None);
        let equal = restriction("p", Some("m"), Some("m"));
        let second_equal = restriction("p", Some("n"), Some("n"));
        filter.property_restrictions.put("p".into(), first_range);
        filter.property_restrictions.put("p".into(), equal.clone());
        filter.property_restrictions.put("p".into(), second_equal);
        assert_eq!(filter.property_restriction("p"), Some(&equal));
        // Among ranges alone the first wins.
        let mut ranges = self::filter();
        ranges
            .property_restrictions
            .put("p".into(), restriction("p", None, None));
        ranges.property_restrictions.put("p".into(), only.clone());
        ranges
            .property_restrictions
            .put("p".into(), restriction("p", Some("b"), None));
        assert_eq!(ranges.property_restriction("p"), Some(&only));
    }

    #[test]
    fn always_false_clears_restrictions_and_points_at_the_root() {
        let mut filter = filter();
        filter.path = "/a".into();
        filter.path_restriction = PathRestriction::AllChildren;
        filter
            .property_restrictions
            .put("p".into(), restriction("p", None, None));
        filter.set_always_false();
        assert!(filter.always_false);
        assert!(filter.property_restrictions.is_empty());
        assert_eq!(filter.path, "/");
        assert_eq!(filter.path_restriction, PathRestriction::Exact);
    }

    #[test]
    fn native_constraints_are_restrictions_on_native_star_names() {
        let mut filter = filter();
        assert!(!filter.contains_native_constraint());
        filter
            .property_restrictions
            .put("native".into(), restriction("native", None, None));
        assert!(!filter.contains_native_constraint());
        filter.property_restrictions.put(
            "native*lucene".into(),
            restriction("native*lucene", Some("mlt?x"), Some("mlt?x")),
        );
        assert!(filter.contains_native_constraint());
        assert_eq!(
            filter
                .native_value("native*lucene")
                .as_ref()
                .map(crate::java_text::JavaText::lossy),
            Some("mlt?x")
        );
        assert_eq!(filter.native_value("native*other"), None);
    }

    #[test]
    fn native_value_is_the_java_text_of_a_single_value() {
        let mut filter = filter();
        let mut put = |name: &str, value: PropertyValue| {
            let mut restriction = PropertyRestriction::new(name.to_owned());
            restriction.first = Some(value.clone());
            restriction.last = Some(value);
            filter.property_restrictions.put(name.into(), restriction);
        };
        put(
            "long",
            PropertyValue::single(PropertyType::Long, Value::Long(-5)),
        );
        put(
            "double",
            PropertyValue::single(PropertyType::Double, Value::Double(1.0)),
        );
        put(
            "binary",
            PropertyValue::single(
                PropertyType::Binary,
                Value::Binary(BinaryReference::Bytes(b"a".to_vec())),
            ),
        );
        put(
            "bound",
            PropertyValue::single(
                PropertyType::Binary,
                Value::Binary(BinaryReference::Created(b"a".to_vec())),
            ),
        );
        put(
            "array",
            PropertyValue::array(PropertyType::String, vec![Value::String("a".into())]),
        );
        assert_eq!(
            filter
                .native_value("long")
                .as_ref()
                .map(crate::java_text::JavaText::lossy),
            Some("-5")
        );
        assert_eq!(
            filter
                .native_value("double")
                .as_ref()
                .map(crate::java_text::JavaText::lossy),
            Some("1.0")
        );
        // A CAST's `StringBasedBlob` is its string; a bound blob's record id
        // is not known here.
        assert_eq!(
            filter
                .native_value("binary")
                .as_ref()
                .map(crate::java_text::JavaText::lossy),
            Some("a")
        );
        assert_eq!(filter.native_value("bound"), None);
        assert_eq!(filter.native_value("array"), None);
        let mut not_null = self::filter();
        not_null
            .property_restrictions
            .put("n".into(), PropertyRestriction::new("n".to_owned()));
        assert_eq!(not_null.native_value("n"), None);
    }

    #[test]
    fn a_copy_keeps_the_restrictions_and_drops_the_plan_and_conditions() {
        let mut original = Filter::new(
            &selector("nt:folder"),
            "q".to_owned(),
            QueryOptions::default(),
        );
        original.matches_all_types = true;
        original.path = "/a".into();
        original.path_restriction = PathRestriction::DirectChildren;
        original.path_plan = Some("//x/*".to_owned());
        original.fulltext_conditions.push("t".to_owned());
        original.preparing = true;
        original.distinct = true;
        for name in ["b", "a", "b"] {
            original
                .property_restrictions
                .put(name.into(), restriction(name, Some(name), None));
        }
        let copy = Filter::copy_of(&original);
        assert!(!copy.matches_all_types);
        assert_eq!(copy.path, "/a");
        assert_eq!(copy.path_restriction, PathRestriction::DirectChildren);
        assert_eq!(copy.path_plan, None);
        assert_eq!(copy.fulltext_conditions, Vec::<String>::new());
        assert!(!copy.preparing);
        assert!(copy.distinct);
        let names: Vec<&JavaText> = copy.property_restrictions.keys().collect();
        let original_names: Vec<&JavaText> = original.property_restrictions.keys().collect();
        assert_eq!(names, original_names);
        assert_eq!(copy.property_restrictions_of("b").len(), 2);
    }

    fn type_node(name: &str, mixin: bool) -> Node {
        Node::typed("rep:NodeType")
            .prop("jcr:nodeTypeName", StoredType::Name, name)
            .boolean("jcr:isMixin", mixin)
    }

    fn with_registry(check: impl FnOnce(&TypeRegistry<'_>)) {
        let types = Node::typed("rep:NodeTypes")
            .child(
                "nt:folder",
                type_node("nt:folder", false)
                    .names("rep:supertypes", &["nt:base"])
                    .names("rep:primarySubtypes", &["sling:Folder"]),
            )
            .child(NT_BASE, type_node(NT_BASE, false))
            .child(
                "qe:Nameless",
                Node::typed("rep:NodeType").string("jcr:nodeTypeName", "qe:Nameless"),
            );
        let root = Node::typed("rep:root").child(
            "jcr:system",
            Node::typed("rep:system").child("jcr:nodeTypes", types),
        );
        let mut writer = fixture::writer();
        let head = fixture::write(&mut writer, &root);
        let segments = writer.finish().expect("segments");
        let registry = TypeRegistry::new(&NodeState::new(&segments, head)).expect("registry");
        check(&registry);
    }

    #[test]
    fn a_filter_over_a_type_node_carries_the_selector_sets() {
        with_registry(|registry| {
            let info = registry.node_type_info("nt:folder").expect("readable");
            let filter = Filter::for_type_node(
                "f".to_owned(),
                &info,
                "q".to_owned(),
                QueryOptions::default(),
            )
            .expect("named type");
            assert_eq!(filter.selector_name, "f");
            assert_eq!(filter.node_type_name.as_deref(), Some("nt:folder"));
            assert!(!filter.matches_all_types);
            assert!(
                filter
                    .primary_types
                    .iter()
                    .any(|name| name == "sling:Folder")
            );
            assert!(filter.primary_types.iter().any(|name| name == "nt:folder"));
            assert!(filter.supertypes.iter().any(|name| name == "nt:folder"));
            assert_eq!(filter.path, "/");
            assert_eq!(filter.path_restriction, PathRestriction::NoRestriction);
            let base = registry.node_type_info(NT_BASE).expect("readable");
            let base = Filter::for_type_node(
                "b".to_owned(),
                &base,
                "q".to_owned(),
                QueryOptions::default(),
            )
            .expect("named type");
            assert!(base.matches_all_types);
            assert!(base.supertypes.is_empty());
        });
    }

    /// Task 1375 review finding F7b: a type node without a single `NAME`
    /// `jcr:nodeTypeName` (and a missing one, which reads the same) gives
    /// Oak's `null` name, which the filter carries instead of the refusal
    /// this test used to expect: not `nt:base`, `null` in the supertypes
    /// and the primary types.
    #[test]
    fn a_type_node_without_a_name_carries_a_null_name() {
        with_registry(|registry| {
            for name in ["qe:Nameless", "qe:Missing"] {
                let info = registry.node_type_info(name).expect("readable");
                let filter = Filter::for_type_node(
                    "s".to_owned(),
                    &info,
                    "q".to_owned(),
                    QueryOptions::default(),
                )
                .expect("a null name");
                assert_eq!(filter.node_type_name, None);
                assert!(!filter.matches_all_types);
                assert!(filter.null_in(TypeSet::Supertypes));
                assert!(filter.null_in(TypeSet::PrimaryTypes));
                assert!(!filter.null_in(TypeSet::MixinTypes));
                assert!(!Filter::copy_of(&filter).matches_all_types);
            }
        });
    }
}
