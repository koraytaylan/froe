---
id: walk-property-index-entries
title: Walk Property Index Entries
workstream: "0013"
kind: task
depends_on: [lay-out-the-index-modules, define-the-query-model, expose-index-planning-helpers]
gated: false
touches:
  - crates/froe/src/query/indexes/property/mod.rs
  - crates/froe/src/query/indexes/property/mirror.rs
  - crates/froe/src/query/indexes/property/unique.rs
  - crates/froe/src/query/indexes/property/counting.rs
  - crates/froe/src/query/indexes/property/plan.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::indexes::property'
status: done
merged_as: "a41d06af"
---
# Walk Property Index Entries

The query side of the mirror and unique strategies (QI §2.3–§2.4): `PathIterator` exactly (keys from a Java hash set visited in reverse, depth-first in raw child order, `ALL_CHILDREN` pruning, `knownPaths` dedup, the 10000-step read limit), the unique query in forward order, and both `count` estimates with Java `long`/`double` arithmetic and `Math.pow`. `plan.rs` is created empty for `plan-the-property-index`.

**Steps:**

1. Mirror `query` and `PathIterator` (QI §2.3.1–§2.3.2).
2. Mirror `count` with `CountingNodeVisitor`, `:count_*` counters and sampling (QI §2.3.3).
3. Unique `query` and `count` (QI §2.4).
4. Tests over fixture `:index` trees for QI §8.1 #1–#4, #9, #11.

- **Done when:** `cargo +stable test -p froe --lib query::indexes::property` passes with QI §8.1 #1–#4 and #9 orders reproduced over fixture `:index` trees.
