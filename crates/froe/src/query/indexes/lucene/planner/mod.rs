//! Planning a Lucene index for a filter: which `oak:index` definitions
//! and indexing rules apply, the reader statistics, the cost and entry
//! count, the sort the index serves, and the head of the plan text.
//!
//! QI §3.1–§3.4, §3.8 and QE §6.5.1–§6.5.3, §6.5.7 specify it; task 1354
//! `plan-lucene-indexes` of plan 0013 fills it. The Java is oak-search
//! 1.90.0's `FulltextIndex.getPlans`, `IndexLookup`, `FulltextIndexPlanner`
//! (`getPlan`, `getPlanBuilder` and its helpers, `PlanResult`,
//! `PropertyIndexResult`) and `IndexDefinition`, and oak-lucene 1.90.0's
//! `IndexTracker.findIndexNode`, `LuceneIndexNodeManager.open`,
//! `DefaultIndexReaderFactory`, `LuceneIndexDefinition` and
//! `LuceneIndexStatistics` (Apache-2.0, read at the `jackrabbit-oak-1.90.0`
//! tag).
//!
//! # Discovery
//!
//! [`plans`] collects the definition paths of `type = "lucene"` (a single
//! `STRING`) under `/oak:index` and under `<ancestor>/oak:index` of every
//! ancestor of the filter's path, the path itself included, into a
//! `java.util.HashSet<String>`, and plans them in that set's iteration
//! order. Each is opened as `IndexTracker.acquireIndexNode` opens it
//! ([`index_node`]): a definition Oak cannot open — its definition throws,
//! its `:data` has no readable commit, a record is missing from the named
//! data store (task 1318's settled fallback) — is marked bad and plans
//! nothing, as does one with no `:data` unless it is a hybrid definition
//! whose lane has not yet run. A definition without `:data` whose
//! `persistence = file` names a `path` is opened by Oak from its own file
//! system, which froe refuses (`R-query-file-persistence`). An old-format
//! definition (no `indexRules`) plans with the rules Oak's constructor
//! synthesizes. An exception while planning one definition is logged by Oak
//! and that definition contributes no plan; froe's own refusals (an
//! unreadable store, a nesting bound) are raised instead. A restriction
//! value that is a stored binary is read as its `SegmentPropertyState`
//! reads it.
//!
//! # The plan
//!
//! [`PlanResult`] is the plan's `ATTR_PLAN_RESULT`, kept in
//! [`IndexPlan::private_data`] ([`plan_result`]): the opened definition,
//! the indexing rule, the planned property definitions, the relative
//! mapping, the parent path of a relative plan, the evaluation flags, the
//! synchronous property-index result and the facet fields
//! (`oak.facet.fields`). The request (1355), the full-text query (1356),
//! the cursor (1357) and the auxiliary features read it.
//!
//! **What froe does not reproduce**, as `FulltextIndexPlanner` only logs
//! it: the `WARN` of a strict path restriction and `queryFilterRegex`'s
//! additional messages (the pattern is compiled, as a definition whose
//! pattern does not compile cannot be opened).

#![allow(
    dead_code,
    reason = "the Lucene index (1357), the request (1355) and the full-text query (1356) call it"
)]

#[cfg(test)]
mod tests;

pub(crate) mod cost;
mod discovery;
mod restrictions;
pub(crate) mod statistics;
pub(crate) mod text;

use crate::index::IndexError;
use crate::index::definition::IndexDefinition;
use crate::index::lucene::documents::rules::{AppliedRule, IndexingRules, PropertyDefinition};
use crate::java_hash::{JavaHashMap, JavaListValuedHashMap};
use crate::query::QueryError;
use crate::query::engine::evaluate::StoreBinaries;
use crate::query::indexes::lucene::auxiliary::facets::plan_facet_fields;
use crate::query::indexes::property::{parent_path, unreadable};
use crate::query::model::filter::{Filter, PropertyRestriction, is_ancestor as filter_is_ancestor};
use crate::query::model::index_api::{IndexPlan, OrderEntry, QueryContext};
use crate::query::model::settings::StrictPathRestriction;
use crate::query::model::values::{JavaText, PropertyValue};

use cost::PlannedProperty;
use discovery::failure;
pub(crate) use discovery::{
    IndexNode, index_node, index_node_of_any_version, index_node_paths, read_definition,
};
use restrictions::{
    can_eval_all_full_text, can_eval_node_type_restrictions, can_eval_path_restrictions,
    matches_value_pattern, simple_property,
};
use statistics::IndexStatistics;

