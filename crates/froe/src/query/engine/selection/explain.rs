//! `EXPLAIN`, `EXPLAIN MEASURE` and `MEASURE` (QE §10, QL §12.5): the
//! `plan` and `statement` columns, the selector, join and union plan
//! texts, the `cost: { … }` suffix and the measure rows.
//!
//! Ports, from Apache Jackrabbit Oak 1.90.0 (`oak-core`, read at the tag):
//!
//! * `query/ast/SelectorImpl.java` `toString`, `getPlan`,
//!   `getIndexCostInfo`;
//! * `query/ast/JoinImpl.java` `toString`, `getPlan`, `getIndexCostInfo`;
//! * `query/ast/AstElement.java` `quote`, `quoteJson`;
//! * `query/QueryImpl.java` `getRows` (its `explain` branch), `getPlan`,
//!   `getIndexCostInfo` and `MeasuringIterator`, with the
//!   `getSelectorScanCount` map `getRows` gives it;
//! * `query/UnionQueryImpl.java` `getPlan`, `getRows` (its `explain`
//!   branch and its `MeasuringIterator`).
//!
//! The texts are built over the prepared [`JoinTree`] (QE §3.2: after
//! `prepare` its root is the greedy order, a right outer join already
//! swapped to a left outer one) and each selector's
//! [`SelectorExecutionPlan`], which the engine's selectors give through
//! [`PlannedSelectors`].
//!
//! **Simple indexes.** Oak describes and costs a simple (not advanced)
//! index's plan with `index.getPlan(createFilter(true), root)` and
//! `index.getCost(createFilter(true), root)`: a filter made when `EXPLAIN`
//! runs, which can hold more than the one the plan was chosen for (a
//! selector pushes down the join conditions of every join above it when
//! the greedy order is kept, QE §3.2). froe asks the index for its plan of
//! that fresh filter ([`QueryIndex::plans`], one plan for a simple index)
//! and describes and costs that plan. An advanced plan is described as it
//! was chosen (`getPlanDescription(plan.getIndexPlan(), root)`).
//!
//! **Text.** Every part is a Java `String` concatenation; no step splits
//! a surrogate pair, so a lone surrogate appears only where a name, a
//! condition or an index's description holds one. The plan is built as a
//! [`JavaText`], `QueryIndex::plan_description` answers one, and the row
//! carries it in `Value::String`, so a lone surrogate in the filter's
//! `java_text` or a Lucene query's field name reaches the output exactly.
//! Names and conditions the model holds as Rust text (the AST, the
//! filter's path and property names) still show one as U+FFFD.

use std::rc::Rc;

use crate::java_hash::JavaHashMap;
use crate::java_number::double_to_string;
use crate::query::QueryError;
use crate::query::indexes::property::NULL_POINTER_EXCEPTION;
use crate::query::indexes::traversal::TraversingIndex;
use crate::query::model::filter::Filter;
use crate::query::model::index_api::{QueryContext, QueryIndex};
use crate::query::model::values::{JavaText, PropertyType, PropertyValue, Value};
use crate::regex::{Pattern, RegexError};

use super::join::{JoinTree, Source};
use super::{ChosenIndex, SelectorExecutionPlan};

/// The selector name of the `EXPLAIN` columns (`new ColumnImpl("explain",
/// …)`).
pub(crate) const EXPLAIN_SELECTOR: &str = "explain";

/// The `EXPLAIN` columns: `plan`, `statement` (QE §10.1).
pub(crate) const EXPLAIN_COLUMNS: [&str; 2] = ["plan", "statement"];

/// The selector name of the `MEASURE` columns.
pub(crate) const MEASURE_SELECTOR: &str = "measure";

/// The `MEASURE` columns: `selector`, `scanCount` (QE §10.3).
pub(crate) const MEASURE_COLUMNS: [&str; 2] = ["selector", "scanCount"];

/// The first `MEASURE` row's selector: the query's own read count.
pub(crate) const MEASURE_QUERY_ROW: &str = "query";

/// `getStatement().replaceFirst("(?i)\\bexplain\\s+", "")` (QE §10.1).
const EXPLAIN_KEYWORD: &str = "(?i)\\bexplain\\s+";

/// The refusal of a computation whose outcome in Java depends on its
/// stack (`R-query-stack-depth`).
const STACK_DEPTH_RULE: &str = "R-query-stack-depth";

