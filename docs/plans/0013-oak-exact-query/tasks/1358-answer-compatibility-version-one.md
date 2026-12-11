---
id: answer-compatibility-version-one
title: Answer Compatibility Version One
workstream: "0013"
kind: task
depends_on: [page-lucene-results]
gated: false
touches:
  - crates/froe/src/query/indexes/lucene/cursor/compat.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::indexes::lucene::cursor::compat'
status: done
merged_as: "ec973809"
---
# Answer Compatibility Version One

`AggregateIndex(LuceneIndex)` for compatVersion 1 definitions (QI §3.9, QE §6.6): planning, the `ft:(…)` plan text, the `nt:file` → `jcr:content` aggregator, execution.

**Steps:**

1. `LuceneIndex` planning and query construction.
2. `AggregateIndex` wrapping and plan text.
3. Tests for QI §8.2 #4.

- **Done when:** `cargo +stable test -p froe --lib query::indexes::lucene::cursor::compat` passes with QI §8.2 #4's plan text and rows.
