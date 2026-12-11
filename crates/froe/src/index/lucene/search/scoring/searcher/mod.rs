//! Lucene 4.7.2's `IndexSearcher` as Oak drives it: the per-leaf search
//! loop over `docBase`s, `TopScoreDocCollector` and `TopFieldCollector`
//! with their tie-breaking, the sort comparators and where their values
//! come from, `searchAfter` across Oak's batches, and `explain`.
//!
//! QI §5.1–§5.3 and §5.7 specify the search and collection, which task 1348
//! `collect-sort-and-page-hits` of plan 0013 fills; QI §5.8 specifies the
//! explanations, which task 1349 `explain-lucene-scores` adds.
