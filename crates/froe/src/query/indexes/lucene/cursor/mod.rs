//! `LucenePropertyIndex` as a `QueryIndex`: the plan text with its
//! `luceneQuery:` line, the cursor paging hits in batches with
//! `searchAfter`, stored paths and their transformation, the hybrid
//! property-index rows, the `jcr:score` and `oak:scoreExplanation`
//! columns, and the `LuceneFeature` hooks; compatVersion 1's `LuceneIndex`.
//!
//! QI §3.6–§3.9, §6.8 and QE §6.5.5–§6.6 specify it. Task 1357
//! `page-lucene-results` of plan 0013 fills this module and creates
//! `compat.rs` for task 1358 `answer-compatibility-version-one`. The Java is
//! oak-lucene 1.90.0's `LucenePropertyIndex` (`query`, its
//! `LuceneResultRowIterator` with `loadDocs` and `convertToRow`,
//! `mergePropertyIndexResult`, `getFulltextRequestString`) and
//! `property/HybridPropertyIndexLookup`, and oak-search 1.90.0's
//! `FulltextIndex` (`getPlanDescription`, `addSyncIndexPlan`,
//! `shouldInclude`, `getPathRestriction`, `FulltextPathCursor`,
//! `IndexResultRow`), Apache-2.0, read at the `jackrabbit-oak-1.90.0` tag.
//!
//! * here — [`LucenePropertyIndex`], the plan text, what the request
//!   builders read of the planner's result ([`PlanFacts`]), and the cursor
//!   (`FulltextPathCursor` over the hybrid rows then the Lucene rows);
//! * [`batches`] — `loadDocs` and `convertToRow`;
//! * [`hybrid`] — `mergePropertyIndexResult`'s `:property-index` paths;
//! * [`compat`] — compatVersion 1 (task 1358).
//!
//! # The reader
//!
//! The planner opens the index node to read its statistics and closes it
//! again (task 1354). The cursor reopens `:data` through `OakDirectory` and
//! keeps the directory; each `loadDocs` opens the commit's reader over it
//! afresh, as Oak acquires its index node per batch. froe reads one
//! immutable head, so every reader is the same and the searcher never
//! changes mid-query (no rewind, QI §3.7.1 step 1). A hybrid definition
//! whose lane has not run has no `:data`: its searcher is Oak's empty
//! `MultiReader`, which matches nothing.
//!
//! # The request, once
//!
//! Oak rebuilds the Lucene request (`getLuceneRequest`) at every
//! `loadDocs` from the plan and the live reader. Over one immutable reader
//! the builders are deterministic, so the cursor builds it once, when the
//! plan is executed, and keeps the outcome: an exception is replayed where
//! the first `loadDocs` would have thrown it, which Oak catches (no rows).
//! The full-text query runs on a thread whose stack holds the standard
//! parser's nesting bound (`Settings::fulltext_nesting_limit`).
//!
//! # Rows Oak reads lazily
//!
//! [`IndexRow`] holds its columns, where Oak's `IndexResultRow.getValue`
//! computes each when read. The facet columns are counted once and copied
//! onto every Lucene row (Oak's provider caches them); an error counting
//! them is set on the row as a failing column, raised where the engine
//! reads a facet column. A column Oak would answer with
//! `PropertyValues.newString(null)` — the explanation of a hybrid or
//! unexplained row, the suggestion of a Lucene row — and an excerpt read
//! from a row whose excerpt map is `null` (a hybrid row, or no
//! `rep:excerpt` restriction) throw Oak's `NullPointerException` when read
//! ([`IndexRow::failing_columns`]; texts probed in the image,
//! `tests/fixtures/query-engine/`).

#![allow(
    dead_code,
    reason = "the engine (task 1338) registers the index and runs its cursor"
)]

mod batches;
pub(crate) mod compat;
mod hybrid;
#[cfg(test)]
mod oak_tests;
#[cfg(test)]
mod tests;

use std::collections::{HashSet, VecDeque};
use std::fmt::Write as _;

