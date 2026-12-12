//! The selectors of one query: `SelectorImpl` with its plan, pushed-down
//! constraints, join conditions, outer-join flags and cursor (QE §4.1–§4.5).
//!
//! Ports `oak-core` `query/ast/SelectorImpl.java` of Apache Jackrabbit Oak
//! 1.90.0 (read at the tag): `prepare`, `unprepare`, `pushDown`,
//! `addJoinCondition`, `createFilter`, `execute`, `next` with its
//! existence, type, selector-constraint and join-condition checks, and
//! `getScanCount`. The source tree ([`JoinTree`](crate::query::engine::selection::join::JoinTree))
//! drives them through [`Selectors`], the plan texts through
//! [`PlannedSelectors`].

use std::rc::Rc;

use crate::query::QueryError;
use crate::query::engine::evaluate::joins::JoinFilter;
use crate::query::engine::evaluate::operands::{RowNodes, is_hidden_path};
use crate::query::engine::evaluate::{Evaluator, joins::join_push_down};
use crate::query::engine::selection::explain::PlannedSelectors;
use crate::query::engine::selection::join::{Selectors, apply_join_restrictions};
use crate::query::engine::selection::row::{SelectorRow, StoreRow};

use super::kinds::KindedRow;
use crate::query::engine::selection::{
    ChosenIndex, SelectorExecutionPlan, best_plan, max_entry_count, sort_order,
};
use crate::query::indexes::traversal::TraversingIndex;
use crate::query::model::ast::{
    Column, Constraint, JoinCondition, Ordering, QueryOptions, Selector,
};
use crate::query::model::filter::Filter;
use crate::query::model::index_api::{Cursor, QueryContext, QueryIndex};
use crate::query::model::settings::Settings;
use crate::query::model::values::conversion::{BinaryContent, OakPathMapper};
use crate::query::model::values::{PropertyValue, Value};

use super::restrict::{Pushed, Restrictor};

/// What every selector of a statement reads: the store, the offered
/// indexes, the binaries and the session's name mapper.
pub(super) struct Env<'e, 'a> {
    /// The query's context.
    pub(super) cx: &'e QueryContext<'a>,
    /// The offered indexes, in the provider's order.
    pub(super) indexes: &'e [&'e dyn QueryIndex],
    /// The store's binaries.
    pub(super) binaries: &'e dyn BinaryContent,
    /// `query.getNamePathMapper()`.
    pub(super) mapper: &'e dyn OakPathMapper,
}

impl Env<'_, '_> {
    /// The image's settings.
    pub(super) fn settings(&self) -> &Settings {
        self.cx.settings
    }

    /// `plan.getIndex()`.
    fn index(&self, chosen: ChosenIndex) -> &dyn QueryIndex {
        match chosen {
            ChosenIndex::Offered(position) => self.indexes[position],
            ChosenIndex::Traversal => &TraversingIndex,
        }
    }
}

/// One `SelectorImpl`.
struct SelectorState<'a> {
    /// The parsed selector: its name, type and type sets.
    ast: Selector,
    /// `plan`.
    plan: Option<Rc<SelectorExecutionPlan>>,
    /// `selectorConstraints`: what was pushed down.
    pushed: Vec<Pushed>,
    /// `isParent`.
    is_parent: bool,
    /// `joinCondition`: the condition of the join this selector is the
    /// right-hand side of.
    join_condition: Option<JoinCondition>,
    /// `allJoinConditions`.
    all_join_conditions: Vec<JoinCondition>,
    /// `outerJoinLeftHandSide`.
    outer_left: bool,
    /// `outerJoinRightHandSide`.
    outer_right: bool,
    /// `cursor`; `None` before `execute` and after the end.
    cursor: Option<Box<dyn Cursor + 'a>>,
    /// `scanCount`: every row the cursors gave.
    scan_count: i64,
}

/// What a query knows that its selectors read.
pub(super) struct QueryParts {
    /// [`Initialised::same_node_bound_elsewhere`](crate::query::engine::normalise::Initialised).
    pub(super) same_node_bound_elsewhere: bool,
    /// `getStatement()`.
    pub(super) statement: String,
    /// `queryOptions`.
    pub(super) options: QueryOptions,
    /// `columns`.
    pub(super) columns: Vec<Column>,
    /// `constraint`, simplified.
    pub(super) constraint: Option<Constraint>,
    /// `orderings`.
    pub(super) orderings: Vec<Ordering>,
    /// `limit` as `executeQuery` set it.
    pub(super) limit: Option<i64>,
    /// `offset` as `executeQuery` set it.
    pub(super) offset: Option<i64>,
}

