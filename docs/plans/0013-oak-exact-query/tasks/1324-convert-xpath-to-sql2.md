---
id: convert-xpath-to-sql2
title: Convert XPath To SQL-2
workstream: "0013"
kind: task
depends_on: [lay-out-the-language-modules, define-the-query-model]
gated: false
touches:
  - crates/froe/src/query/language/xpath/mod.rs
  - crates/froe/src/query/language/xpath/tokenizer.rs
  - crates/froe/src/query/language/xpath/parser.rs
  - crates/froe/src/query/language/xpath/render.rs
  - crates/froe/src/query/language/xpath/iso9075.rs
  - crates/froe/src/query/language/xpath/optimise.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::language::xpath'
status: done
merged_as: "e9391454"
---
# Convert XPath To SQL-2

Port `XPathToSQL2Converter` up to its rendering (QL §7.1–§7.7, §7.9, §7.10) and `ISO9075` (QL §15). The output is SQL-2 text the SQL-2 parser then parses with `include_selector_name_in_wildcard_columns = false`. `optimise.rs` is created as the identity for `optimise-xpath-statements`.

**Steps:**

1. Tokenizer and prefixes (QL §7.1–§7.2).
2. Location paths, selectors, predicates, operands, functions and path unions into the statement model (QL §7.3–§7.7), nesting bounded by `R-query-stack-depth`.
3. One-line rendering (QL §7.9) and every error text (QL §7.10).
4. `iso9075::{encode, decode}`.
5. Unit tests for every construct of QL §7.3–§7.7 before optimisation.

- **Done when:** `cargo +stable test -p froe --lib query::language::xpath` passes with every construct of QL §7.3–§7.7 and every error text of §7.10 covered.