use crate::content::node::NodeState;
use crate::index::IndexError;
use crate::index::lucene::INDEX_DATA_CHILD_NAME;
use crate::index::lucene::directory::OakDirectory;
use crate::index::lucene::documents::rules::{PropertyDefinition, fold_case};
use crate::index::lucene::search::api::SearchError;
use crate::index::lucene::search::reader::segment::index_error;
use crate::index::lucene::search::text::query_text::query_to_text;
use crate::java_number::double_to_string;
use crate::query::QueryError;
use crate::query::indexes::lucene::LuceneFeature;
use crate::query::indexes::lucene::auxiliary::facets::{FacetSettings, REP_FACET};
use crate::query::indexes::lucene::auxiliary::similar::{Similar, definition_analyzer};
use crate::query::indexes::lucene::auxiliary::spellcheck::Spellcheck;
use crate::query::indexes::lucene::auxiliary::suggest::Suggest;
use crate::query::indexes::lucene::fulltext::{FullTextPlan, NodeScopeProperty};
use crate::query::indexes::lucene::planner::text::description_head;
use crate::query::indexes::lucene::planner::{self, PlanResult, plan_result};
use crate::query::indexes::lucene::request::native::Native;
use crate::query::indexes::lucene::request::{RequestPlan, RequestProperty, sort};
use crate::query::indexes::property::{
    ILLEGAL_STATE_EXCEPTION, IndexPaths, check_memory_limit, check_read_limit, concat, unreadable,
};
use crate::query::model::filter::Filter;
use crate::query::model::index_api::{
    Cursor, IndexPlan, IndexRow, OrderEntry, QueryContext, QueryIndex,
};
use crate::query::model::values::conversion::BinaryContent;
use crate::query::model::values::{JavaText, PropertyType, PropertyValue, Value};

use batches::Pager;

/// `QueryConstants.JCR_SCORE`.
const SCORE_COLUMN: &str = "jcr:score";

/// `QueryConstants.OAK_SCORE_EXPLANATION`.
const EXPLANATION_COLUMN: &str = "oak:scoreExplanation";

/// `QueryConstants.REP_SPELLCHECK`.
const SPELLCHECK_COLUMN: &str = "rep:spellcheck()";

/// `QueryConstants.REP_SUGGEST`.
const SUGGEST_COLUMN: &str = "rep:suggest()";

/// `QueryConstants.REP_EXCERPT`: `IndexResultRow.getValue` reads the
/// excerpt map for every column starting with it.
const EXCERPT_PREFIX: &str = "rep:excerpt";

/// The helpful `NullPointerException` of `resultRow.excerpts.get(column)`
/// on a row whose excerpt map is `null` (probed in the image).
const EXCERPT_MAP_NULL: &str = "Cannot invoke \"java.util.Map.get(Object)\" because \
     \"this.resultRow.excerpts\" is null";

/// `java.lang.NullPointerException`.
const NULL_POINTER_EXCEPTION: &str = "java.lang.NullPointerException";

/// `PropertyValues.newString(null)`: `requireNonNull` throws a
/// `NullPointerException` with a `null` message, which `Throwable.toString`
/// prints as the bare class name (probed in the image,
/// `fixtures/query-lucene-review/out/`, c1).
pub(crate) fn null_string_column() -> QueryError {
    QueryError::java(NULL_POINTER_EXCEPTION, None)
}

/// Reading an excerpt column of a row whose excerpt map is `null`.
pub(crate) fn excerpt_map_null() -> QueryError {
    QueryError::new(NULL_POINTER_EXCEPTION, EXCERPT_MAP_NULL)
}

/// Whether a row has `FulltextResultRow.excerpts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExcerptMap {
    /// `getExcerpt(…)` ran: the plan's filter restricts `rep:excerpt`.
    Computed,
    /// `null`: a hybrid row, or no `rep:excerpt` restriction.
    Null,
}

/// The columns Oak's `FulltextResultRow` of a virtual (spellcheck or
/// suggest) row throws on: its explanation and its excerpt map are `null`.
pub(crate) fn fail_virtual_row_columns(row: &mut IndexRow) {
    row.fail_column(EXPLANATION_COLUMN, null_string_column());
    row.fail_columns_with_prefix(EXCERPT_PREFIX, excerpt_map_null());
}

/// `JcrConstants.JCR_PRIMARYTYPE`.
const PRIMARY_TYPE: &str = "jcr:primaryType";

/// `JcrConstants.JCR_MIXINTYPES`.
const MIXIN_TYPES: &str = "jcr:mixinTypes";

/// `IndexDefinition.INDEX_DEFINITION_NODE`.
const STORED_DEFINITION: &str = ":index-definition";

/// `FulltextPathCursor.TRAVERSING_WARNING` (`oak.traversing.warning`,
/// unset in the image): the read limit is checked every this many rows.
const TRAVERSING_WARNING: u64 = 10_000;

/// `java.lang.RuntimeException`.
const RUNTIME_EXCEPTION: &str = "java.lang.RuntimeException";

/// `LucenePropertyIndex` (QI §3, QE §6.5): the planner's plans, their
/// text and their cursor.
pub(crate) struct LucenePropertyIndex<'b> {
    /// The content of stored binaries a restriction value may hold (a
    /// join's value), as the request and the plan text read them.
    binaries: &'b dyn BinaryContent,
}