/// What the plan texts need of the query's selectors (`SelectorImpl`),
/// numbered in `QueryImpl.selectors` order. `run-the-engine` (task 1338)
/// implements it beside [`Selectors`](super::join::Selectors).
pub(crate) trait PlannedSelectors {
    /// `getSelectorName()`.
    fn selector_name(&self, selector: usize) -> &str;
    /// `nodeTypeName`: the type node's `jcr:nodeTypeName`, as
    /// `SelectorImpl.toString()` prints it (QL §9); `None` is Oak's `null`.
    fn node_type_name(&self, selector: usize) -> Option<&str>;
    /// `getExecutionPlan()`: the plan the selector keeps, `None` before it
    /// is prepared.
    fn execution_plan(&self, selector: usize) -> Option<Rc<SelectorExecutionPlan>>;
    /// `createFilter(true)`, made now from the selector's current state.
    ///
    /// # Errors
    ///
    /// What building the filter raises.
    fn create_filter(&self, selector: usize) -> Result<Filter, QueryError>;
}

/// The indexes a plan can name: the offered list
/// [`best_plan`](super::best_plan) was given (in the provider's order,
/// which [`ChosenIndex::Offered`] counts in), and traversal.
#[derive(Clone, Copy)]
pub(crate) struct PlanIndexes<'i, 'c> {
    /// The offered indexes.
    pub(crate) offered: &'i [&'i dyn QueryIndex],
    /// The query's context.
    pub(crate) cx: &'i QueryContext<'c>,
}

impl PlanIndexes<'_, '_> {
    /// `plan.getIndex()`.
    fn index(&self, chosen: ChosenIndex) -> &dyn QueryIndex {
        match chosen {
            ChosenIndex::Offered(position) => self.offered[position],
            ChosenIndex::Traversal => &TraversingIndex,
        }
    }
}

/// The one row of an `EXPLAIN`: the `plan` and `statement` values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExplainRow {
    /// `plan`.
    pub(crate) plan: JavaText,
    /// `statement`.
    pub(crate) statement: JavaText,
}

impl ExplainRow {
    /// The row's values in [`EXPLAIN_COLUMNS`] order
    /// (`PropertyValues.newString`).
    pub(crate) fn values(&self) -> Vec<Option<PropertyValue>> {
        vec![
            Some(text_value(self.plan.clone())),
            Some(text_value(self.statement.clone())),
        ]
    }
}

/// One `MEASURE` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MeasureRow {
    /// `selector`: [`MEASURE_QUERY_ROW`] or a selector name.
    pub(crate) selector: String,
    /// `scanCount`.
    pub(crate) scan_count: i64,
}

impl MeasureRow {
    /// The row's values in [`MEASURE_COLUMNS`] order
    /// (`PropertyValues.newString`, `newLong`).
    pub(crate) fn values(&self) -> Vec<Option<PropertyValue>> {
        vec![
            Some(string_value(&self.selector)),
            Some(PropertyValue::single(
                PropertyType::Long,
                Value::Long(self.scan_count),
            )),
        ]
    }
}

fn string_value(text: &str) -> PropertyValue {
    text_value(text.into())
}

fn text_value(text: JavaText) -> PropertyValue {
    PropertyValue::single(PropertyType::String, Value::String(text))
}

/// `AstElement.quote`: `[name]`, every `]` doubled.
fn quote(out: &mut JavaText, name: &str) {
    out.push_str("[");
    out.push_str(&name.replace(']', "]]"));
    out.push_str("]");
}

/// `AstElement.quoteJson`: `"name"`, every `"` doubled.
fn quote_json(out: &mut JavaText, name: &str) {
    out.push_str("\"");
    out.push_str(&name.replace('"', "\"\""));
    out.push_str("\"");
}

/// `SourceImpl.toString()`: a selector's `[nodeType] as [name]`, a join's
/// `<left> <joinType> <right> on <condition>`.
///
/// # Errors
///
/// [`write_selector_text`]'s `NullPointerException` for a `null` type
/// name.
pub(crate) fn source_text(
    tree: &JoinTree,
    source: Source,
    selectors: &dyn PlannedSelectors,
) -> Result<JavaText, QueryError> {
    let mut out = JavaText::new();
    write_source_text(&mut out, tree, source, selectors)?;
    Ok(out)
}

