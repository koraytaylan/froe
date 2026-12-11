//! Lucene 4.7.2's multi-term queries: the terms the prefix, wildcard,
//! fuzzy (Levenshtein automata), term-range and numeric-range queries
//! accept, and their rewrites into boolean or constant-score queries,
//! raising `TooManyClauses` past the boolean clause limit.
//!
//! QI §5.6 and §8.4 specify it. Task 1345 `rewrite-multi-term-queries` of
//! plan 0013 fills this module.
