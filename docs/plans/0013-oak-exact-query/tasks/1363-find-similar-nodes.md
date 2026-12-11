---
id: find-similar-nodes
title: Find Similar Nodes
workstream: "0013"
kind: task
depends_on: [lay-out-the-lucene-auxiliary-modules, collect-sort-and-page-hits]
gated: false
touches:
  - crates/froe/src/query/indexes/lucene/auxiliary/similar/mod.rs
  - crates/froe/src/query/indexes/lucene/auxiliary/similar/vectors.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::indexes::lucene::auxiliary::similar'
status: done
merged_as: "634b7f0c"
---
# Find Similar Nodes

`rep:similar` as a `LuceneFeature` (QI §6.6): `MoreLikeThis` over the source document's stored fields (Java `HashMap` term order, Lucene `PriorityQueue`) and feature-vector similarity (MinHash/Murmur3, rerank, ≤ 15 rows).

**Steps:**

1. MoreLikeThis (QI §6.6.1).
2. Feature vectors (QI §6.6.2).
3. Tests for QI §8.5 #13–#14.

- **Done when:** `cargo +stable test -p froe --lib query::indexes::lucene::auxiliary::similar` passes with QI §8.5 #13–#14 queries and rows.
