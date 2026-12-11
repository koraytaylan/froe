//! `search::api::LeafReaderView` over one segment, joining its files, terms,
//! norms and doc values, and the composite's statistics across leaves
//! (`maxDoc` including deletions, `numDocs`, summed `docFreq`), opened over a
//! definition's `:data` (and `:suggest-data`) through `OakDirectory`.
//!
//! Task 1342 (`assemble-the-leaf-reader`) of plan 0013 fills it, to plan
//! 0013's `ARCHITECTURE.md` § Interfaces and QI §5.12–§5.13.