/// `LucenePropertyIndex.getIndexName()`.
pub(crate) const INDEX_NAME: &str = "lucene-property";

/// `FulltextIndex.MIN_COST`, `getMinimumCost()`.
pub(crate) const MINIMUM_COST: f64 = 2.1;

/// `LuceneIndexConstants.TYPE_LUCENE`.
const TYPE_LUCENE: &str = "lucene";

/// `IndexConstants.INDEX_DEFINITIONS_NAME`.
const OAK_INDEX: &str = "oak:index";

/// `IndexDefinition.INDEX_DEFINITION_NODE`: the stored definition the
/// index node reads in preference to the definition itself.
const STORED_DEFINITION: &str = ":index-definition";

/// `JcrConstants.NT_BASE`.
const NT_BASE: &str = "nt:base";

/// `JcrConstants.JCR_SCORE`.
const JCR_SCORE: &str = "jcr:score";

/// `JcrConstants.JCR_PRIMARYTYPE`.
const JCR_PRIMARY_TYPE: &str = "jcr:primaryType";

/// `QueryConstants.RESTRICTION_LOCAL_NAME`.
const LOCAL_NAME: &str = ":localname";

/// `QueryConstants.FUNCTION_RESTRICTION_PREFIX`.
const FUNCTION_PREFIX: &str = "function*";

/// `IndexConstants.INDEX_NAME_OPTION`.
const INDEX_NAME_OPTION: &str = ":indexName";

/// `IndexConstants.INDEX_TAG_OPTION`.
const INDEX_TAG_OPTION: &str = ":indexTag";

/// `IndexSelectionPolicy.TAG`.
const SELECTION_POLICY_TAG: &str = "tag";

/// `LuceneIndexDefinition.getDefaultFunctionName()`.
const DEFAULT_FUNCTION_NAME: &str = "lucene";

/// `NativeFunctionImpl.NATIVE_PREFIX`.
const NATIVE_PREFIX: &str = "native*";

/// The settings of one Lucene definition the planner reads, as
/// `LuceneIndexDefinition`'s constructor reads them from the stored
/// definition (`getIndexDefinitionState`: `:index-definition` when present).
#[derive(Debug, Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per flag of Oak's own IndexDefinition"
)]
pub(crate) struct LuceneDefinition {
    /// `getIndexPath()`.
    pub(crate) path: String,
    /// The definition as froe's directory and features read it, from the
    /// stored state.
    pub(crate) definition: IndexDefinition,
    /// `getDefinedRules()` with the definition-level settings, read as the
    /// synchronous editor reads them — an old-format definition's from the
    /// rules `createIndexRules` synthesizes — whose format version is
    /// `determineIndexFormatVersion` of the definition node itself.
    pub(crate) rules: IndexingRules,
    /// `getFunctionName()`: `"native*" + functionName`, `functionName`
    /// defaulting to `lucene` for a full-text enabled definition; `None`
    /// when `hasFunctionDefined()` is false.
    pub(crate) function_name: Option<String>,
    /// `isFullTextEnabled()`: some defined rule is full-text enabled.
    pub(crate) fulltext_enabled: bool,
    /// `getIndexTags()`.
    pub(crate) tags: Option<Vec<String>>,
    /// `getIndexSelectionPolicy()`.
    pub(crate) selection_policy: Option<String>,
    /// `getQueryPaths()`.
    pub(crate) query_paths: Option<Vec<String>>,
    /// `useIfExists`.
    pub(crate) use_if_exists: Option<String>,
    /// `isTestMode()`.
    pub(crate) test_mode: bool,
    /// `getEntryCount()` when `isEntryCountDefined()`.
    pub(crate) entry_count: Option<i64>,
    /// `getCostPerEntry()`: default 1.0, 1.5 for a V1 definition.
    pub(crate) cost_per_entry: f64,
    /// `getCostPerExecution()`: default 1.0.
    pub(crate) cost_per_execution: f64,
    /// `isDeprecated()`.
    pub(crate) deprecated: bool,
    /// `isSuggestEnabled()`.
    pub(crate) suggest_enabled: bool,
    /// `isSpellcheckEnabled()`.
    pub(crate) spellcheck_enabled: bool,
    /// `hasSyncPropertyDefinitions()`.
    pub(crate) sync_property_definitions: bool,
}

/// `FulltextIndexPlanner.PropertyIndexResult`: the restriction a hybrid
/// definition's `:property-index` answers (QI §3.6.3).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PropertyIndexResult {
    /// `propertyName`: the restriction's name, mapped through
    /// `relPropMapping`.
    pub(crate) property_name: String,
    /// `pr`.
    pub(crate) restriction: PropertyRestriction,
}

