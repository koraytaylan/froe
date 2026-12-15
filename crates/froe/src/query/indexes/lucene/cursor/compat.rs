//! compatVersion 1's `LuceneIndex` behind oak-core's `AggregateIndex`
//! (QI §3.9, QE §6.6): planning, the `ft:(…)` plan text, Sling's
//! `nt:file` → `jcr:content` aggregator and execution.
//!
//! Task 1358 `answer-compatibility-version-one` of plan 0013 fills this
//! module (task 1357 created it). The Java is oak-lucene 1.90.0's
//! `LuceneIndex`, `LuceneIndexLookupUtil.getOldFullTextIndexPath` and
//! `IndexTracker.getIndexDefinition`, oak-core 1.90.0's `AggregateIndex`
//! and `AggregateIndexPlan`, and Sling's
//! `OakSlingRepositoryManager.getNodeAggregator` (Apache-2.0).
//!
//! * here — [`AggregateLuceneIndex`], the `QueryIndex` the engine sees:
//!   `getPlans` (a composite full-text condition split into one plan per
//!   term), the plan text and the cursor's assembly;
//! * `request` — `LuceneIndex.getLuceneRequest`;
//! * `rows` — the row iterator and the aggregation, intersection and
//!   concatenation cursors;
//! * `features` — `getExcerpt` and the spellcheck and suggest branches of
//!   `loadDocs`;
//! * `constructor` — what building the definition throws.
//!
//! # Which definition
//!
//! `getOldFullTextIndexPath` takes the first, in the `HashSet` order of
//! the `lucene` definitions under `/oak:index` alone, whose format is V1
//! and for which the tracker has a full-text enabled definition. A
//! tracker that has not opened the index yet builds one only from a
//! stored `:index-definition`. Whether a definition without one has been
//! opened depends on the JVM's history (any earlier query of any Lucene
//! index opens every one it collects); froe answers as a freshly started
//! JVM's first query, by the thread-race policy (one real Oak outcome):
//! such a definition is skipped.
//!
//! # What froe refuses
//!
//! Only what it cannot word as Java does (`not-built`): a constructor
//! failure past froe's own bounds (a pattern nested deeper than froe
//! compiles); and a binary stored under a full-text field name, which Oak
//! never stores. A native query over an external binary reads its value
//! record's id, as Oak's `SegmentBlob.toString()` does. An external binary
//! `jcr:primaryType` the aggregator reads is the query's
//! `R-query-external-blob` refusal.
//!
//! # The plan name
//!
//! Oak's plans of this index have no name (`null`), so an exact cost tie
//! with another advanced plan throws a `NullPointerException` in
//! `QueryImpl`'s tie-break. [`IndexPlan::plan_name`] cannot hold Java's
//! `null`; it is `""` here, and the engine (task 1338) owns the tie.

mod constructor;
#[cfg(test)]
mod feature_tests;
mod features;
#[cfg(test)]
mod oak_tests;
mod request;
#[cfg(test)]
mod review_tests;
mod rows;
#[cfg(test)]
mod tests;

use std::collections::{HashSet, VecDeque};

use crate::content::node::NodeState;
use crate::index::IndexError;
use crate::index::lucene::directory::OakDirectory;
use crate::index::lucene::documents::rules::format_version;
use crate::index::lucene::search::reader::view::IndexReaderView;
use crate::index::lucene::search::text::query_text::query_to_text;
use crate::index::lucene::{INDEX_DATA_CHILD_NAME, SUGGEST_DATA_CHILD_NAME};
use crate::java_hash::{JavaHashMap, JavaHashSet};
use crate::query::QueryError;
use crate::query::indexes::lucene::auxiliary::similar::definition_analyzer;
use crate::query::indexes::lucene::auxiliary::suggest::suggest_enabled;
use crate::query::indexes::lucene::planner::{
    LuceneDefinition, index_node_of_any_version, index_node_paths, read_definition,
};
use crate::query::indexes::property::{
    ILLEGAL_ARGUMENT_EXCEPTION, ILLEGAL_STATE_EXCEPTION, parent_path, unreadable,
};
use crate::query::model::ast::FullTextExpression;
use crate::query::model::filter::Filter;
use crate::query::model::index_api::{Cursor, IndexPlan, OrderEntry, QueryContext, QueryIndex};
use crate::query::model::values::JavaText;
use crate::query::model::values::conversion::BinaryContent;

