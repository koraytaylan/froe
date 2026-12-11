---
id: optimise-xpath-statements
title: Optimise XPath Statements
workstream: "0013"
kind: task
depends_on: [convert-xpath-to-sql2]
gated: false
touches:
  - crates/froe/src/query/language/xpath/optimise.rs
  - crates/froe/tests/fixtures/query/xpath.txt
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::language::xpath'
status: done
merged_as: "a1ca9fc4"
---
# Optimise XPath Statements

The statement optimisation of QL §7.8 under the image's settings (node-type optimisation and union on, `MAX_UNION` 1000, `keepUnionOrder` off, `FT_OAK-12007` off) and Oak's 203 conversion vectors.

**Steps:**

1. Port QL §7.8.1–§7.8.4.
2. Copy Oak's `xpath.txt` and run all 203 `xpath2sql` conversions and `invalid:` lines, comparing after Oak's `formatSQL` transformation.

- **Done when:** All 203 `xpath2sql` vectors and every `invalid:` line of `xpath.txt` match, none skipped.
