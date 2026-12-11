//! JCR-SQL2: the tokenizer, the grammar that builds the statement's syntax
//! tree, the static and dynamic operands, and the syntax-error messages
//! the JCR caller sees; and SQL (JCR 1.0), which the same parser reads in
//! its SQL mode.
//!
//! QL §3–§5 (with §1.2 for the parse step) specify SQL-2; QL §6 specifies
//! SQL (JCR 1.0). Task 1322 `parse-sql2` of plan 0013 fills this module;
//! task 1323 `parse-sql1` fills its `sql1` child.
