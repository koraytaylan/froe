//! `Statement.optimize(convertOrToUnion)` (QL §7.8): dropping
//! `order by @jcr:score descending`, the selector node-type optimisation
//! and the OR → UNION split, under the image's settings (node-type
//! optimisation and union on, `MAX_UNION` 1000, `keepUnionOrder` off,
//! `FT_OAK-12007` off, so `convertOrToUnion` is true). The expression-level
//! `Expression.optimize`, which the parser itself calls (merging
//! `x = 1 or x = 2` into `in`), is [`optimize_expression`].
//!
//! Oak's statements are mutable objects that `optimize` changes in place
//! and returns, or replaces by a new `UnionStatement` carrying the same
//! fields; froe's are values, rebuilt as Oak's would read. Each union member
//! created from a split is optimised once before folding into the left-deep
//! union so accumulated leaves are not re-optimised quadratically.
//!
//! Depth: the expression optimisation recurses over the expression tree as
//! Oak's does, one frame per level of an `and`/`or` chain, on the stack the
//! converter sizes for [`Limits::condition_depth`]. The walks Oak recurses over
//! in this step — `getAllAndConditions`, `getMostSpecificNodeType`,
//! `addToUnionList` and `UnionStatement.optimize` — are iterative here. An
//! `and` tree this step builds and Oak then recurses over
//! (`new AndCondition(and.left, or.left)` over `pullOrRight`'s chain), and
//! the union tree it returns, are refused past [`Limits::condition_depth`]
//! (`and`/`or` operators) and [`Limits::union_statements`] (statements
//! along the deepest union) as
//! `R-query-stack-depth`, as the parser refuses the trees it builds. A
//! folded `in(…)` list is flat and never counts against it.
//! (`containsFullTextCondition` is never called in Oak 1.90.0.)

use std::rc::Rc;

use super::render::{
    Body, CommonLeftCache, Expr, Expression, Kind, Order, SelectorId, Selectors, Statement,
};
use super::tokenizer::units;
use super::{Limits, too_deep_condition, too_many_statements};
use crate::query::QueryError;
use crate::query::model::settings::Settings;

/// `statement.optimize(!settings.isOptimizeXPathUnionEnabled())`; new
/// selectors (Oak's `new Selector(s)` copies) go into `arena`. The result's
/// [`Statement::units`] are counted afresh.
pub(super) fn optimise(
    statement: Statement,
    settings: &Settings,
    limits: Limits,
    arena: &mut Selectors,
) -> Result<Statement, QueryError> {
    let mut optimiser = Optimiser {
        settings,
        limits,
        arena,
        convert_or_to_union: !settings.optimize_xpath_union,
    };
    let result = optimiser.statement(statement)?;
    // `unions + 1` statements
    if result.unions >= limits.union_statements {
        return Err(too_many_statements(limits.union_statements));
    }
    Ok(recount(result, optimiser.arena))
}

/// What `Statement.optimize` reads besides the statement.
struct Optimiser<'a> {
    /// The image's settings.
    settings: &'a Settings,
    /// The bounds refused past.
    limits: Limits,
    /// Every selector of the conversion.
    arena: &'a mut Selectors,
    /// `convertOrToUnion`.
    convert_or_to_union: bool,
}

/// An entry of `addToUnionList`'s work: a condition, or the
/// `new AndCondition(left, right)` it builds once it reaches it.
enum Work {
    /// A condition.
    Condition(Expr),
    /// `new AndCondition(left, right)`.
    And(Expr, Expr),
}