use request::{Reader, Request, lucene_request};
use rows::{Aggregation, Concat, Intersection, LuceneRows};

/// The refusal of what froe does not answer for this index, spelled as
/// the not-yet-built refusals are, for task 1375 to name.
const NOT_BUILT: &str = "not-built";

/// `AggregateIndex.getIndexName()`: `"aggregate " + "lucene"`.
const INDEX_NAME: &str = "aggregate lucene";

/// `LuceneIndex.MIN_COST`, through `AggregateIndex.getMinimumCost`.
const MINIMUM_COST: f64 = 2.2;

/// `IndexDefinition.INDEX_DEFINITION_NODE`.
const STORED_DEFINITION: &str = ":index-definition";

/// `QueryConstants.REP_EXCERPT`.
const REP_EXCERPT: &str = "rep:excerpt";

/// `AggregateIndex(new LuceneIndex(tracker, aggregator))` with Sling's
/// aggregator (QE §1.1, §6.6).
pub(crate) struct AggregateLuceneIndex<'b> {
    /// The content of stored binaries a restriction value may hold.
    binaries: &'b dyn BinaryContent,
}

impl<'b> AggregateLuceneIndex<'b> {
    /// The index, reading stored binaries through `binaries`.
    pub(crate) fn new(binaries: &'b dyn BinaryContent) -> Self {
        Self { binaries }
    }
}

/// One `LuceneIndex` plan: the index path (`ATTR_INDEX_PATH`) and the
/// filter it was planned with.
#[derive(Clone)]
struct BasePlan {
    /// `getFilter()`.
    filter: Filter,
    /// `ATTR_INDEX_PATH`.
    index_path: String,
    /// `getCostPerExecution()`.
    cost_per_execution: f64,
    /// `getCostPerEntry()`.
    cost_per_entry: f64,
    /// `getEstimatedEntryCount()`.
    estimated_entry_count: i64,
    /// `isDeprecated()`.
    deprecated: bool,
}

/// What a plan of this index keeps.
enum CompatPlan {
    /// `LuceneIndex`'s plan, passed through (`getFilter()` is the plan's).
    Lucene {
        /// `ATTR_INDEX_PATH`.
        index_path: String,
    },
    /// `AggregateIndexPlan`: the plan of each term, by its path in the
    /// expression (` and(0) or(1)`…), in `HashMap` order.
    Aggregate {
        /// `basePlans`.
        plans: JavaHashMap<BasePlan>,
    },
}

impl BasePlan {
    /// The `IndexPlan` `LuceneIndex.getPlans` returns:
    /// `planBuilder(filter)` with the definition's costs, fulltext,
    /// delayed, no node data, no sort and no name.
    fn into_plan(self) -> IndexPlan {
        let mut plan = IndexPlan::new(String::new(), self.filter);
        plan.cost_per_execution = self.cost_per_execution;
        plan.cost_per_entry = self.cost_per_entry;
        plan.estimated_entry_count = self.estimated_entry_count;
        plan.is_fulltext_index = true;
        plan.is_delayed = true;
        plan.includes_node_data = false;
        plan.is_deprecated = self.deprecated;
        plan.private_data = Some(std::rc::Rc::new(CompatPlan::Lucene {
            index_path: self.index_path,
        }));
        plan
    }
}

