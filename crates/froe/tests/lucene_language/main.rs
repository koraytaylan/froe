//! Lucene 4.7.2's language filters and analyzers, replayed against the
//! image's own output.
//!
//! Every vector under `tests/fixtures/lucene-language/` was produced by
//! `LanguageJudge.java` running the pinned image's classes; a divergence
//! is froe's defect by construction. The README there records how.

mod analyzers;
mod english;
mod failures;
mod hunspell;
mod inflate;
mod normalizers;
mod snowball;
mod stemmers;
mod support;
mod thai;
