//! Text in and out of a Lucene query: `Query.toString` and the rewrites
//! that change its form, the flexible standard query parser Oak's
//! full-text conditions go through, the classic parser of native `lucene`
//! queries, and the postings and weighted-span highlighters behind excerpts.
//!
//! QI §4.5–§4.7, §5.9, §6.2 and §6.7 specify it. Each child is filled by one
//! text task of plan 0013:
//!
//! * `query_text` — `Query.toString` and the form-changing rewrites
//!   (QI §4.7, §5.3.1; task 1343);
//! * `standard_parser` — the flexible standard query parser (QI §4.5,
//!   §5.10; task 1350);
//! * `classic_parser` — the classic `QueryParser` of native `lucene`
//!   queries (QI §6.7; task 1351);
//! * `postings_highlight` — the postings highlighter (QI §6.2.2, §8.5;
//!   task 1352);
//! * `fallback_highlight` — the weighted-span `Highlighter` (QI §6.2.2;
//!   task 1353).

#[cfg(test)]
pub(crate) mod analysis_failures;
pub(crate) mod classic_parser;
pub(crate) mod fallback_highlight;
pub(crate) mod postings_highlight;
pub(crate) mod query_text;
pub(crate) mod standard_parser;
