//! What a rule can evaluate of a filter (QI §3.3): relative property
//! names, value patterns, node-type and path restrictions and full-text
//! property paths — `FulltextIndexPlanner`'s helpers of oak-search 1.90.0
//! (Apache-2.0).

use std::collections::HashSet;

use super::{NT_BASE, PlanResult, depth, nt_base_rule};
use crate::index::IndexError;
use crate::index::lucene::documents::rules::{AppliedRule, PropertyDefinition};
use crate::java_hash::JavaHashSet;
use crate::query::QueryError;
use crate::query::indexes::property::parent_path;
use crate::query::model::ast::FullTextExpression;
use crate::query::model::filter::{Filter, PathRestriction, PropertyRestriction};
use crate::query::model::values::conversion::{BinaryContent, Origin, ValueError};
use crate::query::model::values::{JavaText, PropertyType, PropertyValue, Value};

use crate::regex::{Limit, RegexError};

use super::Planning;
use super::discovery::STACK_DEPTH_RULE;

/// `getSimpleProperty(rule, name)`: the definition of the last element of
/// a relative name (not `./` or `../`).
pub(super) fn simple_property<'r>(
    rule: &AppliedRule<'r>,
    name: &str,
) -> Result<Option<&'r PropertyDefinition>, IndexError> {
    let last = name.rsplit('/').next().unwrap_or(name);
    if last == name || name.starts_with("../") || name.starts_with("./") {
        return Ok(None);
    }
    rule.rule().config_of(last)
}

/// `matchesValuePattern(pr, pd)` (QI §3.3.1).
pub(super) fn matches_value_pattern(
    restriction: &PropertyRestriction,
    definition: &PropertyDefinition,
    filter: &Filter,
    index_path: &str,
    binaries: &dyn BinaryContent,
) -> Result<bool, Planning> {
    let pattern = &definition.value_pattern;
    if pattern.matches_all() {
        return Ok(true);
    }
    if let Some(values) = all_values(restriction, binaries)? {
        return pattern
            .matches_all_values(Some(values), index_path)
            .map_err(beyond_bounds);
    }
    let prefix = longest_prefix(filter, &restriction.property_name, binaries)?;
    Ok(pattern.matches_prefix(prefix.as_deref()))
}

/// A value pattern's failure while planning: Java's exception is logged
/// and the definition gives no plan, but a match froe's engine stops at
/// its own bounds (`RegexError::TooComplex` past the depth or length
/// limit) has an outcome that depends on Oak's thread stack, refused.
pub(super) fn beyond_bounds(error: IndexError) -> Planning {
    if let IndexError::ValuePatternFailed { reason, .. } = &error {
        let bounded = [Limit::Depth, Limit::Length]
            .into_iter()
            .any(|limit| *reason == RegexError::TooComplex(limit).to_string());
        if bounded {
            return Planning::Refused(QueryError::refused(STACK_DEPTH_RULE, error.to_string()));
        }
    }
    Planning::from(error)
}

/// `ValuePatternUtil.getAllValues(pr)`: the values of an equality (a
/// `HashSet`) or an `IN` list (a `LinkedHashSet` of each value's set),
/// `None` for any other restriction.
fn all_values(
    restriction: &PropertyRestriction,
    binaries: &dyn BinaryContent,
) -> Result<Option<Vec<String>>, QueryError> {
    if restriction.first_including
        && restriction.last_including
        && restriction.first.is_some()
        && restriction.last.is_some()
    {
        return restriction
            .first
            .as_ref()
            .map(|first| read_values(first, binaries))
            .transpose();
    }
    let Some(list) = &restriction.list else {
        return Ok(None);
    };
    let mut seen: HashSet<String> = HashSet::new();
    let mut values: Vec<String> = Vec::new();
    for value in list {
        for text in read_values(value, binaries)? {
            if seen.insert(text.clone()) {
                values.push(text);
            }
        }
    }
    Ok(Some(values))
}

/// `ValuePatternUtil.read(value, MATCH_ALL)`: `getValue(Type.STRINGS)`
/// into a `HashSet`, in its iteration order.
fn read_values(
    value: &PropertyValue,
    binaries: &dyn BinaryContent,
) -> Result<Vec<String>, QueryError> {
    let mut set = JavaHashSet::new();
    for single in value
        .values_as(PropertyType::String, origin(value), binaries)
        .map_err(ValueError::into_query_error)?
    {
        set.insert(string_of(single));
    }
    Ok(set.into_keys().collect())
}

/// `pv.getValue(Type.STRING)`: a single value's text — a stored binary's
/// read as `SegmentPropertyState` reads it (`binaries`) — and Oak's
/// `IllegalStateException` for an array.
pub(super) fn string_value(
    value: &PropertyValue,
    binaries: &dyn BinaryContent,
) -> Result<String, QueryError> {
    value
        .value_as(PropertyType::String, origin(value), binaries)
        .map(string_of)
        .map_err(ValueError::into_query_error)
}