/// `FulltextIndexPlanner.PlanResult`, with the `oak.facet.fields` plan
/// attribute (QI §3.2–§3.3).
#[derive(Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per flag of Oak's own PlanResult"
)]
pub(crate) struct PlanResult {
    /// `indexPath`.
    pub(crate) index_path: String,
    /// `indexDefinition`.
    pub(crate) definition: LuceneDefinition,
    /// The defined rule `indexingRule` is, in `rules`.
    rule_index: usize,
    /// The node type the rule was found under: its own, or `nt:base` for a
    /// selector matching every type.
    rule_type: String,
    /// `sortedProperties`, in the plan's sort order.
    pub(crate) sorted_properties: Vec<PropertyDefinition>,
    /// `propDefns`: the planned restriction names' definitions.
    pub(crate) prop_defns: JavaHashMap<PropertyDefinition>,
    /// `relPropMapping`: a relative restriction name to the name it is
    /// searched under (`jcr:content/status` → `status`).
    pub(crate) rel_prop_mapping: JavaHashMap<String>,
    /// `evaluateNonFullTextConstraints()`.
    pub(crate) non_full_text_constraints: bool,
    /// `getParentDepth()`.
    pub(crate) parent_depth: usize,
    /// `getParentPathSegment()`: `"/" + parent`, `None` (Java's `null`)
    /// until a parent path is set.
    pub(crate) parent_path_segment: Option<String>,
    /// `isPathTransformed()`.
    pub(crate) relativize: bool,
    /// `evaluateNodeTypeRestriction()`.
    pub(crate) node_type_restrictions: bool,
    /// `evaluateNodeNameRestriction()`.
    pub(crate) node_name_restriction: bool,
    /// `isUniquePathsRequired()`.
    pub(crate) unique_paths_required: bool,
    /// `getPropertyIndexResult()`.
    pub(crate) property_index_result: Option<PropertyIndexResult>,
    /// `evaluateSyncNodeTypeRestriction()`.
    pub(crate) sync_node_type_restrictions: bool,
    /// The plan attribute `oak.facet.fields`; empty when unset.
    pub(crate) facet_fields: Vec<String>,
}

impl PlanResult {
    fn new(definition: LuceneDefinition, rule_index: usize, rule_type: String) -> Self {
        Self {
            index_path: definition.path.clone(),
            definition,
            rule_index,
            rule_type,
            sorted_properties: Vec::new(),
            prop_defns: JavaHashMap::new(),
            rel_prop_mapping: JavaHashMap::new(),
            non_full_text_constraints: false,
            parent_depth: 0,
            parent_path_segment: None,
            relativize: false,
            node_type_restrictions: false,
            node_name_restriction: false,
            unique_paths_required: true,
            property_index_result: None,
            sync_node_type_restrictions: false,
            facet_fields: Vec::new(),
        }
    }

    /// `indexingRule`: the defined rule, as found under its node type.
    pub(crate) fn indexing_rule(&self) -> AppliedRule<'_> {
        let rules = &self.definition.rules;
        AppliedRule::new(
            &rules.rules[self.rule_index],
            &rules.aggregates,
            &self.rule_type,
        )
    }

    /// `getPropDefn(pr)`.
    pub(crate) fn prop_definition(
        &self,
        restriction: &PropertyRestriction,
    ) -> Option<&PropertyDefinition> {
        // No definition names a property with an unpaired surrogate.
        self.prop_defns.get(restriction.property_name.as_str()?)
    }

    /// `getPropertyName(pr)`: the mapped name of a relative restriction,
    /// else the restriction's own.
    pub(crate) fn property_name<'a>(&'a self, restriction: &'a PropertyRestriction) -> &'a str {
        let name = restriction.property_name.lossy();
        match restriction.property_name.as_str() {
            Some(exact) => self
                .rel_prop_mapping
                .get(exact)
                .map_or(name, String::as_str),
            None => name,
        }
    }

    /// `transformPath(path)` (QI §3.6.2): the ancestor a relative plan
    /// reports for a stored path, `None` where the path does not end with
    /// the parent segment (full text) or is shallower than it.
    pub(crate) fn transform_path(&self, path: &str) -> Option<String> {
        if !self.relativize {
            return Some(path.to_owned());
        }
        let segment = self.parent_path_segment.as_deref().unwrap_or("");
        if (!self.non_full_text_constraints && !path.ends_with(segment))
            || (self.non_full_text_constraints && depth(path) < self.parent_depth)
        {
            return None;
        }
        Some(ancestor_path(path, self.parent_depth))
    }

    /// `setParentPath(relativePath)`.
    fn set_parent_path(&mut self, relative_path: &str) {
        self.parent_path_segment = Some(format!("/{relative_path}"));
        if relative_path.is_empty() {
            self.non_full_text_constraints = true;
        } else {
            self.relativize = true;
            self.parent_depth = depth(relative_path);
        }
    }
}

