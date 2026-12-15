//! The driver that runs a statement end to end: parsing and the statement
//! length limit, the settings of the pinned image, selectors and their
//! per-row work, the columns and values of each row, the read limit and
//! the query validator.
//!
//! QL §1–§2, §12.2 and §13, and QE §0–§4.5 specify it. Ports `oak-core`
//! `query/QueryEngineImpl.java` (`parseQuery`, `executeQuery`,
//! `prepareAndSelect`), `QueryImpl.java` (`prepare`, `getRows`,
//! `RowIterator`, `MeasuringIterator`) and `UnionQueryImpl.java`, and the
//! JCR layer's `oak-jcr` `jcr/query/QueryResultImpl.getRows`, of Apache
//! Jackrabbit Oak 1.90.0 (read at the tag).
//!
//! Children:
//!
//! * `selector` — `SelectorImpl`;
//! * `restrict` — what the constraints do to filters and selectors;
//! * `columns` — the columns and each row's values;
//! * `validator` — `QueryValidator`.
//!
//! # Phases
//!
//! Everything up to `prepareAndSelect` throws before the rows
//! ([`ErrorPhase::BeforeRows`](crate::query::ErrorPhase)); `getRows()` —
//! the plan text of an `EXPLAIN`, the first cursor, a sorted query's first
//! pull — and every row after it run while iterating, as the JCR caller
//! iterates the result.
//!
//! # The JCR caller's look-ahead
//!
//! `QueryResultImpl.getRows()` fetches the first row before returning the
//! iterator, and each `next()` hands over the row it holds and fetches the
//! following one. A row is therefore seen only once the row after it has
//! been fetched: when that fetch throws, the row before it is lost
//! (QE §6.1, the read limit). [`execute`] delivers rows the same way.

mod columns;
mod parse;
mod restrict;
mod selector;
mod shape;
mod validator;

#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use crate::query::engine::evaluate::{StoreBinaries, StoreMapper};
use crate::query::engine::normalise::Initialised;
use crate::query::engine::results::union::{Union as UnionParams, UnionSide, union_rows};
use crate::query::engine::results::{
    Peeked, ResultRow, RowColumns, RowList, RowOrder, RowStream, Rows, combined_filter,
};
use crate::query::engine::selection::explain::{
    EXPLAIN_COLUMNS, Measure, PlanIndexes, explain_query, explain_union, query_plan, union_plan,
};
use crate::query::engine::selection::join::{JoinTree, MAX_JOIN_PREPARE_STEPS, Prepared};
use crate::query::engine::selection::{can_sort_by_index, verify_not_potentially_slow};
use crate::query::language::sql2::{self, PARSE_EXCEPTION};
use crate::query::model::ast::{JavaString, Ordering, Query, Selector, Source, Statement};
use crate::query::model::index_api::{QueryContext, QueryIndex};
use crate::query::model::values::conversion::{ILLEGAL_ARGUMENT, Origin};
use crate::query::model::values::{JavaText, PropertyValue};
use crate::query::{QueryColumns, QueryError, QueryOutcome, QueryRequest, QueryRow, RowSink};

use columns::{DeliveredRow, RowOrigin, current_row, query_columns, row_columns, row_path};
use parse::parse_query;
use selector::{Env, QueryParts, QuerySelectors};
use shape::contains_unfiltered_full_text;

/// `java.io.IOException`: the sink could not take a row. The caller's
/// own failure, which it reports in place of this error.
const IO_EXCEPTION: &str = "java.io.IOException";
/// `java.lang.NullPointerException`.
const NULL_POINTER_EXCEPTION: &str = "java.lang.NullPointerException";
/// The image's helpful `NullPointerException` text for a variable left
/// unbound once another was bound (`convertMap`'s `value.getType()`).
const UNBOUND_VARIABLE: &str =
    "Cannot invoke \"javax.jcr.Value.getType()\" because \"value\" is null";
/// `QueryConstants.REP_FACET + "("`, the start of a facet column's name
/// (`FacetMerger.hasFacets`).
const FACET_COLUMN_PREFIX: &str = "rep:facet(";
/// Maximum cumulative selector prepare calls across all plans and union
/// branches in [`prepare_and_select`] (`R-query-heap`).
const MAX_TOTAL_PREPARE_STEPS: usize = 50_000;

