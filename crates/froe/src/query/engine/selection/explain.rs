//! `EXPLAIN`, `EXPLAIN MEASURE` and `MEASURE` (QE §10, QL §12.5): the
//! `plan` and `statement` columns, the selector, join and union plan
//! texts, the `cost: { … }` suffix and the measure rows.
//!
//! Created empty by task 1332 `select-plans-and-order-joins` of plan
//! 0013; task 1334 `explain-and-measure` fills it, over the prepared
//! [`JoinTree`](super::join::JoinTree) and each selector's
//! [`SelectorExecutionPlan`](super::SelectorExecutionPlan).