fn write_source_text(
    out: &mut JavaText,
    tree: &JoinTree,
    source: Source,
    selectors: &dyn PlannedSelectors,
) -> Result<(), QueryError> {
    match source {
        Source::Selector(selector) => write_selector_text(out, selector, selectors),
        Source::Join(join) => {
            let node = &tree.joins[join];
            write_source_text(out, tree, node.left, selectors)?;
            out.push_str(" ");
            out.push_str(&node.join_type.to_string());
            out.push_str(" ");
            write_source_text(out, tree, node.right, selectors)?;
            out.push_str(" on ");
            out.push_str(&node.condition.to_string());
            Ok(())
        }
    }
}

/// The image's helpful message for `quote(null)`: `AstElement.quote`
/// calls `pathOrName.replaceAll("]", "]]")` (probed,
/// `tests/fixtures/query-review-1375-f7b/out/types.tsv`).
pub(crate) const QUOTE_NULL_MESSAGE: &str =
    "Cannot invoke \"String.replaceAll(String, String)\" because \"pathOrName\" is null";

/// `SelectorImpl.toString()`: `quote(nodeTypeName) + " as " +
/// quote(selectorName)`.
///
/// # Errors
///
/// A `null` type name (a type node without a single-`NAME`
/// `jcr:nodeTypeName`, task 1375's F7b) is `quote(null)`'s
/// `NullPointerException`: every plan text of such a selector fails, in
/// `getRows()`, before any index describes its plan.
fn write_selector_text(
    out: &mut JavaText,
    selector: usize,
    selectors: &dyn PlannedSelectors,
) -> Result<(), QueryError> {
    let Some(node_type_name) = selectors.node_type_name(selector) else {
        return Err(QueryError::new(NULL_POINTER_EXCEPTION, QUOTE_NULL_MESSAGE));
    };
    quote(out, node_type_name);
    out.push_str(" as ");
    quote(out, selectors.selector_name(selector));
    Ok(())
}

/// The plan of a simple index for the selector's filter as it is now
/// (`createFilter(true)`): the one plan its `plans` gives, which carries
/// `getCost` and describes as `getPlan` (module docs, *Simple indexes*).
fn fresh_simple_plan(
    index: &dyn QueryIndex,
    selector: usize,
    selectors: &dyn PlannedSelectors,
    indexes: &PlanIndexes<'_, '_>,
) -> Result<Option<crate::query::model::index_api::IndexPlan>, QueryError> {
    let filter = selectors.create_filter(selector)?;
    Ok(index.plans(&filter, &[], indexes.cx)?.into_iter().next())
}

/// `SourceImpl.getPlan(rootState)` (QE §10.1, QL §12.5): a selector's
/// `[nodeType] as [name] /* <index plan> */`, a join's `<left plan>
/// <joinType> <right plan> on <condition>`.
///
/// # Errors
///
/// What an index raises while describing its plan, or building a
/// selector's filter raises.
pub(crate) fn source_plan(
    tree: &JoinTree,
    source: Source,
    selectors: &dyn PlannedSelectors,
    indexes: &PlanIndexes<'_, '_>,
) -> Result<JavaText, QueryError> {
    let mut out = JavaText::new();
    write_source_plan(&mut out, tree, source, selectors, indexes)?;
    Ok(out)
}

fn write_source_plan(
    out: &mut JavaText,
    tree: &JoinTree,
    source: Source,
    selectors: &dyn PlannedSelectors,
    indexes: &PlanIndexes<'_, '_>,
) -> Result<(), QueryError> {
    match source {
        Source::Selector(selector) => write_selector_plan(out, selector, selectors, indexes),
        Source::Join(join) => {
            let node = &tree.joins[join];
            write_source_plan(out, tree, node.left, selectors, indexes)?;
            out.push_str(" ");
            out.push_str(&node.join_type.to_string());
            out.push_str(" ");
            write_source_plan(out, tree, node.right, selectors, indexes)?;
            out.push_str(" on ");
            out.push_str(&node.condition.to_string());
            Ok(())
        }
    }
}