/// Answers `request` over the store of `cx` with the offered `indexes`
/// (in the index provider's order), as `QueryManager.createQuery(…)
/// .execute()` and the iteration of its rows do for the JCR caller,
/// delivering the columns and rows to `sink`.
///
/// # Errors
///
/// The exception Oak raises, in its phase (module docs, *Phases*), or a
/// refusal.
pub(crate) fn execute(
    cx: &QueryContext<'_>,
    indexes: &[&dyn QueryIndex],
    request: &QueryRequest,
    sink: &mut dyn RowSink,
) -> Result<QueryOutcome, QueryError> {
    let binaries = StoreBinaries {
        provider: cx.provider,
    };
    let mapper = StoreMapper::new(cx.root)?;
    let env = Env {
        cx,
        indexes,
        binaries: &binaries,
        mapper: &mapper,
    };
    let statements = parse_query(&env, request)?;
    let mut plans = Vec::with_capacity(statements.len());
    let limit = actual(request.limit, &statements, |statement| match statement {
        (Statement::Query(query), _) => query.limit,
        (Statement::Union(union), _) => union.limit,
    })?
    .unwrap_or(i64::MAX);
    let offset = actual(request.offset, &statements, |statement| match statement {
        (Statement::Query(query), _) => query.offset,
        (Statement::Union(union), _) => union.offset,
    })?
    .unwrap_or(0);
    for (mut statement, initialised) in statements {
        sql2::set_limit(&mut statement, limit);
        sql2::set_offset(&mut statement, offset);
        let mut initialised = initialised.into_iter();
        plans.push(Plan::build(
            &env,
            statement,
            &mut initialised,
            &request.bindings,
        ));
    }
    let chosen = prepare_and_select(&env, plans)?;
    deliver(&env, chosen, sink)
}

/// The JCR caller's `bindValue` for each binding of `request`, in order
/// (task 1365; `oak-jcr` `QueryImpl.bindValue`, read from the image's
/// jar): the first call parses the statement
/// (`QueryManagerImpl.parse` → `QueryEngineImpl.getBindVariableNames`,
/// this module's `parse_query`), and a name the first query does not use
/// is `IllegalArgumentException("Variable name <name> is not a valid
/// variable in this query")`. Then `execute`: a variable no binding sets
/// is the `NullPointerException` of `QueryManagerImpl.convertMap` (with no
/// binding at all `parse()` never ran, the map is empty, and the engine's
/// own `Bind variable value not set` is raised later).
///
/// # Errors
///
/// Neither error passes through `executeQuery`'s mapping: a
/// `ParseException` is wrapped as `InvalidQueryException(e)` by `parse`
/// itself (the same text), and anything else — an
/// `IllegalArgumentException` included — reaches the caller unchanged,
/// which [`ErrorPhase::WhileIterating`](crate::query::ErrorPhase) stands
/// for here.
pub(crate) fn check_bind_names(
    cx: &QueryContext<'_>,
    indexes: &[&dyn QueryIndex],
    request: &QueryRequest,
) -> Result<(), QueryError> {
    let binaries = StoreBinaries {
        provider: cx.provider,
    };
    let mapper = StoreMapper::new(cx.root)?;
    let env = Env {
        cx,
        indexes,
        binaries: &binaries,
        mapper: &mapper,
    };
    let statements = parse_query(&env, request).map_err(|error| {
        if error.java_class == PARSE_EXCEPTION {
            error
        } else {
            error.while_iterating()
        }
    })?;
    // `getBindVariableNames` of the first query: a union's are both sides'.
    let names: std::collections::HashSet<&str> = statements
        .first()
        .into_iter()
        .flat_map(|(_, initialised)| initialised)
        .flat_map(|initialised| &initialised.bind_variable_names)
        .map(String::as_str)
        .collect();
    if let Some((name, _)) = request
        .bindings
        .iter()
        .find(|(name, _)| !names.contains(name.as_str()))
    {
        return Err(QueryError::new(
            ILLEGAL_ARGUMENT,
            format!("Variable name {name} is not a valid variable in this query"),
        )
        .while_iterating());
    }
    // `parse()` put every variable in `bindVariableMap` with `null`, so a
    // variable no `bindValue` set reaches `QueryManagerImpl.convertMap`'s
    // `PropertyStates.createProperty("", null)` first thing in `execute`:
    // the helpful `NullPointerException`, which nothing maps (probed,
    // `tests/fixtures/query-review-1375/`, `partial-*`).
    if names
        .iter()
        .any(|name| !request.bindings.iter().any(|(bound, _)| bound == name))
    {
        return Err(QueryError::new(NULL_POINTER_EXCEPTION, UNBOUND_VARIABLE));
    }
    Ok(())
}

