---
id: open-lucene-segments-for-search
title: Open Lucene Segments For Search
workstream: "0013"
kind: task
depends_on: [lay-out-the-reader-modules]
gated: false
touches:
  - crates/froe/src/index/lucene/search/reader/segment/mod.rs
  - crates/froe/src/index/lucene/search/reader/segment/field_infos.rs
  - crates/froe/src/index/lucene/search/reader/segment/live_documents.rs
  - crates/froe/src/index/lucene/search/reader/segment/stored_fields.rs
  - crates/froe/src/index/lucene/term_lookup.rs
  - crates/froe/src/index/lucene/term_lookup/compressed.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib index::lucene'
status: done
merged_as: "a4528752"
---
# Open Lucene Segments For Search

A reusable segment reader (QI §5.13 gaps 1, 7, 8): parsed `.fnm` with norms and doc-values bits, live docs, `maxDoc`, `docBase`, every stored field of a document (Lucene40 and compressing formats, binary values), and the composite over `segments_N` order (QI §5.1). `term_lookup`'s private readers move onto it so there is one reader.

**Steps:**

1. `SegmentFiles` and the composite with leaf order and `docBase`.
2. Field infos and live docs.
3. Stored fields, bounded by file sizes.
4. Rebase `term_lookup` on these types with `stored_paths_for_term` unchanged.
5. Tests over existing fixtures and froe-written segments; corrupt input is an error, never a panic.

- **Done when:** `cargo +stable test -p froe --lib index::lucene` passes, including the unchanged `term_lookup` tests and the new segment tests.