impl<'b> LucenePropertyIndex<'b> {
    /// The index, reading stored binaries through `binaries`.
    pub(crate) fn new(binaries: &'b dyn BinaryContent) -> Self {
        Self { binaries }
    }
}

impl QueryIndex for LucenePropertyIndex<'_> {
    fn index_name(&self) -> &'static str {
        planner::INDEX_NAME
    }

    /// `FulltextIndex implements NativeQueryIndex,
    /// AdvanceFulltextQueryIndex`, whatever the definition indexes.
    fn is_full_text_query_index(&self) -> bool {
        true
    }

    fn is_native_query_index(&self) -> bool {
        true
    }

    fn minimum_cost(&self) -> f64 {
        planner::MINIMUM_COST
    }

    fn plans(
        &self,
        filter: &Filter,
        sort: &[OrderEntry],
        cx: &QueryContext<'_>,
    ) -> Result<Vec<IndexPlan>, QueryError> {
        planner::plans(filter, sort, cx)
    }

    /// `FulltextIndex.getPlanDescription` (QI §3.8).
    fn plan_description(
        &self,
        plan: &IndexPlan,
        cx: &QueryContext<'_>,
    ) -> Result<crate::query::model::values::JavaText, QueryError> {
        let result = result_of(plan)?;
        let mut text = JavaText::from(description_head(plan, result));
        let definition = Definition::read(result, cx)?;
        let features = definition.features(&plan.filter)?;
        let request = batches::request(plan, &definition, &features, self.binaries, cx)?;
        text.push_str("    luceneQuery: ");
        text.push_text(&query_to_text(&request));
        text.push('\n');
        if let Some(order) = plan.sort_order.as_deref().filter(|order| !order.is_empty()) {
            text.push_str("    sortOrder: [");
            for (index, entry) in order.iter().enumerate() {
                if index > 0 {
                    text.push_str(", ");
                }
                text.push_text(&order_entry_text(entry));
            }
            text.push_str("]\n");
        }
        if let Some(full_text) = &plan.filter.full_text_constraint {
            text.push_str("    fulltextCondition: ");
            text.push_text(&full_text.text_form());
            text.push('\n');
        }
        add_sync_index_plan(&mut text, plan, result, self.binaries)?;
        Ok(text)
    }

    /// `SelectorImpl.getIndexCostInfo`'s advanced-plan part.
    fn cost_info(&self, plan: &IndexPlan) -> String {
        format!(
            "{{ perEntry: {}, perExecution: {}, count: {} }}",
            double_to_string(plan.cost_per_entry),
            double_to_string(plan.cost_per_execution),
            plan.estimated_entry_count
        )
    }

    /// `LucenePropertyIndex.query(plan, root)` (QI §3.7): `getSort`, the
    /// row iterator, and the hybrid rows merged in front.
    fn query<'a>(
        &self,
        plan: &IndexPlan,
        cx: &QueryContext<'a>,
    ) -> Result<Box<dyn Cursor + 'a>, QueryError> {
        let result = result_of(plan)?;
        let definition = Definition::read(result, cx)?;
        // `getSort(plan)`, outside `loadDocs`: its exception propagates.
        let sort = sort::sort(plan, &definition.facts)?;
        let hybrid = hybrid::paths(plan, result, cx, self.binaries)?;
        let pager = Pager::new(plan, definition, sort, result, cx, self.binaries)?;
        Ok(Box::new(LuceneCursor {
            hybrid,
            pager,
            queue: VecDeque::new(),
            ended: false,
            known: result.unique_paths_required.then(HashSet::new),
            path_prefix: plan.path_prefix.clone(),
            settings: *cx,
            read: 0,
            rows: 0,
        }))
    }
}

/// The planner's result of a plan, which every plan of this index has.
fn result_of(plan: &IndexPlan) -> Result<&PlanResult, QueryError> {
    plan_result(plan).ok_or_else(|| {
        QueryError::new(
            ILLEGAL_STATE_EXCEPTION,
            format!("{} is not a plan of the Lucene index", plan.plan_name),
        )
    })
}

/// `OrderEntry.toString()`: `{ propertyName : <name>, propertyType :
/// <Type>, order : ASCENDING|DESCENDING }`, the type as `Type.toString()`.
fn order_entry_text(entry: &OrderEntry) -> JavaText {
    let property_type = match entry.property_type {
        None => "UNDEFINED",
        Some(PropertyType::String) => "STRING",
        Some(PropertyType::Binary) => "BINARY",
        Some(PropertyType::Long) => "LONG",
        Some(PropertyType::Double) => "DOUBLE",
        Some(PropertyType::Date) => "DATE",
        Some(PropertyType::Boolean) => "BOOLEAN",
        Some(PropertyType::Name) => "NAME",
        Some(PropertyType::Path) => "PATH",
        Some(PropertyType::Reference) => "REFERENCE",
        Some(PropertyType::WeakReference) => "WEAKREFERENCE",
        Some(PropertyType::Uri) => "URI",
        Some(PropertyType::Decimal) => "DECIMAL",
    };
    let order = if entry.descending {
        "DESCENDING"
    } else {
        "ASCENDING"
    };
    let mut text = JavaText::from("{ propertyName : ");
    text.push_text(&entry.property_name);
    text.push_str(&format!(
        ", propertyType : {property_type}, order : {order} }}"
    ));
    text
}

