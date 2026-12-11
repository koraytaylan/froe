//! `Statement.optimize(convertOrToUnion)` (QL §7.8): dropping
//! `order by @jcr:score descending`, the selector node-type optimisation
//! and the OR → UNION split.
//!
//! Task 1325 `optimise-xpath-statements` of plan 0013 fills this; until
//! then the statement is returned unchanged. The expression-level
//! `Expression.optimize` the parser itself calls (merging `x = 1 or x = 2`
//! into `in`) is `render::optimize_expression`.

use super::render::{Selectors, Statement};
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