/// The plan result of a plan this module made.
pub(crate) fn plan_result(plan: &IndexPlan) -> Option<&PlanResult> {
    plan.private_data.as_ref()?.downcast_ref::<PlanResult>()
}

/// `FulltextIndex.getPlans(filter, sortOrder, root)` of
/// `LucenePropertyIndex` (QI §3.1): one plan per definition that plans, in
/// the `HashSet` order of the definition paths.
///
/// # Errors
///
/// froe's refusals: a store record that cannot be read, a definition
/// nested past a bound, a binary froe cannot read. Oak's own exceptions
/// while opening or planning a definition leave it out instead.
pub(crate) fn plans(
    filter: &Filter,
    sort: &[OrderEntry],
    cx: &QueryContext<'_>,
) -> Result<Vec<IndexPlan>, QueryError> {
    let mut plans = Vec::new();
    for path in index_node_paths(&cx.root, filter.path.lossy())?.iter() {
        let Some(node) = index_node(cx, path)? else {
            continue;
        };
        if let Some(plan) = plan(node, filter, sort, cx)? {
            plans.push(plan);
        }
    }
    Ok(plans)
}

/// `FulltextIndexPlanner.getPlan()` over an opened index node.
fn plan(
    node: IndexNode,
    filter: &Filter,
    sort: &[OrderEntry],
    cx: &QueryContext<'_>,
) -> Result<Option<IndexPlan>, QueryError> {
    let test_mode = node.definition.test_mode;
    let built = match plan_builder(node, filter, sort, cx) {
        Ok(built) => built,
        Err(Planning::Refused(error)) => return Err(error),
        // Logged by `getPlans`; no plan.
        Err(Planning::Failed) => return Ok(None),
    };
    // `isTestMode()`: no plan throws (caught by `getPlans`), a plan is the
    // cheapest possible.
    Ok(built.map(|mut plan| {
        if test_mode {
            plan.estimated_entry_count = 1;
            plan.cost_per_execution = 1e-3;
            plan.cost_per_entry = 1e-3;
        }
        plan
    }))
}

/// Why planning a definition stopped: an exception Oak logs, or froe's
/// refusal.
enum Planning {
    /// An exception `getPlans` catches: no plan.
    Failed,
    /// froe's refusal, raised.
    Refused(QueryError),
}

impl From<IndexError> for Planning {
    fn from(error: IndexError) -> Self {
        match failure(&error) {
            Ok(()) => Planning::Failed,
            Err(error) => Planning::Refused(error),
        }
    }
}

impl From<QueryError> for Planning {
    fn from(error: QueryError) -> Self {
        if error.refusal.is_some() {
            Planning::Refused(error)
        } else {
            Planning::Failed
        }
    }
}