/// The selectors of one query, in `QueryImpl.selectors` order.
pub(super) struct QuerySelectors<'e, 'a> {
    env: &'e Env<'e, 'a>,
    /// The selector names.
    pub(super) names: Vec<String>,
    /// The bind values.
    pub(super) bindings: Vec<(String, PropertyValue)>,
    /// The query.
    pub(super) parts: QueryParts,
    states: Vec<SelectorState<'a>>,
    /// Each selector's current row.
    pub(super) rows: Vec<SelectorRow>,
    /// Whether each selector's index is a `NativeQueryIndex`; whether it
    /// is a `FulltextQueryIndex` is `rows[selector].full_text_index`.
    native_query_index: Vec<bool>,
    /// The query's `potentiallySlowTraversalQuery`.
    potentially_slow: bool,
}

impl<'e, 'a> QuerySelectors<'e, 'a> {
    /// The selectors `selectors`, named `names` (the same order).
    pub(super) fn new(
        env: &'e Env<'e, 'a>,
        selectors: Vec<Selector>,
        bindings: Vec<(String, PropertyValue)>,
        parts: QueryParts,
    ) -> Self {
        let names = selectors
            .iter()
            .map(|selector| selector.selector_name.clone())
            .collect();
        let rows = vec![SelectorRow::default(); selectors.len()];
        let native_query_index = vec![false; selectors.len()];
        let states = selectors
            .into_iter()
            .map(|ast| SelectorState {
                ast,
                plan: None,
                pushed: Vec::new(),
                is_parent: false,
                join_condition: None,
                all_join_conditions: Vec::new(),
                outer_left: false,
                outer_right: false,
                cursor: None,
                scan_count: 0,
            })
            .collect();
        Self {
            env,
            names,
            bindings,
            parts,
            states,
            rows,
            native_query_index,
            potentially_slow: false,
        }
    }

