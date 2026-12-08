---
id: implement-structural-operations
title: Implement Move, Copy, Rename And Reorder
workstream: "0011"
kind: task
depends_on: [build-the-edit-tree-and-spine-rewriter, specify-oaks-commit-hook-chain]
gated: false
touches:
  - crates/froe/src/writer/content_edit/structure.rs
  - crates/froe/src/writer/content_edit/tree.rs
status: planned
merged_as: ""
---
# Implement Move, Copy, Rename And Reorder

Structural operations are cheap in segment-tar because subtrees are shared by record identity; the work is in the semantics task 1102 specifies.

**Steps:**

1. `move` and `rename`: detach the subtree record from the source parent and attach it at the target, keeping `jcr:uuid`; refuse a target that exists, a move into its own descendant, and a move of the root.
2. `copy`: attach the source record at the target; when the subtree contains referenceable nodes, rewrite only those nodes (and their ancestors within the copy) with fresh `jcr:uuid` values and remap REFERENCE/WEAKREFERENCE values that target uuids inside the copy, per 1102.
3. Maintain `:childOrder` on orderable parents for add, remove, rename, move and `order-before`, exactly as 1102 specifies.
4. Report the changed-node set each structural operation implies for the index stage (removal plus addition for move), walking a subtree only when the caller says a synchronous definition can reach it.

- **Done when:** tests cover move, rename, copy with and without referenceable nodes (remapped references asserted), `order-before` and `:childOrder` contents, and each refusal case.
