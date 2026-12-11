//! `PropertyIndex` and `PropertyIndexPlan` (QI §2.2, QE §6.2): the
//! `getCost` gates, the candidate definitions, the plan, its execution
//! over the strategies of [`super::mirror`] and [`super::unique`] and the
//! plan text ([`text`]).
//!
//! Ported from Oak 1.90.0 `oak-core` `plugins/index/property/`
//! `PropertyIndex.java`, `PropertyIndexPlan.java`, `ValuePattern.java`,
//! `ValuePatternUtil.java` and `PropertyIndexUtil.java`, `plugins/index/
//! cursor/AncestorCursor.java`, and `oak-commons` `PathUtils.java`
//! (Apache-2.0, read at the `jackrabbit-oak-1.90.0` tag).
//!
//! **Where errors surface.** Everything a plan reads — the definitions,
//! the value pattern, the strategies' counts — is read while the query is
//! planned, so its exceptions come before any row (QL §1.3). The walks run
//! as the rows are read, and their exceptions come after the rows before
//! them ([`super::mirror`], [`super::unique`]).
//!
//! **The plan cache.** Oak's `PropertyIndex` keeps the last plan it made
//! and reuses it while `filter.toString()` is unchanged; otherwise
//! `getPlan` plans again (and `query`/`getPlan` do so with the filter they
//! are handed). [`PropertyIndex`] keeps that cache in the [`IndexPlan`]'s
//! private data, so a join's run-time filter is planned again exactly when
//! Oak plans it again.
//!
//! **UTF-16.** A `LIKE` without wildcards becomes an `EQUAL` restriction
//! on `LikePattern.getLowerBound()`, which can end in a lone surrogate
//! (QL §8.4); the filter keeps such a value's units
//! ([`PropertyRestriction::value_units`]), and the values, prefixes and
//! keys here are computed over Java's units, so a lone surrogate is
//! hashed, compared and encoded (`%3F`) as Java does.

pub(crate) mod text;
mod value_pattern;

#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::collections::HashSet;

use crate::content::node::PropertyValues;
use crate::content::property::PropertyValue as StoredValue;
use crate::content::{BinaryValue, NodeState, PropertyState};
use crate::index::definition::planner_definition_entries;
use crate::index::path_filter::PathFilter;
use crate::index::{strict_boolean, strict_names, strict_string, strict_strings};
use crate::java_hash::JavaHashSet;
use crate::query::QueryError;
use crate::query::model::filter::{Filter, PropertyRestriction};
use crate::query::model::index_api::{Cursor, IndexPlan, OrderEntry, QueryContext, QueryIndex};
use crate::query::model::settings::Settings;
use crate::query::model::values::conversion::{BinaryContent, Origin, ValueError, java_utf8, text};
use crate::query::model::values::{PropertyType, PropertyValue, Value};

use self::value_pattern::PlannerPattern;
use super::mirror::MirrorQuery;
use super::unique::UniqueQuery;
use super::{
    ChainedPaths, ILLEGAL_STATE_EXCEPTION, INDEX_CONTENT_NODE_NAME, IndexPaths,
    NO_SUCH_ELEMENT_EXCEPTION, NULL_POINTER_EXCEPTION, PathCursor, PathIterable, unreadable,
};

/// `PropertyIndexPlan.COST_OVERHEAD`: the cost of using the index at all,
/// and `PropertyIndex.getMinimumCost()` (QI §2.1).
pub(crate) const COST_OVERHEAD: f64 = 2.0;

/// `PropertyIndexPlan.MAX_COST`: the `max` every strategy's `count` is
/// given (QI §2.2.3, QE §6.2.3).
pub(crate) const MAX_COST: i32 = 100;

/// `PropertyIndex.PROPERTY`: the index name and the `type` it plans.
const PROPERTY: &str = "property";

/// `IndexConstants.INDEX_NAME_OPTION`.
const INDEX_NAME_OPTION: &str = ":indexName";