/// Which state a restriction value stands for: one holding a stored
/// binary was read from a `SegmentPropertyState` (a join's other
/// selector); every other is read the same way from either.
fn origin(value: &PropertyValue) -> Origin {
    let stored = value
        .values
        .iter()
        .any(|single| matches!(single, Value::Binary(binary) if binary.stored().is_some()));
    if stored {
        Origin::Segment
    } else {
        Origin::Memory
    }
}

/// The text of a value converted to `STRING`, as the planner's value
/// patterns read it: Rust text, an unpaired surrogate as U+FFFD (as for
/// the restriction's `value_units` above).
fn string_of(value: Value) -> String {
    match value {
        Value::String(text) => text.into_lossy(),
        other => unreachable!("a STRING conversion gives a string, not {other:?}"),
    }
}

/// `ValuePatternUtil.getLongestPrefix(filter, name)`, in UTF-16 units.
fn longest_prefix(
    filter: &Filter,
    name: &JavaText,
    binaries: &dyn BinaryContent,
) -> Result<Option<Vec<u16>>, QueryError> {
    use crate::index::value_pattern::{PrefixRestriction, longest_prefix};
    let mut collected: Vec<(bool, Option<Bound>, Option<Bound>)> = Vec::new();
    for restriction in filter.property_restrictions.get(name) {
        let units = restriction.value_units.as_deref();
        let first = bound(restriction.first.as_ref(), units, binaries)?;
        if restriction.is_like {
            collected.push((true, first, None));
        } else {
            collected.push((
                false,
                first,
                bound(restriction.last.as_ref(), units, binaries)?,
            ));
        }
    }
    Ok(longest_prefix(collected.iter().map(
        |(like, first, last)| {
            if *like {
                PrefixRestriction::Like(match first {
                    Some(Bound::Text(text)) => text,
                    _ => "",
                })
            } else {
                PrefixRestriction::Bounds {
                    first: first.as_ref().map(Bound::view),
                    last: last.as_ref().map(Bound::view),
                }
            }
        },
    )))
}

/// One bound `getLongestPrefix` reads: `getValue(Type.STRING)`, or an
/// array, which ends the search.
enum Bound {
    Text(String),
    Array,
}

impl Bound {
    fn view(&self) -> crate::index::value_pattern::RestrictionBound<'_> {
        use crate::index::value_pattern::RestrictionBound;
        match self {
            Bound::Text(text) => RestrictionBound::Value(text),
            Bound::Array => RestrictionBound::Array,
        }
    }
}

/// A restriction's bound as [`Bound`]: its exact units where the
/// restriction keeps them, else the value's text.
fn bound(
    value: Option<&PropertyValue>,
    units: Option<&[u16]>,
    binaries: &dyn BinaryContent,
) -> Result<Option<Bound>, QueryError> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_array {
        return Ok(Some(Bound::Array));
    }
    if let Some(units) = units {
        return Ok(Some(Bound::Text(String::from_utf16_lossy(units))));
    }
    Ok(Some(Bound::Text(string_value(value, binaries)?)))
}

/// `canEvalNodeTypeRestrictions(rule)`.
pub(super) fn can_eval_node_type_restrictions(result: &PlanResult, filter: &Filter) -> bool {
    if filter.matches_all_types {
        return false;
    }
    let rule = result.indexing_rule();
    rule.indexes_all_nodes_of_matching_type && !is_based_on_nt_base(result)
}

/// `IndexingRule.isBasedOnNtBase()`: the rule's base type (the defined
/// rule's own) is `nt:base`.
fn is_based_on_nt_base(result: &PlanResult) -> bool {
    result.definition.rules.rules[result.rule_index].node_type_name == NT_BASE
}

/// `canEvalPathRestrictions(rule)`.
pub(super) fn can_eval_path_restrictions(result: &PlanResult, filter: &Filter) -> bool {
    if filter.path_restriction == PathRestriction::NoRestriction
        || (filter.path_restriction == PathRestriction::AllChildren && filter.path == "/")
    {
        return false;
    }
    result.definition.rules.evaluate_path_restrictions
        && result.indexing_rule().indexes_all_nodes_of_matching_type
}

