//! Result handling after evaluation: the combined filter iterator,
//! in-memory ordering, distinct, offset and limit under the memory limit,
//! explicit and alternative unions, and facet merging across a union.
//!
//! QE §7 (§7.1–§7.6), QL §12.1–§12.4 and QI §8.5 specify it. Task 1333
//! `sort-distinct-page-and-merge-unions` of plan 0013 fills this module.