/// `QueryEngineImpl.getValue`: the caller's value, refused when negative,
/// or the first query's own.
fn actual(
    given: Option<i64>,
    statements: &[(Statement, Vec<Initialised>)],
    own: impl Fn(&(Statement, Vec<Initialised>)) -> Option<i64>,
) -> Result<Option<i64>, QueryError> {
    match given {
        Some(value) if value < 0 => Err(QueryError::new(
            ILLEGAL_ARGUMENT,
            format!("Value may not be negative, is: {value}"),
        )),
        Some(value) => Ok(Some(value)),
        None => Ok(statements.iter().find_map(own)),
    }
}

/// A `QueryImpl` with its selectors and source.
#[allow(
    clippy::struct_excessive_bools,
    reason = "the flags are `QueryImpl`'s own fields, set independently"
)]
struct QueryRun<'e, 'a> {
    tree: JoinTree,
    selectors: QuerySelectors<'e, 'a>,
    distinct: bool,
    explain: bool,
    measure: bool,
    /// `OPTION(TRAVERSAL ...)`.
    traversal: crate::query::model::ast::Traversal,
    /// `toString()`.
    text: JavaText,
    distinct_columns: Vec<bool>,
    columns: Rc<RowColumns>,
    sorted_by_index: bool,
    prepared: Option<Prepared>,
    /// `RowIterator`: started, ended, and the rows it returned.
    started: bool,
    end: bool,
    read_count: i64,
}

/// A `Query`: one query or a union of two.
enum Plan<'e, 'a> {
    Query(Box<QueryRun<'e, 'a>>),
    Union(Box<UnionRun<'e, 'a>>),
}

/// A `UnionQueryImpl`.
struct UnionRun<'e, 'a> {
    left: Plan<'e, 'a>,
    right: Plan<'e, 'a>,
    all: bool,
    orderings: Vec<Ordering>,
    explain: bool,
    measure: bool,
    limit: Option<i64>,
    offset: Option<i64>,
}

/// The selectors of `source`, left before right.
fn source_selectors(source: &Source, out: &mut Vec<Selector>) {
    match source {
        Source::Selector(selector) => out.push(selector.clone()),
        Source::Join(join) => {
            source_selectors(&join.left, out);
            source_selectors(&join.right, out);
        }
    }
}

impl<'e, 'a> Plan<'e, 'a> {
    /// The plan of an initialised statement; `initialised` gives its
    /// queries' `init` results, left to right.
    fn build(
        env: &'e Env<'e, 'a>,
        statement: Statement,
        initialised: &mut impl Iterator<Item = Initialised>,
        bindings: &[(String, PropertyValue)],
    ) -> Self {
        match statement {
            Statement::Query(query) => {
                let init = initialised.next().unwrap_or_else(|| Initialised {
                    selector_names: Vec::new(),
                    bind_variable_names: Vec::new(),
                    distinct_columns: Vec::new(),
                    same_node_bound_elsewhere: false,
                });
                Self::Query(Box::new(QueryRun::new(env, query, init, bindings)))
            }
            Statement::Union(union) => {
                let union = *union;
                let left = Self::build(env, union.left, initialised, bindings);
                let right = Self::build(env, union.right, initialised, bindings);
                Self::Union(Box::new(UnionRun {
                    left,
                    right,
                    all: union.all,
                    orderings: union.orderings,
                    explain: union.explain,
                    measure: union.measure,
                    limit: union.limit,
                    offset: union.offset,
                }))
            }
        }
    }

    /// `prepare()`, bounded by a shared cumulative selector-prepare budget.
    fn prepare_with_budget(&mut self, budget: &mut usize) -> Result<(), QueryError> {
        match self {
            Self::Query(run) => run.prepare_with_budget(budget),
            Self::Union(union) => {
                union.left.prepare_with_budget(budget)?;
                union.right.prepare_with_budget(budget)
            }
        }
    }

    /// `getEstimatedCost()`: a union costs 10 more than its sides.
    fn cost(&self) -> f64 {
        match self {
            Self::Query(run) => run.prepared.map_or(f64::INFINITY, |prepared| prepared.cost),
            Self::Union(union) => 10.0 + union.left.cost() + union.right.cost(),
        }
    }

    /// `isPotentiallySlow()`.
    fn potentially_slow(&self) -> bool {
        match self {
            Self::Query(run) => run
                .prepared
                .is_some_and(|prepared| prepared.potentially_slow),
            Self::Union(union) => union.left.potentially_slow() || union.right.potentially_slow(),
        }
    }

