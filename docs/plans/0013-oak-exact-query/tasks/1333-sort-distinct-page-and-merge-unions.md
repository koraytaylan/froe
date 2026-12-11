---
id: sort-distinct-page-and-merge-unions
title: Sort Distinct Page And Merge Unions
workstream: "0013"
kind: task
depends_on: [lay-out-the-engine-modules, convert-and-compare-values]
gated: false
touches:
  - crates/froe/src/query/engine/results/mod.rs
  - crates/froe/src/query/engine/results/sort.rs
  - crates/froe/src/query/engine/results/distinct.rs
  - crates/froe/src/query/engine/results/union.rs
  - crates/froe/src/query/engine/results/facet_merge.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::engine::results'
status: done
merged_as: "18a744a9"
---
# Sort Distinct Page And Merge Unions

The row pipeline after the source (QE §7, QL §12.1–§12.4): `newCombinedFilter` (distinct with Java hashing and the memory limit, the stable sort keeping `2 × (offset + limit)`, offset, limit), the comparator, union concatenation or `mergeSorted` with the tie rule the open-questions task observed, distinct unions, `applyLimitOffset`, and `FacetMerger` for facet columns of a union.

**Steps:**

1. Comparator and stable truncating sort.
2. Distinct over paths and distinct columns with `ResultRowImpl.hashCode`/`equals` and the memory limit at Oak's count.
3. Union execution and merge order (QE §7.5–§7.6).
4. Facet merge (QL §12.4, QI §8.5 #10).
5. Tests for QE §14 #17–#23, #38–#39 over synthetic rows.

- **Done when:** `cargo +stable test -p froe --lib query::engine::results` passes with QE §14 #17–#23 and #38–#39 orders reproduced over synthetic rows.