impl Optimiser<'_> {
    /// `Statement.optimize` or `UnionStatement.optimize`.
    fn statement(&mut self, statement: Statement) -> Result<Statement, QueryError> {
        if matches!(statement.body, Body::Union(..)) {
            self.union(statement)
        } else {
            self.select(statement)
        }
    }

    /// `UnionStatement.optimize`: its own `order by @jcr:score descending`
    /// dropped (unless `keepUnionOrder`), then `s1` and `s2` optimised.
    /// The left spine (Oak's `s1` recursion) is walked iteratively, in
    /// Oak's order: each union's order down the spine, the leftmost
    /// statement, then each `s2` from the bottom up.
    fn union(&mut self, statement: Statement) -> Result<Statement, QueryError> {
        let mut spine: Vec<(Statement, Statement)> = Vec::new();
        let mut node = statement;
        loop {
            match std::mem::take(&mut node.body) {
                Body::Union(s1, s2) => {
                    if !self.settings.xpath_keep_union_order {
                        self.ignore_order_by_score_desc(&mut node.order_list)?;
                    }
                    spine.push((node, *s2));
                    node = *s1;
                }
                body @ Body::Select { .. } => {
                    node.body = body;
                    break;
                }
            }
        }
        let mut result = self.select(node)?;
        while let Some((header, s2)) = spine.pop() {
            let s2 = self.statement(s2)?;
            let mut union = Statement::union(result, s2);
            if union.unions >= self.limits.union_statements {
                return Err(too_many_statements(self.limits.union_statements));
            }
            union.explain = header.explain;
            union.measure = header.measure;
            union.order_list = header.order_list;
            union.query_options = header.query_options;
            union.xpath_query = header.xpath_query;
            result = union;
        }
        Ok(result)
    }

    /// `Statement.optimize` of a plain statement (QL §7.8 steps 1–6).
    fn select(&mut self, mut statement: Statement) -> Result<Statement, QueryError> {
        self.ignore_order_by_score_desc(&mut statement.order_list)?;
        let Body::Select {
            column_selector,
            column_list,
            selectors,
            where_clause: Some(where_clause),
        } = &mut statement.body
        else {
            return Ok(statement);
        };
        let optimised = optimize_expression(where_clause, self.settings, self.arena)?;
        *where_clause = Rc::clone(&optimised);
        self.optimize_selector_node_types(selectors, &optimised);
        if !self.convert_or_to_union {
            return Ok(statement);
        }
        let Some(members) = self.union_list(&optimised)? else {
            // too many union members: the statement stays whole
            return Ok(statement);
        };
        if members.len() == 1 {
            return Ok(statement);
        }
        if members.len() > self.limits.union_statements {
            return Err(too_many_statements(self.limits.union_statements));
        }
        let (column_selector, column_list, selectors) =
            (*column_selector, column_list.clone(), selectors.clone());
        let mut union: Option<Statement> = None;
        for member in members {
            let copy = self.arena.get(column_selector).clone();
            let column_selector = self.arena.add(copy);
            let selectors: Vec<SelectorId> = selectors
                .iter()
                .map(|&id| {
                    let copy = self.arena.get(id).clone();
                    self.arena.add(copy)
                })
                .collect();
            let s = Statement {
                body: Body::Select {
                    column_selector,
                    column_list: column_list.clone(),
                    selectors,
                    where_clause: Some(member),
                },
                ..Statement::default()
            };
            let s = self.statement(s)?;
            union = Some(match union {
                None => s,
                Some(acc) => {
                    let union = Statement::union(acc, s);
                    if union.unions >= self.limits.union_statements {
                        return Err(too_many_statements(self.limits.union_statements));
                    }
                    union
                }
            });
        }
        let Some(mut union) = union else {
            return Ok(statement);
        };
        union.order_list = statement.order_list;
        union.xpath_query = statement.xpath_query;
        union.measure = statement.measure;
        union.explain = statement.explain;
        union.query_options = statement.query_options;
        Ok(union)
    }

    /// `Statement.ignoreOrderByScoreDesc`: an order list of exactly one
    /// descending item rendering as `[jcr:score]` is emptied.
    fn ignore_order_by_score_desc(&self, order_list: &mut Vec<Order>) -> Result<(), QueryError> {
        if let [order] = order_list.as_slice()
            && order.descending
            && order.expr.text(self.arena)? == units("[jcr:score]")
        {
            order_list.clear();
        }
        Ok(())
    }

    /// `optimizeSelectorNodeTypes` (QL §7.8.1): a selector without a node
    /// type, or of `nt:base`, takes `where`'s most specific node type, read
    /// for that selector only when there are several.
    fn optimize_selector_node_types(&mut self, selectors: &[SelectorId], where_clause: &Expr) {
        if !self.settings.xpath_node_type_optimization {
            return;
        }
        let nt_base = units("nt:base");
        for &id in selectors {
            let selector = self.arena.get(id);
            if selector
                .node_type
                .as_ref()
                .is_some_and(|node_type| *node_type != nt_base)
            {
                continue;
            }
            let selector_name = (selectors.len() != 1).then_some(selector.name);
            if let Some(node_type) =
                most_specific_node_type(where_clause, selector_name, self.arena)
            {
                self.arena.get_mut(id).node_type = Some(node_type);
            }
        }
    }

    /// `addToUnionList(where, unionList)` (QL §7.8.2–§7.8.3), in Oak's
    /// order; `None` once it would pass `MAX_UNION` members
    /// (`TOO_MANY_UNION`).
    fn union_list(&self, where_clause: &Expr) -> Result<Option<Vec<Expr>>, QueryError> {
        let mut members = Vec::new();
        let mut work = vec![Work::Condition(Rc::clone(where_clause))];
        while let Some(item) = work.pop() {
            let condition = match item {
                Work::Condition(condition) => condition,
                Work::And(left, right) => {
                    let and = Expression::and(left, right);
                    if and.depth > self.limits.condition_depth {
                        return Err(too_deep_condition(&self.limits));
                    }
                    and
                }
            };
            match &condition.kind {
                Kind::Condition {
                    left: Some(left),
                    operator: "or",
                    right: Some(right),
                    ..
                } => {
                    work.push(Work::Condition(Rc::clone(right)));
                    work.push(Work::Condition(Rc::clone(left)));
                    continue;
                }
                Kind::Condition {
                    operator: "and", ..
                } => {
                    if let Some((left, (or_left, or_right))) = pull_or_right(&condition) {
                        work.push(Work::And(Rc::clone(&left), or_right));
                        work.push(Work::And(left, or_left));
                        continue;
                    }
                }
                _ => {}
            }
            if members.len() > self.settings.max_union {
                return Ok(None);
            }
            members.push(condition);
        }
        Ok(Some(members))
    }
}