/// `getPlanBuilder()` (QI §3.2–§3.3), built into the plan.
#[expect(
    clippy::too_many_lines,
    reason = "one function per Oak method keeps the gates in Oak's order"
)]
fn plan_builder(
    node: IndexNode,
    filter: &Filter,
    sort: &[OrderEntry],
    cx: &QueryContext<'_>,
) -> Result<Option<IndexPlan>, Planning> {
    let IndexNode {
        definition,
        statistics,
    } = node;
    if wrong_index(&definition, filter, cx)? {
        return Ok(None);
    }
    if cx.settings.strict_path_restriction == StrictPathRestriction::Enable
        && !definition
            .definition
            .path_filter
            .are_all_descendants_included(filter.path.lossy())
    {
        return Ok(None);
    }
    // The version gate passed when the node was opened.
    let ft = filter.full_text_constraint.as_ref();
    if ft.is_some() && !definition.fulltext_enabled {
        return Ok(None);
    }
    let Some((rule_index, rule_type)) = applicable_rule(&definition.rules, filter) else {
        return Ok(None);
    };
    let mut result = PlanResult::new(definition, rule_index, rule_type);
    let rule_fulltext_enabled = result.indexing_rule().fulltext_enabled;
    if ft.is_some() && !rule_fulltext_enabled {
        return Ok(None);
    }
    if !check_for_query_paths(&result.definition, filter) {
        return Ok(None);
    }
    if let Some(function_name) = result.definition.function_name.clone()
        && filter.property_restriction(&function_name).is_some()
    {
        return native_function_plan(result, &function_name, filter, &statistics, cx);
    }

    let (indexed_props, relative_prop_defns, facet_fields) = {
        let rule = result.indexing_rule();
        let mut indexed_props: Vec<String> = Vec::new();
        let mut planned: Vec<(String, PropertyDefinition)> = Vec::new();
        for function in &rule.function_restrictions {
            let Some(name) = function.function.as_deref() else {
                continue;
            };
            for restriction in filter.property_restrictions.values() {
                if restriction.property_name == name {
                    indexed_props.push(name.to_owned());
                    planned.push((name.to_owned(), function.clone()));
                }
            }
        }
        // `NT_BASE.equals(indexingRule.getNodeTypeName())`.
        let nt_base_rule = result.rule_type == NT_BASE;
        let mut relative = JavaHashMap::new();
        let mut facet_fields = Vec::new();
        if property_index_enabled(&rule) {
            match plan_facet_fields(filter, |field| {
                rule.config_of(field)
                    .ok()
                    .flatten()
                    .is_some_and(|definition| definition.facet)
            })? {
                Some(fields) => facet_fields = fields,
                None => return Ok(None),
            }
            for restriction in filter.property_restrictions.values() {
                // A name holding an unpaired surrogate matches no
                // definition: no stored name holds one.
                let Some(name) = restriction.property_name.as_str() else {
                    continue;
                };
                if name == LOCAL_NAME || name.starts_with(FUNCTION_PREFIX) {
                    continue;
                }
                let mut definition = rule.config_of(name)?;
                let mut relative_match = false;
                if definition.is_none() && nt_base_rule {
                    definition = simple_property(&rule, name)?;
                    relative_match = definition.is_some();
                }
                let Some(definition) = definition else {
                    continue;
                };
                if !(definition.index && definition.property_index) {
                    continue;
                }
                if restriction.is_null_restriction() && !definition.null_check_enabled {
                    continue;
                }
                if !matches_value_pattern(
                    restriction,
                    definition,
                    filter,
                    &result.index_path,
                    &StoreBinaries {
                        provider: cx.provider,
                    },
                )? {
                    continue;
                }
                if definition.weight != 0 && !relative_match {
                    indexed_props.push(name.to_owned());
                }
                if relative_match {
                    relative.insert(name.to_owned(), definition.clone());
                } else {
                    planned.push((name.to_owned(), definition.clone()));
                }
            }
        }
        for (name, definition) in planned {
            result.prop_defns.insert(name, definition);
        }
        (indexed_props, relative, facet_fields)
    };
    let mut indexed_props = indexed_props;

    let eval_node_type = can_eval_node_type_restrictions(&result, filter);
    let eval_path = can_eval_path_restrictions(&result, filter);
    let can_eval_full_text = can_eval_all_full_text(&mut result, ft)?;
    let eval_node_name = filter.property_restriction(LOCAL_NAME).is_some()
        && result.indexing_rule().node_name_indexed;
    if ft.is_some() && !can_eval_full_text {
        return Ok(None);
    }
    if indexed_props.is_empty() && !relative_prop_defns.is_empty() && !can_eval_full_text {
        indexed_props = plan_for_relative_properties(&mut result, &relative_prop_defns);
    }
    let sort_order = create_sort_order(&mut result, sort)?;
    // `canSortByProperty`: some entry, and not `jcr:score` alone.
    let can_sort = match sort_order.as_slice() {
        [] => false,
        [only] => only.property_name != JCR_SCORE,
        _ => true,
    };
    if !(!indexed_props.is_empty()
        || can_sort
        || ft.is_some()
        || eval_path
        || eval_node_type
        || eval_node_name)
    {
        return Ok(None);
    }
    let mut plan = default_plan(&result, filter, &statistics);
    if !sort_order.is_empty() {
        plan.sort_order = Some(sort_order.clone());
    }
    result.facet_fields = facet_fields;
    if ft.is_none() {
        result.non_full_text_constraints = true;
    }
    result.node_type_restrictions = eval_node_type;
    result.node_name_restriction = eval_node_name;
    if result.definition.entry_count.is_none() {
        let maximum = max_possible_num_docs(&result, filter, &statistics, cx);
        if maximum >= 0 {
            plan.estimated_entry_count = i64::from(maximum);
        }
    }
    if sort_order.is_empty() && ft.is_none() && plan_for_sync_indexes(&mut result, filter)? {
        plan.estimated_entry_count = 1;
    }
    plan.cost_per_entry = cost::cost_per_entry(result.definition.cost_per_entry, sort_order.len());
    plan.private_data = Some(std::rc::Rc::new(result));
    Ok(Some(plan))
}

