//! The query languages: the JCR-SQL2 and SQL (JCR 1.0) tokenizer and
//! grammar, the `XPath` → SQL-2 conversion and the full-text expression
//! grammar (`docs/analysis/query-languages.md` §3–§8, QL).
//!
//! Each child is filled by the language task of plan 0013 its module
//! comment names:
//!
//! * `sql2` — the SQL-2 tokenizer, grammar and error messages, and the
//!   SQL (JCR 1.0) dialect (QL §3–§6);
//! * `xpath` — the `XPath` tokenizer and parser, its conversion and
//!   rendering to SQL-2, and the statement optimisation (QL §7, §15);
//! * `fulltext` — the full-text expression grammar, `LIKE` patterns and
//!   the simple excerpt (QL §8, §12.8; QI §4.2);
//! * `nesting` — the recursion bounds shared by the parsers (QL §13.5).

pub(crate) mod fulltext;
pub(crate) mod nesting;
pub(crate) mod sql2;
pub(crate) mod xpath;
