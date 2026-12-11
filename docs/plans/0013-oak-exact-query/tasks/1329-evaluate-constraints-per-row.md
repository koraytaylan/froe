---
id: evaluate-constraints-per-row
title: Evaluate Constraints Per Row
workstream: "0013"
kind: task
depends_on: [lay-out-the-engine-modules, convert-and-compare-values, parse-full-text-and-like]
gated: false
touches:
  - crates/froe/src/query/engine/evaluate/mod.rs
  - crates/froe/src/query/engine/evaluate/operands.rs
  - crates/froe/src/query/engine/evaluate/joins.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::engine::evaluate'
status: done
merged_as: "cccbf0a2"
---
# Evaluate Constraints Per Row

Every constraint's `evaluate()`/`evaluateStop()` and every operand's `currentProperty()` over a `RowView` (QL §11.4, §12.1–§12.2, QE §3.3): comparisons with conversion, `IN`, `LIKE`, existence and the new inexistence rule, relative properties, `LENGTH` (multi-valued failure at iteration), `NAME`/`LOCALNAME`/`PATH`, `LOWER`/`UPPER`, `COALESCE`, `FIRST`, `SCORE`, full text with and without a full-text index, path constraints, join conditions and their push-down restrictions (QE §8.2).

**Steps:**

1. Operands, including `jcr:path`/`jcr:score` and relative paths.
2. Constraints, including `FullTextSearchImpl`'s index rule and `evaluateStop`.
3. Join conditions and their filter additions.
4. Tests for QL §14 #8–#17 shapes over an in-memory `RowView`.

- **Done when:** `cargo +stable test -p froe --lib query::engine::evaluate` passes with a case for every constraint and operand kind.
