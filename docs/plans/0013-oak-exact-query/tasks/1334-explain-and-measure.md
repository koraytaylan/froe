---
id: explain-and-measure
title: Explain And Measure
workstream: "0013"
kind: task
depends_on: [select-plans-and-order-joins, render-the-ast-text]
gated: false
touches:
  - crates/froe/src/query/engine/selection/explain.rs
  - crates/froe/tests/fixtures/query/sql2_measure.txt
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::engine::selection'
status: done
merged_as: "43515f46"
---
# Explain And Measure

`EXPLAIN`, `EXPLAIN MEASURE` and `MEASURE` (QE §10, QL §12.5): the `plan` and `statement` columns, selector, join and union plan texts, the `cost: { … }` suffix, measure rows in Java `HashMap` order of selector names.

**Steps:**

1. Plan texts (QE §10.1–§10.2) with `Double.toString`.
2. Cost info and measure rows (QE §10.1, §10.3).
3. Copy `sql2_measure.txt`; test it and the plan columns of `sql2_explain.txt` with fake indexes.

- **Done when:** Every `sql2_explain.txt` plan column and `sql2_measure.txt` case reproducible with fake indexes passes.