/// `addSyncIndexPlan(plan, sb)`: the `propertyCondition` and
/// `synchronousNodeType` lines.
fn add_sync_index_plan(
    text: &mut JavaText,
    plan: &IndexPlan,
    result: &PlanResult,
    binaries: &dyn BinaryContent,
) -> Result<(), QueryError> {
    if let Some(index_result) = &result.property_index_result {
        let restriction = &index_result.restriction;
        text.push_str("    propertyCondition: ");
        text.push_str(&index_result.property_name);
        if restriction.property_name != index_result.property_name.as_str() {
            text.push('[');
            text.push_text(&restriction.property_name);
            text.push(']');
        }
        text.push(' ');
        text.push_text(&JavaText::from_units(&restriction.java_text(binaries)?));
        text.push('\n');
    }
    if result.sync_node_type_restrictions {
        let set = |types: &crate::java_hash::GenericJavaHashSet<String>| {
            let names: Vec<&str> = types.iter().map(String::as_str).collect();
            format!("[{}]", names.join(", "))
        };
        let _ = writeln!(
            text,
            "    synchronousNodeType: primaryTypes={} mixinTypes={}",
            set(&plan.filter.primary_types),
            set(&plan.filter.mixin_types)
        );
    }
    Ok(())
}

/// What the request builders read of a plan's `PlanResult`, its
/// `IndexDefinition` and its `IndexingRule` (QI §3.5, §4.4–§4.5), owned so
/// that the cursor keeps it beyond the plan's borrow.
#[expect(
    clippy::struct_excessive_bools,
    reason = "one field per flag of Oak's PlanResult and definition"
)]
pub(crate) struct PlanFacts {
    non_full_text_constraints: bool,
    node_type_restriction: bool,
    node_name_restriction: bool,
    path_restrictions: bool,
    primary_type_indexed: bool,
    mixin_types_indexed: bool,
    path_transformed: bool,
    parent_path_segment: String,
    parent_depth: i32,
    /// `propDefns`, by restriction name.
    definitions: Vec<(String, RequestProperty)>,
    /// `relPropMapping`.
    mapping: Vec<(String, String)>,
    /// `sortedProperties`.
    ordered: Vec<RequestProperty>,
    function_name: Option<String>,
    node_scope: Vec<NodeScopeProperty>,
    dynamic_boost_lite: bool,
}

impl RequestPlan for PlanFacts {
    fn evaluate_non_full_text_constraints(&self) -> bool {
        self.non_full_text_constraints
    }
    fn evaluate_node_type_restriction(&self) -> bool {
        self.node_type_restriction
    }
    fn evaluate_node_name_restriction(&self) -> bool {
        self.node_name_restriction
    }
    fn evaluate_path_restrictions(&self) -> bool {
        self.path_restrictions
    }
    fn primary_type_indexed(&self) -> bool {
        self.primary_type_indexed
    }
    fn mixin_types_indexed(&self) -> bool {
        self.mixin_types_indexed
    }
    fn is_path_transformed(&self) -> bool {
        self.path_transformed
    }
    fn parent_path_segment(&self) -> &str {
        &self.parent_path_segment
    }
    fn parent_depth(&self) -> i32 {
        self.parent_depth
    }
    fn property_definition(&self, restriction_name: &str) -> Option<&RequestProperty> {
        self.definitions
            .iter()
            .find(|(name, _)| name == restriction_name)
            .map(|(_, definition)| definition)
    }
    fn property_name<'name>(&'name self, restriction_name: &'name str) -> &'name str {
        self.mapping
            .iter()
            .find(|(name, _)| name == restriction_name)
            .map_or(restriction_name, |(_, mapped)| mapped.as_str())
    }
    fn ordered_properties(&self) -> &[RequestProperty] {
        &self.ordered
    }
    fn function_name(&self) -> Option<&str> {
        self.function_name.as_deref()
    }
}

impl FullTextPlan for PlanFacts {
    fn is_path_transformed(&self) -> bool {
        self.path_transformed
    }
    fn node_scope_analyzed_properties(&self) -> &[NodeScopeProperty] {
        &self.node_scope
    }
    fn dynamic_boost_lite(&self) -> bool {
        self.dynamic_boost_lite
    }
}