impl QueryIndex for AggregateLuceneIndex<'_> {
    fn index_name(&self) -> &'static str {
        INDEX_NAME
    }

    /// `AggregateIndex implements AdvanceFulltextQueryIndex`; it is no
    /// `NativeQueryIndex`.
    fn is_full_text_query_index(&self) -> bool {
        true
    }

    fn minimum_cost(&self) -> f64 {
        MINIMUM_COST
    }

    /// `AggregateIndex.getPlans` over `LuceneIndex.getPlans`.
    fn plans(
        &self,
        filter: &Filter,
        _sort: &[OrderEntry],
        cx: &QueryContext<'_>,
    ) -> Result<Vec<IndexPlan>, QueryError> {
        // Without a condition the base index has no plan either.
        let Some(expression) = &filter.full_text_constraint else {
            return Ok(Vec::new());
        };
        if !has_composite_expression(expression) {
            // Passed through, without the node-type restriction.
            let filter = aggregation_filter(filter, None);
            return Ok(lucene_plan(filter, cx)?
                .into_iter()
                .map(BasePlan::into_plan)
                .collect());
        }
        let mut plans = JavaHashMap::new();
        let mut without_plan = false;
        let mut term_count = 0usize;
        collect_combined_plan(
            expression,
            filter,
            cx,
            "",
            &mut plans,
            &mut without_plan,
            &mut term_count,
        )?;
        if without_plan {
            return Ok(Vec::new());
        }
        Ok(vec![aggregate_plan(filter, plans)])
    }

    /// `AggregateIndex.getPlanDescription`: `aggregate ` and the base
    /// description, or each term plan's followed by a space.
    fn plan_description(
        &self,
        plan: &IndexPlan,
        cx: &QueryContext<'_>,
    ) -> Result<crate::query::model::values::JavaText, QueryError> {
        let mut text = JavaText::from("aggregate ");
        match private(plan)? {
            CompatPlan::Lucene { index_path } => {
                text.push_text(&self.lucene_description(&plan.filter, index_path, cx)?);
            }
            CompatPlan::Aggregate { plans } => {
                for base in plans.values() {
                    text.push_text(&self.lucene_description(&base.filter, &base.index_path, cx)?);
                    text.push(' ');
                }
            }
        }
        Ok(text)
    }

    /// `SelectorImpl.getIndexCostInfo`'s advanced-plan part.
    fn cost_info(&self, plan: &IndexPlan) -> String {
        format!(
            "{{ perEntry: {}, perExecution: {}, count: {} }}",
            crate::java_number::double_to_string(plan.cost_per_entry),
            crate::java_number::double_to_string(plan.cost_per_execution),
            plan.estimated_entry_count
        )
    }

    /// `AggregateIndex.query`: a `LuceneIndex` plan's cursor over the
    /// aggregation filter, aggregated; an `AggregateIndexPlan`'s term
    /// cursors combined as the expression combines its terms.
    fn query<'a>(
        &self,
        plan: &IndexPlan,
        cx: &QueryContext<'a>,
    ) -> Result<Box<dyn Cursor + 'a>, QueryError> {
        match private(plan)? {
            CompatPlan::Lucene { index_path } => {
                let filter = aggregation_filter(&plan.filter, None);
                let rows = self.lucene_rows(&filter, index_path, cx)?;
                Ok(Box::new(Aggregation::new(Box::new(rows), cx.root)))
            }
            CompatPlan::Aggregate { plans } => {
                let expression = plan.filter.full_text_constraint.as_ref().ok_or_else(|| {
                    QueryError::new(
                        "java.lang.NullPointerException",
                        "an aggregate plan without a full-text condition",
                    )
                })?;
                let mut term_count = 0usize;
                self.flatten(expression, plans, cx, "", &mut term_count)
            }
        }
    }
}

