---
id: answer-node-type-and-reference-indexes
title: Answer Node Type And Reference Indexes
workstream: "0013"
kind: task
depends_on: [walk-property-index-entries, build-selector-filters, read-node-type-sets]
gated: false
touches:
  - crates/froe/src/query/indexes/node_type/mod.rs
  - crates/froe/src/query/indexes/node_type/reference.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::indexes::node_type'
status: done
merged_as: "d0c45474"
---
# Answer Node Type And Reference Indexes

`NodeTypeIndex` through `PropertyIndexLookup` (QI §2.5, QE §6.3) and `ReferenceIndex` (QI §2.6, QE §6.4): costs, cursors, plan texts.

**Steps:**

1. Node type cost (minimum 2.05), rows per type key in reverse hash order, `primaryTypes:`/`mixinTypes:` text.
2. Reference cost (1), rows for `PROPERTY([p]|*, 'Reference'|'WeakReference')`, plan text.
3. Tests for QI §8.1 #15–#17 and QE §14 #5, #6, #26, #27.

- **Done when:** `cargo +stable test -p froe --lib query::indexes::node_type` passes with QI §8.1 #16–#17 rows and plan texts.
