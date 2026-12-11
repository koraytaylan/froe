---
id: lay-out-the-scoring-modules
title: Lay Out The Scoring Modules
workstream: "0013"
kind: task
depends_on: [lay-out-the-search-module]
gated: false
touches:
  - crates/froe/src/index/lucene/search/scoring/mod.rs
  - crates/froe/src/index/lucene/search/scoring/similarity/mod.rs
  - crates/froe/src/index/lucene/search/scoring/multi_term/mod.rs
  - crates/froe/src/index/lucene/search/scoring/basic/mod.rs
  - crates/froe/src/index/lucene/search/scoring/boolean/mod.rs
  - crates/froe/src/index/lucene/search/scoring/searcher/mod.rs
checks:
  - name: task
    command: 'cargo +stable clippy --workspace --all-targets -- -D warnings'
status: done
merged_as: "80af1c18"
---
# Lay Out The Scoring Modules

Create `search::scoring` (`similarity`, `multi_term`, `basic`, `boolean`, `searcher`) as `ARCHITECTURE.md` § Modules lays it out: the directory's `mod.rs` with its documentation and the declarations of its children, and each child as an empty, documented module its owning task fills. No behaviour.

**Steps:**

1. Create the directory `mod.rs` declaring exactly the children § Modules names for it, each with the visibility it gives.
2. Create each child module file with a module comment naming its owning task and the specification sections it implements.
3. Build and lint the crate.

- **Done when:** `cargo +stable clippy --workspace --all-targets -- -D warnings` passes with every listed module present.