/// `defaultPlan()`: the builder every plan starts from. The plan result
/// is attached last, once complete.
fn default_plan(result: &PlanResult, filter: &Filter, statistics: &IndexStatistics) -> IndexPlan {
    let definition = &result.definition;
    let mut plan = IndexPlan::new(result.index_path.clone(), filter.clone());
    plan.cost_per_execution = definition.cost_per_execution;
    plan.cost_per_entry = definition.cost_per_entry;
    plan.is_fulltext_index = definition.fulltext_enabled;
    plan.includes_node_data = false;
    plan.path_prefix = path_prefix(&result.index_path);
    plan.supports_path_restriction = definition.rules.evaluate_path_restrictions;
    plan.is_delayed = true;
    plan.is_deprecated = definition.deprecated;
    plan.estimated_entry_count = cost::default_entry_count(definition.entry_count, statistics);
    plan
}

/// `getPathPrefix()`: the definition path's ancestor two levels up, `""`
/// for the root.
fn path_prefix(index_path: &str) -> String {
    let parent = ancestor_path(index_path, 2);
    if parent == "/" { String::new() } else { parent }
}

/// `getNativeFunctionPlanBuilder(indexingRule.getBaseNodeType())`.
fn native_function_plan(
    mut result: PlanResult,
    function_name: &str,
    filter: &Filter,
    statistics: &IndexStatistics,
    cx: &QueryContext<'_>,
) -> Result<Option<IndexPlan>, Planning> {
    // `PropertyValue pv = filter.getPropertyRestriction(fn).first;
    //  String query = pv.getValue(Type.STRING);`: a restriction without
    // `first` (the "is not null" one a join's unprepared selector leaves,
    // `restrictProperty(fn, NOT_EQUAL, null)`) is a NullPointerException and
    // an array an IllegalStateException, both caught and logged by
    // `getPlans`: no plan. A stored binary is read as its
    // `SegmentPropertyState` reads it.
    let Some(restriction) = filter.property_restriction(function_name) else {
        return Ok(None);
    };
    let Some(first) = restriction.first.as_ref() else {
        return Err(Planning::Failed);
    };
    let query = match &restriction.value_units {
        Some(units) if !first.is_array => String::from_utf16_lossy(units),
        _ => restrictions::string_value(
            first,
            &StoreBinaries {
                provider: cx.provider,
            },
        )?,
    };
    let base_type = result.definition.rules.rules[result.rule_index]
        .node_type_name
        .clone();
    let mut can_handle = true;
    for (prefix, enabled) in [
        ("suggest?term=", result.definition.suggest_enabled),
        ("spellcheck?term=", result.definition.spellcheck_enabled),
    ] {
        if query.starts_with(prefix) {
            if enabled {
                can_handle = filter.node_type_name.as_ref() == Some(&base_type);
                result.unique_paths_required = false;
            } else {
                can_handle = false;
            }
            break;
        }
    }
    if !can_handle {
        return Ok(None);
    }
    let mut plan = default_plan(&result, filter, statistics);
    plan.estimated_entry_count = 1;
    plan.private_data = Some(std::rc::Rc::new(result));
    Ok(Some(plan))
}

/// `wrongIndex()`: disabled, or excluded by `option(index name …)`,
/// `option(index tag …)` or `selectionPolicy = tag`.
fn wrong_index(
    definition: &LuceneDefinition,
    filter: &Filter,
    cx: &QueryContext<'_>,
) -> Result<bool, Planning> {
    if !is_enabled(definition, cx)? {
        return Ok(true);
    }
    let mut wrong = false;
    if let Some(first) = filter
        .property_restriction(INDEX_NAME_OPTION)
        .and_then(|restriction| restriction.first.as_ref())
    {
        let name = single_text(first, cx)?;
        let this_name = definition
            .path
            .rsplit('/')
            .next()
            .unwrap_or(&definition.path);
        if this_name == name {
            return Ok(false);
        }
        wrong = true;
    }
    if let Some(first) = filter
        .property_restriction(INDEX_TAG_OPTION)
        .and_then(|restriction| restriction.first.as_ref())
    {
        let Some(tags) = &definition.tags else {
            return Ok(true);
        };
        let tag = single_text(first, cx)?;
        return Ok(!tags.contains(&tag));
    }
    if definition.selection_policy.as_deref() == Some(SELECTION_POLICY_TAG) {
        return Ok(true);
    }
    Ok(wrong)
}

