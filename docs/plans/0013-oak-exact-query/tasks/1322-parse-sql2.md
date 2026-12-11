---
id: parse-sql2
title: Parse SQL-2
workstream: "0013"
kind: task
depends_on: [lay-out-the-language-modules, render-the-ast-text]
gated: false
touches:
  - crates/froe/src/query/language/sql2/mod.rs
  - crates/froe/src/query/language/sql2/lexer.rs
  - crates/froe/src/query/language/sql2/parser.rs
  - crates/froe/src/query/language/sql2/operands.rs
  - crates/froe/src/query/language/sql2/sql1.rs
  - crates/froe/tests/fixtures/query/sql2.txt
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::language::sql2'
status: done
merged_as: "dd91d79d"
---
# Parse SQL-2

Port `SQL2Parser` for `JCR-SQL2` (QL §3–§5) into the AST: tokenizer, grammar, `OPTION`, implicit selectors, wildcard columns, `-noLiterals`, the length limit, the nesting bound, and every syntax-error text with its `(*)` marker. Node types are consulted through `NodeTypeInfo`. `sql1.rs` is created empty for `parse-sql1`.

**Steps:**

1. Lexer (QL §3) over UTF-16 positions.
2. Grammar (QL §4) with `R-query-stack-depth` past the frozen depth and the query-length limit (QL §1.2).
3. Error texts (QL §5), number texts through `model::values`.
4. Copy Oak's `sql2.txt` (Apache-2.0, `oak-core` test resources at the 1.90.0 tag) and run every parse and `invalid:` line, comparing parsed statements through their text.

- **Done when:** Every parse and `invalid:` vector of `sql2.txt` yields Oak's statement text or exception text, none skipped.
