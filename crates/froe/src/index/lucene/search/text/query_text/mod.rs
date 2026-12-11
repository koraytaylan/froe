//! Lucene 4.7.2 `Query.toString(field)` for every query class Oak builds,
//! with Java `Float.toString` boosts, and the rewrites that change a query's
//! form before it is weighted.
//!
//! QI §4.7 and §5.3.1 specify it. Task 1343
//! (`render-and-rewrite-lucene-queries`) of plan 0013 fills it.