    /// `verifyNotPotentiallySlow()`.
    fn verify(&self, env: &Env<'_, '_>) -> Result<(), QueryError> {
        match self {
            Self::Query(run) => verify_not_potentially_slow(
                run.prepared
                    .is_some_and(|prepared| prepared.potentially_slow),
                run.traversal,
                env.settings(),
                &run.selectors.parts.statement,
            ),
            Self::Union(union) => {
                union.left.verify(env)?;
                union.right.verify(env)
            }
        }
    }

    /// `containsUnfilteredFullTextCondition()`.
    fn contains_unfiltered_full_text(&self) -> bool {
        match self {
            Self::Query(run) => run
                .selectors
                .parts
                .constraint
                .as_ref()
                .is_some_and(contains_unfiltered_full_text),
            Self::Union(union) => {
                union.left.contains_unfiltered_full_text()
                    || union.right.contains_unfiltered_full_text()
            }
        }
    }

    /// `getColumns()` (a union's are its left side's) as Oak reports
    /// them, and `getSelectorNames()`.
    fn columns(&self) -> (&[crate::query::model::ast::Column], &[String]) {
        match self {
            Self::Query(run) => (&run.selectors.parts.columns, &run.selectors.names),
            Self::Union(union) => union.left.columns(),
        }
    }

    /// `getStatement()`: a query's text, a union's `toString()`.
    fn statement(&self) -> JavaText {
        match self {
            Self::Query(run) => run.selectors.parts.statement.clone(),
            Self::Union(_) => self.text(),
        }
    }

    /// `toString()`: the queries' AST texts.
    fn text(&self) -> JavaText {
        match self {
            Self::Query(run) => run.text.clone(),
            Self::Union(union) => {
                let mut text = union.left.text();
                text.push_str(" union ");
                if union.all {
                    text.push_str("all ");
                }
                text.push_text(&union.right.text());
                text.push_text(&order_by_text(&union.orderings));
                text
            }
        }
    }

    /// `getPlan()`.
    fn plan_text(&self, env: &Env<'_, '_>) -> Result<JavaText, QueryError> {
        match self {
            Self::Query(run) => run.plan_text(env),
            Self::Union(union) => Ok(union_plan(
                &union.left.plan_text(env)?,
                union.all,
                &union.right.plan_text(env)?,
            )),
        }
    }

    /// Where each row's paths are read, for every query of the plan.
    fn origins(&self, out: &mut Vec<RowOrigin>) {
        match self {
            Self::Query(run) => out.push(RowOrigin {
                columns: Rc::clone(&run.columns),
                selector_names: run.selectors.names.clone(),
                constraint: run.selectors.parts.constraint.clone(),
            }),
            Self::Union(union) => {
                union.left.origins(out);
                union.right.origins(out);
            }
        }
    }
}

/// ` order by <o>, …` of a union's `toString()`.
fn order_by_text(orderings: &[Ordering]) -> JavaText {
    let mut text = JavaText::default();
    for (index, ordering) in orderings.iter().enumerate() {
        text.push_str(if index == 0 { " order by " } else { ", " });
        ordering.write_java(&mut text);
    }
    text
}

impl<'e, 'a> QueryRun<'e, 'a> {
    fn new(
        env: &'e Env<'e, 'a>,
        query: Query,
        init: Initialised,
        bindings: &[(String, PropertyValue)],
    ) -> Self {
        let text = query.java_text();
        let (tree, names) = JoinTree::from_ast(&query.source);
        let mut found = Vec::new();
        source_selectors(&query.source, &mut found);
        let mut by_name: HashMap<String, Selector> = HashMap::with_capacity(found.len());
        for selector in found {
            by_name
                .entry(selector.selector_name.clone())
                .or_insert(selector);
        }
        let selectors: Vec<Selector> = names
            .iter()
            .filter_map(|name| by_name.get(name).cloned())
            .collect();
        let columns = row_columns(&query.columns);
        let parts = QueryParts {
            same_node_bound_elsewhere: init.same_node_bound_elsewhere,
            statement: query.statement,
            options: query.options.clone(),
            columns: query.columns,
            constraint: query.constraint,
            orderings: query.orderings,
            limit: query.limit,
            offset: query.offset,
        };
        Self {
            tree,
            selectors: QuerySelectors::new(env, selectors, bindings.to_vec(), parts),
            distinct: query.distinct,
            explain: query.explain,
            measure: query.measure,
            traversal: query.options.traversal,
            text,
            distinct_columns: init.distinct_columns,
            columns,
            sorted_by_index: false,
            prepared: None,
            started: false,
            end: false,
            read_count: 0,
        }
    }