/// `IndexConstants.INDEX_TAG_OPTION`.
const INDEX_TAG_OPTION: &str = ":indexTag";

/// `IndexSelectionPolicy.TAG`.
const SELECTION_POLICY_TAG: &str = "tag";

/// `PropertyIndexUtil.EMPTY_TOKEN`: the key of the empty string.
const EMPTY_TOKEN: &str = ":";

/// `PropertyIndexUtil.MAX_STRING_LENGTH`, in UTF-16 units.
const MAX_STRING_LENGTH: usize = 100;

/// The helpful `NullPointerException` `getLongestPrefix` would raise on a
/// `LIKE` restriction without a pattern, which no statement builds.
const LIKE_WITHOUT_PATTERN: &str = "Cannot invoke \"org.apache.jackrabbit.oak.api.PropertyValue.getValue(org.apache.jackrabbit.oak.api.Type)\" because \"p.first\" is null";

/// One `PropertyIndexPlan`: the winning definition, its cost and what it
/// looks up (QI §2.2.3).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PropertyIndexPlan {
    /// The definition's node name under `/oak:index`.
    pub(crate) name: String,
    /// `unique`: the unique strategy, else the mirror one.
    pub(crate) unique: bool,
    /// `deprecated`: Oak only logs it on execute.
    pub(crate) deprecated: bool,
    /// `COST_OVERHEAD + bestCost`.
    pub(crate) cost: f64,
    /// The encoded keys in their `HashSet`'s iteration order; `None` is
    /// Oak's `null`, every value in the index.
    pub(crate) values: Option<Vec<String>>,
    /// `depth`: 1, or the depth of the relative restriction's name, whose
    /// rows are mapped to their ancestors.
    pub(crate) depth: i32,
}

/// `PropertyIndex`, reading stored binaries a filter holds through
/// `binaries` (a join's row value, QE §8.2).
pub(crate) struct PropertyIndex<'b> {
    binaries: &'b dyn BinaryContent,
}

/// The plan the index made last and the filter it made it for
/// (`PropertyIndex.cachedPlan`).
struct CachedPlan {
    filter: Filter,
    plan: Option<PropertyIndexPlan>,
}

/// What [`PropertyIndex`] keeps in an [`IndexPlan`]'s private data.
#[derive(Default)]
struct PlanCache(RefCell<Option<CachedPlan>>);

impl<'b> PropertyIndex<'b> {
    /// `new PropertyIndex(mountInfoProvider)` with the image's default
    /// mounts.
    pub(crate) fn new(binaries: &'b dyn BinaryContent) -> Self {
        Self { binaries }
    }

    /// `getCost(filter, root)` (QI §2.2.1): the gates, then the plan's
    /// cost; the plan made is cached in `cache`.
    fn cost(
        &self,
        filter: &Filter,
        root: &NodeState<'_>,
        cache: &PlanCache,
    ) -> Result<f64, QueryError> {
        if filter.full_text_constraint.is_some()
            || filter.contains_native_constraint()
            || filter.property_restrictions.is_empty()
        {
            return Ok(f64::INFINITY);
        }
        Ok(self
            .plan_for(filter, root, cache)?
            .map_or(f64::INFINITY, |plan| plan.cost))
    }

    /// `getPlan(root, filter)`: the cached plan while the filter's text is
    /// the one it was made for, else a new one, which replaces it.
    fn plan_for(
        &self,
        filter: &Filter,
        root: &NodeState<'_>,
        cache: &PlanCache,
    ) -> Result<Option<PropertyIndexPlan>, QueryError> {
        if let Some(CachedPlan {
            filter: cached,
            plan: Some(plan),
        }) = cache.0.borrow().as_ref()
            && cached.java_text(self.binaries)? == filter.java_text(self.binaries)?
        {
            return Ok(Some(plan.clone()));
        }
        let plan = create_plan(root, filter, self.binaries)?;
        *cache.0.borrow_mut() = Some(CachedPlan {
            filter: filter.clone(),
            plan: plan.clone(),
        });
        Ok(plan)
    }
}

