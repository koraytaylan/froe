---
id: lay-out-the-index-modules
title: Lay Out The Index Modules
workstream: "0013"
kind: task
depends_on: [lay-out-the-query-module]
gated: false
touches:
  - crates/froe/src/query/indexes/mod.rs
  - crates/froe/src/query/indexes/type_registry/mod.rs
  - crates/froe/src/query/indexes/traversal/mod.rs
  - crates/froe/src/query/indexes/property/mod.rs
  - crates/froe/src/query/indexes/node_type/mod.rs
  - crates/froe/src/query/indexes/lucene/mod.rs
checks:
  - name: task
    command: 'cargo +stable clippy --workspace --all-targets -- -D warnings'
status: done
merged_as: "45b17fc1"
---
# Lay Out The Index Modules

Create `query::indexes` (`type_registry`, `traversal`, `property`, `node_type`, `lucene`) as `ARCHITECTURE.md` § Modules lays it out: the directory's `mod.rs` with its documentation and the declarations of its children, and each child as an empty, documented module its owning task fills. No behaviour.

**Steps:**

1. Create the directory `mod.rs` declaring exactly the children § Modules names for it, each with the visibility it gives.
2. Create each child module file with a module comment naming its owning task and the specification sections it implements.
3. Build and lint the crate.

- **Done when:** `cargo +stable clippy --workspace --all-targets -- -D warnings` passes with every listed module present.
