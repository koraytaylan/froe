---
id: complete-the-session-layer
title: Complete The Session Layer
workstream: "0012"
kind: task
depends_on: [implement-java-regex]
gated: false
touches:
  - crates/froe/src/java_hash.rs
  - crates/froe/src/lib.rs
  - crates/froe/src/writer/content_edit/model.rs
  - crates/froe/src/writer/content_edit/pipeline.rs
  - crates/froe/src/writer/content_edit/tree.rs
  - crates/froe/src/writer/content_edit/tree/structure.rs
status: done
merged_as: "70a91d0"
---
# Complete The Session Layer

Implement the structural half of `docs/analysis/write-session-semantics.md`: Java hash order, save boundaries, copy and move-after-copy, in-session child order, and the new operations' model. Task 1213 completes the value half.

**Steps:**

1. Java hash order: `String.hashCode`, `HashMap`/`HashSet` iteration including resize and treeified bins, as one shared module.
2. Save boundaries: split the batch, run the hooks and index maintenance per boundary, carry the boundary root forward; copy and move-after-copy as ordinary operations.
3. Protected-item checks and value conversion on every generic operation; autocreated values with `--user`, `--now`, `--time-zone` and a generated-value log.
4. Mixin removal, `set-primary-type`, `add-node` without `primaryType`, default primary type, in-session child order, `lock`/`unlock`, atomic counters, every value constraint through 1201.
5. Replace each lifted refusal's test by a reproduction test; correct the two interop refusal cases the spec found wrong.

- **Done when:** every behaviour in the spec has a unit test, no refusal of plan 0011 that the spec lifts remains, and `cargo test -p froe` passes.
