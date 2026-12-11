//! The query engine: per-row evaluation, normalisation and the OR → UNION
//! alternative, plan selection and join order, sorting, distinct, paging
//! and unions, and the driver that runs a prepared query
//! (`docs/analysis/query-engine.md`, QE; QL §10, §12).
//!
//! Each child is filled by the engine task of plan 0013 its module
//! comment names:
//!
//! * `evaluate` — a constraint and its operands against one row, and the
//!   join conditions (QL §11.4, QE §3.3, QE §8.2);
//! * `normalise` — `init`, `simplify` and the OR → UNION alternative
//!   (QL §10, QE §2.2);
//! * `selection` — index plans per selector, the cheapest candidate, join
//!   order, and the `EXPLAIN` and `MEASURE` text (QE §3.2, §5, §8.1, §10;
//!   QL §12.5);
//! * `results` — in-memory sort, distinct, offset and limit, union
//!   execution and facet merging (QE §7, QL §12.1–§12.4, QI §8.5);
//! * `driver` — the statement run end to end: selectors, columns, the
//!   length and read limits and the query validator (QL §1–§2, §12.2,
//!   §13; QE §0–§4.5).

pub(crate) mod driver;
pub(crate) mod evaluate;
pub(crate) mod normalise;
pub(crate) mod results;
pub(crate) mod selection;
