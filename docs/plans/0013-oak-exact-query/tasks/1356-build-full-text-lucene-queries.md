---
id: build-full-text-lucene-queries
title: Build Full Text Lucene Queries
workstream: "0013"
kind: task
depends_on: [parse-full-text-and-like, port-the-standard-query-parser, build-lucene-property-queries]
gated: false
touches:
  - crates/froe/src/query/indexes/lucene/fulltext/mod.rs
  - crates/froe/src/query/indexes/lucene/fulltext/field_names.rs
  - crates/froe/src/query/indexes/lucene/fulltext/token_to_query.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::indexes::lucene::fulltext'
status: done
merged_as: "6c7c5221"
---
# Build Full Text Lucene Queries

`getFullTextQuery` (QI §4.3–§4.5.4): the outer tree over Oak's expression, field names (`:fulltext`, `full:`, `fullnode:`), `tokenToQuery` (both overloads), the analyzer choice, `rewriteQueryText`, the vacuous match-all wrap, and the combination with non-full-text clauses.

**Steps:**

1. Outer tree and `isNot` (QI §4.3).
2. Field names and aggregates (QI §4.4).
3. `tokenToQuery`, analyzer, `rewriteQueryText` (QI §4.5.1–§4.5.4).
4. Tests for QI §8.3 #1–#16 query texts.

- **Done when:** `cargo +stable test -p froe --lib query::indexes::lucene::fulltext` passes with every QI §8.3 query text.
