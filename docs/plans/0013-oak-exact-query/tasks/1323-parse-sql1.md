---
id: parse-sql1
title: Parse SQL-1
workstream: "0013"
kind: task
depends_on: [parse-sql2]
gated: false
touches:
  - crates/froe/src/query/language/sql2/sql1.rs
  - crates/froe/tests/fixtures/query/sql1.txt
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::language::sql2'
status: done
merged_as: "d7b77eff"
---
# Parse SQL-1

The JCR 1.0 `sql` dialect (QL §6): the parser in SQL-1 mode, its `jcr:path`/`jcr:score` columns and its `LIKE`/`CONTAINS` forms.

**Steps:**

1. Implement the SQL-1 rules the parser consults in SQL-1 mode.
2. Copy Oak's `sql1.txt` and run every vector.

- **Done when:** Every vector of `sql1.txt` yields Oak's statement or exception text, none skipped.
