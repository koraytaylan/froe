---
id: traverse-the-tree
title: Traverse The Tree
workstream: "0013"
kind: task
depends_on: [lay-out-the-index-modules, expose-index-planning-helpers, build-selector-filters]
gated: false
touches:
  - crates/froe/src/query/indexes/traversal/mod.rs
  - crates/froe/src/query/indexes/traversal/cursor.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::indexes::traversal'
status: done
merged_as: "31850d1b"
---
# Traverse The Tree

`TraversingIndex` (QE §6.1, QL §13.2): cost from counter estimates, the pre-order walk in map-record child order skipping hidden nodes, each path-restriction shape, the read-limit check every 1000 nodes, the plan text.

**Steps:**

1. Cost per path restriction (QE §5.6, §6.1).
2. Cursor with the exact order, hidden-name skip and read counting so the limit error fires at Oak's row.
3. Plan text and the potentially-slow flag.
4. Tests for QE §14 #1–#4, #42–#44 over fixture stores.

- **Done when:** `cargo +stable test -p froe --lib query::indexes::traversal` passes with QE §14 #1–#4 and #43 reproduced over fixture stores.
