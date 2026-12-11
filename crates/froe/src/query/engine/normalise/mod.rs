//! Normalisation of a parsed statement: `QueryImpl.init`, `simplify`,
//! `prepare`'s rewrites and the alternative query that converts `OR` to
//! `UNION`.
//!
//! QL §10 (§10.1–§10.5) and QE §2.2 specify it. Task 1330
//! `normalise-and-build-alternatives` of plan 0013 fills this module.