/// `canEvalAllFullText(rule, ft)` (QI §3.3.2), setting the plan's parent
/// path.
pub(super) fn can_eval_all_full_text(
    result: &mut PlanResult,
    ft: Option<&FullTextExpression>,
) -> Result<bool, Planning> {
    let Some(ft) = ft else {
        return Ok(false);
    };
    // The property names the visitor meets: every term's and every
    // `CONTAINS`'s own, without entering a `CONTAINS`'s base.
    //
    // A name holding an unpaired surrogate is read as U+FFFD for its shape
    // (relative or not, its parent) and matches no definition: no stored
    // name holds one.
    let mut names: Vec<(Option<&str>, bool, bool)> = Vec::new();
    let mut pending = vec![ft];
    while let Some(expression) = pending.pop() {
        match expression {
            FullTextExpression::And(children) | FullTextExpression::Or(children) => {
                pending.extend(children.iter().rev());
            }
            FullTextExpression::Term { property, .. }
            | FullTextExpression::Contains { property, .. } => names.push((
                property.as_ref().map(JavaText::lossy),
                property
                    .as_ref()
                    .is_none_or(|property| !property.has_unpaired_surrogate()),
                property.as_ref().is_none_or(|property| {
                    let units = property.units();
                    let last = units.rsplit(|&unit| unit == u16::from(b'/')).next();
                    String::from_utf16(last.unwrap_or_default()).is_ok()
                }),
            )),
        }
    }
    let (rel_paths, non_indexed, relative_parents, node_scoped) = {
        let rule = result.indexing_rule();
        let mut rel_paths: Vec<String> = Vec::new();
        let mut non_indexed: Vec<(&str, bool)> = Vec::new();
        let mut relative_parents = false;
        let mut node_scoped = false;
        let add = |paths: &mut Vec<String>, path: &str| {
            if !paths.iter().any(|known| known == path) {
                paths.push(path.to_owned());
            }
        };
        for (name, exact, last_exact) in names {
            let mut property_path = None;
            let mut node_path = None;
            match name {
                None => add(&mut rel_paths, ""),
                Some(p) if p.starts_with("../") || p.starts_with("./") => {
                    add(&mut rel_paths, p);
                    relative_parents = true;
                }
                Some(p) if depth(p) > 1 => {
                    let parent = parent_path(p);
                    if p.ends_with("/*") {
                        node_path = Some(parent);
                    } else {
                        property_path = Some(p);
                    }
                    add(&mut rel_paths, parent);
                }
                Some(p) => {
                    property_path = Some(p);
                    add(&mut rel_paths, "");
                }
            }
            if let Some(node_path) = node_path {
                if !(exact && is_aggregated(&rule, node_path)) {
                    non_indexed.push((name.unwrap_or(""), last_exact));
                }
            } else if let Some(property_path) = property_path
                && !(exact
                    && rule
                        .config_of(property_path)?
                        .is_some_and(|definition| definition.analyzed))
            {
                non_indexed.push((property_path, last_exact));
            }
            if matches!(name, None | Some("." | "*")) {
                node_scoped = true;
            }
        }
        (rel_paths, non_indexed, relative_parents, node_scoped)
    };
    if node_scoped && !result.indexing_rule().node_fulltext_indexed {
        return Ok(false);
    }
    if relative_parents {
        return Ok(false);
    }
    if non_indexed.is_empty() {
        result.set_parent_path("");
        return Ok(true);
    }
    if rel_paths.len() > 1 {
        return Ok(false);
    }
    result.set_parent_path(rel_paths.first().map_or("", String::as_str));
    let rules = &result.definition.rules;
    let Some(index) = nt_base_rule(rules) else {
        return Ok(false);
    };
    let rule = AppliedRule::new(&rules.rules[index], &rules.aggregates, NT_BASE);
    for (path, last_exact) in non_indexed {
        if path.ends_with("/*") {
            if !rule.node_fulltext_indexed {
                return Ok(false);
            }
        } else {
            let name = path.rsplit('/').next().unwrap_or(path);
            if !last_exact
                || !rule
                    .config_of(name)?
                    .is_some_and(|definition| definition.analyzed)
            {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// `IndexingRule.isAggregated(nodePath)`: a relative node include of the
/// rule's aggregate matches the path, `*` matching any element.
fn is_aggregated(rule: &AppliedRule<'_>, node_path: &str) -> bool {
    let elements: Vec<&str> = node_path
        .split('/')
        .filter(|element| !element.is_empty())
        .collect();
    rule.aggregate.includes.iter().any(|include| {
        include.relative_node
            && include.elements.len() == elements.len()
            && include
                .elements
                .iter()
                .zip(&elements)
                .all(|(pattern, element)| pattern == "*" || pattern == element)
    })
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::query::model::values::conversion::NO_STORE;

    #[test]
    fn all_values_deduplicates_large_in_list_linearly_preserving_order() {
        let mut list = Vec::with_capacity(55_000);
        // 50,000 unique values in descending order, plus 5,000 interleaved duplicates
        // to verify exact first-seen insertion order is preserved.
        for i in (0..50_000).rev() {
            list.push(PropertyValue::single(
                PropertyType::String,
                Value::String(JavaText::from(format!("v{i}"))),
            ));
            if i % 10 == 0 {
                list.push(PropertyValue::single(
                    PropertyType::String,
                    Value::String(JavaText::from(format!("v{i}"))),
                ));
            }
        }
        let mut restriction = PropertyRestriction::new("p");
        restriction.list = Some(list);

        let started = Instant::now();
        let values = all_values(&restriction, NO_STORE)
            .expect("in memory")
            .expect("IN list");
        let elapsed = started.elapsed();

        assert!(
            elapsed.as_secs_f64() < 2.0,
            "55,000-value all_values took {elapsed:?}"
        );
        assert_eq!(values.len(), 50_000);
        assert_eq!(values.first().map(String::as_str), Some("v49999"));
        assert_eq!(values.last().map(String::as_str), Some("v0"));
        for (pos, got) in values.iter().enumerate() {
            assert_eq!(got, &format!("v{}", 49_999 - pos));
        }
    }
}
