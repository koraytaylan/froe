//! Block-tree terms and postings for search: seek-exact, seek-ceil and
//! ordered `next` with `docFreq` and `totalTermFreq`; postings with
//! frequencies, live-document filtering and `advance`; positions, payload
//! and offset lengths; per-field `docCount` and summed statistics.
//!
//! Task 1340 (`read-terms-and-postings`) of plan 0013 fills it, to QI §5.13
//! gaps 2–4 and 8 and `docs/analysis/lucene-4-7-codec.md` §6.5.
