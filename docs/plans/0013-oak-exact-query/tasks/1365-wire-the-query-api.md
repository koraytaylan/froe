---
id: wire-the-query-api
title: Wire The Query API
workstream: "0013"
kind: task
depends_on: [run-the-engine, answer-compatibility-version-one, return-lucene-excerpts, count-facets, answer-spellcheck, answer-suggest, find-similar-nodes, answer-native-queries, read-index-files-from-a-data-store]
gated: false
touches:
  - crates/froe/src/query/mod.rs
  - crates/froe/src/query/indexes/mod.rs
  - crates/froe/tests/query_api_tests.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --test query_api_tests'
status: done
merged_as: "0eaa1ed6"
---
# Wire The Query API

Join the pieces: `indexes::offered_indexes` in Oak's provider order (QE §1.1: property, node type, reference, `AggregateIndex(LuceneIndex)`, `LucenePropertyIndex` with every `LuceneFeature`), and `query::run` opening the context (node types, `--data-store`) and calling the driver.

**Steps:**

1. `offered_indexes` in QE §1.1 order.
2. `run` over the driver.
3. Integration tests through the public API over fixture stores with Lucene indexes (QL §14 #20–#21, QE §14 #28–#34).

- **Done when:** `cargo +stable test -p froe --test query_api_tests` passes with the listed Lucene cases answered through `froe::query::run`.
