//! `IndexSearcher.explain(query, doc)` and the `Explanation` text Oak's
//! `oak:scoreExplanation` column prints (QI §5.8): the weight's `explain`
//! for the leaf holding the document, rendered with `Float.toString`
//! values.
//!
//! Task 1349 `explain-lucene-scores` of plan 0013 fills it; task 1348
//! `collect-sort-and-page-hits` created it empty.