    /// `QueryImpl.prepare()`: the source's plan once, then whether the
    /// index sorts the rows.
    fn prepare(&mut self) -> Result<(), QueryError> {
        let mut budget = MAX_JOIN_PREPARE_STEPS;
        self.prepare_with_budget(&mut budget)
    }

    /// `QueryImpl.prepare()` bounded by a shared cumulative selector-prepare
    /// budget (`budget` decremented by the actual steps spent).
    fn prepare_with_budget(&mut self, budget: &mut usize) -> Result<(), QueryError> {
        if self.prepared.is_some() {
            return Ok(());
        }
        let allowed = (*budget).min(MAX_JOIN_PREPARE_STEPS);
        let mut query_budget = allowed;
        let result = self
            .tree
            .prepare_query_with_budget(&mut self.selectors, &mut query_budget);
        let spent = allowed - query_budget;
        *budget = budget.saturating_sub(spent);
        let prepared = result?;
        self.prepared = Some(prepared);
        self.sorted_by_index = match self.selectors.plan(0) {
            Some(plan) if self.selectors.names.len() == 1 => can_sort_by_index(
                &self.selectors.parts.orderings,
                &self.selectors.names,
                plan,
                &self.selectors.evaluator().names(),
            )?,
            _ => false,
        };
        Ok(())
    }

    /// `QueryImpl.getPlan()`.
    fn plan_text(&self, env: &Env<'_, '_>) -> Result<JavaText, QueryError> {
        let indexes = PlanIndexes {
            offered: env.indexes,
            cx: env.cx,
        };
        query_plan(&self.tree, &self.selectors, &indexes)
    }

    /// One `RowIterator.fetchNext()`: the source executed on the first
    /// call, then its rows until one passes the constraint, or one fails
    /// it and stops the iteration.
    fn fetch_next(&mut self) -> Result<Option<ResultRow>, QueryError> {
        if self.end {
            return Ok(None);
        }
        let root = self.tree.root;
        if !self.started {
            self.tree.execute(root, &mut self.selectors)?;
            self.started = true;
        }
        loop {
            if !self.tree.next(root, &mut self.selectors)? {
                self.end = true;
                return Ok(None);
            }
            let Some(constraint) = self.selectors.parts.constraint.as_ref() else {
                return self.accept();
            };
            let (passes, stops) = self.selectors.with_row(|evaluator, row| {
                if evaluator.evaluate(constraint, row)? {
                    Ok::<_, QueryError>((true, false))
                } else {
                    Ok((false, evaluator.evaluate_stop(constraint, row)?))
                }
            })?;
            if passes {
                return self.accept();
            }
            if stops {
                self.end = true;
                return Ok(None);
            }
        }
    }

    /// `currentRow()`, counted.
    fn accept(&mut self) -> Result<Option<ResultRow>, QueryError> {
        let row = current_row(&self.selectors, &self.columns, &self.distinct_columns)?;
        self.read_count += 1;
        Ok(Some(row))
    }

    /// `MEASURE`'s counts.
    fn measure(&self) -> Measure {
        Measure::query(self.read_count, self.selectors.scan_counts())
    }
}

/// `RowIterator` over a shared query.
struct QueryRows<'e, 'a> {
    run: Rc<RefCell<QueryRun<'e, 'a>>>,
}

impl RowStream for QueryRows<'_, '_> {
    fn next_row(&mut self) -> Result<Option<ResultRow>, QueryError> {
        self.run.borrow_mut().fetch_next()
    }
}

/// Where `MEASURE` reads its counts once the rows are drained.
enum Measured<'e, 'a> {
    Query(Rc<RefCell<QueryRun<'e, 'a>>>),
    Union(Box<Measured<'e, 'a>>, Box<Measured<'e, 'a>>),
}

impl Measured<'_, '_> {
    fn measure(&self) -> Measure {
        match self {
            Self::Query(run) => run.borrow().measure(),
            Self::Union(left, right) => Measure::union(&left.measure(), &right.measure()),
        }
    }
}

/// `MeasuringIterator`: drains its rows at the first pull, then gives the
/// counts.
struct MeasureRows<'e, 'a> {
    source: Option<Rows<'e>>,
    measured: Measured<'e, 'a>,
    rows: Option<RowList>,
}

