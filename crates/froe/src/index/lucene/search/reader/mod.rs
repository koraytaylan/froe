//! The read side of a committed Lucene 4.7.2 index as a search needs it:
//! segments in `segments_N` order with their `docBase`, live documents,
//! field infos, ordered terms with postings (frequencies, positions,
//! offsets), norms, doc values and stored fields, behind
//! `search::api::LeafReaderView`.
//!
//! QI §5.1, §5.12 and §5.13 specify what is read; the formats are
//! `docs/analysis/lucene-4-7-codec.md`'s. Each child is filled by its reader
//! task of plan 0013:
//!
//! * `segment` — segment files, field infos, live documents, stored fields
//!   and the composite in `segments_N` order (1339);
//! * `terms` — block-tree terms, postings, positions, offsets and per-field
//!   statistics (1340);
//! * `doc_values` — norms and the `Lucene45` doc values (1341);
//! * `view` — `LeafReaderView` over a segment and the composite's
//!   statistics, opened over a definition's `:data` (1342).

pub(crate) mod doc_values;
pub(crate) mod segment;
pub(crate) mod terms;
pub(crate) mod view;
