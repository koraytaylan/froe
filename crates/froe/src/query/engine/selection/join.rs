//! The query's source as Oak holds it — selectors and `JoinImpl`s — its
//! preparation (the greedy inner-join order of `QueryImpl.prepare`,
//! QE §3.2) and its nested-loop execution with outer joins (QE §8.1).
//!
//! Ports `oak-core` `query/QueryImpl.java` (`prepare`, `buildJoin`) and
//! `query/ast/JoinImpl.java` of Apache Jackrabbit Oak 1.90.0 (read at the
//! tag), each cited at its site.
//!
//! Oak's selectors and joins are objects with state that the greedy
//! search prepares, unprepares and prepares again, and a selector's plan
//! depends on that state (the join conditions it was given, whether the
//! other side is prepared, its pushed-down constraints). The order of those
//! calls is reproduced exactly: the joins live in a [`JoinTree`] arena
//! (the greedy's trial joins share the partial result as Oak's do), and
//! the selectors behind the [`Selectors`] trait, which
//! `run-the-engine` (task 1338) implements with `SelectorImpl`.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::query::QueryError;
use crate::query::engine::evaluate::joins::JoinRestriction;
use crate::query::model::ast::{JoinCondition, JoinType, Source as AstSource};
use crate::query::model::filter::Filter;
use crate::query::model::values::conversion::{BinaryContent, ILLEGAL_ARGUMENT, NULL_POINTER};

use super::SelectorExecutionPlan;

/// The most inner-join selectors [`JoinTree::prepare_query`] accepts before
/// refusing (`R-query-heap`), bounding both greedy planning and join-tree
/// depth.
const MAX_INNER_JOIN_SELECTORS: usize = 64;

/// The most total selectors [`JoinTree::prepare_query`] accepts across inner
/// and outer joins before refusing (`R-query-heap`).
pub(crate) const MAX_JOIN_SELECTORS: usize = MAX_INNER_JOIN_SELECTORS;

/// Maximum cumulative selector prepare calls permitted within one
/// [`JoinTree::prepare_query`] call before refusing (`R-query-heap`).
pub(crate) const MAX_JOIN_PREPARE_STEPS: usize = 16_384;

/// The helpful `NullPointerException` of `QueryImpl.prepare` when no join
/// condition links the next source (QE §8.4: `a INNER JOIN b LEFT OUTER
/// JOIN c`).
const NO_JOIN_CONDITION: &str = "Cannot invoke \"org.apache.jackrabbit.oak.query.ast.SourceImpl.\
     prepare(org.apache.jackrabbit.oak.query.plan.ExecutionPlan)\" because \"best\" is null";

/// What the source tree needs of the query's selectors (`SelectorImpl`),
/// numbered in `QueryImpl.selectors` order. `run-the-engine` (task 1338)
/// implements it.
pub(crate) trait Selectors {
    /// `getSelectorName()`.
    fn name(&self, selector: usize) -> &str;
    /// `SelectorImpl.prepare()`: the selector's plan, kept by the
    /// selector; when it has none, `pushDown()` and then
    /// [`best_plan`](super::best_plan) over `createFilter(true)`, which
    /// also sets the query's [`potentially_slow`](Self::potentially_slow).
    ///
    /// # Errors
    ///
    /// What planning raises.
    fn prepare(&mut self, selector: usize) -> Result<Rc<SelectorExecutionPlan>, QueryError>;
    /// `SelectorImpl.prepare(plan)`: `pushDown()`, then keep `plan`.
    ///
    /// # Errors
    ///
    /// What the push-down raises.
    fn prepare_with(
        &mut self,
        selector: usize,
        plan: Rc<SelectorExecutionPlan>,
    ) -> Result<(), QueryError>;
    /// `unprepare()`: the plan, the pushed-down constraints, the join
    /// conditions and `isParent` cleared (the outer-join flags kept).
    fn unprepare(&mut self, selector: usize);
    /// `addJoinCondition(condition, forThisSelector)`.
    fn add_join_condition(
        &mut self,
        selector: usize,
        condition: &JoinCondition,
        for_this_selector: bool,
    );
    /// `setOuterJoin(outerJoinLeftHandSide, outerJoinRightHandSide)`.
    fn set_outer_join(&mut self, selector: usize, left_hand_side: bool, right_hand_side: bool);
    /// `isOuterJoinRightHandSide()`.
    fn is_outer_join_right_hand_side(&self, selector: usize) -> bool;
    /// `execute(rootState)`: a fresh cursor over `createFilter(false)`.
    ///
    /// # Errors
    ///
    /// What the index raises when it opens the cursor.
    fn execute(&mut self, selector: usize) -> Result<(), QueryError>;
    /// `next()`: the selector's next accepted row (QE §4.5); `false` at the
    /// end, after which its current row is null.
    ///
    /// # Errors
    ///
    /// What the cursor or the row checks raise.
    fn next(&mut self, selector: usize) -> Result<bool, QueryError>;
    /// `joinCondition.evaluate()` over the selectors' current rows.
    ///
    /// # Errors
    ///
    /// What the evaluation raises.
    fn evaluate_join(&mut self, condition: &JoinCondition) -> Result<bool, QueryError>;
    /// The query's `potentiallySlowTraversalQuery`, as the last plan made
    /// left it (QE §5.5).
    fn potentially_slow(&self) -> bool;
}