/// `Expression.getMostSpecificNodeType(selectorName)`: the raw text of the
/// first `[jcr:primaryType] = <literal>` in `and` order (on the selector
/// named, if one is), else `None`; `or` and every other expression give
/// `None`.
fn most_specific_node_type(
    expr: &Expr,
    selector_name: Option<u16>,
    selectors: &Selectors,
) -> Option<Vec<u16>> {
    let primary_type = units("jcr:primaryType");
    let mut stack = vec![expr];
    while let Some(expr) = stack.pop() {
        let Kind::Condition {
            left: Some(left),
            operator,
            right: Some(right),
            ..
        } = &expr.kind
        else {
            continue;
        };
        match *operator {
            "and" => {
                stack.push(right);
                stack.push(left);
            }
            "=" => {
                if let (Kind::Property { selector, name, .. }, Kind::Literal { raw, .. }) =
                    (&left.kind, &right.kind)
                    && *name == primary_type
                    && selector_name.is_none_or(|wanted| wanted == selectors.get(*selector).name)
                {
                    return Some(raw.clone());
                }
            }
            _ => {}
        }
    }
    None
}

/// `AndCondition.pullOrRight()` when it finds an `or`: the `and` terms
/// flattened (`getAllAndConditions`), the first `or` among them moved to
/// the right and the others `and`-ed in order on the left. Gives the
/// result's left side and its `or`'s two sides; `None` without an `or`
/// term (Oak's result then ends in a non-`or`, which `addToUnionList`
/// discards).
fn pull_or_right(and: &Expr) -> Option<(Expr, (Expr, Expr))> {
    let mut or: Option<(Expr, Expr)> = None;
    let mut result: Option<Expr> = None;
    for term in all_and_conditions(and) {
        if or.is_none()
            && let Kind::Condition {
                left: Some(left),
                operator: "or",
                right: Some(right),
                ..
            } = &term.kind
        {
            or = Some((Rc::clone(left), Rc::clone(right)));
            continue;
        }
        result = Some(match result {
            None => term,
            Some(result) => Expression::and(result, term),
        });
    }
    Some((result?, or?))
}

/// `AndCondition.getAllAndConditions()`: the terms of an `and` tree, left
/// to right.
fn all_and_conditions(and: &Expr) -> Vec<Expr> {
    let mut terms = Vec::new();
    let mut stack = vec![Rc::clone(and)];
    while let Some(expr) = stack.pop() {
        if let Kind::Condition {
            left: Some(left),
            operator: "and",
            right: Some(right),
            ..
        } = &expr.kind
        {
            stack.push(Rc::clone(right));
            stack.push(Rc::clone(left));
        } else {
            terms.push(expr);
        }
    }
    terms
}

