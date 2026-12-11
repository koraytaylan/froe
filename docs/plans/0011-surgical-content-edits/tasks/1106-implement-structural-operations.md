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
status: done
merged_as: "9b63593"
---
# Implement Move, Copy, Rename And Reorder

Structural operations are cheap in segment-tar because subtrees are shared by record identity; the work is in the semantics task 1102 specifies.

**Steps:**

1. `move` and `rename`: detach the subtree from the source parent and attach it at the target, keeping `jcr:uuid` and writing `:source-path` on the moved node as `MemoryNodeBuilder.moveTo` does (specification §5.5); refuse a target that exists, a move into its own descendant, and a move of the root.
2. `copy`: rebuild the subtree node by node as `WorkspaceDelegate.copy` does (specification §5.6) — fresh `jcr:uuid` values, strong and weak references inside the subtree remapped, hidden, version and lock properties dropped, `:childOrder` rebuilt only on orderable primary types, missing autocreated items added.
3. Maintain `:childOrder` on orderable parents for add, remove, rename, move and `order-before`, exactly as specification §5.4 says; refuse a parent whose `:childOrder` is missing or incomplete.
4. Walk each moved, copied or removed subtree once, yielding both the nodes the refusal scan must see and the changed-node set for the index stage (removal plus addition for move).

- **Done when:** tests cover move (`:source-path` asserted, descendants shared by identity), rename, copy with and without referenceable nodes (fresh identifiers, remapped strong and weak references, dropped hidden/version/lock properties asserted), `order-before` and `:childOrder` contents, and each refusal case.