impl AggregateLuceneIndex<'_> {
    /// `LuceneIndex.getPlanDescription(plan, root)`:
    /// `<luceneQuery> ft:(<ft>)[ parent:<parent>]`.
    fn lucene_description(
        &self,
        filter: &Filter,
        index_path: &str,
        cx: &QueryContext<'_>,
    ) -> Result<JavaText, QueryError> {
        let node = index_node_of_any_version(cx, index_path)?.ok_or_else(|| {
            QueryError::new(ILLEGAL_STATE_EXCEPTION, "The Lucene index is not available")
        })?;
        let expression = filter.full_text_constraint.as_ref();
        let parent = single_parent(expression)?;
        let analyzer = definition_analyzer(&node.definition.rules, index_path)?;
        // A plan's request is always a `Query`: the native branches that
        // give another need a reader.
        let query = lucene_request(&Request {
            filter,
            reader: Reader::Plan,
            non_full_text_constraints: parent.is_empty(),
            definition: &node.definition,
            analyzer: &analyzer,
            settings: cx.settings,
            binaries: self.binaries,
        })?
        .into_query()?;
        let condition = expression.map_or_else(|| "null".into(), FullTextExpression::text_form);
        let mut text = query_to_text(&query);
        text.push_str(" ft:(");
        text.push_text(&condition);
        text.push(')');
        if !parent.is_empty() {
            text.push_str(" parent:");
            text.push_str(&parent);
        }
        Ok(text)
    }

    /// `LuceneIndex.query(plan, root)` for `filter`: the row iterator,
    /// its request built once over the head.
    fn lucene_rows<'a>(
        &self,
        filter: &Filter,
        index_path: &str,
        cx: &QueryContext<'a>,
    ) -> Result<LuceneRows<'a>, QueryError> {
        let parent = single_parent(filter.full_text_constraint.as_ref())?;
        let parent_depth = parent.split('/').filter(|name| !name.is_empty()).count();
        let add_excerpt = filter
            .property_restriction(REP_EXCERPT)
            .is_some_and(crate::query::model::filter::PropertyRestriction::is_not_null_restriction);
        let mut rows = LuceneRows {
            directory: None,
            suggest_directory: None,
            analyzer: None,
            request: Err(QueryError::new(ILLEGAL_STATE_EXCEPTION, "")),
            parent,
            parent_depth,
            add_excerpt,
            cx: *cx,
            queue: VecDeque::new(),
            seen_paths: HashSet::new(),
            last_doc: None,
            next_batch_size: 50,
            no_docs: false,
            ended: false,
            known: HashSet::new(),
            read: 0,
            rows: 0,
        };
        // `Validate.checkState(indexNode != null)` in `loadDocs`: the
        // request stays that exception.
        let Some(index) = index_node_of_any_version(cx, index_path)? else {
            return Ok(rows);
        };
        let definition = &index.definition;
        let state = definition_node(cx, index_path)?;
        rows.directory = OakDirectory::open_with_data_store(
            cx.provider,
            &state,
            &definition.definition,
            INDEX_DATA_CHILD_NAME,
            cx.data_store,
        )
        .map_err(|error| index_failure(&error, index_path))?;
        if suggest_enabled(&definition.rules) {
            rows.suggest_directory = OakDirectory::open_with_data_store(
                cx.provider,
                &state,
                &definition.definition,
                SUGGEST_DATA_CHILD_NAME,
                cx.data_store,
            )
            .map_err(|error| index_failure(&error, index_path))?;
        }
        let analyzer = definition_analyzer(&definition.rules, index_path)?;
        let non_full_text_constraints = rows.parent.is_empty();
        let build = |reader: Reader<'_, '_>| {
            lucene_request(&Request {
                filter,
                reader,
                non_full_text_constraints,
                definition,
                analyzer: &analyzer,
                settings: cx.settings,
                binaries: self.binaries,
            })
        };
        rows.request = match &rows.directory {
            None => build(Reader::Empty),
            Some(directory) => {
                let reader = IndexReaderView::open(directory)
                    .map_err(|error| unreadable(&error))?
                    .ok_or_else(|| unreadable(&"the Lucene index has no commit"))?;
                build(Reader::Open(&reader))
            }
        };
        rows.analyzer = Some(analyzer);
        Ok(rows)
    }

    /// `AggregateIndex.flatten`: a term's plan as an aggregated cursor; an
    /// `AND` the intersection of its children's cursors, left to right; an
    /// `OR` their concatenation.
    fn flatten<'a>(
        &self,
        expression: &FullTextExpression,
        plans: &JavaHashMap<BasePlan>,
        cx: &QueryContext<'a>,
        path: &str,
        term_count: &mut usize,
    ) -> Result<Box<dyn Cursor + 'a>, QueryError> {
        match expression {
            FullTextExpression::Contains { base, .. } => {
                self.flatten(base, plans, cx, path, term_count)
            }
            FullTextExpression::Term { .. } => {
                *term_count += 1;
                if *term_count > cx.settings.boolean_clause_limit {
                    return Err(exceeded_clause_limit(cx.settings.boolean_clause_limit));
                }
                let base = plans.get(path).ok_or_else(|| {
                    QueryError::new(
                        "java.lang.NullPointerException",
                        format!("no plan for the term at{path}"),
                    )
                })?;
                let rows = self.lucene_rows(&base.filter, &base.index_path, cx)?;
                Ok(Box::new(Aggregation::new(Box::new(rows), cx.root)))
            }
            FullTextExpression::And(list) => {
                let mut cursors = Vec::with_capacity(list.len());
                for (index, child) in list.iter().enumerate() {
                    cursors.push(self.flatten(
                        child,
                        plans,
                        cx,
                        &format!("{path} and({index})"),
                        term_count,
                    )?);
                }
                match cursors.len() {
                    0 => Err(QueryError::new(
                        "java.util.NoSuchElementException",
                        "an empty AND",
                    )),
                    1 => Ok(cursors.pop().expect("one cursor")),
                    _ => Ok(Box::new(Intersection::new(cursors, *cx))),
                }
            }
            FullTextExpression::Or(list) => {
                let mut cursors = Vec::with_capacity(list.len());
                for (index, child) in list.iter().enumerate() {
                    cursors.push(self.flatten(
                        child,
                        plans,
                        cx,
                        &format!("{path} or({index})"),
                        term_count,
                    )?);
                }
                Ok(Box::new(Concat::new(cursors, *cx)))
            }
        }
    }
}

