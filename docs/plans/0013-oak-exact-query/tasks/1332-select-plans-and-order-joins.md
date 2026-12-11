---
id: select-plans-and-order-joins
title: Select Plans And Order Joins
workstream: "0013"
kind: task
depends_on: [evaluate-constraints-per-row, traverse-the-tree]
gated: false
touches:
  - crates/froe/src/query/engine/selection/mod.rs
  - crates/froe/src/query/engine/selection/join.rs
  - crates/froe/src/query/engine/selection/explain.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::engine::selection'
status: done
merged_as: "64b5b744"
---
# Select Plans And Order Joins

Index selection per selector (QE §5): candidates, the minimum-cost skip, advanced plans capped by `offset + limit`, traversal last, ties by plan name, `OPTION(INDEX NAME|TAG)` and `wrongIndex`, potentially-slow verification with SCOPE's text deviation; the greedy inner-join order and nested-loop execution with outer joins and `RIGHT` → `LEFT` (QE §3.2, §8), including the mixed shapes the open-questions task traced. `explain.rs` is created empty for `explain-and-measure`.

**Steps:**

1. `best_plan` over the offered indexes, then traversal (QE §5.1–§5.5).
2. Greedy join order (ties to the earlier source, cost `left + 2 × right`).
3. Join execution (QE §8.1) with the outer-join null rows.
4. Tests with fake `QueryIndex`es for every tie and skip rule, and QE §14 #35–#37.

- **Done when:** `cargo +stable test -p froe --lib query::engine::selection` passes with every tie, skip and `OPTION(INDEX …)` rule of QE §5 covered.