/// The cache an [`IndexPlan`] this index made carries; a fresh one for a
/// plan it did not make.
fn cache_of(plan: &IndexPlan) -> Option<&PlanCache> {
    plan.private_data.as_ref()?.downcast_ref::<PlanCache>()
}

impl QueryIndex for PropertyIndex<'_> {
    fn index_name(&self) -> &'static str {
        PROPERTY
    }

    fn minimum_cost(&self) -> f64 {
        COST_OVERHEAD
    }

    /// One plan whose `simple_cost` is `getCost(filter, root)`; its name is
    /// `getIndexName(filter, root)`, the definition's, or empty.
    fn plans(
        &self,
        filter: &Filter,
        _sort: &[OrderEntry],
        cx: &QueryContext<'_>,
    ) -> Result<Vec<IndexPlan>, QueryError> {
        let cache = PlanCache::default();
        let cost = self.cost(filter, &cx.root, &cache)?;
        let name = match cache.0.borrow().as_ref() {
            Some(CachedPlan {
                plan: Some(plan), ..
            }) => plan.name.clone(),
            _ => String::new(),
        };
        let mut plan = IndexPlan::new(name, filter.clone());
        plan.simple_cost = Some(cost);
        plan.private_data = Some(Box::new(cache));
        Ok(vec![plan])
    }

    /// `getPlan(filter, root)` (QI §2.2.5): the plan text, or `property
    /// index not applicable`.
    fn plan_description(
        &self,
        plan: &IndexPlan,
        cx: &QueryContext<'_>,
    ) -> Result<String, QueryError> {
        let fresh = PlanCache::default();
        let cache = cache_of(plan).unwrap_or(&fresh);
        Ok(match self.plan_for(&plan.filter, &cx.root, cache)? {
            Some(plan) => text::plan_text(&plan),
            None => text::NOT_APPLICABLE.to_owned(),
        })
    }

    fn cost_info(&self, plan: &IndexPlan) -> String {
        crate::content::property::double_to_text(plan.simple_cost.unwrap_or(f64::INFINITY))
    }

    /// `query(filter, root)` (QI §2.2.4).
    fn query<'a>(
        &self,
        plan: &IndexPlan,
        cx: &QueryContext<'a>,
    ) -> Result<Box<dyn Cursor + 'a>, QueryError> {
        let fresh = PlanCache::default();
        let cache = cache_of(plan).unwrap_or(&fresh);
        let chosen = self.plan_for(&plan.filter, &cx.root, cache)?;
        // Java builds `checkState`'s message before the check.
        let message = format!(
            "Property index is used even when no index is available for filter {}",
            plan.filter.to_java_string(self.binaries)?
        );
        let Some(chosen) = chosen else {
            return Err(QueryError::new(ILLEGAL_STATE_EXCEPTION, message));
        };
        let definition = cx
            .root
            .child_node(crate::index::INDEX_DEFINITIONS_NAME)
            .map_err(|error| unreadable(&error))?
            .map(|index| index.child_node(&chosen.name))
            .transpose()
            .map_err(|error| unreadable(&error))?
            .flatten()
            .ok_or_else(|| unreadable(&"the planned index definition is gone"))?;
        execute(&chosen, &definition, &plan.filter, cx.settings)
    }
}

