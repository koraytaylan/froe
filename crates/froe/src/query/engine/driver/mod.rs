//! The driver that runs a statement end to end: parsing and the statement
//! length limit, the settings of the pinned image, selectors and their
//! per-row work, the columns and values of each row, the read limit and
//! the query validator.
//!
//! QL §1–§2, §12.2 and §13, and QE §0–§4.5 specify it. Task 1338
//! `run-the-engine` of plan 0013 fills this module.