/// The private data of a plan of this index.
fn private(plan: &IndexPlan) -> Result<&CompatPlan, QueryError> {
    plan.private_data
        .as_ref()
        .and_then(|data| data.downcast_ref::<CompatPlan>())
        .ok_or_else(|| {
            QueryError::new(
                ILLEGAL_STATE_EXCEPTION,
                "not a plan of the compatVersion 1 Lucene index",
            )
        })
}

/// `newAggregationFilter(filter, exp)`: `new FilterImpl(filter)` matching
/// every type, its full-text condition replaced by `expression` when one
/// is given.
fn aggregation_filter(filter: &Filter, expression: Option<&FullTextExpression>) -> Filter {
    let mut copy = Filter::copy_of(filter);
    copy.matches_all_types = true;
    if let Some(expression) = expression {
        copy.full_text_constraint = Some(expression.clone());
    }
    copy
}

/// `hasCompositeExpression(ft)`: an `AND` or `OR` at the top (below a
/// `CONTAINS`), and no negated term anywhere.
fn has_composite_expression(expression: &FullTextExpression) -> bool {
    fn composite(expression: &FullTextExpression) -> bool {
        match expression {
            FullTextExpression::Contains { base, .. } => composite(base),
            FullTextExpression::Term { .. } => false,
            FullTextExpression::And(_) | FullTextExpression::Or(_) => true,
        }
    }
    composite(expression) && !has_negative(expression)
}

/// `hasNegativeContains(ft)`: some term is negated.
fn has_negative(expression: &FullTextExpression) -> bool {
    let mut pending = vec![expression];
    while let Some(expression) = pending.pop() {
        match expression {
            FullTextExpression::Contains { base, .. } => pending.push(base),
            FullTextExpression::Term { not, .. } => {
                if *not {
                    return true;
                }
            }
            FullTextExpression::And(list) | FullTextExpression::Or(list) => {
                pending.extend(list.iter());
            }
        }
    }
    false
}

/// Refusal when a composite full-text expression exceeds `boolean_clause_limit`.
fn exceeded_clause_limit(limit: usize) -> QueryError {
    QueryError::refused(
        "R-query-heap",
        format!("aggregate full-text condition exceeds boolean clause limit ({limit})"),
    )
}

/// `collectCombinedPlan`: each term's plans over the aggregation filter
/// holding that term alone, by its path; a term without one marks the
/// plan unusable.
fn collect_combined_plan(
    expression: &FullTextExpression,
    filter: &Filter,
    cx: &QueryContext<'_>,
    path: &str,
    plans: &mut JavaHashMap<BasePlan>,
    without_plan: &mut bool,
    term_count: &mut usize,
) -> Result<(), QueryError> {
    match expression {
        FullTextExpression::Contains { base, .. } => {
            collect_combined_plan(base, filter, cx, path, plans, without_plan, term_count)
        }
        FullTextExpression::Term { .. } => {
            *term_count += 1;
            if *term_count > cx.settings.boolean_clause_limit {
                return Err(exceeded_clause_limit(cx.settings.boolean_clause_limit));
            }
            let term_filter = aggregation_filter(filter, Some(expression));
            match lucene_plan(term_filter, cx)? {
                Some(plan) => {
                    plans.insert(path.to_owned(), plan);
                }
                // `basePlans.put(path, null)`: the plan is dropped below.
                None => *without_plan = true,
            }
            Ok(())
        }
        FullTextExpression::And(list) | FullTextExpression::Or(list) => {
            let operator = if matches!(expression, FullTextExpression::And(_)) {
                "and"
            } else {
                "or"
            };
            for (index, child) in list.iter().enumerate() {
                let child_path = format!("{path} {operator}({index})");
                collect_combined_plan(
                    child,
                    filter,
                    cx,
                    &child_path,
                    plans,
                    without_plan,
                    term_count,
                )?;
            }
            Ok(())
        }
    }
}

