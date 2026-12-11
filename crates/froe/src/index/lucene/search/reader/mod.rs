//! The read side of a committed Lucene 4.7.2 index as a search needs it:
//! segments in `segments_N` order with their `docBase`, live documents,
//! field infos, ordered terms with postings (frequencies, positions,
//! offsets), norms, doc values and stored fields, behind
//! `search::api::LeafReaderView`.
//!
//! QI §5.1, §5.12 and §5.13 specify what is read; the formats are
//! `docs/analysis/lucene-4-7-codec.md`'s. The child modules are added by the
//! reader tasks of plan 0013.