/// `PropertyIndex.createPlan(root, filter)` (QI §2.2.2): the cheapest plan
/// of the definitions directly under `/oak:index`, in raw child order; the
/// first of equal cost wins, and one costing `COST_OVERHEAD` ends the
/// search.
pub(crate) fn create_plan(
    root: &NodeState<'_>,
    filter: &Filter,
    binaries: &dyn BinaryContent,
) -> Result<Option<PropertyIndexPlan>, QueryError> {
    let mut best: Option<PropertyIndexPlan> = None;
    for (name, definition) in planner_definition_entries(root).map_err(|e| unreadable(&e))? {
        if wrong_index(&name, &definition, filter, root, binaries)? {
            continue;
        }
        let property_type = definition.property("type").map_err(|e| unreadable(&e))?;
        if strict_string(property_type.as_ref()) != Some(PROPERTY)
            || definition
                .child_node(INDEX_CONTENT_NODE_NAME)
                .map_err(|e| unreadable(&e))?
                .is_none()
        {
            continue;
        }
        let plan = plan_definition(name, root, &definition, filter, binaries)?;
        if plan.cost != f64::INFINITY && best.as_ref().is_none_or(|best| plan.cost < best.cost) {
            let done = plan.cost == COST_OVERHEAD;
            best = Some(plan);
            if done {
                break;
            }
        }
    }
    Ok(best)
}

/// `PropertyIndex.wrongIndex` (QI §2.2.2): `useIfExists`, then
/// `OPTION(INDEX NAME …)`, then `OPTION(INDEX TAG …)` or the `tag`
/// selection policy.
fn wrong_index(
    name: &str,
    definition: &NodeState<'_>,
    filter: &Filter,
    root: &NodeState<'_>,
    binaries: &dyn BinaryContent,
) -> Result<bool, QueryError> {
    if !is_enabled(definition, root)? {
        return Ok(true);
    }
    let mut wrong = false;
    if let Some(first) = filter
        .property_restriction(INDEX_NAME_OPTION)
        .and_then(|restriction| restriction.first.as_ref())
    {
        if string_of(first, binaries)? == name {
            return Ok(false);
        }
        wrong = true;
    }
    if let Some(first) = filter
        .property_restriction(INDEX_TAG_OPTION)
        .and_then(|restriction| restriction.first.as_ref())
    {
        let Some(tags) = definition.property("tags").map_err(|e| unreadable(&e))? else {
            return Ok(true);
        };
        let tags = stored_strings(definition, &tags)?;
        let tag = string_of(first, binaries)?;
        return Ok(!tags.contains(&tag));
    }
    let policy = definition
        .property("selectionPolicy")
        .map_err(|e| unreadable(&e))?;
    if strict_string(policy.as_ref()) == Some(SELECTION_POLICY_TAG) {
        return Ok(true);
    }
    Ok(wrong)
}

/// `PropertyIndex.isEnabled`: no `useIfExists` (read strictly) → enabled;
/// an invalid path → disabled; else its elements walked from the root, an
/// `@name` element answering whether the node has that property.
fn is_enabled(definition: &NodeState<'_>, root: &NodeState<'_>) -> Result<bool, QueryError> {
    let property = definition
        .property("useIfExists")
        .map_err(|e| unreadable(&e))?;
    let Some(use_if_exists) = strict_string(property.as_ref()) else {
        return Ok(true);
    };
    if !is_valid_path(use_if_exists) {
        return Ok(false);
    }
    let mut node = *root;
    for element in elements(use_if_exists) {
        if let Some(property_name) = element.strip_prefix('@') {
            return Ok(node
                .property(property_name)
                .map_err(|e| unreadable(&e))?
                .is_some());
        }
        match node.child_node(element).map_err(|e| unreadable(&e))? {
            Some(child) => node = child,
            None => return Ok(false),
        }
    }
    Ok(true)
}

/// `PathUtils.isValid`: empty, `/`, or no trailing `/` and no `//`.
fn is_valid_path(path: &str) -> bool {
    path.is_empty() || path == "/" || (!path.ends_with('/') && !path.contains("//"))
}

/// `PathUtils.elements(path)` of a valid path.
fn elements(path: &str) -> impl Iterator<Item = &str> {
    path.strip_prefix('/')
        .unwrap_or(path)
        .split('/')
        .filter(|element| !element.is_empty())
}

/// `PathUtils.getDepth(path)`: the number of elements.
fn depth_of(path: &str) -> i32 {
    i32::try_from(elements(path).count()).unwrap_or(i32::MAX)
}

