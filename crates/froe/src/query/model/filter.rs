//! A selector's filter: what Oak hands each query index to plan and answer
//! — `oak-core` `query/index/FilterImpl.java` over the `oak-query-spi`
//! `spi/query/Filter.java` types (QE §4.2, §4.3).
//!
//! Data only. `build-selector-filters` (task 1321) adds the behaviour:
//! `restrictProperty`, `restrictPropertyAsList`, `restrictPath` (the
//! intersection table of QE §4.3), `setAlwaysFalse`,
//! `getPropertyRestriction`'s `sortOrder` choice, and the string forms the
//! plans print.

use crate::java_hash::{GenericJavaHashSet, JavaListValuedHashMap};

use super::ast::{FullTextExpression, QueryOptions};
use super::values::{PropertyType, PropertyValue};

/// `Filter.PathRestriction`, in declaration order; `toString` is the text
/// each variant documents (QE §4.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PathRestriction {
    /// `NO_RESTRICTION`, `*`: every node.
    #[default]
    NoRestriction,
    /// `PARENT`, `/..`: the parent of the path.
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
/// skip a duplicate, never a hash collection.
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors `PropertyRestriction`'s public fields one to one"
)]
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PropertyRestriction {
    /// `propertyName`.
    pub(crate) property_name: String,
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
}

impl PropertyRestriction {
    /// `new PropertyRestriction()` with its name: every bound absent, both
    /// exclusive, type `UNDEFINED` — the "is not null" restriction.
    pub(crate) fn new(property_name: String) -> Self {
        Self {
            property_name,
            first: None,
            first_including: false,
            last: None,
            last_including: false,
            is_not: false,
            not: None,
            is_like: false,
            list: None,
            property_type: None,
        }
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
    /// `getNodeType()`: the selector's `jcr:nodeTypeName`.
    pub(crate) node_type_name: String,
    /// `matchesAllTypes()`: copied from the selector (`nt:base`), and
    /// overwritable.
    pub(crate) matches_all_types: bool,
    /// `getSupertypes()`: the selector's set.
    pub(crate) supertypes: GenericJavaHashSet<String>,
    /// `getPrimaryTypes()`: the selector's set.
    pub(crate) primary_types: GenericJavaHashSet<String>,
    /// `getMixinTypes()`: the selector's set.
    pub(crate) mixin_types: GenericJavaHashSet<String>,
    /// `getPath()`: `/` until restricted.
    pub(crate) path: String,
    /// `getPathRestriction()`.
    pub(crate) path_restriction: PathRestriction,
    /// `pathPlan`: restrictions known only at run time (a join's `//…`
    /// placeholder paths), joined with ` && `.
    pub(crate) path_plan: Option<String>,
    /// `propertyRestrictions`: commons-collections
    /// `ArrayListValuedHashMap`, keys in Java `HashMap` order and each
    /// key's list in insertion order (QE §4.3, QI §1).
    pub(crate) property_restrictions: JavaListValuedHashMap<String, PropertyRestriction>,
    /// `fulltextConditions`: the deprecated list of full-text strings.
    pub(crate) fulltext_conditions: Vec<String>,
    /// `getFullTextConstraint()`.
    pub(crate) full_text_constraint: Option<FullTextExpression>,
    /// `isAlwaysFalse()`: no row can match.
    pub(crate) always_false: bool,
    /// `getQueryStatement()`: the statement of the query the filter is for.
    pub(crate) query_statement: String,
    /// The query's options (`OPTION(INDEX NAME …)` and the rest).
    pub(crate) query_options: QueryOptions,
    /// `distinct`.
    pub(crate) distinct: bool,
    /// `isPreparing()`: built for costing and `EXPLAIN` rather than to
    /// execute (QE §4.2).
    pub(crate) preparing: bool,
}

impl Filter {
    /// `new FilterImpl(selector, statement, settings)`: the selector's type
    /// sets, path `/` with no restriction, nothing else restricted.
    pub(crate) fn new(
        selector: &super::ast::Selector,
        query_statement: String,
        query_options: QueryOptions,
    ) -> Self {
        Self {
            selector_name: selector.selector_name.clone(),
            node_type_name: selector.node_type_name.clone(),
            matches_all_types: selector.matches_all_types,
            supertypes: selector.supertypes.clone(),
            primary_types: selector.primary_types.clone(),
            mixin_types: selector.mixin_types.clone(),
            path: "/".to_owned(),
            path_restriction: PathRestriction::NoRestriction,
            path_plan: None,
            property_restrictions: JavaListValuedHashMap::new(),
            fulltext_conditions: Vec::new(),
            full_text_constraint: None,
            always_false: false,
            query_statement,
            query_options,
            distinct: false,
            preparing: false,
        }
    }
}
