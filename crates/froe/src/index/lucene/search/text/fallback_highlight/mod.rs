//! The fallback `Highlighter` of Oak's excerpts: `WeightedSpanTermExtractor`
//! with phrase positions, the one-document in-memory index for multi-term
//! rewrites, and the fragmenter and `<strong>` formatter over the index
//! analyzer's token streams.
//!
//! QI §6.2.2 specifies it. Task 1353 (`highlight-with-weighted-spans`) of
//! plan 0013 fills it.