    /// The query's evaluator.
    pub(super) fn evaluator(&self) -> Evaluator<'_> {
        Evaluator {
            selectors: &self.names,
            bindings: &self.bindings,
            settings: self.env.settings(),
            binaries: self.env.binaries,
            mapper: self.env.mapper,
        }
    }

    /// The selectors' current rows over the store, with the kind of each
    /// selector's index.
    pub(super) fn with_row<T>(
        &self,
        work: impl FnOnce(&Evaluator<'_>, &KindedRow<'_, '_, '_>) -> T,
    ) -> T {
        let evaluator = self.evaluator();
        let row = StoreRow {
            evaluator: &evaluator,
            root: self.env.cx.root,
            node_types: self.env.cx.node_types,
            selectors: &self.rows,
        };
        work(
            &evaluator,
            &KindedRow {
                row: &row,
                native: &self.native_query_index,
            },
        )
    }

    /// `getScanCount()` of each selector, in `selectors` order.
    pub(super) fn scan_counts(&self) -> impl Iterator<Item = (&str, i64)> {
        self.names
            .iter()
            .zip(&self.states)
            .map(|(name, state)| (name.as_str(), state.scan_count))
    }

    /// The kept plan of `selector`.
    pub(super) fn plan(&self, selector: usize) -> Option<&Rc<SelectorExecutionPlan>> {
        self.states[selector].plan.as_ref()
    }

    /// The outer-join right-hand-side flags, in `selectors` order.
    fn outer_right(&self) -> Vec<bool> {
        self.states.iter().map(|state| state.outer_right).collect()
    }

    /// `pushDown()`.
    fn push_down(&mut self, selector: usize) -> Result<(), QueryError> {
        let name = self.names[selector].clone();
        let mut pushed = Vec::new();
        {
            let outer_right = self.outer_right();
            let restrictor = Restrictor {
                evaluator: self.evaluator(),
                outer_right: &outer_right,
            };
            if let Some(constraint) = &self.parts.constraint {
                restrictor.push_down(constraint, &name, &mut pushed)?;
            }
            let state = &self.states[selector];
            if !state.outer_left && !state.outer_right {
                for condition in &state.all_join_conditions {
                    if let Some(constraint) = join_push_down(condition, &name) {
                        restrictor.push_down(&constraint, &name, &mut pushed)?;
                    }
                }
            }
        }
        self.states[selector].pushed.extend(pushed);
        Ok(())
    }

    /// `createFilter(preparing)` (QE §4.2): the join condition's
    /// restrictions, the columns', the query constraint's with its
    /// full-text condition, the pushed-down constraints', then the
    /// options'.
    ///
    /// # Errors
    ///
    /// What a restriction raises.
    pub(super) fn create_filter(
        &self,
        selector: usize,
        preparing: bool,
    ) -> Result<Filter, QueryError> {
        let state = &self.states[selector];
        let name = &self.names[selector];
        let binaries = self.env.binaries;
        let mut filter = Filter::new(
            &state.ast,
            self.parts.statement.clone(),
            self.parts.options.clone(),
        );
        filter.preparing = preparing;
        let bound_here = |condition: &JoinCondition| {
            !(self.parts.same_node_bound_elsewhere
                && matches!(condition, JoinCondition::SameNode { .. }))
        };
        // An `ISSAMENODE` bound to another query's selectors restricts
        // nothing: their `currentPath()` is null and none is prepared.
        if let Some(condition) = state.join_condition.as_ref().filter(|c| bound_here(c)) {
            let prepared = |other: &str| {
                self.names
                    .iter()
                    .position(|known| known == other)
                    .is_some_and(|at| self.states[at].plan.is_some())
            };
            let join_filter = JoinFilter {
                selector_name: name,
                preparing,
                prepared: &prepared,
            };
            let restrictions = self.with_row(|evaluator, row| {
                evaluator.join_restrictions(condition, &join_filter, row)
            })?;
            apply_join_restrictions(&mut filter, restrictions, binaries)?;
        }
        filter.restrict_columns(&self.parts.columns)?;
        let outer_right = self.outer_right();
        let restrictor = Restrictor {
            evaluator: self.evaluator(),
            outer_right: &outer_right,
        };
        if let Some(constraint) = &self.parts.constraint {
            restrictor.restrict(constraint, &mut filter)?;
            let full_text = restrictor.full_text_constraint(constraint, name)?;
            filter.set_full_text_constraint(full_text);
        }
        for pushed in &state.pushed {
            restrictor.restrict_pushed(pushed, &mut filter)?;
        }
        filter.restrict_options()?;
        Ok(filter)
    }

    /// `nextInternal()`'s existence check: `query.getTree(path).exists()`,
    /// a hidden path having no tree.
    fn exists(&self, path: &str) -> Result<bool, QueryError> {
        if is_hidden_path(path) {
            return Ok(false);
        }
        self.with_row(|_, row| row.node_exists(path))
    }

    /// `evaluateCurrentRow()`: a virtual row passes; otherwise the type
    /// match, each pushed constraint (a failing one that stops ends the
    /// cursor) and the join condition.
    fn evaluate_current_row(&mut self, selector: usize) -> Result<bool, QueryError> {
        let Some(row) = self.rows[selector].row.as_ref() else {
            return Ok(false);
        };
        if row.is_virtual {
            return Ok(true);
        }
        let path = row.path.clone();
        if !self.states[selector].ast.matches_all_types && !self.type_match(selector, &path)? {
            return Ok(false);
        }
        for at in 0..self.states[selector].pushed.len() {
            let (passes, stop) = self.with_row(|evaluator, row| {
                let constraint = &self.states[selector].pushed[at].constraint;
                if evaluator.evaluate(constraint, row)? {
                    Ok::<_, QueryError>((true, false))
                } else {
                    Ok((false, evaluator.evaluate_stop(constraint, row)?))
                }
            })?;
            if !passes {
                if stop {
                    self.states[selector].cursor = None;
                }
                return Ok(false);
            }
        }
        if let Some(condition) = &self.states[selector].join_condition {
            if let JoinCondition::SameNode { selector2_path, .. } = condition
                && self.parts.same_node_bound_elsewhere
            {
                return self.evaluator().evaluate_unbound_same_node(selector2_path);
            }
            return self.with_row(|evaluator, row| evaluator.evaluate_join(condition, row));
        }
        Ok(true)
    }

    /// `evaluateTypeMatch()`: the node exists and its primary type is one
    /// of `primaryTypes` or a mixin one of `mixinTypes`.
    fn type_match(&self, selector: usize, path: &str) -> Result<bool, QueryError> {
        if !self.exists(path)? {
            return Ok(false);
        }
        let ast = &self.states[selector].ast;
        self.with_row(|_, row| {
            if let Some(primary) = row.node_property(path, "jcr:primaryType")?
                && !primary.is_array
                && let Some(Value::String(name)) = primary.values.first()
                && name
                    .as_str()
                    .is_some_and(|name| ast.primary_types.contains(&name.to_owned()))
            {
                return Ok(true);
            }
            if let Some(mixins) = row.node_property(path, "jcr:mixinTypes")? {
                for mixin in &mixins.values {
                    if let Value::String(name) = mixin
                        && name
                            .as_str()
                            .is_some_and(|name| ast.mixin_types.contains(&name.to_owned()))
                    {
                        return Ok(true);
                    }
                }
            }
            Ok(false)
        })
    }
}

impl Selectors for QuerySelectors<'_, '_> {
    fn name(&self, selector: usize) -> &str {
        &self.names[selector]
    }