impl RowStream for MeasureRows<'_, '_> {
    fn next_row(&mut self) -> Result<Option<ResultRow>, QueryError> {
        if let Some(mut source) = self.source.take() {
            while source.next_row()?.is_some() {}
            let columns = Rc::new(RowColumns {
                names: crate::query::engine::selection::explain::MEASURE_COLUMNS
                    .iter()
                    .map(|&name| name.into())
                    .collect(),
            });
            let rows = self
                .measured
                .measure()
                .rows()
                .into_iter()
                .map(|row| {
                    let values = row.values();
                    ResultRow {
                        columns: Rc::clone(&columns),
                        paths: Vec::new(),
                        origins: vec![Origin::Memory; values.len()],
                        values,
                        distinct_values: None,
                        order_values: Vec::new(),
                    }
                })
                .collect();
            self.rows = Some(RowList::new(rows));
        }
        match &mut self.rows {
            Some(rows) => rows.next_row(),
            None => Ok(None),
        }
    }
}

/// `QueryEngineImpl.prepareAndSelect`: one query is prepared and verified;
/// of several, each is prepared and costed (an unfiltered full-text
/// condition costs infinity) and the strictly cheapest kept, verified
/// only when every one is potentially slow.
fn prepare_and_select<'e, 'a>(
    env: &Env<'_, '_>,
    mut plans: Vec<Plan<'e, 'a>>,
) -> Result<Plan<'e, 'a>, QueryError> {
    let mut budget = MAX_TOTAL_PREPARE_STEPS;
    if plans.len() == 1 {
        let mut plan = plans.remove(0);
        plan.prepare_with_budget(&mut budget)?;
        plan.verify(env)?;
        return Ok(plan);
    }
    let mut best: Option<usize> = None;
    let mut best_cost = f64::INFINITY;
    let mut potentially_slow = true;
    for (at, plan) in plans.iter_mut().enumerate() {
        plan.prepare_with_budget(&mut budget)?;
        if !plan.potentially_slow() {
            potentially_slow = false;
        }
        let cost = if plan.contains_unfiltered_full_text() {
            f64::INFINITY
        } else {
            plan.cost()
        };
        if best.is_none() || cost < best_cost {
            best = Some(at);
            best_cost = cost;
        }
    }
    let plan = plans.swap_remove(best.unwrap_or(0));
    if potentially_slow {
        plan.verify(env)?;
    }
    Ok(plan)
}

