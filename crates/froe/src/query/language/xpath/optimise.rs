//! `Statement.optimize(convertOrToUnion)` (QL §7.8): dropping
//! `order by @jcr:score descending`, the selector node-type optimisation
//! and the OR → UNION split.
//!
//! Task 1325 `optimise-xpath-statements` of plan 0013 fills the statement
//! optimisation; until then the statement is returned unchanged. The
//! expression-level `Expression.optimize`, which the parser itself calls
//! (merging `x = 1 or x = 2` into `in`), is [`optimize_expression`].
//!
//! Both recurse over the expression tree as Oak's do: a left-deep chain of
//! `n` `and`/`or` terms is `n` frames deep. The converter bounds that depth
//! (`super::TREE_DEPTH_LIMIT`) and runs on a stack sized for it.

use std::rc::Rc;

use super::render::{Expr, Expression, Kind, Selectors, Statement};
use super::tokenizer::units;
use crate::query::QueryError;
use crate::query::model::settings::Settings;

/// `statement.optimize(!settings.isOptimizeXPathUnionEnabled())`; new
/// selectors (Oak's `new Selector(s)` copies) go into `arena`.
#[expect(
    clippy::unnecessary_wraps,
    reason = "the signature task 1325 fills: optimisation renders texts that can throw"
)]
pub(super) fn optimise(
    statement: Statement,
    _settings: &Settings,
    _arena: &mut Selectors,
) -> Result<Statement, QueryError> {
    Ok(statement)
}

/// `Expression.optimize()` (QL §7.5, §7.8 step 2): `and` and `or` optimise
/// their sides; `x = 1 or x = 2` becomes `x in(1, 2)` unless the common
/// left part ends with `[jcr:primaryType]` (`NODETYPE_UNION`).
pub(super) fn optimize_expression(
    expr: &Expr,
    settings: &Settings,
    selectors: &Selectors,
) -> Result<Expr, QueryError> {
    // `and`/`or` chains recurse one level per term: this frame stays small.
    let Kind::Condition {
        left: Some(left),
        operator: operator @ ("and" | "or"),
        right: Some(right),
        ..
    } = &expr.kind
    else {
        return Ok(Rc::clone(expr));
    };
    let l = optimize_expression(left, settings, selectors)?;
    optimize_after_left(expr, (left, l), operator, right, settings, selectors)
}

/// [`optimize_expression`] of an `and` or `or` once its left side is
/// optimised (`l`).
#[inline(never)]
fn optimize_after_left(
    expr: &Expr,
    (left, l): (&Expr, Expr),
    operator: &str,
    right: &Expr,
    settings: &Settings,
    selectors: &Selectors,
) -> Result<Expr, QueryError> {
    let r = optimize_expression(right, settings, selectors)?;
    let changed = !Rc::ptr_eq(&l, left) || !Rc::ptr_eq(&r, right);
    if operator == "and" {
        return Ok(if changed {
            Expression::and(l, r)
        } else {
            Rc::clone(expr)
        });
    }
    if changed {
        return optimize_expression(&Expression::or(l, r), settings, selectors);
    }
    let Some(common_left) = expr.common_left_part(selectors)? else {
        // (other > 0 or x = 1) or x = 2 → other > 0 or (x = 1 or x = 2)
        if let Kind::Condition {
            left: Some(l1),
            operator: "or",
            right: Some(l2),
            ..
        } = &left.kind
        {
            let or_right = Expression::or(Rc::clone(l2), Rc::clone(right));
            let o2 = optimize_expression(&or_right, settings, selectors)?;
            if !Rc::ptr_eq(&o2, &or_right) {
                return Ok(Expression::or(Rc::clone(l1), o2));
            }
        }
        return Ok(Rc::clone(expr));
    };
    if let Kind::In {
        left: in_left,
        list,
    } = &left.kind
    {
        let added: Vec<Expr> = right
            .right_list()
            .unwrap_or_default()
            .into_iter()
            .flatten()
            .collect();
        list.borrow_mut().extend(added);
        return Ok(Expression::new(Kind::In {
            left: Rc::clone(in_left),
            list: Rc::clone(list),
        }));
    }
    if settings.xpath_node_type_union && common_left.ends_with(&units("[jcr:primaryType]")) {
        return Ok(Rc::clone(expr));
    }
    let mut list: Vec<Expr> = left
        .right_list()
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .collect();
    list.extend(right.right_list().unwrap_or_default().into_iter().flatten());
    let Some(le) = left.left() else {
        return Ok(Rc::clone(expr));
    };
    Ok(Expression::new(Kind::In {
        left: Rc::clone(le),
        list: Rc::new(std::cell::RefCell::new(list)),
    }))
}
