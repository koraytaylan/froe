---
id: lay-out-the-engine-modules
title: Lay Out The Engine Modules
workstream: "0013"
kind: task
depends_on: [lay-out-the-query-module]
gated: false
touches:
  - crates/froe/src/query/engine/mod.rs
  - crates/froe/src/query/engine/evaluate/mod.rs
  - crates/froe/src/query/engine/normalise/mod.rs
  - crates/froe/src/query/engine/selection/mod.rs
  - crates/froe/src/query/engine/results/mod.rs
  - crates/froe/src/query/engine/driver/mod.rs
checks:
  - name: task
    command: 'cargo +stable clippy --workspace --all-targets -- -D warnings'
status: done
merged_as: "811f0da0"
---
# Lay Out The Engine Modules

Create `query::engine` (`evaluate`, `normalise`, `selection`, `results`, `driver`) as `ARCHITECTURE.md` § Modules lays it out: the directory's `mod.rs` with its documentation and the declarations of its children, and each child as an empty, documented module its owning task fills. No behaviour.

**Steps:**

1. Create the directory `mod.rs` declaring exactly the children § Modules names for it, each with the visibility it gives.
2. Create each child module file with a module comment naming its owning task and the specification sections it implements.
3. Build and lint the crate.

- **Done when:** `cargo +stable clippy --workspace --all-targets -- -D warnings` passes with every listed module present.