/// `SelectorImpl.getPlan(rootState)`: an advanced index's
/// `getPlanDescription` of the kept plan, a simple index's `getPlan` of
/// `createFilter(true)`, or `no-index\n` before a plan; the selector
/// constraints are not printed (Oak keeps that code commented out).
fn write_selector_plan(
    out: &mut JavaText,
    selector: usize,
    selectors: &dyn PlannedSelectors,
    indexes: &PlanIndexes<'_, '_>,
) -> Result<(), QueryError> {
    write_selector_text(out, selector, selectors)?;
    out.push_str(" /* ");
    match selectors.execution_plan(selector) {
        None => out.push_str("no-index\n"),
        Some(plan) => {
            let index = indexes.index(plan.index);
            if plan.is_advanced() {
                out.push_text(&index.plan_description(&plan.plan, indexes.cx)?);
            } else {
                let fresh = fresh_simple_plan(index, selector, selectors, indexes)?;
                let fresh = fresh.as_ref().unwrap_or(&plan.plan);
                out.push_text(&index.plan_description(fresh, indexes.cx)?);
            }
        }
    }
    out.push_str(" */");
    Ok(())
}

/// `SourceImpl.getIndexCostInfo(rootState)` (QE §10.1): a selector's
/// `"<name>": { perEntry: <d>, perExecution: <d>, count: <long> }` for an
/// advanced plan or `"<name>": <getCost>` for a simple one; a join's
/// `toString()` then `{ <left>, <right> }`.
///
/// # Errors
///
/// What a simple index raises while costing, or building a selector's
/// filter raises.
pub(crate) fn index_cost_info(
    tree: &JoinTree,
    source: Source,
    selectors: &dyn PlannedSelectors,
    indexes: &PlanIndexes<'_, '_>,
) -> Result<JavaText, QueryError> {
    let mut out = JavaText::new();
    write_index_cost_info(&mut out, tree, source, selectors, indexes)?;
    Ok(out)
}

fn write_index_cost_info(
    out: &mut JavaText,
    tree: &JoinTree,
    source: Source,
    selectors: &dyn PlannedSelectors,
    indexes: &PlanIndexes<'_, '_>,
) -> Result<(), QueryError> {
    match source {
        Source::Selector(selector) => {
            quote_json(out, selectors.selector_name(selector));
            out.push_str(": ");
            let Some(plan) = selectors.execution_plan(selector) else {
                return Ok(());
            };
            let index = indexes.index(plan.index);
            if plan.is_advanced() {
                let plan = &plan.plan;
                out.push_str("{ perEntry: ");
                out.push_str(&double_to_string(plan.cost_per_entry));
                out.push_str(", perExecution: ");
                out.push_str(&double_to_string(plan.cost_per_execution));
                out.push_str(", count: ");
                out.push_str(&plan.estimated_entry_count.to_string());
                out.push_str(" }");
            } else {
                let fresh = fresh_simple_plan(index, selector, selectors, indexes)?;
                out.push_str(&index.cost_info(fresh.as_ref().unwrap_or(&plan.plan)));
            }
            Ok(())
        }
        Source::Join(join) => {
            write_source_text(out, tree, source, selectors)?;
            let node = &tree.joins[join];
            out.push_str("{ ");
            write_index_cost_info(out, tree, node.left, selectors, indexes)?;
            out.push_str(", ");
            write_index_cost_info(out, tree, node.right, selectors, indexes)?;
            out.push_str(" }");
            Ok(())
        }
    }
}

/// `QueryImpl.getPlan()`: the plan of the prepared source.
///
/// # Errors
///
/// As [`source_plan`].
pub(crate) fn query_plan(
    tree: &JoinTree,
    selectors: &dyn PlannedSelectors,
    indexes: &PlanIndexes<'_, '_>,
) -> Result<JavaText, QueryError> {
    source_plan(tree, tree.root, selectors, indexes)
}

/// `UnionQueryImpl.getPlan()`: `<left plan> union [all ]<right plan>`,
/// each side a query's [`query_plan`] or a union's own (QE §10.2).
pub(crate) fn union_plan(left: &JavaText, all: bool, right: &JavaText) -> JavaText {
    let mut out = left.clone();
    out.push_str(" union ");
    if all {
        out.push_str("all ");
    }
    out.push_text(right);
    out
}

/// `statement.replaceFirst("(?i)\\bexplain\\s+", "")`: the statement the
/// `statement` column shows, the first `explain` keyword removed
/// (`EXPLAIN MEASURE SELECT …` gives `MEASURE SELECT …`).
///
/// # Errors
///
/// A refusal where froe's regular expressions refuse a match whose
/// outcome in Java depends on its stack; none is known for this pattern.
pub(crate) fn explained_statement(statement: &str) -> Result<JavaText, QueryError> {
    let pattern = Pattern::compile(EXPLAIN_KEYWORD).map_err(|error| regex_failure(&error))?;
    let units: Vec<u16> = statement.encode_utf16().collect();
    let replaced = pattern
        .matcher(&units)
        .replace_first(&[])
        .map_err(|error| regex_failure(&error))?;
    Ok(JavaText::from_units(&replaced))
}