/// `AggregateIndexPlan`'s getters over its base plans, in `HashMap`
/// order: the summed costs and entries, the entries' weighted cost per
/// entry, no sort, no name of its own (the base names, all `null`).
fn aggregate_plan(filter: &Filter, plans: JavaHashMap<BasePlan>) -> IndexPlan {
    let mut total: i64 = 0;
    let mut cost_per_execution = 0.0;
    let mut names = Vec::new();
    let (mut delayed, mut deprecated, mut fulltext) = (false, false, false);
    for base in plans.values() {
        total = total.wrapping_add(base.estimated_entry_count);
        cost_per_execution += base.cost_per_execution;
        names.push("null");
        delayed = true;
        fulltext = true;
        deprecated |= base.deprecated;
    }
    let mut cost_per_entry = 0.0;
    if total != 0 {
        for base in plans.values() {
            #[expect(
                clippy::cast_precision_loss,
                reason = "Java's long-to-double widening in `p.getCostPerEntry() * p.getEstimatedEntryCount() / totalEntries`"
            )]
            let share = base.cost_per_entry * base.estimated_entry_count as f64 / total as f64;
            cost_per_entry += share;
        }
    }
    let mut plan = IndexPlan::new(names.join(","), filter.clone());
    plan.cost_per_execution = cost_per_execution;
    plan.cost_per_entry = cost_per_entry;
    plan.estimated_entry_count = total;
    plan.is_delayed = delayed;
    plan.is_deprecated = deprecated;
    plan.is_fulltext_index = fulltext;
    plan.includes_node_data = plans.values().next().is_none();
    plan.private_data = Some(std::rc::Rc::new(CompatPlan::Aggregate { plans }));
    plan
}

/// `LuceneIndex.getPlans(filter, sortOrder, root)`: with a full-text
/// condition, an old full-text definition, at most one relative parent
/// and an index node, one plan of `getFulltextEntryCount(numDocs)`.
fn lucene_plan(filter: Filter, cx: &QueryContext<'_>) -> Result<Option<BasePlan>, QueryError> {
    let Some(expression) = &filter.full_text_constraint else {
        return Ok(None);
    };
    let Some(index_path) = old_full_text_index_path(cx)? else {
        return Ok(None);
    };
    if relative_paths(expression)?.len() > 1 {
        return Ok(None);
    }
    let Some(node) = index_node_of_any_version(cx, &index_path)? else {
        return Ok(None);
    };
    let definition = &node.definition;
    let num_docs = i64::from(node.statistics.num_docs());
    Ok(Some(BasePlan {
        estimated_entry_count: fulltext_entry_count(definition, num_docs),
        cost_per_execution: definition.cost_per_execution,
        cost_per_entry: definition.cost_per_entry,
        deprecated: definition.deprecated,
        index_path,
        filter,
    }))
}

/// `IndexDefinition.getFulltextEntryCount(numOfDocs)`.
fn fulltext_entry_count(definition: &LuceneDefinition, num_docs: i64) -> i64 {
    definition
        .entry_count
        .map_or(num_docs, |count| count.min(num_docs))
}

/// `LuceneIndexLookupUtil.getOldFullTextIndexPath(root, filter, tracker)`
/// with a fresh tracker (module docs): the first `/oak:index` definition,
/// in `HashSet` order, of format V1 with a stored definition whose rules
/// are full-text enabled.
///
/// # Errors
///
/// What the definition's constructor throws, which nothing catches.
fn old_full_text_index_path(cx: &QueryContext<'_>) -> Result<Option<String>, QueryError> {
    // `collectIndexNodePaths(filter, false)`: `/oak:index` alone.
    let paths: JavaHashSet<String> = index_node_paths(&cx.root, "/")?;
    for path in paths.iter() {
        let node = definition_node(cx, path)?;
        if format_version(&node, path).map_err(|error| constructor_failure(&error, &node, path))?
            != 1
        {
            continue;
        }
        if node
            .child_node(STORED_DEFINITION)
            .map_err(|error| unreadable(&error))?
            .is_none()
        {
            continue;
        }
        // The constructor, analyzers included (`definition_settings`).
        let Some(definition) = read_definition(cx, &node, path, true)
            .map_err(|error| constructor_failure(&error, &node, path))?
        else {
            continue;
        };
        if definition.fulltext_enabled {
            return Ok(Some(path.to_owned()));
        }
    }
    Ok(None)
}

