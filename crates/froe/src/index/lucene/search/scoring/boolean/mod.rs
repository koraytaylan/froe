//! Lucene 4.7.2's `BooleanQuery` scoring: `BooleanWeight.scorer`'s choice
//! between `BooleanScorer` (out of order) and `BooleanScorer2`, and the
//! disjunction, required and exclusion scorers behind them, with `coord`.
//!
//! QI §5.5.2, §5.5.4 and §5.5.5 specify it. Task 1347
//! `score-boolean-queries` of plan 0013 fills this module.
