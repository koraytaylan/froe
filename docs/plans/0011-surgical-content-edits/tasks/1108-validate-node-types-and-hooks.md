---
id: validate-node-types-and-hooks
title: Validate Node Types And Refuse Unreproducible Hooks
workstream: "0011"
kind: task
depends_on: [build-the-edit-tree-and-spine-rewriter, specify-oaks-commit-hook-chain]
gated: false
touches:
  - crates/froe/src/writer/content_edit/node_types.rs
  - crates/froe/src/writer/content_edit/hooks.rs
status: done
merged_as: "9b63593"
---
# Validate Node Types And Refuse Unreproducible Hooks

**Steps:**

1. Read the node-type registry from `/jcr:system/jcr:nodeTypes` with supertype closure, property and child-node definitions.
2. Implement the `TypeEditor` checks of specification §5.1 over each changed node, refusing by name the value constraints froe does not evaluate and a node without a primary type.
3. Implement `NameValidator` (§5.3, including PATH values with `.`/`..` elements and identifier paths) and `ReferenceEditor` integrity (§5.2, including the `entryCount` and same-commit quirks), and refuse the `rep:MergeConflict` mixin as `ConflictValidator` would.
4. Implement the refuse-disposition scan from §3.12 — containment and ancestry for access control, versioning and `oak:index`, not only named items — each refusal its own typed error naming the hook and the path.

- **Done when:** each check and each refusal has a test with a fixture node that triggers it and one that does not, and a valid AEM-shaped page/asset edit passes all checks.