/// The definition node at `path`, which discovery found.
fn definition_node<'a>(cx: &QueryContext<'a>, path: &str) -> Result<NodeState<'a>, QueryError> {
    let mut node = cx.root;
    for name in path.split('/').filter(|name| !name.is_empty()) {
        node = node
            .child_node(name)
            .map_err(|error| unreadable(&error))?
            .ok_or_else(|| {
                QueryError::new(ILLEGAL_STATE_EXCEPTION, "The Lucene index is not available")
            })?;
    }
    Ok(node)
}

/// What building the definition at `path` (the node `state`) throws, as
/// `getPlans` lets it out: Oak's exception, or froe's refusals and an
/// unreadable store as such.
fn constructor_failure(error: &IndexError, state: &NodeState<'_>, path: &str) -> QueryError {
    match error {
        IndexError::Refused { rule, reason, .. } => QueryError::refused(rule, reason.clone()),
        IndexError::Record(error) => unreadable(error),
        error => constructor::constructor_exception(error, state, path)
            .unwrap_or_else(|| constructor::unworded(error, path)),
    }
}

/// An `IndexError` reading a definition that Oak lets propagate: froe's
/// refusals and an unreadable store as such; an exception of Oak's own,
/// whose text froe does not reproduce here, refused.
fn index_failure(error: &IndexError, path: &str) -> QueryError {
    match error {
        IndexError::Refused { rule, reason, .. } => QueryError::refused(rule, reason.clone()),
        IndexError::Record(error) => unreadable(error),
        error => constructor::unworded(error, path),
    }
}

/// `getRelativePaths(ft)`: the parent of each term's property (`""` for
/// none or a direct one), as a `HashSet`.
///
/// # Errors
///
/// The `IllegalArgumentException` of a property starting `../` or `./`.
fn relative_paths(expression: &FullTextExpression) -> Result<JavaHashSet<String>, QueryError> {
    let mut paths = JavaHashSet::new();
    let mut pending = vec![expression];
    let mut terms = Vec::new();
    // The visitor's order: depth first, children in order.
    while let Some(expression) = pending.pop() {
        match expression {
            FullTextExpression::Contains { base, .. } => pending.push(base),
            // A relative parent holding an unpaired surrogate reads as
            // U+FFFD here (compatVersion 1 only).
            FullTextExpression::Term { property, .. } => {
                terms.push(property.as_ref().map(JavaText::lossy));
            }
            FullTextExpression::And(list) | FullTextExpression::Or(list) => {
                pending.extend(list.iter().rev());
            }
        }
    }
    for property in terms {
        let Some(name) = property else {
            paths.insert(String::new());
            continue;
        };
        if name.starts_with("../") || name.starts_with("./") {
            return Err(QueryError::new(
                ILLEGAL_ARGUMENT_EXCEPTION,
                format!("Relative parent is not supported:{name}"),
            ));
        }
        if name.split('/').filter(|part| !part.is_empty()).count() > 1 {
            paths.insert(parent_path(name).to_owned());
        } else {
            paths.insert(String::new());
        }
    }
    Ok(paths)
}

/// The one relative parent of a condition (`""` for none); the
/// `MultiLuceneIndex` of several is never planned (`getPlans` returns
/// none), so froe does not build it.
fn single_parent(expression: Option<&FullTextExpression>) -> Result<String, QueryError> {
    let Some(expression) = expression else {
        return Ok(String::new());
    };
    let paths = relative_paths(expression)?;
    if paths.len() > 1 {
        return Err(QueryError::refused(
            NOT_BUILT,
            "a compatVersion 1 full-text condition over several relative parents",
        ));
    }
    Ok(paths.iter().next().map(str::to_owned).unwrap_or_default())
}

/// `PathUtils.getName(path)`: the last element.
fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

#[cfg(test)]
mod clause_limit_tests {
    use super::AggregateLuceneIndex;
    use super::tests::{add, commit, committed, context, filter};
    use crate::content::property::PropertyType as ContentType;
    use crate::query::model::index_api::{QueryContext, QueryIndex};
    use crate::query::model::settings::Settings;
    use crate::query::model::values::conversion::NO_STORE;
    use crate::store::Repository;
    use crate::writer::content_edit::fixture::{Node, disk_store, standard_types};
    use crate::writer::content_edit::operation_tests::Scratch;

