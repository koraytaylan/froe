---
id: normalise-and-build-alternatives
title: Normalise And Build Alternatives
workstream: "0013"
kind: task
depends_on: [lay-out-the-engine-modules, parse-sql2]
gated: false
touches:
  - crates/froe/src/query/engine/normalise/mod.rs
  - crates/froe/src/query/engine/normalise/union_conversion.rs
  - crates/froe/tests/fixtures/query/sql2_explain.txt
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::engine::normalise'
status: done
merged_as: "760df23f"
---
# Normalise And Build Alternatives

`simplify`, `convertToUnion`, `buildAlternativeQuery` and `recomposeStatement` (QL §10, QE §2.2): `HashSet` order of `OR` operands by constraint text hash, the `LinkedHashSet` `AND` distribution under `SQL2_OPTIMIZATION_2`, `MAX_UNION`, the left-deep tree built from the end, and the `init` order (conversion before `simplify`).

**Steps:**

1. `simplify` (QL §10.2).
2. `convert_to_union` for `OR`, `AND` and the rest.
3. `build_alternative` and `recompose_statement`.
4. Copy `sql2_explain.txt`; test `SQL2OptimiseQueryTest`'s expectations and every statement column of `sql2_explain.txt`.

- **Done when:** Every `SQL2OptimiseQueryTest` expectation and every `sql2_explain.txt` statement column reproduce exactly.