/// A `SourceImpl`: a selector (by number) or a join of the arena.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    /// A `SelectorImpl`.
    Selector(usize),
    /// A `JoinImpl`, by its position in [`JoinTree::joins`].
    Join(usize),
}

/// `ExecutionPlan`: a selector's or a join's.
#[derive(Clone)]
pub(crate) enum ExecutionPlan {
    /// `SelectorExecutionPlan`.
    Selector(Rc<SelectorExecutionPlan>),
    /// `JoinExecutionPlan`.
    Join(Rc<JoinPlan>),
}

impl ExecutionPlan {
    /// `getEstimatedCost()`.
    pub(crate) fn cost(&self) -> f64 {
        match self {
            Self::Selector(plan) => plan.cost,
            Self::Join(plan) => plan.cost,
        }
    }
}

/// `JoinExecutionPlan`.
pub(crate) struct JoinPlan {
    /// The join it was made for.
    pub(crate) join: usize,
    /// `getLeftPlan()`.
    pub(crate) left: ExecutionPlan,
    /// `getRightPlan()`.
    pub(crate) right: ExecutionPlan,
    /// `left + 2 × right` (QE §3.2).
    pub(crate) cost: f64,
}

/// A `JoinImpl`.
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors `JoinImpl`'s iteration flags one to one"
)]
pub(crate) struct JoinNode {
    /// `getLeft()`.
    pub(crate) left: Source,
    /// `getRight()`.
    pub(crate) right: Source,
    /// `joinType`: `RIGHT_OUTER` until prepared, which swaps the sides and
    /// makes it `LEFT_OUTER` (QE §8.1).
    pub(crate) join_type: JoinType,
    /// `getJoinCondition()`.
    pub(crate) condition: JoinCondition,
    /// The plan while prepared.
    plan: Option<Rc<JoinPlan>>,
    left_need_execute: bool,
    right_need_execute: bool,
    left_need_next: bool,
    found_joined_row: bool,
    end: bool,
}

impl JoinNode {
    fn new(left: Source, right: Source, join_type: JoinType, condition: JoinCondition) -> Self {
        Self {
            left,
            right,
            join_type,
            condition,
            plan: None,
            left_need_execute: false,
            right_need_execute: false,
            left_need_next: false,
            found_joined_row: false,
            end: false,
        }
    }
}

/// What `QueryImpl.prepare()` leaves: `estimatedCost` and
/// `potentiallySlowTraversalQuery`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Prepared {
    /// `getEstimatedCost()`.
    pub(crate) cost: f64,
    /// `isPotentiallySlow()`: for a join of several inner sources, only if
    /// every trial of the greedy order was (QE §5.5).
    pub(crate) potentially_slow: bool,
}

/// The query's source: the joins (the statement's, and those the greedy
/// order builds) and the source the query runs.
pub(crate) struct JoinTree {
    /// Every `JoinImpl` made, by number.
    pub(crate) joins: Vec<JoinNode>,
    /// `QueryImpl.source`: the statement's, then the greedy order's.
    pub(crate) root: Source,
    /// What `prepare` answered, once it ran.
    prepared: Option<Prepared>,
}

impl JoinTree {
    /// The statement's source, with its selectors numbered in the order
    /// `QueryImpl.init`'s visitor meets them (left before right), which is
    /// `QueryImpl.selectors` order. Answers the tree and the selector
    /// names in that order.
    pub(crate) fn from_ast(source: &AstSource) -> (Self, Vec<String>) {
        let mut tree = Self {
            joins: Vec::new(),
            root: Source::Selector(0),
            prepared: None,
        };
        let mut names = Vec::new();
        tree.root = tree.add_ast(source, &mut names);
        (tree, names)
    }

    fn add_ast(&mut self, source: &AstSource, names: &mut Vec<String>) -> Source {
        match source {
            AstSource::Selector(selector) => {
                names.push(selector.selector_name.clone());
                Source::Selector(names.len() - 1)
            }
            AstSource::Join(join) => {
                let left = self.add_ast(&join.left, names);
                let right = self.add_ast(&join.right, names);
                self.push(JoinNode::new(
                    left,
                    right,
                    join.join_type,
                    join.condition.clone(),
                ))
            }
        }
    }

    fn push(&mut self, node: JoinNode) -> Source {
        self.joins.push(node);
        Source::Join(self.joins.len() - 1)
    }

