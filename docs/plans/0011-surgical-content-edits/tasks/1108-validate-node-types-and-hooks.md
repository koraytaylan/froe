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
status: planned
merged_as: ""
---
# Validate Node Types And Refuse Unreproducible Hooks

**Steps:**

1. Read the node-type registry from `/jcr:system/jcr:nodeTypes` with supertype closure, property and child-node definitions.
2. Implement the `TypeEditor` checks 1102 specifies over each changed node only.
3. Implement `NameValidator` and `ReferenceEditor` integrity as specified.
4. Implement the refuse-disposition scan: each refusal its own typed error naming the hook and the path.

- **Done when:** each check and each refusal has a test with a fixture node that triggers it and one that does not, and a valid AEM-shaped page/asset edit passes all checks.
