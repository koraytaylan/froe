---
id: lay-out-the-lucene-auxiliary-modules
title: Lay Out The Lucene Auxiliary Modules
workstream: "0013"
kind: task
depends_on: [lay-out-the-lucene-query-modules]
gated: false
touches:
  - crates/froe/src/query/indexes/lucene/auxiliary/mod.rs
  - crates/froe/src/query/indexes/lucene/auxiliary/excerpt.rs
  - crates/froe/src/query/indexes/lucene/auxiliary/facets.rs
  - crates/froe/src/query/indexes/lucene/auxiliary/spellcheck.rs
  - crates/froe/src/query/indexes/lucene/auxiliary/suggest.rs
  - crates/froe/src/query/indexes/lucene/auxiliary/similar/mod.rs
checks:
  - name: task
    command: 'cargo +stable clippy --workspace --all-targets -- -D warnings'
status: done
merged_as: "8b890eca"
---
# Lay Out The Lucene Auxiliary Modules

Create `query::indexes::lucene::auxiliary` (`excerpt`, `facets`, `spellcheck`, `suggest`, `similar`) as `ARCHITECTURE.md` § Modules lays it out: the directory's `mod.rs` with its documentation and the declarations of its children, and each child as an empty, documented module its owning task fills. No behaviour.

**Steps:**

1. Create the directory `mod.rs` declaring exactly the children § Modules names for it, each with the visibility it gives.
2. Create each child module file with a module comment naming its owning task and the specification sections it implements.
3. Build and lint the crate.

- **Done when:** `cargo +stable clippy --workspace --all-targets -- -D warnings` passes with every listed module present.