    /// `getInnerJoinSelectors()`: an inner join's selectors on both sides,
    /// a left outer join's left side only, a right outer join's (not yet
    /// rewritten) right side only.
    pub(crate) fn inner_join_selectors(&self, source: Source) -> Vec<usize> {
        let mut list = Vec::new();
        let mut stack = vec![source];
        while let Some(current) = stack.pop() {
            match current {
                Source::Selector(selector) => list.push(selector),
                Source::Join(join) => {
                    let node = &self.joins[join];
                    match node.join_type {
                        JoinType::Inner => {
                            stack.push(node.right);
                            stack.push(node.left);
                        }
                        JoinType::LeftOuter => stack.push(node.left),
                        JoinType::RightOuter => stack.push(node.right),
                    }
                }
            }
        }
        list
    }

    /// Total selectors in `source`, across `Inner`, `LeftOuter`, and
    /// `RightOuter` joins.
    fn selector_count(&self, source: Source) -> usize {
        let mut count = 0;
        let mut stack = vec![source];
        while let Some(current) = stack.pop() {
            match current {
                Source::Selector(_) => count += 1,
                Source::Join(join) => {
                    let node = &self.joins[join];
                    stack.push(node.right);
                    stack.push(node.left);
                }
            }
        }
        count
    }

    /// `getInnerJoinConditions()`: an inner join's own condition, then its
    /// left side's and its right side's; nothing for an outer join.
    pub(crate) fn inner_join_conditions(&self, source: Source) -> Vec<JoinCondition> {
        let mut list = Vec::new();
        let mut stack = vec![source];
        while let Some(current) = stack.pop() {
            if let Source::Join(join) = current {
                let node = &self.joins[join];
                if node.join_type == JoinType::Inner {
                    list.push(node.condition.clone());
                    stack.push(node.right);
                    stack.push(node.left);
                }
            }
        }
        list
    }

