---
id: read-node-type-sets
title: Read Node Type Sets
workstream: "0013"
kind: task
depends_on: [lay-out-the-index-modules, define-the-query-model]
gated: false
touches:
  - crates/froe/src/query/indexes/type_registry/mod.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::indexes::type_registry'
status: done
merged_as: "5e8643d8"
---
# Read Node Type Sets

`NodeStateNodeTypeInfoProvider` over `/jcr:system/jcr:nodeTypes` (QE §4.1, QI §2.5): `NodeTypeInfo` with supertypes, primary and mixin subtypes as Java hash sets built in Oak's insertion order, mixin-ness, and `rep:namedSingleValuedProperties` for wildcard columns (QL §4.3).

**Steps:**

1. Read the compiled registry and build each set as Oak does.
2. Answer unknown types as the parser's refusal expects.
3. Tests over a fixture registry with `nt:base`, `nt:folder`, `sling:Folder`, `sling:OrderedFolder`, `mix:referenceable` and a custom mixin.

- **Done when:** `cargo +stable test -p froe --lib query::indexes::type_registry` passes with the QE §14 #5–#6 and QI §8.1 #16 sets in Java hash order.
