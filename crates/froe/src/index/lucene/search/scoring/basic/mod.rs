//! The weights and scorers of Lucene 4.7.2's leaf queries: `TermWeight`
//! and `TermScorer`, the exact and sloppy phrase scorers,
//! `ConjunctionScorer`, and the constant-score queries.
//!
//! QI §5.5.1, §5.5.3, §5.5.6 and §5.5.7 specify it. Task 1346
//! `score-terms-phrases-and-conjunctions` of plan 0013 fills this module.
