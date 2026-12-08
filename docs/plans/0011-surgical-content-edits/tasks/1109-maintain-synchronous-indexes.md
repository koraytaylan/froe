---
id: maintain-synchronous-indexes
title: Maintain Synchronous Property-Family Indexes Incrementally
workstream: "0011"
kind: task
depends_on: [build-the-edit-tree-and-spine-rewriter, implement-structural-operations, specify-oaks-commit-hook-chain]
gated: false
touches:
  - crates/froe/src/writer/content_edit/index_maintenance.rs
  - crates/froe/src/writer/index/property_collector.rs
  - crates/froe/src/writer/index/approximate_counter.rs
status: planned
merged_as: ""
---
# Maintain Synchronous Property-Family Indexes Incrementally

**Steps:**

1. Select the synchronous property-family definitions (no `async`) whose path filter and `declaringNodeTypes` can reach a changed node; classify every async definition as "catches up on lane" for the outcome; refuse hybrid Lucene, `valuePattern` and mount definitions a change reaches.
2. Expose `property_collector`'s per-node entry derivation so before and after states of one node produce key sets; compute additions and removals per definition.
3. Apply them incrementally: mirror trie insertion and removal with empty-ancestor pruning, unique `entry` update with a typed uniqueness violation, `:references`/`:weakreferences` maintenance; apply `adjustCountSync` to `:count_*` as Oak's editor does.
4. Write the changed index records as one more branch of the same super-root rewrite.
5. Equivalence test: for generated edit batches on a fixture, incremental maintenance followed by digest equals plan 0007's full rebuild of the same definitions on the edited content, excluding `:count_*`.

- **Done when:** the incremental-equals-rebuild equivalence test passes across generated batches of every operation kind, and a uniqueness violation refuses the batch with the head unmoved.