/// `getRows()`: the plan's rows (an `EXPLAIN` row, a `MEASURE`'s, or the
/// query's), and where `MEASURE` reads its counts.
#[allow(
    clippy::too_many_lines,
    reason = "`QueryImpl.getRows` and `UnionQueryImpl.getRows` side by side, as one dispatch"
)]
fn rows<'e, 'a>(
    env: &'e Env<'e, 'a>,
    plan: Plan<'e, 'a>,
    measure_wrapped: bool,
) -> Result<(Rows<'e>, Measured<'e, 'a>), QueryError> {
    let settings = env.settings();
    match plan {
        Plan::Query(mut run) => {
            run.prepare()?;
            if run.explain {
                let indexes = PlanIndexes {
                    offered: env.indexes,
                    cx: env.cx,
                };
                let explain = explain_query(
                    &run.tree,
                    &run.selectors,
                    &indexes,
                    run.measure,
                    &run.selectors.parts.statement,
                )?;
                let measured = Measured::Query(Rc::new(RefCell::new(*run)));
                return Ok((explain_rows(explain.values()), measured));
            }
            let order = (!run.sorted_by_index && !run.selectors.parts.orderings.is_empty())
                .then(|| descending(&run.selectors.parts.orderings));
            let (distinct, limit, offset, measure) = (
                run.distinct,
                run.selectors.parts.limit.unwrap_or(i64::MAX),
                run.selectors.parts.offset.unwrap_or(0),
                run.measure,
            );
            let shared = Rc::new(RefCell::new(*run));
            let source: Rows<'e> = Box::new(QueryRows {
                run: Rc::clone(&shared),
            });
            let forced = order.is_some();
            let mut rows = combined_filter(
                source,
                distinct,
                limit,
                offset,
                order.map(|flags| RowOrder::new(flags, env.binaries)),
                settings,
                env.binaries,
            );
            if forced {
                let mut peeked = Peeked::new(rows);
                peeked.has_next()?;
                rows = Box::new(peeked);
            }
            let measured = Measured::Query(shared);
            if measure && measure_wrapped {
                return Ok((
                    Box::new(MeasureRows {
                        source: Some(rows),
                        measured: Measured::Query(match &measured {
                            Measured::Query(run) => Rc::clone(run),
                            Measured::Union(..) => unreachable!("a query's own"),
                        }),
                        rows: None,
                    }),
                    measured,
                ));
            }
            Ok((rows, measured))
        }
        Plan::Union(union) => {
            let union = *union;
            if union.explain {
                let text = union_plan(
                    &union.left.plan_text(env)?,
                    union.all,
                    &union.right.plan_text(env)?,
                );
                let explain = explain_union(text, &union.left.statement())?;
                let measured = empty_measured(Plan::Union(Box::new(union)));
                return Ok((explain_rows(explain.values()), measured));
            }
            let (left_columns, _) = union.left.columns();
            let left_names: Vec<JavaText> = left_columns
                .iter()
                .map(|column| column.column_name.clone())
                .collect();
            let (right_columns, _) = union.right.columns();
            let right_names: Vec<JavaText> = right_columns
                .iter()
                .map(|column| column.column_name.clone())
                .collect();
            // `setMeasure` reaches both sides, so `left.getRows()` and
            // `right.getRows()` are measuring iterators. Without facet
            // columns the union reads their delegates, the plain rows;
            // with them `FacetMerger` reads the measuring iterators' own
            // rows, which have only MEASURE's columns, and fails on
            // `rep:facet(…)` (`Column not found`, wrapped by
            // `FacetResult`).
            let measured_sides = union.measure
                && left_names
                    .iter()
                    .any(|name| name.lossy().starts_with(FACET_COLUMN_PREFIX));
            let (left_rows, left_measured) = rows(env, union.left, measured_sides)?;
            let (right_rows, right_measured) = rows(env, union.right, measured_sides)?;
            let order_by = (!union.orderings.is_empty())
                .then(|| RowOrder::new(descending(&union.orderings), env.binaries));
            let merged = union_rows(
                UnionParams {
                    all: union.all,
                    order_by,
                    limit: union.limit,
                    offset: union.offset,
                },
                UnionSide {
                    column_names: left_names,
                    rows: left_rows,
                },
                UnionSide {
                    column_names: right_names,
                    rows: right_rows,
                },
                settings,
                env.binaries,
            )?;
            let measured = Measured::Union(Box::new(left_measured), Box::new(right_measured));
            if union.measure && measure_wrapped {
                let again = clone_measured(&measured);
                return Ok((
                    Box::new(MeasureRows {
                        source: Some(merged),
                        measured: again,
                        rows: None,
                    }),
                    measured,
                ));
            }
            Ok((merged, measured))
        }
    }
}

/// Another handle on the same counts.
fn clone_measured<'e, 'a>(measured: &Measured<'e, 'a>) -> Measured<'e, 'a> {
    match measured {
        Measured::Query(run) => Measured::Query(Rc::clone(run)),
        Measured::Union(left, right) => Measured::Union(
            Box::new(clone_measured(left)),
            Box::new(clone_measured(right)),
        ),
    }
}

/// Counts of a plan that is not run.
fn empty_measured<'e, 'a>(plan: Plan<'e, 'a>) -> Measured<'e, 'a> {
    match plan {
        Plan::Query(run) => Measured::Query(Rc::new(RefCell::new(*run))),
        Plan::Union(union) => Measured::Union(
            Box::new(empty_measured(union.left)),
            Box::new(empty_measured(union.right)),
        ),
    }
}

/// The orderings' `DESC` flags.
fn descending(orderings: &[Ordering]) -> Vec<bool> {
    orderings
        .iter()
        .map(|ordering| ordering.descending)
        .collect()
}

/// The one row of an `EXPLAIN`, without trees.
fn explain_rows<'e>(values: Vec<Option<PropertyValue>>) -> Rows<'e> {
    let columns = Rc::new(RowColumns {
        names: EXPLAIN_COLUMNS.iter().map(|&name| name.into()).collect(),
    });
    Box::new(RowList::new(vec![ResultRow {
        columns,
        paths: Vec::new(),
        origins: vec![Origin::Memory; values.len()],
        values,
        distinct_values: None,
        order_values: Vec::new(),
    }]))
}

