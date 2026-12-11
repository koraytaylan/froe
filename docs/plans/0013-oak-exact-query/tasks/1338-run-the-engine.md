---
id: run-the-engine
title: Run The Engine
workstream: "0013"
kind: task
depends_on: [optimise-xpath-statements, parse-sql1, normalise-and-build-alternatives, explain-and-measure, sort-distinct-page-and-merge-unions, plan-the-property-index, answer-node-type-and-reference-indexes, provide-simple-excerpts]
gated: false
touches:
  - crates/froe/src/query/engine/driver/mod.rs
  - crates/froe/src/query/engine/driver/selector.rs
  - crates/froe/src/query/engine/driver/columns.rs
  - crates/froe/src/query/engine/driver/validator.rs
  - crates/froe/src/query/engine/driver/tests.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::engine::driver'
status: done
merged_as: "c6015006"
---
# Run The Engine

`QueryEngineImpl` and `QueryImpl` end to end over a given index list (QL §1–§2, §12, QE §0–§4.5): languages, the length limit, the validator, parse, the alternative, `init`, limit/offset and bindings, prepare and select, `SelectorImpl` (filter creation, push-down, per-row checks), columns and the JCR row view (with `SimpleExcerptProvider` for an index-less `rep:excerpt`), rows streamed into the `RowSink` so an iteration error follows the rows before it.

**Steps:**

1. Driver (QE §2): `[original, alternative]`, init errors as `<statement>: <message>`, limit/offset/bindings, cheapest candidate.
2. `SelectorImpl` (QE §4.1–§4.5).
3. Columns and row values (QL §12.2, §12.9).
4. Query validator over `/oak:index/queryValidator` with `regex` under its budgets (QL §13.3).
5. End-to-end tests over fixture stores for QL §14 #1–#19, #22–#27, #35 and QE §14 #1–#27, #35–#45 that need no Lucene index.

- **Done when:** `cargo +stable test -p froe --lib query::engine::driver` passes with every listed case that needs no Lucene index reproduced end to end.