    /// `QueryImpl.prepare()` (QE §3.2): one inner source is prepared as it
    /// is; several are joined greedily, each step taking the cheapest
    /// trial (ties to the earlier source), and the result replaces the
    /// source. Runs once; later calls answer the first result.
    ///
    /// # Errors
    ///
    /// What planning raises, `R-query-heap` when the inner-join or total join
    /// selector count exceeds [`MAX_INNER_JOIN_SELECTORS`] /
    /// [`MAX_JOIN_SELECTORS`], or the `NullPointerException` Oak throws when no
    /// join condition links a remaining source (QE §8.4).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn prepare_query(
        &mut self,
        selectors: &mut dyn Selectors,
    ) -> Result<Prepared, QueryError> {
        let mut budget = MAX_JOIN_PREPARE_STEPS;
        self.prepare_query_with_budget(selectors, &mut budget)
    }

    /// [`Self::prepare_query`] bounded by a caller-supplied selector-prepare
    /// `budget` (`R-query-heap` when exhausted).
    pub(crate) fn prepare_query_with_budget(
        &mut self,
        selectors: &mut dyn Selectors,
        budget: &mut usize,
    ) -> Result<Prepared, QueryError> {
        if let Some(prepared) = self.prepared {
            return Ok(prepared);
        }
        let mut sources = self.inner_join_selectors(self.root);
        if sources.len() > MAX_INNER_JOIN_SELECTORS {
            return Err(QueryError::refused(
                "R-query-heap",
                format!(
                    "inner join has {} selectors, exceeding limit of {MAX_INNER_JOIN_SELECTORS}",
                    sources.len()
                ),
            ));
        }
        let total = self.selector_count(self.root);
        if total > MAX_JOIN_SELECTORS {
            return Err(QueryError::refused(
                "R-query-heap",
                format!("join has {total} selectors, exceeding limit of {MAX_JOIN_SELECTORS}"),
            ));
        }
        if sources.len() <= 1 {
            let cost = self.prepare(self.root, selectors, budget)?.cost();
            let prepared = Prepared {
                cost,
                potentially_slow: selectors.potentially_slow(),
            };
            self.prepared = Some(prepared);
            return Ok(prepared);
        }
        let conditions = self.inner_join_conditions(self.root);
        let selector_names: HashMap<usize, String> = sources
            .iter()
            .map(|&selector| (selector, selectors.name(selector).to_owned()))
            .collect();
        let conditions_by_selector = index_conditions(&conditions);
        let mut joined_selectors: Vec<usize> = Vec::with_capacity(sources.len());
        let mut result: Option<Source> = None;
        // The query is only slow if every join order tried is.
        let mut potentially_slow_join = true;
        while !sources.is_empty() {
            let old_names: HashSet<&str> = joined_selectors
                .iter()
                .map(|selector| selector_names[selector].as_str())
                .collect();
            let (best_index, best, best_plan) = self.pick_best_join_candidate(
                result,
                &sources,
                &selector_names,
                &old_names,
                &conditions,
                &conditions_by_selector,
                selectors,
                &mut potentially_slow_join,
                budget,
            )?;
            let chosen = sources.remove(best_index);
            joined_selectors.push(chosen);
            result = Some(best);
            self.prepare_with(best, &best_plan, selectors)?;
        }
        let result = result.unwrap_or_else(|| unreachable!("two sources or more were joined"));
        let cost = self.prepare(result, selectors, budget)?.cost();
        self.root = result;
        let prepared = Prepared {
            cost,
            potentially_slow: potentially_slow_join,
        };
        self.prepared = Some(prepared);
        Ok(prepared)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "keeps greedy candidate selection linear per round without extra wrapper types"
    )]
    fn pick_best_join_candidate(
        &mut self,
        result: Option<Source>,
        sources: &[usize],
        selector_names: &HashMap<usize, String>,
        old_names: &HashSet<&str>,
        conditions: &[JoinCondition],
        conditions_by_selector: &HashMap<&str, Vec<usize>>,
        selectors: &mut dyn Selectors,
        potentially_slow_join: &mut bool,
        budget: &mut usize,
    ) -> Result<(usize, Source, ExecutionPlan), QueryError> {
        let mut best_index = 0;
        let mut best_cost = f64::INFINITY;
        let mut best: Option<(Source, ExecutionPlan)> = None;
        for (i, &last) in sources.iter().enumerate() {
            let last_name = selector_names[&last].as_str();
            let Some(test) = self.build_join(
                result,
                last,
                last_name,
                old_names,
                conditions,
                conditions_by_selector,
            ) else {
                continue;
            };
            let test_plan = self.prepare(test, selectors, budget)?;
            let cost = test_plan.cost();
            if best.is_none() || cost < best_cost {
                best = Some((test, test_plan));
                best_cost = cost;
                best_index = i;
            }
            if !selectors.potentially_slow() {
                *potentially_slow_join = false;
            }
            self.unprepare(test, selectors);
        }
        let Some((best, best_plan)) = best else {
            return Err(QueryError::new(NULL_POINTER, NO_JOIN_CONDITION));
        };
        Ok((best_index, best, best_plan))
    }

    /// `QueryImpl.buildJoin(result, last, conditions)`: `last` alone at
    /// first, then `result INNER JOIN last` on the first condition that
    /// `last` makes evaluable, or `None` when there is none.
    fn build_join(
        &mut self,
        result: Option<Source>,
        last: usize,
        last_name: &str,
        old_names: &HashSet<&str>,
        conditions: &[JoinCondition],
        conditions_by_selector: &HashMap<&str, Vec<usize>>,
    ) -> Option<Source> {
        let Some(result) = result else {
            return Some(Source::Selector(last));
        };
        if old_names.contains(last_name) {
            return None;
        }
        let candidate_indices = conditions_by_selector.get(last_name)?;
        let condition = candidate_indices
            .iter()
            .map(|&index| &conditions[index])
            .find(|condition| {
                let (first, second) = condition_selectors(condition);
                let other = if first == last_name { second } else { first };
                other == last_name || old_names.contains(other)
            })?
            .clone();
        Some(self.push(JoinNode::new(
            result,
            Source::Selector(last),
            JoinType::Inner,
            condition,
        )))
    }

    /// `SourceImpl.prepare()`: a selector's plan, or a join's — its own
    /// when it has one, else its conditions applied and both sides
    /// prepared, at the cost `left + 2 × right` (QE §3.2).
    ///
    /// # Errors
    ///
    /// What planning raises.
    pub(crate) fn prepare(
        &mut self,
        source: Source,
        selectors: &mut dyn Selectors,
        budget: &mut usize,
    ) -> Result<ExecutionPlan, QueryError> {
        let join = match source {
            Source::Selector(selector) => {
                if *budget == 0 {
                    return Err(QueryError::refused(
                        "R-query-heap",
                        "join planning exceeded selector prepare budget",
                    ));
                }
                *budget -= 1;
                return Ok(ExecutionPlan::Selector(selectors.prepare(selector)?));
            }
            Source::Join(join) => join,
        };
        if let Some(plan) = &self.joins[join].plan {
            return Ok(ExecutionPlan::Join(Rc::clone(plan)));
        }
        self.apply_join_conditions(join, selectors);
        let (left, right) = (self.joins[join].left, self.joins[join].right);
        let left = self.prepare(left, selectors, budget)?;
        let right = self.prepare(right, selectors, budget)?;
        let cost = left.cost() + 2.0 * right.cost();
        let plan = Rc::new(JoinPlan {
            join,
            left,
            right,
            cost,
        });
        self.joins[join].plan = Some(Rc::clone(&plan));
        Ok(ExecutionPlan::Join(plan))
    }

    /// `SourceImpl.prepare(plan)`: a join keeps `plan`, applies its
    /// conditions and prepares its sides with their plans; a selector
    /// pushes down and keeps its plan.
    ///
    /// # Errors
    ///
    /// `IllegalArgumentException` for a plan made for another source (which
    /// the engine never passes), or what the push-down raises.
    fn prepare_with(
        &mut self,
        source: Source,
        plan: &ExecutionPlan,
        selectors: &mut dyn Selectors,
    ) -> Result<(), QueryError> {
        match (source, plan) {
            (Source::Selector(selector), ExecutionPlan::Selector(plan)) => {
                if plan.selector != selector {
                    return Err(QueryError::new(
                        ILLEGAL_ARGUMENT,
                        "Not a plan for this selector",
                    ));
                }
                selectors.prepare_with(selector, Rc::clone(plan))
            }
            (Source::Selector(_), ExecutionPlan::Join(_)) => {
                Err(QueryError::new(ILLEGAL_ARGUMENT, "Not a selector plan"))
            }
            (Source::Join(_), ExecutionPlan::Selector(_)) => {
                Err(QueryError::new(ILLEGAL_ARGUMENT, "Not a join plan"))
            }
            (Source::Join(join), ExecutionPlan::Join(plan)) => {
                if plan.join != join {
                    return Err(QueryError::new(
                        ILLEGAL_ARGUMENT,
                        "Not a plan for this join",
                    ));
                }
                self.joins[join].plan = Some(Rc::clone(plan));
                self.apply_join_conditions(join, selectors);
                let (left, right) = (self.joins[join].left, self.joins[join].right);
                self.prepare_with(left, &plan.left, selectors)?;
                self.prepare_with(right, &plan.right, selectors)
            }
        }
    }

    /// `SourceImpl.unprepare()`.
    pub(crate) fn unprepare(&mut self, source: Source, selectors: &mut dyn Selectors) {
        match source {
            Source::Selector(selector) => selectors.unprepare(selector),
            Source::Join(join) => {
                let (left, right) = (self.joins[join].left, self.joins[join].right);
                self.unprepare(left, selectors);
                self.unprepare(right, selectors);
                self.joins[join].plan = None;
            }
        }
    }

    /// `JoinImpl.applyJoinConditions()`: the condition goes to both sides
    /// (for the right side's own filter); an outer join marks its sides,
    /// and a right outer join first becomes a left outer join with the
    /// sides swapped (QE §8.1).
    fn apply_join_conditions(&mut self, join: usize, selectors: &mut dyn Selectors) {
        let node = &mut self.joins[join];
        if node.join_type == JoinType::RightOuter {
            node.join_type = JoinType::LeftOuter;
            std::mem::swap(&mut node.left, &mut node.right);
        }
        let (left, right, outer) = (node.left, node.right, node.join_type == JoinType::LeftOuter);
        let condition = node.condition.clone();
        if outer {
            self.set_outer_join(left, true, false, selectors);
            self.set_outer_join(right, false, true, selectors);
        }
        self.add_join_condition(left, &condition, false, selectors);
        self.add_join_condition(right, &condition, true, selectors);
    }

    /// `SourceImpl.addJoinCondition`: every selector of a join gets it.
    fn add_join_condition(
        &self,
        source: Source,
        condition: &JoinCondition,
        for_this_selector: bool,
        selectors: &mut dyn Selectors,
    ) {
        match source {
            Source::Selector(selector) => {
                selectors.add_join_condition(selector, condition, for_this_selector);
            }
            Source::Join(join) => {
                let node = &self.joins[join];
                self.add_join_condition(node.left, condition, for_this_selector, selectors);
                self.add_join_condition(node.right, condition, for_this_selector, selectors);
            }
        }
    }

    /// `SourceImpl.setOuterJoin`: every selector of a join gets it.
    fn set_outer_join(
        &self,
        source: Source,
        left_hand_side: bool,
        right_hand_side: bool,
        selectors: &mut dyn Selectors,
    ) {
        match source {
            Source::Selector(selector) => {
                selectors.set_outer_join(selector, left_hand_side, right_hand_side);
            }
            Source::Join(join) => {
                let node = &self.joins[join];
                self.set_outer_join(node.left, left_hand_side, right_hand_side, selectors);
                self.set_outer_join(node.right, left_hand_side, right_hand_side, selectors);
            }
        }
    }

    /// `SourceImpl.isOuterJoinRightHandSide()`: a join is if either side
    /// is.
    pub(crate) fn is_outer_join_right_hand_side(
        &self,
        source: Source,
        selectors: &dyn Selectors,
    ) -> bool {
        match source {
            Source::Selector(selector) => selectors.is_outer_join_right_hand_side(selector),
            Source::Join(join) => {
                let node = &self.joins[join];
                self.is_outer_join_right_hand_side(node.left, selectors)
                    || self.is_outer_join_right_hand_side(node.right, selectors)
            }
        }
    }

    /// `SourceImpl.execute(rootState)`: a selector opens its cursor; a join
    /// only marks its left side to be executed at the first `next()`.
    ///
    /// # Errors
    ///
    /// What a selector's index raises.
    pub(crate) fn execute(
        &mut self,
        source: Source,
        selectors: &mut dyn Selectors,
    ) -> Result<(), QueryError> {
        match source {
            Source::Selector(selector) => selectors.execute(selector),
            Source::Join(join) => {
                let node = &mut self.joins[join];
                node.left_need_execute = true;
                node.end = false;
                Ok(())
            }
        }
    }

    /// `SourceImpl.next()`. A join is a nested loop (QE §8.1): for each
    /// left row the right side is executed again and read through; a pair
    /// is a row when the join condition holds, and an outer join gives one
    /// row with the right side null for a left row nothing matched.
    ///
    /// # Errors
    ///
    /// What a selector or the join condition raises, after the rows
    /// before it.
    pub(crate) fn next(
        &mut self,
        source: Source,
        selectors: &mut dyn Selectors,
    ) -> Result<bool, QueryError> {
        let join = match source {
            Source::Selector(selector) => return selectors.next(selector),
            Source::Join(join) => join,
        };
        let (left, right) = (self.joins[join].left, self.joins[join].right);
        if self.joins[join].end {
            return Ok(false);
        }
        if self.joins[join].left_need_execute {
            self.execute(left, selectors)?;
            let node = &mut self.joins[join];
            node.left_need_execute = false;
            node.left_need_next = true;
        }
        loop {
            if self.joins[join].left_need_next {
                if !self.next(left, selectors)? {
                    self.joins[join].end = true;
                    return Ok(false);
                }
                let node = &mut self.joins[join];
                node.left_need_next = false;
                node.right_need_execute = true;
            }
            if self.joins[join].right_need_execute {
                self.execute(right, selectors)?;
                let node = &mut self.joins[join];
                node.found_joined_row = false;
                node.right_need_execute = false;
            }
            if self.next(right, selectors)? {
                let condition = self.joins[join].condition.clone();
                if selectors.evaluate_join(&condition)? {
                    self.joins[join].found_joined_row = true;
                    return Ok(true);
                }
            } else {
                self.joins[join].left_need_next = true;
            }
            let node = &self.joins[join];
            if node.left_need_next
                && !node.found_joined_row
                && self.is_outer_join_right_hand_side(right, selectors)
            {
                return Ok(true);
            }
        }
    }
}