/// `PlanResult.transformPath` (QI §3.6.2), owned.
#[derive(Clone, Debug)]
pub(crate) struct PathTransform {
    /// `isPathTransformed()`.
    transformed: bool,
    /// `nonFullTextConstraints`.
    non_full_text_constraints: bool,
    /// `parentPathSegment`.
    parent_path_segment: String,
    /// `parentDepth`.
    parent_depth: usize,
}

impl PathTransform {
    /// The transform of `result`'s plan.
    pub(crate) fn of(result: &PlanResult) -> Self {
        Self {
            transformed: result.relativize,
            non_full_text_constraints: result.non_full_text_constraints,
            parent_path_segment: result.parent_path_segment.clone().unwrap_or_default(),
            parent_depth: result.parent_depth,
        }
    }

    /// Whether paths are transformed at all.
    pub(crate) const fn is_transformed(&self) -> bool {
        self.transformed
    }

    /// `transformPath(path)`: the path itself for a plan that is not
    /// relative; else `None` where a full-text plan's path does not end
    /// with the parent segment or a property plan's is shallower than the
    /// parent depth, and otherwise `getAncestorPath(path, parentDepth)`.
    pub(crate) fn apply(&self, path: &str) -> Option<String> {
        if !self.transformed {
            return Some(path.to_owned());
        }
        if (!self.non_full_text_constraints && !path.ends_with(&self.parent_path_segment))
            || (self.non_full_text_constraints && depth(path) < self.parent_depth)
        {
            return None;
        }
        Some(ancestor_path(path, self.parent_depth))
    }
}

/// `PathUtils.getDepth(path)`: the number of elements.
fn depth(path: &str) -> usize {
    if path.is_empty() || path == "/" {
        return 0;
    }
    path.strip_prefix('/').unwrap_or(path).split('/').count()
}

/// `PathUtils.getAncestorPath(path, nth)`: the path itself for the root,
/// the empty path or `nth == 0`; `/` once the root is passed, and `""` for
/// a relative path with too few elements.
fn ancestor_path(path: &str, nth: usize) -> String {
    if path.is_empty() || path == "/" || nth == 0 {
        return path.to_owned();
    }
    let mut end = path.len();
    let mut position = 0;
    for _ in 0..nth {
        match path[..end].rfind('/') {
            Some(0) => return "/".to_owned(),
            Some(found) => {
                position = found;
                end = found;
            }
            None => return String::new(),
        }
    }
    path[..position].to_owned()
}

/// `PropertyDefinition` as the request reads it: its name, `getType()`
/// when `isTypeDefined()`, and `notNullCheckEnabled`.
fn request_property(definition: &PropertyDefinition) -> RequestProperty {
    RequestProperty {
        name: definition.name.clone(),
        property_type: definition.declared_type.as_deref().and_then(type_of_name),
        not_null_check_enabled: definition.not_null_check_enabled,
    }
}

/// `PropertyType.valueFromName`, as `PropertyDefinition` reads `type`:
/// `None` for `undefined` and for a name it rejects (both `UNDEFINED`).
fn type_of_name(name: &str) -> Option<PropertyType> {
    Some(match name {
        "String" => PropertyType::String,
        "Binary" => PropertyType::Binary,
        "Long" => PropertyType::Long,
        "Double" => PropertyType::Double,
        "Date" => PropertyType::Date,
        "Boolean" => PropertyType::Boolean,
        "Name" => PropertyType::Name,
        "Path" => PropertyType::Path,
        "Reference" => PropertyType::Reference,
        "WeakReference" => PropertyType::WeakReference,
        "URI" => PropertyType::Uri,
        "Decimal" => PropertyType::Decimal,
        _ => return None,
    })
}

/// What an `IndexError` of the definition's reads is: froe's refusals and
/// an unreadable store are raised as such; anything else is Oak's
/// exception, which the definition's constructor would have thrown.
fn definition_error(error: &IndexError) -> QueryError {
    match error {
        IndexError::Refused { rule, reason, .. } => QueryError::refused(rule, reason.clone()),
        IndexError::Record(error) => unreadable(error),
        error => QueryError::new(RUNTIME_EXCEPTION, error.to_string()),
    }
}

/// The definition of a plan, as the cursor and the plan text read it.
pub(crate) struct Definition<'a> {
    /// The planner's opened definition.
    pub(crate) lucene: planner::LuceneDefinition,
    /// The definition node under the query's root.
    pub(crate) node: NodeState<'a>,
    /// The stored definition (`:index-definition` when present).
    pub(crate) state: NodeState<'a>,
    /// What the request reads.
    pub(crate) facts: PlanFacts,
}