/// The columns, then the rows as the JCR caller iterates them (module
/// docs, *The JCR caller's look-ahead*).
fn deliver<'e, 'a>(
    env: &'e Env<'e, 'a>,
    plan: Plan<'e, 'a>,
    sink: &mut dyn RowSink,
) -> Result<QueryOutcome, QueryError> {
    let (columns, selector_names) = plan.columns();
    let reported: QueryColumns = query_columns(columns, selector_names);
    let explained = matches!(&plan, Plan::Query(run) if run.explain || run.measure)
        || matches!(&plan, Plan::Union(union) if union.explain || union.measure);
    // `getRows()` swaps an EXPLAIN's or MEASURE's columns for its own,
    // whose selector is null: the JCR row then has no single path.
    let path_selector = (!explained && reported.column_selector_names.len() == 1)
        .then(|| reported.column_selector_names[0].clone());
    let mut origins = Vec::new();
    plan.origins(&mut origins);
    sink.columns(&reported)
        .map_err(|error| sink_failure(&error))?;
    let iterating = |error: QueryError| error.while_iterating();
    let (mut rows, _) = rows(env, plan, true).map_err(iterating)?;
    let mut delivered = 0;
    let mut current = rows.next_row().map_err(iterating)?;
    while let Some(row) = current {
        let following = rows.next_row().map_err(iterating)?;
        let out = QueryRow {
            path: row_path(&row, path_selector.as_deref(), &origins),
            values: row.values.clone(),
        };
        let values = DeliveredRow {
            row: &row,
            root: &env.cx.root,
            origins: &origins,
            settings: env.settings(),
        };
        sink.row_with_values(&out, &values)
            .map_err(|error| sink_failure(&error))?;
        delivered += 1;
        current = following;
    }
    Ok(QueryOutcome { rows: delivered })
}

/// The sink's own failure, which stops the run.
fn sink_failure(error: &std::io::Error) -> QueryError {
    QueryError::new(IO_EXCEPTION, error.to_string()).while_iterating()
}

#[cfg(test)]
mod r14_3_tests {
    use std::fmt::Write as _;
    use std::time::Instant;

    use crate::content::NodeState;
    use crate::query::indexes::type_registry::TypeRegistry;
    use crate::query::model::settings::Settings;
    use crate::query::{Language, QueryColumns, QueryOutcome, QueryRow};
    use crate::writer::content_edit::fixture::{standard_types, store};

    use super::*;

    struct NoopSink;

    impl RowSink for NoopSink {
        fn columns(&mut self, _: &QueryColumns) -> std::io::Result<()> {
            Ok(())
        }

        fn row(&mut self, _: &QueryRow) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn multi_selector_star_join_times_wide_or_union_refuses_within_max_total_prepare_steps() {
        // 20-selector star join: each union branch requires ~1,400 prepare steps
        // (well within MAX_JOIN_PREPARE_STEPS = 16,384), while 120 OR branches
        // exceed MAX_TOTAL_PREPARE_STEPS = 50,000 in prepare_and_select.
        let mut sql = String::from("SELECT s0.[jcr:path] FROM [nt:base] AS s0");
        for i in 1..20 {
            write!(sql, " INNER JOIN [nt:base] AS s{i} ON ISCHILDNODE(s{i}, s0)")
                .expect("string write");
        }
        sql.push_str(" WHERE ");
        for i in 0..120 {
            if i > 0 {
                sql.push_str(" OR ");
            }
            write!(sql, "s0.[p{i}] = 1").expect("string write");
        }

        let outcome: Result<QueryOutcome, QueryError> = std::thread::Builder::new()
            .stack_size(crate::query::STACK_SIZE)
            .spawn(move || {
                let (segments, head) = store(&standard_types(), vec![]);
                let super_root = NodeState::new(&segments, head);
                let root = super_root.child_node("root").unwrap().unwrap();
                let registry = TypeRegistry::new(&root).unwrap();
                let settings = Settings::IMAGE;
                let cx = QueryContext {
                    provider: &segments,
                    root,
                    settings: &settings,
                    node_types: &registry,
                    data_store: None,
                };
                let request = QueryRequest {
                    statement: sql,
                    language: Language::Sql2,
                    no_literals: false,
                    limit: None,
                    offset: None,
                    bindings: Vec::new(),
                    data_store: None,
                };
                let mut sink = NoopSink;
                let started = Instant::now();
                let res = execute(&cx, &[], &request, &mut sink);
                assert!(
                    started.elapsed().as_secs_f64() < 15.0,
                    "multi-selector join * wide OR took {:?}",
                    started.elapsed()
                );
                res
            })
            .expect("spawn")
            .join()
            .expect("join");

        let err = outcome.expect_err("must refuse within MAX_TOTAL_PREPARE_STEPS");
        assert_eq!(err.refusal, Some("R-query-heap"));
    }
}