/// `PathUtils.getAncestorPath(path, nth)`: `nth` levels up, `/` past the
/// root of an absolute path and `""` past the first element of a relative
/// one.
fn ancestor_path(path: &str, nth: i32) -> &str {
    if path.is_empty() || path == "/" || nth <= 0 {
        return path;
    }
    let mut end = path.len();
    let mut position = 0;
    for _ in 0..nth {
        match path[..end].rfind('/') {
            Some(0) => return "/",
            Some(found) => {
                position = found;
                end = found;
            }
            None => return "",
        }
    }
    &path[..position]
}

/// `PropertyValue.getValue(Type.STRING)` of a filter value: its single
/// value as text (an array throws, as Oak's does).
fn string_of(value: &PropertyValue, binaries: &dyn BinaryContent) -> Result<String, QueryError> {
    let read = value
        .value_as(PropertyType::String, Origin::Memory, binaries)
        .and_then(|value| match value {
            Value::String(text) => Ok(text),
            other => text(&other, binaries),
        });
    read.map_err(ValueError::into_query_error)
}

/// `PropertyState.getValue(Type.STRINGS)` of a stored definition property:
/// each value's stored text; an inline binary's bytes as UTF-8; an
/// external binary's `IllegalStateException`.
fn stored_strings(
    node: &NodeState<'_>,
    property: &PropertyState,
) -> Result<Vec<String>, QueryError> {
    let values: &[StoredValue] = match &property.values {
        PropertyValues::Single(value) => std::slice::from_ref(value),
        PropertyValues::Multiple(values) => values,
    };
    values
        .iter()
        .map(|value| match value {
            StoredValue::Binary(BinaryValue::Inline {
                record_identifier, ..
            }) => crate::content::value::read_binary_content(node.provider(), *record_identifier)
                .map(|bytes| java_utf8(&bytes))
                .map_err(|error| unreadable(&error)),
            StoredValue::Binary(BinaryValue::External { .. }) => {
                Err(QueryError::new(ILLEGAL_STATE_EXCEPTION, String::new()))
            }
            other => Ok(other.as_text().unwrap_or_default()),
        })
        .collect()
}

/// The `PropertyIndexPlan` constructor (QI §2.2.3) for the definition
/// `name`.
fn plan_definition(
    name: String,
    root: &NodeState<'_>,
    definition: &NodeState<'_>,
    filter: &Filter,
    binaries: &dyn BinaryContent,
) -> Result<PropertyIndexPlan, QueryError> {
    let read = |property: &str| definition.property(property).map_err(|e| unreadable(&e));
    let unique = strict_boolean(read("unique")?.as_ref());
    let mut properties = JavaHashSet::<String>::new();
    for property in strict_names(read("propertyNames")?.as_ref()).unwrap_or_default() {
        properties.insert(property);
    }
    let path_filter = read_path_filter(definition)?;
    let declaring = read("declaringNodeTypes")?;
    let matches_all_types = declaring.is_none();
    let deprecated = strict_boolean(read("deprecated")?.as_ref());
    let matches_node_types = matches_all_types
        || strict_names(declaring.as_ref())
            .unwrap_or_default()
            .iter()
            .any(|declared| filter.supertypes.contains(declared));
    let value_pattern = PlannerPattern::read(definition)?;

    let mut best_cost = f64::INFINITY;
    let mut best_values: Option<Vec<String>> = Some(Vec::new());
    let mut best_depth = 1;
    if matches_node_types && path_filter.are_all_descendants_included(&filter.path) {
        for property in properties.iter() {
            let mut restriction = filter.property_restriction(property);
            let mut depth = 1;
            if restriction.is_none() {
                let suffix = format!("/{property}");
                for relative in filter.property_restrictions.values() {
                    if relative.property_name.ends_with(&suffix) {
                        restriction = Some(relative);
                        depth = depth_of(&relative.property_name);
                    }
                }
            }
            let Some(restriction) = restriction else {
                continue;
            };
            if restriction.is_null_restriction() || (depth != 1 && !matches_all_types) {
                continue;
            }
            let values = restriction_values(restriction, binaries)?;
            if !value_pattern.matches_all() {
                let admitted = match &values {
                    None => value_pattern
                        .matches_prefix(longest_prefix(filter, property, binaries)?.as_deref())?,
                    Some(values) => value_pattern.matches_all_values(values.iter())?,
                };
                if !admitted {
                    continue;
                }
            }
            let values = values.map(|values| encode(&values));
            let count = if unique {
                super::unique::count(
                    definition,
                    INDEX_CONTENT_NODE_NAME,
                    values.as_deref(),
                    MAX_COST,
                )?
            } else {
                super::mirror::count(
                    Some(filter),
                    root,
                    definition,
                    INDEX_CONTENT_NODE_NAME,
                    values.as_deref(),
                    MAX_COST,
                )?
            };
            #[expect(
                clippy::cast_precision_loss,
                reason = "Java's long-to-double widening rounds the same way"
            )]
            let mut cost = 0.0 + count as f64;
            if unique && cost <= 1.0 {
                cost = 0.0;
            }
            if cost < best_cost {
                best_depth = depth;
                best_values = values;
                best_cost = cost;
                if best_cost == 0.0 {
                    break;
                }
            }
        }
    }
    Ok(PropertyIndexPlan {
        name,
        unique,
        deprecated,
        cost: COST_OVERHEAD + best_cost,
        values: best_values,
        depth: best_depth,
    })
}

