---
id: render-the-ast-text
title: Render The AST Text
workstream: "0013"
kind: task
depends_on: [convert-and-compare-values]
gated: false
touches:
  - crates/froe/src/query/model/ast.rs
  - crates/froe/src/query/model/ast/text.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::model::ast'
status: done
merged_as: "7056491f"
---
# Render The AST Text

Every AST node's `toString` (QL §9): `EXPLAIN`'s statement, a union branch's recomposed statement, and `ConstraintImpl.hashCode()` (`toString().hashCode()`), which orders `OrImpl.convertToUnion`'s `HashSet` (QE §2.2).

**Steps:**

1. `Display` for every constraint, operand, static operand (literal quoting, `cast(… as …)`, `BigDecimal` text), column, ordering, selector, join and statement (QL §9).
2. `JavaHashed` for `Constraint` (text hash, text equality).
3. Table tests for every node kind QL §9 lists, built as ASTs by hand.

- **Done when:** `cargo +stable test -p froe --lib query::model::ast` passes with a case for every AST node kind QL §9 lists.