/// `pv.getValue(Type.STRING)`: an array throws; a stored binary is read
/// as its `SegmentPropertyState` reads it.
fn single_text(value: &PropertyValue, cx: &QueryContext<'_>) -> Result<String, Planning> {
    let binaries = StoreBinaries {
        provider: cx.provider,
    };
    Ok(restrictions::string_value(value, &binaries)?)
}

/// `IndexDefinition.isEnabled()`: `useIfExists` names an existing node, or
/// with a final `@name` element an existing property.
fn is_enabled(definition: &LuceneDefinition, cx: &QueryContext<'_>) -> Result<bool, QueryError> {
    let Some(path) = &definition.use_if_exists else {
        return Ok(true);
    };
    if !is_valid_path(path) {
        return Ok(false);
    }
    let mut node = cx.root;
    for element in path.split('/').filter(|element| !element.is_empty()) {
        if let Some(property) = element.strip_prefix('@') {
            return Ok(node
                .property(property)
                .map_err(|error| unreadable(&error))?
                .is_some());
        }
        match node
            .child_node(element)
            .map_err(|error| unreadable(&error))?
        {
            Some(child) => node = child,
            None => return Ok(false),
        }
    }
    Ok(true)
}

/// `PathUtils.isValid(path)`: empty or `/`, or no trailing `/` and no
/// `//`.
fn is_valid_path(path: &str) -> bool {
    path.is_empty() || path == "/" || (!path.ends_with('/') && !path.contains("//"))
}

/// `checkForQueryPaths()`: no `queryPaths`, or one equal to or an
/// ancestor of the filter's path.
fn check_for_query_paths(definition: &LuceneDefinition, filter: &Filter) -> bool {
    definition.query_paths.as_ref().is_none_or(|paths| {
        paths.iter().any(|path| {
            let path = JavaText::from(path);
            path == filter.path || filter_is_ancestor(&path, &filter.path)
        })
    })
}

/// `getApplicableRule()`: the rule and the type it was found under.
fn applicable_rule(rules: &IndexingRules, filter: &Filter) -> Option<(usize, String)> {
    if filter.matches_all_types {
        return nt_base_rule(rules).map(|index| (index, NT_BASE.to_owned()));
    }
    for (index, rule) in rules.rules.iter().enumerate() {
        if filter.supertypes.contains(&rule.node_type_name) {
            // `getApplicableIndexingRule(rule.getNodeTypeName())`, or the
            // stale-registry fallback on the selector's own type.
            let matching = rules
                .rules
                .iter()
                .any(|candidate| candidate.registers_under(&rule.node_type_name))
                || filter.node_type_name.as_ref() == Some(&rule.node_type_name);
            if matching {
                return Some((index, rule.node_type_name.clone()));
            }
        }
        // A rule for `nt:base` met first applies to every selector (mixin
        // queries).
        if rule.node_type_name == NT_BASE {
            return Some((index, NT_BASE.to_owned()));
        }
    }
    None
}

/// `getApplicableIndexingRule("nt:base")`: the first rule registered
/// under `nt:base`.
fn nt_base_rule(rules: &IndexingRules) -> Option<usize> {
    rules
        .rules
        .iter()
        .position(|rule| rule.registers_under(NT_BASE))
}

/// `IndexingRule.propertyIndexEnabled`: some property definition, named
/// or patterned, has `propertyIndex`.
fn property_index_enabled(rule: &AppliedRule<'_>) -> bool {
    rule.definitions()
        .any(|definition| definition.property_index)
}

/// `planForRelativeProperties(relativePropDefns)`: the parent shared by
/// the most relative names (the first to reach the maximum, in `HashMap`
/// order), whose names are planned under their last element.
fn plan_for_relative_properties(
    result: &mut PlanResult,
    relative: &JavaHashMap<PropertyDefinition>,
) -> Vec<String> {
    let mut by_parent: JavaListValuedHashMap<String, (String, PropertyDefinition)> =
        JavaListValuedHashMap::new();
    let mut maximum = 0;
    let mut parent_with_most: Option<String> = None;
    for (name, definition) in relative.iter() {
        let parent = parent_path(name).to_owned();
        by_parent.put(parent.clone(), (name.to_owned(), definition.clone()));
        let count = by_parent.get(&parent).len();
        if count > maximum {
            maximum = count;
            parent_with_most = Some(parent);
        }
    }
    let parent = parent_with_most.unwrap_or_default();
    result.set_parent_path(&parent);
    let mut indexed = Vec::new();
    for (name, definition) in by_parent.get(&parent) {
        result.prop_defns.insert(name.clone(), definition.clone());
        let last = name.rsplit('/').next().unwrap_or(name).to_owned();
        result.rel_prop_mapping.insert(name.clone(), last);
        if definition.weight != 0 {
            indexed.push(name.clone());
        }
    }
    indexed
}