/// The two selector names a join condition references.
fn condition_selectors(condition: &JoinCondition) -> (&str, &str) {
    match condition {
        JoinCondition::Equi {
            selector1,
            selector2,
            ..
        }
        | JoinCondition::SameNode {
            selector1,
            selector2,
            ..
        } => (selector1.as_str(), selector2.as_str()),
        JoinCondition::ChildNode { child, parent } => (child.as_str(), parent.as_str()),
        JoinCondition::DescendantNode {
            descendant,
            ancestor,
        } => (descendant.as_str(), ancestor.as_str()),
    }
}

/// Indexes `conditions` by referenced selector name while preserving
/// `conditions` order within each selector's list.
fn index_conditions(conditions: &[JoinCondition]) -> HashMap<&str, Vec<usize>> {
    let mut indexed: HashMap<&str, Vec<usize>> = HashMap::new();
    for (index, condition) in conditions.iter().enumerate() {
        let (first, second) = condition_selectors(condition);
        indexed.entry(first).or_default().push(index);
        if second != first {
            indexed.entry(second).or_default().push(index);
        }
    }
    indexed
}

/// `JoinConditionImpl.restrict(f)` applied: each [`JoinRestriction`] of
/// [`Evaluator::join_restrictions`](crate::query::engine::evaluate::Evaluator::join_restrictions),
/// in order, through `restrictProperty` (type `UNDEFINED`) and
/// `restrictPath` (QE §4.2 step 1, §8.2).
///
/// # Errors
///
/// A failed read of a stored binary the filter's `equals` compares.
pub(crate) fn apply_join_restrictions(
    filter: &mut Filter,
    restrictions: Vec<JoinRestriction>,
    binaries: &dyn BinaryContent,
) -> Result<(), QueryError> {
    for restriction in restrictions {
        match restriction {
            JoinRestriction::Property {
                property_name,
                operator,
                value,
                origin,
            } => {
                filter.restrict_property_from(&property_name, operator, value, origin, binaries)?;
            }
            JoinRestriction::Path { path, restriction } => {
                filter.restrict_path(Some(path), restriction);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "join_tests.rs"]
mod tests;

#[cfg(test)]
mod regression_tests {
    use std::time::Instant;

    use super::*;
    use crate::query::engine::selection::ChosenIndex;
    use crate::query::indexes::property::test_support::filter;
    use crate::query::model::filter::PathRestriction;
    use crate::query::model::index_api::IndexPlan;

    struct StubSelectors {
        names: Vec<String>,
        costs: Vec<(f64, f64)>,
        plans: Vec<Option<Rc<SelectorExecutionPlan>>>,
        conditions: Vec<Vec<JoinCondition>>,
        prepare_calls: usize,
    }

    impl StubSelectors {
        fn new(items: &[(&str, f64, f64)]) -> Self {
            let len = items.len();
            Self {
                names: items.iter().map(|(n, _, _)| (*n).to_owned()).collect(),
                costs: items.iter().map(|(_, b, j)| (*b, *j)).collect(),
                plans: vec![None; len],
                conditions: vec![Vec::new(); len],
                prepare_calls: 0,
            }
        }
    }

    impl Selectors for StubSelectors {
        fn name(&self, selector: usize) -> &str {
            &self.names[selector]
        }
        fn prepare(&mut self, selector: usize) -> Result<Rc<SelectorExecutionPlan>, QueryError> {
            self.prepare_calls += 1;
            if let Some(plan) = &self.plans[selector] {
                return Ok(Rc::clone(plan));
            }
            let (base, joined) = self.costs[selector];
            let peer_ready = self.conditions[selector].iter().any(|condition| {
                let (a, b) = condition_selectors(condition);
                let other = if a == self.names[selector] { b } else { a };
                self.names
                    .iter()
                    .position(|n| n == other)
                    .is_some_and(|i| self.plans[i].is_some())
            });
            let plan = Rc::new(SelectorExecutionPlan {
                selector,
                index: ChosenIndex::Traversal,
                plan: IndexPlan::new("t".to_owned(), filter(PathRestriction::NoRestriction, "/")),
                cost: if peer_ready { joined } else { base },
            });
            self.plans[selector] = Some(Rc::clone(&plan));
            Ok(plan)
        }
        fn prepare_with(
            &mut self,
            selector: usize,
            plan: Rc<SelectorExecutionPlan>,
        ) -> Result<(), QueryError> {
            self.plans[selector] = Some(plan);
            Ok(())
        }
        fn unprepare(&mut self, selector: usize) {
            self.plans[selector] = None;
            self.conditions[selector].clear();
        }
        fn add_join_condition(&mut self, selector: usize, cond: &JoinCondition, _: bool) {
            self.conditions[selector].push(cond.clone());
        }
        fn set_outer_join(&mut self, _: usize, _: bool, _: bool) {}
        fn is_outer_join_right_hand_side(&self, _: usize) -> bool {
            false
        }
        fn execute(&mut self, _: usize) -> Result<(), QueryError> {
            Ok(())
        }
        fn next(&mut self, _: usize) -> Result<bool, QueryError> {
            Ok(false)
        }
        fn evaluate_join(&mut self, _: &JoinCondition) -> Result<bool, QueryError> {
            Ok(false)
        }
        fn potentially_slow(&self) -> bool {
            false
        }
    }

    fn build_chain_tree(count: usize) -> (JoinTree, StubSelectors) {
        build_typed_chain_tree(count, JoinType::Inner)
    }

    fn build_typed_chain_tree(count: usize, join_type: JoinType) -> (JoinTree, StubSelectors) {
        let names: Vec<String> = (0..count).map(|i| format!("s{i}")).collect();
        let items: Vec<(&str, f64, f64)> = names.iter().map(|n| (n.as_str(), 10.0, 1.0)).collect();
        let selectors = StubSelectors::new(&items);
        let mut tree = JoinTree {
            joins: Vec::with_capacity(count.saturating_sub(1)),
            root: Source::Selector(0),
            prepared: None,
        };
        let mut root = Source::Selector(0);
        for i in 1..count {
            let cond = JoinCondition::ChildNode {
                child: names[i].clone(),
                parent: names[i - 1].clone(),
            };
            root = tree.push(JoinNode::new(root, Source::Selector(i), join_type, cond));
        }
        tree.root = root;
        (tree, selectors)
    }

    fn format_shape(tree: &JoinTree, selectors: &dyn Selectors, source: Source) -> String {
        match source {
            Source::Selector(idx) => selectors.name(idx).to_owned(),
            Source::Join(idx) => format!(
                "({} inner {})",
                format_shape(tree, selectors, tree.joins[idx].left),
                format_shape(tree, selectors, tree.joins[idx].right)
            ),
        }
    }

    #[test]
    fn four_thousand_selector_inner_join_is_refused_with_r_query_heap() {
        let (mut tree, mut selectors) = build_chain_tree(4_000);
        let started = Instant::now();
        let error = tree.prepare_query(&mut selectors).expect_err("refused");
        assert_eq!(error.refusal, Some("R-query-heap"));
        assert!(started.elapsed().as_secs_f64() < 1.0);
    }

    #[test]
    fn inner_join_selector_cap_allows_limit_and_refuses_above() {
        let (mut ok_tree, mut ok_selectors) = build_chain_tree(MAX_INNER_JOIN_SELECTORS);
        assert!(ok_tree.prepare_query(&mut ok_selectors).is_ok());
        let (mut over_tree, mut over_selectors) = build_chain_tree(MAX_INNER_JOIN_SELECTORS + 1);
        let error = over_tree
            .prepare_query(&mut over_selectors)
            .expect_err("refused");
        assert_eq!(error.refusal, Some("R-query-heap"));
    }

    #[test]
    fn outer_join_selector_cap_allows_limit_and_refuses_above() {
        for join_type in [JoinType::LeftOuter, JoinType::RightOuter] {
            let (mut ok_tree, mut ok_selectors) =
                build_typed_chain_tree(MAX_JOIN_SELECTORS, join_type);
            assert!(ok_tree.prepare_query(&mut ok_selectors).is_ok());

            let (mut over_tree, mut over_selectors) =
                build_typed_chain_tree(MAX_JOIN_SELECTORS + 1, join_type);
            let error = over_tree
                .prepare_query(&mut over_selectors)
                .expect_err("refused");
            assert_eq!(error.refusal, Some("R-query-heap"));

            let (mut deep_tree, mut deep_selectors) = build_typed_chain_tree(4_000, join_type);
            let started = Instant::now();
            let deep_error = deep_tree
                .prepare_query(&mut deep_selectors)
                .expect_err("refused");
            assert_eq!(deep_error.refusal, Some("R-query-heap"));
            assert!(started.elapsed().as_secs_f64() < 1.0);
        }
    }

    #[test]
    fn multi_way_join_preserves_greedy_order_and_ties() {
        let same_bc = JoinCondition::SameNode {
            selector1: "b".to_owned(),
            selector2: "c".to_owned(),
            selector2_path: ".".to_owned(),
        };
        let child = |c: &str, p: &str| JoinCondition::ChildNode {
            child: c.to_owned(),
            parent: p.to_owned(),
        };
        let mut tree = JoinTree {
            joins: Vec::new(),
            root: Source::Selector(0),
            prepared: None,
        };
        let j_ab = tree.push(JoinNode::new(
            Source::Selector(0),
            Source::Selector(1),
            JoinType::Inner,
            child("b", "a"),
        ));
        let j_cd = tree.push(JoinNode::new(
            Source::Selector(2),
            Source::Selector(3),
            JoinType::Inner,
            child("d", "c"),
        ));
        tree.root = tree.push(JoinNode::new(j_ab, j_cd, JoinType::Inner, same_bc.clone()));
        let mut selectors = StubSelectors::new(&[
            ("a", 10.0, 10.0),
            ("b", 10.0, 2.0),
            ("c", 5.0, 5.0),
            ("d", 10.0, 2.0),
        ]);
        let prepared = tree.prepare_query(&mut selectors).expect("prepared");
        assert_eq!(prepared.cost.to_bits(), 33.0_f64.to_bits());
        assert_eq!(
            format_shape(&tree, &selectors, tree.root),
            "(((c inner b) inner d) inner a)"
        );
        let Source::Join(r) = tree.root else {
            panic!("join");
        };
        let Source::Join(cd) = tree.joins[r].left else {
            panic!("join");
        };
        let Source::Join(cb) = tree.joins[cd].left else {
            panic!("join");
        };
        assert_eq!(tree.joins[cb].condition, same_bc);
    }

    #[test]
    fn sixty_four_selector_star_join_refuses_within_max_join_prepare_steps() {
        let names: Vec<String> = (0..MAX_JOIN_SELECTORS).map(|i| format!("s{i}")).collect();
        let items: Vec<(&str, f64, f64)> = names
            .iter()
            .enumerate()
            .map(|(i, n)| (n.as_str(), if i == 0 { 1.0 } else { 10.0 }, 1.0))
            .collect();
        let mut selectors = StubSelectors::new(&items);
        let mut tree = JoinTree {
            joins: Vec::with_capacity(MAX_JOIN_SELECTORS - 1),
            root: Source::Selector(0),
            prepared: None,
        };
        let mut root = Source::Selector(0);
        for i in 1..MAX_JOIN_SELECTORS {
            let cond = JoinCondition::ChildNode {
                child: names[i].clone(),
                parent: names[0].clone(),
            };
            root = tree.push(JoinNode::new(
                root,
                Source::Selector(i),
                JoinType::Inner,
                cond,
            ));
        }
        tree.root = root;

        let started = Instant::now();
        let error = tree
            .prepare_query(&mut selectors)
            .expect_err("64-selector star join must refuse");
        assert_eq!(error.refusal, Some("R-query-heap"));
        assert_eq!(selectors.prepare_calls, MAX_JOIN_PREPARE_STEPS);
        assert!(started.elapsed().as_secs_f64() < 1.0);
    }
}