    fn prepare(&mut self, selector: usize) -> Result<Rc<SelectorExecutionPlan>, QueryError> {
        if let Some(plan) = &self.states[selector].plan {
            return Ok(Rc::clone(plan));
        }
        self.push_down(selector)?;
        let filter = self.create_filter(selector, true)?;
        let order = sort_order(
            &self.parts.orderings,
            &self.names[selector],
            &self.evaluator().names(),
        )?;
        let selection = best_plan(
            selector,
            self.env.indexes,
            &filter,
            order.as_deref(),
            max_entry_count(self.parts.offset, self.parts.limit),
            self.env.cx,
        )?;
        self.potentially_slow = selection.potentially_slow;
        let plan = Rc::new(selection.plan);
        self.states[selector].plan = Some(Rc::clone(&plan));
        Ok(plan)
    }

    fn prepare_with(
        &mut self,
        selector: usize,
        plan: Rc<SelectorExecutionPlan>,
    ) -> Result<(), QueryError> {
        self.push_down(selector)?;
        self.states[selector].plan = Some(plan);
        Ok(())
    }

    fn unprepare(&mut self, selector: usize) {
        let state = &mut self.states[selector];
        state.plan = None;
        state.pushed.clear();
        state.is_parent = false;
        state.join_condition = None;
        state.all_join_conditions.clear();
    }

    fn add_join_condition(&mut self, selector: usize, condition: &JoinCondition, for_this: bool) {
        let name = &self.names[selector];
        let is_parent = match condition {
            JoinCondition::ChildNode { parent, .. } => parent == name,
            JoinCondition::DescendantNode { ancestor, .. } => ancestor == name,
            JoinCondition::Equi { .. } | JoinCondition::SameNode { .. } => false,
        };
        let state = &mut self.states[selector];
        if for_this {
            state.join_condition = Some(condition.clone());
        }
        state.all_join_conditions.push(condition.clone());
        if is_parent {
            state.is_parent = true;
        }
    }

    fn set_outer_join(&mut self, selector: usize, left_hand_side: bool, right_hand_side: bool) {
        let state = &mut self.states[selector];
        state.outer_left = left_hand_side;
        state.outer_right = right_hand_side;
    }

    fn is_outer_join_right_hand_side(&self, selector: usize) -> bool {
        self.states[selector].outer_right
    }

    fn execute(&mut self, selector: usize) -> Result<(), QueryError> {
        let Some(plan) = self.states[selector].plan.clone() else {
            return Err(QueryError::new(
                crate::query::model::values::conversion::NULL_POINTER,
                "Cannot invoke \"org.apache.jackrabbit.oak.query.plan.SelectorExecutionPlan.\
                 getIndex()\" because \"this.plan\" is null",
            ));
        };
        let index = self.env.index(plan.index);
        let mut executing = plan.plan.clone();
        executing.filter = self.create_filter(selector, false)?;
        let cursor = index.query(&executing, self.env.cx)?;
        // `instanceof FulltextQueryIndex` / `NativeQueryIndex`: type tests,
        // not the index's name, so compatVersion 1's `aggregate lucene`
        // trusts its own full-text rows (and evaluating them on the node,
        // which fails without `fullTextComparisonWithoutIndex`, would also
        // stop the cursor through `evaluateStop`).
        self.rows[selector].full_text_index = index.is_full_text_query_index();
        self.native_query_index[selector] = index.is_native_query_index();
        self.states[selector].cursor = Some(cursor);
        Ok(())
    }

    fn next(&mut self, selector: usize) -> Result<bool, QueryError> {
        loop {
            let Some(cursor) = self.states[selector].cursor.as_mut() else {
                break;
            };
            let Some(row) = cursor.next_row()? else {
                break;
            };
            let state = &mut self.states[selector];
            state.scan_count = state.scan_count.wrapping_add(1);
            let is_parent = state.is_parent;
            let path = row.path.clone();
            let is_virtual = row.is_virtual;
            self.rows[selector].row = Some(row);
            if is_parent {
                // The parent of a join is not checked for existence.
            } else if is_virtual {
                return Ok(true);
            } else if !self.exists(&path)? {
                continue;
            }
            if self.evaluate_current_row(selector)? {
                return Ok(true);
            }
        }
        self.states[selector].cursor = None;
        self.rows[selector].row = None;
        Ok(false)
    }

    fn evaluate_join(&mut self, condition: &JoinCondition) -> Result<bool, QueryError> {
        self.with_row(|evaluator, row| evaluator.evaluate_join(condition, row))
    }

    fn potentially_slow(&self) -> bool {
        self.potentially_slow
    }
}

impl PlannedSelectors for QuerySelectors<'_, '_> {
    fn selector_name(&self, selector: usize) -> &str {
        &self.names[selector]
    }

    fn node_type_name(&self, selector: usize) -> &str {
        &self.states[selector].ast.node_type_name
    }

    fn execution_plan(&self, selector: usize) -> Option<Rc<SelectorExecutionPlan>> {
        self.states[selector].plan.clone()
    }

    fn create_filter(&self, selector: usize) -> Result<Filter, QueryError> {
        QuerySelectors::create_filter(self, selector, true)
    }
}
