---
id: lay-out-the-query-module
title: Lay Out The Query Module
workstream: "0013"
kind: task
depends_on: []
gated: false
touches:
  - crates/froe/src/lib.rs
  - crates/froe/src/query/mod.rs
  - crates/froe/src/query/model/mod.rs
  - crates/froe/src/query/language/mod.rs
  - crates/froe/src/query/engine/mod.rs
  - crates/froe/src/query/indexes/mod.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query'
status: done
merged_as: "aa867148"
---
# Lay Out The Query Module

Declare `pub mod query` and write the public library API of `ARCHITECTURE.md` § Interfaces into `query/mod.rs` — `Language`, `QueryRequest`, `QueryColumns`, `QueryRow`, `RowSink`, `QueryOutcome`, `QueryError` and `ErrorPhase` with the JCR caller's text (QL §1.3), and `run`, which returns `QueryError::not_built` until `wire-the-query-api` lands — and create the four group modules empty.

**Steps:**

1. Add `pub mod query;` to `lib.rs`.
2. Write the public types and `QueryError` (`Display` per QL §1.3: `ParseException` as `java.text.ParseException: …` inside `InvalidQueryException`, `IllegalArgumentException` likewise, others unwrapped; refusals as `R-query-…`).
3. Write `run` with its final signature, returning `QueryError::not_built("wire-the-query-api")`.
4. Create `model/`, `language/`, `engine/`, `indexes/` as empty documented modules.
5. Unit tests for every `Display` shape of QL §1.3.

- **Done when:** `cargo +stable test -p froe --lib query` passes with each QL §1.3 exception mapping rendered as Oak's caller sees it.
