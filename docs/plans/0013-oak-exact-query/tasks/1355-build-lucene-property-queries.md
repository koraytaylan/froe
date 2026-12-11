---
id: build-lucene-property-queries
title: Build Lucene Property Queries
workstream: "0013"
kind: task
depends_on: [lay-out-the-lucene-query-modules, build-selector-filters, render-and-rewrite-lucene-queries]
gated: false
touches:
  - crates/froe/src/query/indexes/lucene/request/mod.rs
  - crates/froe/src/query/indexes/lucene/request/clauses.rs
  - crates/froe/src/query/indexes/lucene/request/sort.rs
  - crates/froe/src/query/indexes/lucene/request/native.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::indexes::lucene::request'
status: done
merged_as: "987dbd91"
---
# Build Lucene Property Queries

`getLuceneRequest` without full text (QI §3.5, §3.6.1): node-type clauses in hash order, path clauses, property restrictions in the filter's hash order, `createQuery` per type (the `Double.MIN_VALUE` not-null quirk, `!=` with match-all), LIKE as wildcard, the reference constraint, `:nullProps`/`:notNullProps`, and the `Sort`. `native.rs` is created empty for `answer-native-queries`.

**Steps:**

1. Node type and path clauses (QI §3.5.1).
2. `createQuery`, LIKE, reference (QI §3.5.2–§3.5.4).
3. Sort fields (QI §3.6.1).
4. Tests for QI §8.2 #6–#13, #17 query texts.

- **Done when:** `cargo +stable test -p froe --lib query::indexes::lucene::request` passes with QI §8.2 #6–#13 query texts.
