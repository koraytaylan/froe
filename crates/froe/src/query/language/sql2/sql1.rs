//! SQL (JCR 1.0), QL §6: Oak reads it with the SQL-2 parser in its SQL-1
//! mode (`setSupportSQL1(true)`), whose branches sit inside the SQL-2
//! grammar; froe's parser carries them the same way
//! ([`super::Dialect::Sql1`]). Task 1323 `parse-sql1` of plan 0013 fills
//! this module with the language's known-answer vectors (`sql1.txt`).