/// `PathFilter.from(definition.builder())`, with the constructor's
/// `IllegalStateException`s: an `includedPaths` or `excludedPaths` read
/// only when `STRING` or `STRINGS`, a relative path refused, and an
/// include set the unification empties refused.
fn read_path_filter(definition: &NodeState<'_>) -> Result<PathFilter, QueryError> {
    let read = |name: &str| definition.property(name).map_err(|e| unreadable(&e));
    let include_property = read("includedPaths")?;
    let exclude_property = read("excludedPaths")?;
    if include_property.is_none() && exclude_property.is_none() {
        return Ok(PathFilter::default());
    }
    let strings = |property: Option<&PropertyState>| {
        strict_strings(property)
            .or_else(|| strict_string(property).map(|text| vec![text.to_owned()]))
    };
    let includes = strings(include_property.as_ref()).unwrap_or_else(|| vec!["/".to_owned()]);
    let excludes = strings(exclude_property.as_ref()).unwrap_or_default();
    for (paths, kind) in [(&includes, "included"), (&excludes, "excluded")] {
        if let Some(path) = paths.iter().find(|path| !path.starts_with('/')) {
            return Err(QueryError::new(
                ILLEGAL_STATE_EXCEPTION,
                format!("Invalid path in {kind} paths list: {path}. Paths must be absolute."),
            ));
        }
    }
    PathFilter::new(&includes, &excludes, "").map_err(|_| {
        QueryError::new(
            ILLEGAL_STATE_EXCEPTION,
            format!(
                "No valid include provided. Includes [{}], Excludes [{}]",
                includes.join(", "),
                excludes.join(", ")
            ),
        )
    })
}

/// `ValuePatternUtil.getValues(restriction, MATCH_ALL)` over UTF-16: an
/// `EQUAL` reads its value's strings into a `HashSet`; an `IN` list each
/// value's `HashSet` into a `LinkedHashSet`, in list order; anything else
/// is `None`, every value.
fn restriction_values(
    restriction: &PropertyRestriction,
    binaries: &dyn BinaryContent,
) -> Result<Option<Vec<Vec<u16>>>, QueryError> {
    if let (true, true, Some(first), Some(_)) = (
        restriction.first_including,
        restriction.last_including,
        &restriction.first,
        &restriction.last,
    ) {
        return Ok(Some(read_set(
            first,
            restriction.value_units.as_deref(),
            binaries,
        )?));
    }
    let Some(list) = &restriction.list else {
        return Ok(None);
    };
    let mut seen = HashSet::new();
    let mut values = Vec::new();
    for value in list {
        for units in read_set(value, None, binaries)? {
            if seen.insert(units.clone()) {
                values.push(units);
            }
        }
    }
    Ok(Some(values))
}

