//! Index selection: the plans each offered index gives a selector's
//! filter, the skip rule, advanced plans, traversal last and Oak's tie
//! order, the cheapest candidate, and the join order; with `EXPLAIN` and
//! `MEASURE` in its `explain` child.
//!
//! QE §3.2, §5 (§5.1–§5.5) and §8.1 specify the selection, and QE §10 and
//! QL §12.5 the plan text. Task 1332 `select-plans-and-order-joins` of
//! plan 0013 fills this module; task 1334 `explain-and-measure` fills
//! `explain`.
