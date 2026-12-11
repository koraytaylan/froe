//! Lucene 4.7.2's scoring, replayed in Java's float and double order:
//! `DefaultSimilarity`, multi-term rewrites, the weights and scorers of
//! every query Oak builds, `BooleanScorer` and `BooleanScorer2`, the two
//! top-docs collectors with `searchAfter`, and `explain`.
//!
//! QI §5.3–§5.8 and §5.11 specify it. The child modules are added by the
//! scoring tasks of plan 0013.
