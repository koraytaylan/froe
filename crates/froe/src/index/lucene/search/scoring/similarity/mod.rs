//! Lucene 4.7.2's `DefaultSimilarity` as Oak's searcher uses it: the
//! one-byte norm encoding, `lengthNorm`, `idf` and phrase `idf`,
//! `queryNorm`, `coord`, and the `getValueForNormalization` and
//! `normalize` steps of `createNormalizedWeight`, in Java's float and
//! double order.
//!
//! QI §5.3 (with §5.3.2) and §5.4 specify it. Task 1344
//! `compute-default-similarity` of plan 0013 fills this module.
