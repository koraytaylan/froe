---
id: plan-lucene-indexes
title: Plan Lucene Indexes
workstream: "0013"
kind: task
depends_on: [lay-out-the-lucene-query-modules, expose-index-planning-helpers, build-selector-filters, assemble-the-leaf-reader]
gated: false
touches:
  - crates/froe/src/query/indexes/lucene/planner/mod.rs
  - crates/froe/src/query/indexes/lucene/planner/statistics.rs
  - crates/froe/src/query/indexes/lucene/planner/cost.rs
  - crates/froe/src/query/indexes/lucene/planner/text.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::indexes::lucene::planner'
status: done
merged_as: "0807a05a"
---
# Plan Lucene Indexes

Discovery and `FulltextIndexPlanner` (QI §3.1–§3.4, §3.8, QE §6.5.1–§6.5.3, §6.5.7): definition paths and the plan-name tie rule, index-node presence, eligibility gates, property restrictions and capability flags, sort support, the bit-exact entry-count cost from `numDocs` and per-field `docCount`, and the plan description up to its `luceneQuery:` line.

**Steps:**

1. Discovery including nested `oak:index` along the filter path.
2. Gates and plan builder over the `documents` rule views.
3. Statistics and cost (`FT_OAK-10532` off).
4. Plan text.
5. Tests for QI §8.2 #1–#5, #18 over froe-written index fixtures.

- **Done when:** `cargo +stable test -p froe --lib query::indexes::lucene::planner` passes with QI §8.2 #1–#5 plans and costs.
