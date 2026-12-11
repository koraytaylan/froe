---
id: lay-out-the-text-modules
title: Lay Out The Text Modules
workstream: "0013"
kind: task
depends_on: [lay-out-the-search-module]
gated: false
touches:
  - crates/froe/src/index/lucene/search/text/mod.rs
  - crates/froe/src/index/lucene/search/text/query_text/mod.rs
  - crates/froe/src/index/lucene/search/text/standard_parser/mod.rs
  - crates/froe/src/index/lucene/search/text/classic_parser/mod.rs
  - crates/froe/src/index/lucene/search/text/postings_highlight/mod.rs
  - crates/froe/src/index/lucene/search/text/fallback_highlight/mod.rs
checks:
  - name: task
    command: 'cargo +stable clippy --workspace --all-targets -- -D warnings'
status: done
merged_as: "fa394c0e"
---
# Lay Out The Text Modules

Create `search::text` (`query_text`, `standard_parser`, `classic_parser`, `postings_highlight`, `fallback_highlight`) as `ARCHITECTURE.md` § Modules lays it out: the directory's `mod.rs` with its documentation and the declarations of its children, and each child as an empty, documented module its owning task fills. No behaviour.

**Steps:**

1. Create the directory `mod.rs` declaring exactly the children § Modules names for it, each with the visibility it gives.
2. Create each child module file with a module comment naming its owning task and the specification sections it implements.
3. Build and lint the crate.

- **Done when:** `cargo +stable clippy --workspace --all-targets -- -D warnings` passes with every listed module present.
