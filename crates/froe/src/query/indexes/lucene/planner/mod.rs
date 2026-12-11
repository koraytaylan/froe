//! Planning a Lucene index for a filter: which `oak:index` definitions
//! and indexing rules apply, the reader statistics, the cost and entry
//! count, the sort the index serves, and the full-text field plan.
//!
//! QI §3.1–§3.4 and QE §6.5.1–§6.5.3 specify it. Task 1354
//! `plan-lucene-indexes` of plan 0013 fills this module.