fn regex_failure(error: &RegexError) -> QueryError {
    QueryError::refused(STACK_DEPTH_RULE, error.to_string())
}

/// `QueryImpl.getRows()` under `EXPLAIN` (QE §10.1): the plan, with
/// `MEASURE` followed by ` cost: { <getIndexCostInfo()> }`, and the
/// statement without its `explain` keyword.
///
/// # Errors
///
/// As [`source_plan`], [`index_cost_info`] and [`explained_statement`].
pub(crate) fn explain_query(
    tree: &JoinTree,
    selectors: &dyn PlannedSelectors,
    indexes: &PlanIndexes<'_, '_>,
    measure: bool,
    statement: &str,
) -> Result<ExplainRow, QueryError> {
    let mut plan = query_plan(tree, selectors, indexes)?;
    if measure {
        plan.push_str(" cost: { ");
        plan.push_text(&index_cost_info(tree, tree.root, selectors, indexes)?);
        plan.push_str(" }");
    }
    Ok(ExplainRow {
        plan,
        statement: explained_statement(statement)?,
    })
}

/// `UnionQueryImpl.getRows()` under `EXPLAIN` (QE §10.2): the union's
/// [`union_plan`] with no cost even under `MEASURE`, and the left query's
/// statement without its `explain` keyword.
///
/// # Errors
///
/// As [`explained_statement`].
pub(crate) fn explain_union(
    union_plan_text: JavaText,
    left_statement: &str,
) -> Result<ExplainRow, QueryError> {
    Ok(ExplainRow {
        plan: union_plan_text,
        statement: explained_statement(left_statement)?,
    })
}

/// What a `MEASURE` reports once the query has run to its end: the
/// `RowIterator` read count and `getSelectorScanCount()`.
#[derive(Debug, Clone)]
pub(crate) struct Measure {
    /// `getReadCount()`: the rows that passed the constraint (QE §10.3).
    pub(crate) read_count: i64,
    /// `getSelectorScanCount()`: a `HashMap<String, Long>`.
    scan_counts: JavaHashMap<i64>,
}

impl Measure {
    /// `QueryImpl`'s measuring iterator: `read_count` and, for each
    /// selector in `QueryImpl.selectors` order, `put(name, scanCount)`
    /// into a `new HashMap<>()` — each selector's count is every row its
    /// cursor gave (`SelectorImpl.scanCount`, QL §12.5).
    pub(crate) fn query<'a>(
        read_count: i64,
        scan_counts: impl IntoIterator<Item = (&'a str, i64)>,
    ) -> Self {
        let mut map = JavaHashMap::new();
        for (name, count) in scan_counts {
            map.insert(name.to_owned(), count);
        }
        Self {
            read_count,
            scan_counts: map,
        }
    }

    /// `UnionQueryImpl`'s measuring iterator (QE §10.3): the read counts
    /// added, and the scan counts `new HashMap<>(left)` with each of the
    /// right's (in its order) added to a name already there or put.
    /// `Long` addition wraps.
    #[must_use]
    pub(crate) fn union(left: &Self, right: &Self) -> Self {
        let mut map = left.scan_counts.copy_with(|count| *count);
        for (name, count) in right.scan_counts.iter() {
            let sum = map
                .get(name)
                .map_or(*count, |existing| count.wrapping_add(*existing));
            map.insert(name.to_owned(), sum);
        }
        Self {
            read_count: left.read_count.wrapping_add(right.read_count),
            scan_counts: map,
        }
    }

    /// The rows: `query` with the read count, then one per selector in
    /// the map's iteration order.
    pub(crate) fn rows(&self) -> Vec<MeasureRow> {
        let mut rows = Vec::with_capacity(self.scan_counts.iter().count() + 1);
        rows.push(MeasureRow {
            selector: MEASURE_QUERY_ROW.to_owned(),
            scan_count: self.read_count,
        });
        rows.extend(self.scan_counts.iter().map(|(name, count)| MeasureRow {
            selector: name.to_owned(),
            scan_count: *count,
        }));
        rows
    }
}

#[cfg(test)]
#[path = "explain_tests.rs"]
mod tests;
