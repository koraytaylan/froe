---
id: read-terms-and-postings
title: Read Terms And Postings
workstream: "0013"
kind: task
depends_on: [open-lucene-segments-for-search]
gated: false
touches:
  - crates/froe/src/index/lucene/search/reader/terms/mod.rs
  - crates/froe/src/index/lucene/search/reader/terms/block_tree.rs
  - crates/froe/src/index/lucene/search/reader/terms/postings.rs
  - crates/froe/src/index/lucene/search/reader/terms/tests.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib index::lucene::search::reader::terms'
status: done
merged_as: "c4aee936"
---
# Read Terms And Postings

Block-tree terms and postings for search (QI §5.13 gaps 2–4, 8): seek-exact, seek-ceil and ordered `next` across floor blocks and sub-blocks with `docFreq`/`totalTermFreq`; postings with freqs, live-doc filtering and `advance`; positions, payload and offset lengths; per-field `docCount` and summed statistics.

**Steps:**

1. `TermsEnum` over `.tim` without the `.tip` FST.
2. Postings with freqs and `advance`.
3. Positions and offsets (`lucene-4-7-codec.md` §6.5).
4. Statistics.
5. Tests against froe-written segments from known documents and the plan 0009 corpus, multi-segment and with deletions.

- **Done when:** `cargo +stable test -p froe --lib index::lucene::search::reader::terms` passes with term order, postings, positions and offsets equal to the documents the fixtures were written from.