/// `statement` with [`Statement::units`] counted afresh, its left spine
/// walked iteratively.
fn recount(statement: Statement, arena: &Selectors) -> Statement {
    let mut spine: Vec<(Statement, Statement)> = Vec::new();
    let mut node = statement;
    loop {
        match std::mem::take(&mut node.body) {
            Body::Union(s1, s2) => {
                spine.push((node, *s2));
                node = *s1;
            }
            body @ Body::Select { .. } => {
                node.body = body;
                break;
            }
        }
    }
    node.recount(arena);
    let mut result = node;
    while let Some((mut header, s2)) = spine.pop() {
        let s2 = recount(s2, arena);
        header.body = Body::Union(Box::new(result), Box::new(s2));
        header.recount(arena);
        result = header;
    }
    result
}

/// Cached `common_left_part` propagated bottom-up through [`optimize_expr`].
/// `Uncomputed` is returned only by non-`or`, non-`and` leaves so
/// `left.text(selectors)` is never evaluated unless an `or` parent asks.
enum CommonLeft {
    Uncomputed,
    None,
    Some(Vec<u16>),
}

impl CommonLeft {
    fn resolve(
        self,
        expr: &Expr,
        selectors: &Selectors,
        cache: &mut CommonLeftCache,
    ) -> Result<Option<Vec<u16>>, QueryError> {
        match self {
            Self::Uncomputed => Expression::common_left_part_cached(expr, selectors, cache),
            Self::None => Ok(None),
            Self::Some(text) => Ok(Some(text)),
        }
    }
}

/// Shared state across one [`optimize_expression`] pass, memoizing
/// `common_left_part` results by `Expr` pointer address.
struct ExprOptimiser<'a> {
    settings: &'a Settings,
    selectors: &'a Selectors,
    cache: CommonLeftCache,
}

/// `Expression.optimize()` (QL §7.5, §7.8 step 2): `and` and `or` optimise
/// their sides; `x = 1 or x = 2` becomes `x in(1, 2)` unless the common
/// left part ends with `[jcr:primaryType]` (`NODETYPE_UNION`).
pub(super) fn optimize_expression(
    expr: &Expr,
    settings: &Settings,
    selectors: &Selectors,
) -> Result<Expr, QueryError> {
    let mut optimiser = ExprOptimiser {
        settings,
        selectors,
        cache: CommonLeftCache::default(),
    };
    optimiser
        .optimize_expr(expr)
        .map(|(optimized, _)| optimized)
}