    #[test]
    fn composite_and_or_exceeding_boolean_clause_limit_refuses_with_r_query_heap() {
        let scratch = committed();
        let repository = Repository::open(&scratch.0).expect("store");
        let limited = Settings {
            boolean_clause_limit: 4,
            ..Settings::IMAGE
        };
        let cx = QueryContext {
            settings: &limited,
            ..context(&repository)
        };
        let index = AggregateLuceneIndex::new(NO_STORE);

        // Exactly at the limit (4 terms) plans cleanly.
        let ok_and = filter(None, "a b c d");
        assert_eq!(index.plans(&ok_and, &[], &cx).expect("4-term AND").len(), 1);
        let ok_or = filter(None, "a OR b OR c OR d");
        assert_eq!(index.plans(&ok_or, &[], &cx).expect("4-term OR").len(), 1);

        // Exceeding the limit (5 terms) refuses in `plans` with `R-query-heap`.
        for condition in ["a b c d e", "a OR b OR c OR d OR e"] {
            let Err(err) = index.plans(&filter(None, condition), &[], &cx) else {
                panic!("expected refusal for {condition}");
            };
            assert_eq!(err.refusal, Some("R-query-heap"), "{condition}: {err}");
        }

        // Default limit (1024): 1025-term composite refuses without constructing 1025 plans.
        let default_cx = context(&repository);
        let words: Vec<String> = (0..1025).map(|i| format!("t{i}")).collect();
        let over_and = filter(None, &words.join(" "));
        let Err(err) = index.plans(&over_and, &[], &default_cx) else {
            panic!("expected refusal for 1025-term AND");
        };
        assert_eq!(err.refusal, Some("R-query-heap"), "{err}");

        // Defensive check in `flatten`: a 4-term plan queried under a limit of 3 refuses.
        let mut plans = index.plans(&ok_and, &[], &cx).expect("4-term plan");
        let plan = plans.remove(0);
        let tighter = Settings {
            boolean_clause_limit: 3,
            ..Settings::IMAGE
        };
        let tighter_cx = QueryContext {
            settings: &tighter,
            ..context(&repository)
        };
        let Err(err) = index.query(&plan, &tighter_cx) else {
            panic!("flatten should refuse");
        };
        assert_eq!(err.refusal, Some("R-query-heap"), "{err}");
    }

    #[test]
    fn aggregate_and_512_completes_on_small_stack() {
        let scratch = Scratch::new("compat-512-and");
        let old = Node::typed("oak:QueryIndexDefinition")
            .string("type", "lucene")
            .prop("compatVersion", ContentType::Long, "1")
            .boolean("reindex", true);
        disk_store(
            &scratch.0,
            &standard_types(),
            vec![
                (
                    "oak:index",
                    Node::typed("nt:unstructured").child("old", old),
                ),
                ("content", Node::typed("nt:unstructured")),
            ],
        );
        let terms: Vec<String> = (0..512).map(|i| format!("w{i}")).collect();
        let all_terms = terms.join(" ");
        let partial_terms = terms[..511].join(" ");
        commit(
            &scratch,
            &[
                add("/content/both", "nt:unstructured", Some(&all_terms)),
                add("/content/partial", "nt:unstructured", Some(&partial_terms)),
            ],
        );
        let and_512 = filter(None, &all_terms);

        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .stack_size(256 * 1024)
                .spawn_scoped(scope, || {
                    let repository = Repository::open(&scratch.0).expect("store");
                    let cx = context(&repository);
                    let index = AggregateLuceneIndex::new(NO_STORE);
                    let mut plans = index.plans(&and_512, &[], &cx).expect("plans");
                    assert_eq!(plans.len(), 1);
                    let plan = plans.remove(0);
                    let mut cursor = index.query(&plan, &cx).expect("cursor");
                    let mut paths = Vec::new();
                    while let Some(row) = cursor.next_row().expect("row") {
                        paths.push(row.path);
                    }
                    assert_eq!(paths, vec!["/content/both"]);
                })
                .expect("spawn")
                .join()
                .expect("completed on 256 KiB stack");
        });
    }
}
