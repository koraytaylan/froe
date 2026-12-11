//! Lucene 4.7.2's scoring, replayed in Java's float and double order:
//! `DefaultSimilarity`, multi-term rewrites, the weights and scorers of
//! every query Oak builds, `BooleanScorer` and `BooleanScorer2`, the two
//! top-docs collectors with `searchAfter`, and `explain`.
//!
//! QI §5.3–§5.8 and §5.11 specify it. Each child is filled by the scoring
//! task of plan 0013 its module comment names:
//!
//! * `similarity` — `DefaultSimilarity`: norms, `idf`, query
//!   normalization and the statistics behind them (QI §5.3–§5.4);
//! * `multi_term` — prefix, wildcard, fuzzy, term-range and numeric-range
//!   rewrites and the boolean clause limit (QI §5.6, §8.4);
//! * `basic` — term, phrase, conjunction and constant-score weights and
//!   scorers (QI §5.5.1, §5.5.3, §5.5.6, §5.5.7);
//! * `boolean` — `BooleanWeight`'s scorer selection, `BooleanScorer`,
//!   `BooleanScorer2` and the disjunction and required scorers
//!   (QI §5.5.2, §5.5.4, §5.5.5);
//! * `searcher` — `IndexSearcher`'s search loop, the top-docs collectors,
//!   sorting, `searchAfter` and explanations (QI §5.1–§5.3, §5.7, §5.8).

pub(crate) mod basic;
pub(crate) mod boolean;
pub(crate) mod multi_term;
pub(crate) mod searcher;
pub(crate) mod similarity;