/// `createSortOrder(rule)` (QI §3.3.3): the entries the rule can order,
/// in query order, `jcr:score` as the native descending entry.
fn create_sort_order(
    result: &mut PlanResult,
    sort: &[OrderEntry],
) -> Result<Vec<OrderEntry>, Planning> {
    let mut entries = Vec::new();
    let mut sorted = Vec::new();
    {
        let rule = result.indexing_rule();
        for entry in sort {
            // `o.getPropertyType()` is never null and never an array in
            // froe's model (`None` is `Type.UNDEFINED`).
            let config = match entry.property_name.as_str() {
                Some(name) => rule.config_of(name)?,
                None => None,
            };
            match config {
                Some(definition) if definition.ordered => {
                    entries.push(entry.clone());
                    sorted.push(definition.clone());
                }
                _ if entry.property_name == JCR_SCORE => entries.push(OrderEntry {
                    property_name: JCR_SCORE.into(),
                    property_type: None,
                    descending: true,
                }),
                _ => {}
            }
            for function in &rule.function_restrictions {
                if function.ordered
                    && entry
                        .property_name
                        .as_str()
                        .is_some_and(|name| function.function.as_deref() == Some(name))
                {
                    entries.push(entry.clone());
                    sorted.push(function.clone());
                }
            }
        }
    }
    result.sorted_properties = sorted;
    Ok(entries)
}

/// `getMaxPossibleNumDocs(result.propDefns, filter)` (QI §3.4).
fn max_possible_num_docs(
    result: &PlanResult,
    filter: &Filter,
    statistics: &IndexStatistics,
    cx: &QueryContext<'_>,
) -> i32 {
    cost::max_possible_num_docs(
        result
            .prop_defns
            .iter()
            .map(|(key, definition)| PlannedProperty {
                key,
                relative: result.rel_prop_mapping.contains_key(key),
                weight: definition.weight,
            }),
        filter,
        statistics,
        result.definition.rules.evaluate_path_restrictions,
        cx.settings.improved_is_null_cost,
    )
}

/// `planForSyncIndexes(rule)` (QI §3.6.3): whether a synchronous unique
/// property was found.
fn plan_for_sync_indexes(result: &mut PlanResult, filter: &Filter) -> Result<bool, Planning> {
    if !result.definition.sync_property_definitions {
        return Ok(false);
    }
    if result.prop_defns.is_empty() && !result.node_type_restrictions {
        return Ok(false);
    }
    let mut unique = Vec::new();
    let mut non_unique = Vec::new();
    for restriction in filter.property_restrictions.values() {
        let Some(definition) = restriction
            .property_name
            .as_str()
            .and_then(|name| result.prop_defns.get(name))
        else {
            continue;
        };
        let entry = PropertyIndexResult {
            property_name: result.property_name(restriction).to_owned(),
            restriction: restriction.clone(),
        };
        if definition.unique {
            unique.push(entry);
        } else {
            non_unique.push(entry);
        }
    }
    let unique_found = !unique.is_empty();
    result.property_index_result = unique
        .into_iter()
        .next()
        .or_else(|| non_unique.into_iter().next());
    if result.property_index_result.is_none() && result.node_type_restrictions {
        let primary_sync = result
            .indexing_rule()
            .config_of(JCR_PRIMARY_TYPE)?
            .is_some_and(|definition| definition.sync);
        if primary_sync {
            result.sync_node_type_restrictions = true;
        }
    }
    Ok(unique_found)
}

/// `PathUtils.getDepth(path)`: the number of elements.
fn depth(path: &str) -> usize {
    if path.is_empty() || path == "/" {
        return 0;
    }
    let relative = path.strip_prefix('/').unwrap_or(path);
    relative.split('/').count()
}

/// `PathUtils.getAncestorPath(path, nth)`.
fn ancestor_path(path: &str, nth: usize) -> String {
    if path.is_empty() || path == "/" || nth == 0 {
        return path.to_owned();
    }
    let mut end = path.len();
    let mut position = None;
    for _ in 0..nth {
        match path[..end].rfind('/') {
            Some(0) => return "/".to_owned(),
            Some(found) => {
                position = Some(found);
                end = found;
            }
            None => return String::new(),
        }
    }
    path[..position.unwrap_or(end)].to_owned()
}