impl ExprOptimiser<'_> {
    fn optimize_expr(&mut self, expr: &Expr) -> Result<(Expr, CommonLeft), QueryError> {
        // `and`/`or` chains recurse one level per term: this frame stays small.
        let Kind::Condition {
            left: Some(left),
            operator: operator @ ("and" | "or"),
            right: Some(right),
            ..
        } = &expr.kind
        else {
            return Ok((Rc::clone(expr), CommonLeft::Uncomputed));
        };
        let (l, l_cl) = self.optimize_expr(left)?;
        self.optimize_after_left(expr, (left, l, l_cl), operator, right)
    }

    /// [`optimize_expr`] of an `and` or `or` once its left side is optimised (`l`).
    #[inline(never)]
    fn optimize_after_left(
        &mut self,
        expr: &Expr,
        (left, l, l_cl): (&Expr, Expr, CommonLeft),
        operator: &str,
        right: &Expr,
    ) -> Result<(Expr, CommonLeft), QueryError> {
        let (r, r_cl) = self.optimize_expr(right)?;
        let changed = !Rc::ptr_eq(&l, left) || !Rc::ptr_eq(&r, right);
        if operator == "and" {
            return Ok((
                if changed {
                    Expression::and(l, r)
                } else {
                    Rc::clone(expr)
                },
                CommonLeft::None,
            ));
        }
        // `l` and `r` are already optimised: apply one `or` factoring step
        // directly without re-traversing `l` and `r`.
        self.optimize_or(expr, changed, (l, l_cl), (r, r_cl))
    }

    /// Single-step optimisation of `l or r` when `l` and `r` are already optimised,
    /// returning the resulting expression and its `common_left_part`.
    #[inline(never)]
    fn optimize_or(
        &mut self,
        expr: &Expr,
        changed: bool,
        (l, l_cl): (Expr, CommonLeft),
        (r, r_cl): (Expr, CommonLeft),
    ) -> Result<(Expr, CommonLeft), QueryError> {
        let l_part = l_cl.resolve(&l, self.selectors, &mut self.cache)?;
        let (common_left, r_cl) = if let Some(lc) = l_part {
            let r_part = r_cl.resolve(&r, self.selectors, &mut self.cache)?;
            if r_part.as_ref() == Some(&lc) {
                (Some(lc), CommonLeft::None)
            } else {
                let r_cl = r_part.map_or(CommonLeft::None, CommonLeft::Some);
                (None, r_cl)
            }
        } else {
            (None, r_cl)
        };
        let Some(common_left) = common_left else {
            // (other > 0 or x = 1) or x = 2 → other > 0 or (x = 1 or x = 2)
            if let Kind::Condition {
                left: Some(l1),
                operator: "or",
                right: Some(l2),
                ..
            } = &l.kind
                && let Some(o2) = self.simplify_or_pair(l2, CommonLeft::Uncomputed, &r, r_cl)?
            {
                return Ok((Expression::or(Rc::clone(l1), o2), CommonLeft::None));
            }
            let result = if changed {
                Expression::or(l, r)
            } else {
                Rc::clone(expr)
            };
            self.cache.insert(&result, None);
            return Ok((result, CommonLeft::None));
        };
        if let Some(merged) = merge_or_common_left(&l, &r, &common_left, self.settings) {
            self.cache.insert(&merged, Some(common_left.clone()));
            return Ok((merged, CommonLeft::Some(common_left)));
        }
        let result = if changed {
            Expression::or(l, r)
        } else {
            Rc::clone(expr)
        };
        self.cache.insert(&result, Some(common_left.clone()));
        Ok((result, CommonLeft::Some(common_left)))
    }

    /// Factors an already-optimised `l or r` pair when it simplifies, returning
    /// `None` if no transformation applies (avoiding allocating `Expression::or`).
    fn simplify_or_pair(
        &mut self,
        l: &Expr,
        l_cl: CommonLeft,
        r: &Expr,
        r_cl: CommonLeft,
    ) -> Result<Option<Expr>, QueryError> {
        let l_part = l_cl.resolve(l, self.selectors, &mut self.cache)?;
        let (common_left, r_cl) = if let Some(lc) = l_part {
            let r_part = r_cl.resolve(r, self.selectors, &mut self.cache)?;
            if r_part.as_ref() == Some(&lc) {
                (Some(lc), CommonLeft::None)
            } else {
                let r_cl = r_part.map_or(CommonLeft::None, CommonLeft::Some);
                (None, r_cl)
            }
        } else {
            (None, r_cl)
        };
        if let Some(common_left) = common_left {
            let merged = merge_or_common_left(l, r, &common_left, self.settings);
            if let Some(ref expr) = merged {
                self.cache.insert(expr, Some(common_left));
            }
            return Ok(merged);
        }
        if let Kind::Condition {
            left: Some(l1),
            operator: "or",
            right: Some(l2),
            ..
        } = &l.kind
            && let Some(o2) = self.simplify_or_pair(l2, CommonLeft::Uncomputed, r, r_cl)?
        {
            return Ok(Some(Expression::or(Rc::clone(l1), o2)));
        }
        Ok(None)
    }
}

/// Merges `l` and `r` into `Kind::In` when they share `common_left` and node-type
/// union splitting allows it; returns `None` if no merge applies.
fn merge_or_common_left(
    l: &Expr,
    r: &Expr,
    common_left: &[u16],
    settings: &Settings,
) -> Option<Expr> {
    if let Kind::In {
        left: in_left,
        list,
    } = &l.kind
    {
        let added: Vec<Expr> = r
            .right_list()
            .unwrap_or_default()
            .into_iter()
            .flatten()
            .collect();
        list.borrow_mut().extend(added);
        return Some(Expression::new(Kind::In {
            left: Rc::clone(in_left),
            list: Rc::clone(list),
        }));
    }
    if settings.xpath_node_type_union && common_left.ends_with(&units("[jcr:primaryType]")) {
        return None;
    }
    let mut list: Vec<Expr> = l
        .right_list()
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .collect();
    list.extend(r.right_list().unwrap_or_default().into_iter().flatten());
    let le = l.left()?;
    Some(Expression::new(Kind::In {
        left: Rc::clone(le),
        list: Rc::new(std::cell::RefCell::new(list)),
    }))
}

#[cfg(test)]
#[path = "optimise_tests.rs"]
mod tests;
