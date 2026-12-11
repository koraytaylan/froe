//! Full-text expressions: the `CONTAINS` grammar, its terms and how they
//! match without an index, `LIKE` patterns, vector (inference) queries and
//! the simple excerpt Oak returns when no index provides one.
//!
//! QL §8 and QI §4.2 specify the grammar and `LIKE`; QL §12.8 specifies
//! the simple excerpt. Task 1326 `parse-full-text-and-like` of plan 0013
//! fills this module; task 1327 `provide-simple-excerpts` fills its
//! `excerpt` child.
