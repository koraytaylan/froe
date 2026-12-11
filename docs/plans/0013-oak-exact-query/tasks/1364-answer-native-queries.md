---
id: answer-native-queries
title: Answer Native Queries
workstream: "0013"
kind: task
depends_on: [port-the-classic-query-parser, build-lucene-property-queries]
gated: false
touches:
  - crates/froe/src/query/indexes/lucene/request/native.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::indexes::lucene::request::native'
status: done
merged_as: "8fdfe4d0"
---
# Answer Native Queries

`native('lucene', …)` as a `LuceneFeature` (QI §6.7): the classic parser's query combined with a full-text constraint only; a parse failure gives no rows at execution and fails `EXPLAIN`.

**Steps:**

1. Query and combination rule.
2. Failure behaviour in execution and description.
3. Tests for QI §8.5 #15–#16.

- **Done when:** `cargo +stable test -p froe --lib query::indexes::lucene::request::native` passes with QI §8.5 #15–#16.