/// `ValuePatternUtil.read(value, MATCH_ALL)`: `getValue(Type.STRINGS)` into
/// a `HashSet`, in its iteration order. `units` are the exact text of a
/// single STRING value that holds a lone surrogate.
fn read_set(
    value: &PropertyValue,
    units: Option<&[u16]>,
    binaries: &dyn BinaryContent,
) -> Result<Vec<Vec<u16>>, QueryError> {
    let mut set = JavaHashSet::<Vec<u16>>::new();
    match units {
        Some(units) if !value.is_array => {
            set.insert(units.to_vec());
        }
        _ => {
            for value in value
                .values_as(PropertyType::String, Origin::Memory, binaries)
                .map_err(ValueError::into_query_error)?
            {
                let text = match value {
                    Value::String(text) => text,
                    other => text(&other, binaries).map_err(ValueError::into_query_error)?,
                };
                set.insert(text.encode_utf16().collect());
            }
        }
    }
    Ok(set.iter().map(<[u16]>::to_vec).collect())
}

/// `PropertyIndexUtil.encode(set)`: each value's key — the empty token,
/// or the first 100 units URL-encoded as UTF-8 — into a new `HashSet`, in
/// its iteration order.
fn encode(values: &[Vec<u16>]) -> Vec<String> {
    if values.is_empty() {
        return Vec::new();
    }
    let mut keys = JavaHashSet::<String>::new();
    for value in values {
        keys.insert(if value.is_empty() {
            EMPTY_TOKEN.to_owned()
        } else {
            crate::java::url_encode(value.iter().copied().take(MAX_STRING_LENGTH))
        });
    }
    keys.iter().map(str::to_owned).collect()
}

/// The text `restriction`'s `first` or `last` reads as a STRING, in
/// UTF-16: the exact units where the filter kept them.
fn bound_units(
    value: &PropertyValue,
    restriction: &PropertyRestriction,
    binaries: &dyn BinaryContent,
) -> Result<Vec<u16>, QueryError> {
    if let Some(units) = &restriction.value_units {
        return Ok(units.clone());
    }
    Ok(string_of(value, binaries)?.encode_utf16().collect())
}

/// `ValuePatternUtil.getLongestPrefix(filter, property)` over UTF-16
/// (QI §2.2.3 step 6): a `LIKE`'s literal prefix counts as both bounds;
/// any other restriction contributes its `first` and `last` (an array
/// answers `None`); without both a lower and an upper bound, `None`;
/// otherwise the first collected text shortened one unit at a time until
/// every one starts with it, `None` once empty.
fn longest_prefix(
    filter: &Filter,
    property: &str,
    binaries: &dyn BinaryContent,
) -> Result<Option<Vec<u16>>, QueryError> {
    let (mut saw_first, mut saw_last) = (false, false);
    let mut list: Vec<Vec<u16>> = Vec::new();
    for restriction in filter.property_restrictions_of(property) {
        if restriction.is_like {
            // `ComparisonImpl.restrict` restricts a `LIKE` only with a
            // value, so `p.first` is never null here.
            let Some(pattern) = &restriction.first else {
                return Err(QueryError::new(
                    NULL_POINTER_EXCEPTION,
                    LIKE_WITHOUT_PATTERN,
                ));
            };
            if let Some(prefix) = like_prefix(&bound_units(pattern, restriction, binaries)?) {
                list.push(prefix);
                saw_first = true;
                saw_last = true;
            }
            continue;
        }
        for (bound, seen) in [
            (&restriction.first, &mut saw_first),
            (&restriction.last, &mut saw_last),
        ] {
            if let Some(value) = bound {
                if value.is_array {
                    return Ok(None);
                }
                list.push(bound_units(value, restriction, binaries)?);
                *seen = true;
            }
        }
    }
    if !saw_first || !saw_last {
        return Ok(None);
    }
    let mut prefix = list[0].clone();
    for value in &list {
        while !value.starts_with(&prefix) {
            prefix.pop();
            if prefix.is_empty() {
                return Ok(None);
            }
        }
    }
    Ok(Some(prefix))
}