impl<'a> Definition<'a> {
    /// The definition of `result`'s plan.
    ///
    /// # Errors
    ///
    /// A store read that fails, or a rule node that does not read as the
    /// planner read it.
    fn read(result: &PlanResult, cx: &QueryContext<'a>) -> Result<Self, QueryError> {
        let mut node = cx.root;
        for name in result.index_path.split('/').filter(|name| !name.is_empty()) {
            node = node
                .child_node(name)
                .map_err(|error| unreadable(&error))?
                .ok_or_else(|| {
                    QueryError::new(
                        ILLEGAL_STATE_EXCEPTION,
                        format!(
                            "The fulltext index of type lucene index is not available: {}",
                            result.index_path
                        ),
                    )
                })?;
        }
        let state = node
            .child_node(STORED_DEFINITION)
            .map_err(|error| unreadable(&error))?
            .unwrap_or(node);
        let facts = plan_facts(result, &state)?;
        Ok(Self {
            lucene: result.definition.clone(),
            node,
            state,
            facts,
        })
    }

    /// The features a plan of this definition reaches through the
    /// function restriction (QI §6.1): native, similar, spellcheck and
    /// suggest, in that order.
    ///
    /// # Errors
    ///
    /// The definition's `analyzers/default` cannot be built.
    fn features(&self, filter: &Filter) -> Result<Features<'_>, QueryError> {
        let lucene = &self.lucene;
        let function = || lucene.function_name.clone();
        Ok(Features {
            native: Native::new(
                function(),
                definition_analyzer(&lucene.rules, &lucene.path)?,
            ),
            similar: Similar::new(&lucene.definition, &lucene.rules, function())?,
            spellcheck: Spellcheck::new(&lucene.definition, &lucene.rules, function())?,
            suggest: Suggest::new(&lucene.definition, &lucene.rules, function())?,
            // Oak's facet provider answers only the `rep:facet` columns the
            // engine restricted (QI §6.3).
            facets: (!filter
                .property_restrictions
                .get(&REP_FACET.into())
                .is_empty())
            .then(|| FacetSettings::read(&self.state, &lucene.path))
            .transpose()?,
        })
    }
}

/// A definition's features.
pub(crate) struct Features<'d> {
    pub(crate) native: Native,
    pub(crate) similar: Similar,
    pub(crate) spellcheck: Spellcheck<'d>,
    pub(crate) suggest: Suggest<'d>,
    /// The facet settings, read when the plan counts facets.
    pub(crate) facets: Option<FacetSettings>,
}

impl Features<'_> {
    /// The features `getLuceneRequest` asks for a query, in order.
    pub(crate) fn queries(&self) -> [&dyn LuceneFeature; 4] {
        [&self.native, &self.similar, &self.spellcheck, &self.suggest]
    }
}

/// [`PlanFacts`] of `result`, the definition's stored state being `state`.
fn plan_facts(result: &PlanResult, state: &NodeState<'_>) -> Result<PlanFacts, QueryError> {
    let rule = result.indexing_rule();
    let indexed = |name: &str| -> Result<bool, QueryError> {
        Ok(rule
            .config_of(name)
            .map_err(|error| definition_error(&error))?
            .is_some_and(|definition| definition.property_index))
    };
    let (primary_type_indexed, mixin_types_indexed) = if result.node_type_restrictions {
        (indexed(PRIMARY_TYPE)?, indexed(MIXIN_TYPES)?)
    } else {
        (false, false)
    };
    let parent_depth = i32::try_from(result.parent_depth).unwrap_or(i32::MAX);
    Ok(PlanFacts {
        non_full_text_constraints: result.non_full_text_constraints,
        node_type_restriction: result.node_type_restrictions,
        node_name_restriction: result.node_name_restriction,
        path_restrictions: result.definition.rules.evaluate_path_restrictions,
        primary_type_indexed,
        mixin_types_indexed,
        path_transformed: result.relativize,
        parent_path_segment: result.parent_path_segment.clone().unwrap_or_default(),
        parent_depth,
        definitions: result
            .prop_defns
            .iter()
            .map(|(name, definition)| (name.to_owned(), request_property(definition)))
            .collect(),
        mapping: result
            .rel_prop_mapping
            .iter()
            .map(|(name, mapped)| (name.to_owned(), mapped.clone()))
            .collect(),
        ordered: result
            .sorted_properties
            .iter()
            .map(request_property)
            .collect(),
        function_name: result.definition.function_name.clone(),
        node_scope: node_scope_properties(result, state)?,
        dynamic_boost_lite: result.definition.rules.dynamic_boost_lite,
    })
}

