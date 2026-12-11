---
id: return-lucene-excerpts
title: Return Lucene Excerpts
workstream: "0013"
kind: task
depends_on: [lay-out-the-lucene-auxiliary-modules, highlight-with-postings, highlight-with-weighted-spans]
gated: false
touches:
  - crates/froe/src/query/indexes/lucene/auxiliary/excerpt.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::indexes::lucene::auxiliary::excerpt'
status: done
merged_as: "e2c03435"
---
# Return Lucene Excerpts

`LucenePropertyIndex.getExcerpt` as a `LuceneFeature` (QI §6.2): which path serves `rep:excerpt` and `rep:excerpt(prop)`, the stored inputs, the mixed-column quirk.

**Steps:**

1. Column selection and path choice (QI §6.2.2).
2. Values, including the null property column when both are selected.
3. Tests for QI §8.5 #1–#5.

- **Done when:** `cargo +stable test -p froe --lib query::indexes::lucene::auxiliary::excerpt` passes with QI §8.5 #1–#5 values over fixture indexes.
