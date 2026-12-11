//! A reusable Lucene 4.7.2 segment reader for search: the segment's files,
//! its parsed `.fnm` with the norms and doc-values bits, live documents,
//! `maxDoc`, every stored field of a document (Lucene40 and compressing
//! formats, binary values), and the composite over `segments_N` order with
//! each leaf's `docBase`.
//!
//! Task 1339 (`open-lucene-segments-for-search`) of plan 0013 fills it, to
//! QI §5.1 and QI §5.13 gaps 1, 7 and 8; `term_lookup`'s private readers move
//! onto it.
