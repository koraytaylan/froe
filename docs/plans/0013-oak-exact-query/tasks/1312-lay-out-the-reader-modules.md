---
id: lay-out-the-reader-modules
title: Lay Out The Reader Modules
workstream: "0013"
kind: task
depends_on: [lay-out-the-search-module]
gated: false
touches:
  - crates/froe/src/index/lucene/search/reader/mod.rs
  - crates/froe/src/index/lucene/search/reader/segment/mod.rs
  - crates/froe/src/index/lucene/search/reader/terms/mod.rs
  - crates/froe/src/index/lucene/search/reader/doc_values/mod.rs
  - crates/froe/src/index/lucene/search/reader/view.rs
checks:
  - name: task
    command: 'cargo +stable clippy --workspace --all-targets -- -D warnings'
status: done
merged_as: "7669c8a3"
---
# Lay Out The Reader Modules

Create `search::reader` (`segment`, `terms`, `doc_values`, `view`) as `ARCHITECTURE.md` § Modules lays it out: the directory's `mod.rs` with its documentation and the declarations of its children, and each child as an empty, documented module its owning task fills. No behaviour.

**Steps:**

1. Create the directory `mod.rs` declaring exactly the children § Modules names for it, each with the visibility it gives.
2. Create each child module file with a module comment naming its owning task and the specification sections it implements.
3. Build and lint the crate.

- **Done when:** `cargo +stable clippy --workspace --all-targets -- -D warnings` passes with every listed module present.
