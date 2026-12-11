---
id: define-the-query-model
title: Define The Query Model
workstream: "0013"
kind: task
depends_on: [lay-out-the-query-module, hash-any-key-in-java-order]
gated: false
touches:
  - crates/froe/src/query/model/mod.rs
  - crates/froe/src/query/model/settings.rs
  - crates/froe/src/query/model/values.rs
  - crates/froe/src/query/model/ast.rs
  - crates/froe/src/query/model/filter.rs
  - crates/froe/src/query/model/index_api.rs
checks:
  - name: task
    command: 'cargo +stable clippy --workspace --all-targets -- -D warnings'
status: done
merged_as: "b6f99a90"
---
# Define The Query Model

The frozen data types every query track compiles against (`ARCHITECTURE.md` § Interfaces): the image's settings, property values, the AST and full-text expression, the filter, and the engine–index contract (`QueryIndex`, `IndexPlan`, `Cursor`, `IndexRow`, `QueryContext`, `NodeTypeInfo`, `RowView`, `OrderEntry`). Types only; behaviour belongs to the tasks that own these files afterwards.

**Steps:**

1. `settings.rs`: the constants of QL §2.2 and QE §1.2–§1.3, including the nesting bound of `R-query-stack-depth`.
2. `values.rs`: `PropertyType`, `Value`, `PropertyValue`, `JavaBigDecimal` as a type.
3. `ast.rs`: every node of QL §4 and the full-text expression of QL §8.2 as plain data.
4. `filter.rs`: `Filter`, `PropertyRestriction`, `PathRestriction` with QE §4.3's fields, over `java_hash`'s generic collections.
5. `index_api.rs`: the engine–index contract.
6. Build and lint.

- **Done when:** `cargo +stable clippy --workspace --all-targets -- -D warnings` passes with every type § Interfaces lists for the query model defined.
