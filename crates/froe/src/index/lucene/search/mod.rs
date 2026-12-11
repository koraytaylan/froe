//! Searching a Lucene 4.7.2 index as Oak's `IndexSearcher` does: the query
//! tree Oak builds, the reader the scorers read through, the scoring and
//! collecting arithmetic, and the parsers and highlighters that turn text
//! into queries and excerpts.
//!
//! `docs/analysis/query-indexes.md` (QI) §4.7 and §5 specify it; plan 0013's
//! `ARCHITECTURE.md` § Interfaces freezes the types in `api`, which every
//! group below builds on:
//!
//! * `reader` — the segment, terms, postings, norms, doc-values and stored
//!   field readers behind `api::LeafReaderView` (QI §5.12, §5.13);
//! * `scoring` — similarity, multi-term rewrites, weights, scorers,
//!   collectors and explanations (QI §5.3–§5.8, §5.11);
//! * `text` — `Query.toString`, the standard and classic query parsers and
//!   the two highlighters (QI §4.5–§4.7, §5.9, §6.2, §6.7).
//!
//! Everything here is read-only: it opens nothing for writing and changes no
//! store.

#[allow(
    dead_code,
    reason = "the frozen search API; the reader, scoring and text tasks of plan 0013 are its callers"
)]
pub(crate) mod api;
pub(crate) mod reader;
pub(crate) mod scoring;
pub(crate) mod text;