/// `indexingRule.getNodeScopeAnalyzedProps()`: as `collectPropConfigs`
/// creates the rule's property definitions, in the `properties` node's
/// tree order — a child whose name an earlier definition claimed is
/// skipped, a `function` definition creates nothing else — each one with
/// `nodeScopeIndex` and `analyzed` that is not a pattern. A definition a
/// later child replaced in the rule's map stays in this list, which is why
/// it is read from the definition node rather than the planner's rule. A
/// `nodeTypeIndex` definition has none.
fn node_scope_properties<'s>(
    result: &PlanResult,
    state: &NodeState<'s>,
) -> Result<Vec<NodeScopeProperty>, QueryError> {
    let rule = result.indexing_rule();
    if rule.node_type_index {
        return Ok(Vec::new());
    }
    let read = |node: &NodeState<'s>, name: &str| {
        node.child_node(name).map_err(|error| unreadable(&error))
    };
    let Some(rules) = read(state, "indexRules")? else {
        return Ok(Vec::new());
    };
    let Some(rule_node) = read(&rules, &rule.node_type_name)? else {
        return Ok(Vec::new());
    };
    let Some(properties) = read(&rule_node, "properties")? else {
        return Ok(Vec::new());
    };
    let children =
        crate::index::children_in_tree_order(&properties).map_err(|error| unreadable(&error))?;
    let mut claimed: HashSet<String> = HashSet::new();
    let mut node_scope = Vec::new();
    for (name, child) in children {
        if claimed.contains(&fold_case(&name)) {
            continue;
        }
        let definition = PropertyDefinition::read_for_synchronous_editor(
            &result.index_path,
            &name,
            &child,
            &mut Vec::new(),
        )
        .map_err(|error| definition_error(&error))?;
        if definition.function.is_some() {
            continue;
        }
        if !definition.is_regexp {
            claimed.insert(fold_case(&definition.name));
        }
        if definition.node_scope_index && definition.analyzed && !definition.is_regexp {
            node_scope.push(NodeScopeProperty {
                name: definition.name.clone(),
                boost: definition.boost,
            });
        }
    }
    Ok(node_scope)
}

/// What an exception inside `loadDocs` does (QI §3.7.1 step 6): Oak's
/// `catch (Exception e)` logs it and keeps the rows queued so far, but a
/// `java.lang.Error` escapes it, and froe's refusals are raised as well.
pub(crate) fn escapes(error: &QueryError) -> bool {
    error.refusal.is_some() || error.java_class.ends_with("Error")
}

/// A search error as the exception Oak's `loadDocs` meets: froe's
/// refusals stay refusals; every other one is caught there, so its class
/// only has to be an `Exception`.
pub(crate) fn search_exception(error: &SearchError) -> QueryError {
    match error {
        SearchError::Refused { rule, message } => QueryError::refused(rule, message.clone()),
        SearchError::NotBuilt(task) => QueryError::not_built(task),
        SearchError::Io(_) => match index_error(error) {
            Some(IndexError::Refused { rule, reason, .. }) => {
                QueryError::refused(rule, reason.clone())
            }
            _ => QueryError::new("java.io.IOException", error.to_string()),
        },
        SearchError::NullPointer(place) => {
            QueryError::new("java.lang.NullPointerException", (*place).to_owned())
        }
        SearchError::TooManyClauses => QueryError::new(
            "org.apache.lucene.search.BooleanQuery$TooManyClauses",
            error.to_string(),
        ),
        SearchError::TypeMismatch(message) | SearchError::NoPositions(message) => {
            QueryError::new(ILLEGAL_STATE_EXCEPTION, message.clone())
        }
        SearchError::Parse(message) => QueryError::new(RUNTIME_EXCEPTION, message.clone()),
        SearchError::Corrupt(_) => QueryError::new(RUNTIME_EXCEPTION, error.to_string()),
    }
}

/// `OakDirectory` over the definition's `:data`, `None` without one.
///
/// # Errors
///
/// The directory cannot be opened, which the planner's opening of the
/// same node rules out but for a failing store.
fn open_data<'a>(
    definition: &Definition<'a>,
    cx: &QueryContext<'a>,
) -> Result<Option<OakDirectory<'a>>, QueryError> {
    OakDirectory::open_with_data_store(
        cx.provider,
        &definition.node,
        &definition.lucene.definition,
        INDEX_DATA_CHILD_NAME,
        cx.data_store,
    )
    .map_err(|error| definition_error(&error))
}

/// One row before the cursor's distinct filter: `FulltextResultRow`.
pub(crate) struct ResultRow {
    /// The row, its path as the index stored it (before `pathPrefix`).
    pub(crate) row: IndexRow,
    /// Whether the row carries a facet provider (a Lucene document's row).
    pub(crate) faceted: bool,
}

