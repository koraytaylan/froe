---
id: assemble-the-leaf-reader
title: Assemble The Leaf Reader
workstream: "0013"
kind: task
depends_on: [read-terms-and-postings, read-norms-and-doc-values]
gated: false
touches:
  - crates/froe/src/index/lucene/search/reader/view.rs
  - crates/froe/src/index/lucene/search/reader/view/tests.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib index::lucene::search::reader::view'
status: done
merged_as: "68348e62"
---
# Assemble The Leaf Reader

`LeafReaderView` over a segment, joining segment files, terms, norms and doc values, and the composite's statistics across leaves (`maxDoc` including deletions, `numDocs`, summed `docFreq`).

**Steps:**

1. Implement `LeafReaderView` for a segment and the composite statistics.
2. Open a reader over a definition's `:data` (and `:suggest-data`) through `OakDirectory`.
3. Tests over multi-segment fixtures with deletions.

- **Done when:** `cargo +stable test -p froe --lib index::lucene::search::reader::view` passes with statistics over multi-segment, deleted-document fixtures equal to the documents written.
