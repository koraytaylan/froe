//! Per-row evaluation: every constraint of the whole `WHERE` clause and
//! its dynamic and static operands against one row, relative properties
//! and `IS NULL`, and the join conditions a join evaluates and adds to the
//! other side's filter.
//!
//! QL §11.4, QE §3.3 and QE §8.2 specify it. Task 1329
//! `evaluate-constraints-per-row` of plan 0013 fills this module.