/// `ValuePatternUtil.getPrefixForLikeRestriction`: `None` for a pattern
/// starting with `%` or `_`, else the units before the first unescaped
/// wildcard, `\` escaping the unit after it.
fn like_prefix(pattern: &[u16]) -> Option<Vec<u16>> {
    let (percent, underscore, backslash) = (u16::from(b'%'), u16::from(b'_'), u16::from(b'\\'));
    if matches!(pattern.first(), Some(&unit) if unit == percent || unit == underscore) {
        return None;
    }
    let mut prefix = Vec::new();
    let mut escape = false;
    for &unit in pattern {
        if unit == backslash && !escape {
            escape = true;
        } else {
            if !escape && (unit == percent || unit == underscore) {
                break;
            }
            prefix.push(unit);
            escape = false;
        }
    }
    Some(prefix)
}

/// `PropertyIndexPlan.execute()` (QI §2.2.4): the strategy's lookup in a
/// lazy chain, in a distinct `PathCursor`, wrapped in an `AncestorCursor`
/// for a relative restriction.
fn execute<'a>(
    plan: &PropertyIndexPlan,
    definition: &NodeState<'a>,
    filter: &Filter,
    settings: &'a Settings,
) -> Result<Box<dyn Cursor + 'a>, QueryError> {
    let iterable: Box<dyn PathIterable<'a> + 'a> = if plan.unique {
        Box::new(UniqueQuery::new(
            definition,
            INDEX_CONTENT_NODE_NAME,
            plan.values.clone(),
        )?)
    } else {
        Box::new(MirrorQuery::new(
            filter,
            definition,
            INDEX_CONTENT_NODE_NAME,
            plan.values.clone(),
            settings,
        )?)
    };
    let cursor = PathCursor::new(Box::new(ChainedPaths::new(vec![iterable])), settings);
    if plan.depth > 1 {
        return Ok(Box::new(ancestor_cursor(
            Box::new(cursor),
            plan.depth - 1,
            settings,
        )));
    }
    Ok(Box::new(cursor))
}

/// `Cursors.newAncestorCursor(cursor, level, settings)`: a distinct
/// `PathCursor` over the inner rows' paths at least `level` deep, each
/// mapped `level` levels up.
pub(crate) fn ancestor_cursor<'a, 's>(
    cursor: Box<dyn Cursor + 'a>,
    level: i32,
    settings: &'s Settings,
) -> PathCursor<'a, 's> {
    PathCursor::new(
        Box::new(AncestorPaths {
            cursor,
            level,
            next: None,
        }),
        settings,
    )
}

/// `AncestorCursor.transform`: commons-collections' transform, filter and
/// transform iterators over the inner cursor.
struct AncestorPaths<'a> {
    cursor: Box<dyn Cursor + 'a>,
    level: i32,
    next: Option<String>,
}

impl IndexPaths for AncestorPaths<'_> {
    fn has_next(&mut self) -> Result<bool, QueryError> {
        if self.next.is_some() {
            return Ok(true);
        }
        while let Some(row) = self.cursor.next_row()? {
            if depth_of(&row.path) >= self.level {
                self.next = Some(ancestor_path(&row.path, self.level).to_owned());
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn next(&mut self) -> Result<String, QueryError> {
        if !self.has_next()? {
            return Err(QueryError::new(NO_SUCH_ELEMENT_EXCEPTION, String::new()).while_iterating());
        }
        Ok(self.next.take().expect("has_next answered true"))
    }
}
