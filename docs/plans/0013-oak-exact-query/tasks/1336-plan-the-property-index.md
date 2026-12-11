---
id: plan-the-property-index
title: Plan The Property Index
workstream: "0013"
kind: task
depends_on: [walk-property-index-entries, build-selector-filters]
gated: false
touches:
  - crates/froe/src/query/indexes/property/plan.rs
  - crates/froe/src/query/indexes/property/plan/text.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::indexes::property::plan'
status: done
merged_as: "14cc7701"
---
# Plan The Property Index

`PropertyIndex` as a `QueryIndex` (QI §2.2, QE §6.2): the `getCost` gates, candidate definitions in raw order (`declaringNodeTypes`, path filter, value pattern, `entryCount`/`keyCount`, unique cost 2.0, `useIfExists`, tags, `selectionPolicy`), `PropertyIndexPlan` with the value-set replay, execution with the ancestor and path cursors, and the plan text.

**Steps:**

1. Gates and candidates (QI §2.2.1–§2.2.2).
2. `PropertyIndexPlan` (QI §2.2.3) and execution (§2.2.4).
3. Plan text (QI §2.2.5) with SQL-2 literal escaping and `Double.toString`.
4. Tests for QI §8.1 #5–#15, #19 and QE §14 #8–#16.

- **Done when:** `cargo +stable test -p froe --lib query::indexes::property::plan` passes with the plan text and cost of every QI §8.1 property case.
