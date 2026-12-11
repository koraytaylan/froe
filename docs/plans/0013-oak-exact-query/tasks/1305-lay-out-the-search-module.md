---
id: lay-out-the-search-module
title: Lay Out The Search Module
workstream: "0013"
kind: task
depends_on: []
gated: false
touches:
  - crates/froe/src/index/lucene/mod.rs
  - crates/froe/src/index/lucene/search/mod.rs
  - crates/froe/src/index/lucene/search/api.rs
  - crates/froe/src/index/lucene/search/reader/mod.rs
  - crates/froe/src/index/lucene/search/scoring/mod.rs
  - crates/froe/src/index/lucene/search/text/mod.rs
checks:
  - name: task
    command: 'cargo +stable clippy --workspace --all-targets -- -D warnings'
status: done
merged_as: "cb618dcb"
---
# Lay Out The Search Module

Declare `index::lucene::search` and write its frozen interface (`ARCHITECTURE.md` § Interfaces, search half) into `api.rs`: the Lucene 4.7.2 `Query` tree Oak builds, `SearchError`, and the reader, terms, postings, doc-values, weight, scorer and collector traits; create `reader/`, `scoring/`, `text/` empty.

**Steps:**

1. Add `pub mod search;` to `index/lucene/mod.rs`.
2. Write `api.rs`: `Query` (every class QI §4.7 and §5 name, with boosts as `f32`), `Occur`, `Term`, `SearchError`, `LeafReaderView`, `TermsEnum`, `DocIdSetIterator`, `Postings`, `NumericValues`, `SortedValues`, `SortedSetValues`, `BinaryValues`, `StoredDocument`, `Weight`, `Scorer`, `Collector`, `Explanation`.
3. Create the three group modules empty.
4. Build and lint.

- **Done when:** `cargo +stable clippy --workspace --all-targets -- -D warnings` passes with `search::api` defining every type § Interfaces lists.
