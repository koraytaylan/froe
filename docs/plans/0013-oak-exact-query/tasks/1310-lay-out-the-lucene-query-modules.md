---
id: lay-out-the-lucene-query-modules
title: Lay Out The Lucene Query Modules
workstream: "0013"
kind: task
depends_on: [lay-out-the-index-modules, define-the-query-model, lay-out-the-search-module]
gated: false
touches:
  - crates/froe/src/query/indexes/lucene/mod.rs
  - crates/froe/src/query/indexes/lucene/planner/mod.rs
  - crates/froe/src/query/indexes/lucene/request/mod.rs
  - crates/froe/src/query/indexes/lucene/fulltext/mod.rs
  - crates/froe/src/query/indexes/lucene/cursor/mod.rs
  - crates/froe/src/query/indexes/lucene/auxiliary/mod.rs
checks:
  - name: task
    command: 'cargo +stable clippy --workspace --all-targets -- -D warnings'
status: done
merged_as: "b6c018cf"
---
# Lay Out The Lucene Query Modules

Create `query::indexes::lucene` with its children (`planner`, `request`, `fulltext`, `cursor`, `auxiliary`) empty, and write the one interface of this layer into `lucene/mod.rs`: `LuceneFeature` — the hook through which the cursor reaches the auxiliary features without depending on them (QI §6.1): `wants(&Filter) -> bool`, `query(&Filter, &IndexPlan) -> Option<Query>` (similar, native), `virtual_rows(…)` (spellcheck, suggest), `decorate(&LuceneHit, …)` (excerpts, facets, explanation), and `LuceneHit` (leaf ordinal, doc, score).

**Steps:**

1. Write `lucene/mod.rs` with the trait and `LuceneHit`, declaring the five children.
2. Create each child module empty with its owner named.
3. Build and lint.

- **Done when:** `cargo +stable clippy --workspace --all-targets -- -D warnings` passes with `LuceneFeature` defined and the five children present.
