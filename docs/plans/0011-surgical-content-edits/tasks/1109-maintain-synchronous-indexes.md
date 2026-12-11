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
status: done
merged_as: "9b63593"
---
# Maintain Synchronous Property-Family Indexes Incrementally

**Steps:**

1. Select the property-family definitions `IndexUpdate.isIncluded` admits to a synchronous commit (no `async`, or one containing `nrt` or `sync`) whose path filter and `declaringNodeTypes` can reach a changed node; classify every other definition as "catches up on lane" for the outcome; refuse the index states specification §4 lists (pending `reindex`, missing provider, pending disable flag, hybrid Lucene, synchronous counter, `valuePattern`, mounts, and on 1.90.0 a definition without `propertyNames`).
2. Expose `property_collector`'s per-node entry derivation so before and after states of one node produce key sets; compute additions and removals per definition.
3. Apply them incrementally: mirror trie insertion and removal with empty-ancestor pruning, unique `entry` update with a typed uniqueness violation, `:references`/`:weakreferences` maintenance; apply `adjustCountSync` to `:count_*` as Oak's editor does.
4. Create the empty `:index` Oak's commit creates for a selected `property` definition that lacks one, and write the changed index records as one more branch of the same super-root rewrite.
5. Equivalence test: for generated edit batches on a fixture, incremental maintenance followed by digest equals plan 0007's full rebuild of the same definitions on the edited content, excluding `:count_*`.

- **Done when:** the incremental-equals-rebuild equivalence test passes across generated batches of every operation kind, and a uniqueness violation refuses the batch with the head unmoved.