impl ResultRow {
    /// `new FulltextResultRow(path, score, excerpts, facetProvider,
    /// explanation)` of a Lucene document or a hybrid path. Its suggestion
    /// is `null`, so `rep:spellcheck()` and `rep:suggest()` throw when read;
    /// so do a `null` explanation and, with a `null` map, any excerpt.
    pub(crate) fn document(
        path: String,
        score: f32,
        explanation: Option<String>,
        faceted: bool,
        excerpts: ExcerptMap,
    ) -> Self {
        let mut row = IndexRow::new(path);
        row.columns.push((
            SCORE_COLUMN.to_owned(),
            Some(PropertyValue::single(
                PropertyType::Double,
                Value::Double(f64::from(score)),
            )),
        ));
        match explanation {
            Some(explanation) => row.columns.push((
                EXPLANATION_COLUMN.to_owned(),
                Some(PropertyValue::single(
                    PropertyType::String,
                    Value::String(explanation.into()),
                )),
            )),
            None => row.fail_column(EXPLANATION_COLUMN, null_string_column()),
        }
        row.fail_column(SPELLCHECK_COLUMN, null_string_column());
        row.fail_column(SUGGEST_COLUMN, null_string_column());
        if excerpts == ExcerptMap::Null {
            row.fail_columns_with_prefix(EXCERPT_PREFIX, excerpt_map_null());
        }
        Self { row, faceted }
    }
}

/// `FulltextPathCursor` over `PathCursor` over the hybrid rows then the
/// row iterator (QI §3.7.2).
struct LuceneCursor<'a> {
    /// `mergePropertyIndexResult`'s paths, first.
    hybrid: Option<Box<dyn IndexPaths + 'a>>,
    /// The `LuceneResultRowIterator`.
    pager: Pager<'a>,
    /// Its queue.
    queue: VecDeque<ResultRow>,
    /// `endOfData()` reached.
    ended: bool,
    /// `PathCursor`'s distinct set, when unique paths are required.
    known: Option<HashSet<String>>,
    /// `plan.getPathPrefix()`.
    path_prefix: String,
    /// The query's context (its settings).
    settings: QueryContext<'a>,
    /// `readCount`: the rows pulled from the iterator.
    read: u64,
    /// The rows returned.
    rows: u64,
}

impl LuceneCursor<'_> {
    /// The merged iterator's next row.
    fn pull(&mut self) -> Result<Option<ResultRow>, QueryError> {
        if let Some(hybrid) = &mut self.hybrid {
            if hybrid.has_next()? {
                let path = hybrid.next()?;
                return Ok(Some(ResultRow::document(
                    path,
                    0.0,
                    None,
                    false,
                    ExcerptMap::Null,
                )));
            }
            self.hybrid = None;
        }
        // `computeNext`: `while (!queue.isEmpty() || loadDocs())`.
        loop {
            if let Some(row) = self.queue.pop_front() {
                return Ok(Some(row));
            }
            if self.ended || !self.pager.load_docs(&mut self.queue)? {
                self.ended = true;
                return Ok(None);
            }
        }
    }

    /// `IndexResultRow.getPath()`: a virtual row's path as it is; else
    /// the path prefix re-applied.
    fn index_path(&self, sub: String, is_virtual: bool) -> Result<String, QueryError> {
        if is_virtual {
            Ok(sub)
        } else if !self.path_prefix.is_empty() && sub == "/" {
            Ok(self.path_prefix.clone())
        } else if sub.starts_with('/') {
            Ok(format!("{}{sub}", self.path_prefix))
        } else {
            concat(&self.path_prefix, &sub)
        }
    }
}

impl Cursor for LuceneCursor<'_> {
    fn next_row(&mut self) -> Result<Option<IndexRow>, QueryError> {
        loop {
            let Some(ResultRow { mut row, faceted }) = self.pull()? else {
                return Ok(None);
            };
            self.read += 1;
            if self.read.is_multiple_of(TRAVERSING_WARNING) {
                check_read_limit(
                    i64::try_from(self.read).unwrap_or(i64::MAX),
                    self.settings.settings,
                )?;
            }
            if let Some(known) = &mut self.known {
                check_memory_limit(
                    i64::try_from(known.len()).unwrap_or(i64::MAX),
                    self.settings.settings,
                )?;
                if !known.insert(row.path.clone()) {
                    continue;
                }
            }
            if faceted {
                self.pager.facet_columns(&mut row, &self.settings);
            }
            row.path = self.index_path(std::mem::take(&mut row.path), row.is_virtual)?;
            self.rows += 1;
            return Ok(Some(row));
        }
    }

    fn read_count(&self) -> u64 {
        self.rows
    }
}
