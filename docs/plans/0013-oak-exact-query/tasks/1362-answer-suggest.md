---
id: answer-suggest
title: Answer Suggest
workstream: "0013"
kind: task
depends_on: [lay-out-the-lucene-auxiliary-modules, assemble-the-leaf-reader]
gated: false
touches:
  - crates/froe/src/query/indexes/lucene/auxiliary/suggest.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::indexes::lucene::auxiliary::suggest'
status: done
merged_as: "6689408e"
---
# Answer Suggest

`suggest()` as a `LuceneFeature` (QI §6.5): the `:suggest-data` index, `text`/`textgrams` prefix lookup, BINARY and NUMERIC doc values, weights, row order.

**Steps:**

1. Open `:suggest-data`.
2. Lookup and column value.
3. Tests for QI §8.5 #12.

- **Done when:** `cargo +stable test -p froe --lib query::indexes::lucene::auxiliary::suggest` passes with QI §8.5 #12 rows.
