---
id: parse-full-text-and-like
title: Parse Full Text And LIKE
workstream: "0013"
kind: task
depends_on: [lay-out-the-language-modules, define-the-query-model]
gated: false
touches:
  - crates/froe/src/query/language/fulltext/mod.rs
  - crates/froe/src/query/language/fulltext/parser.rs
  - crates/froe/src/query/language/fulltext/like.rs
  - crates/froe/src/query/language/fulltext/excerpt.rs
  - crates/froe/tests/fixtures/query/sql2-fulltext.txt
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::language::fulltext'
status: done
merged_as: "7f71be3b"
---
# Parse Full Text And LIKE

Oak's `FullTextParser`, `FullTextTerm` and `LikePattern` (QL §8, QI §4.2): the expression the filter carries, its `EXPLAIN` text, its evaluation without an index, `LIKE` matching and bounds. `excerpt.rs` is created empty for `provide-simple-excerpts`.

**Steps:**

1. `parse` (QL §8.2) with the `Invalid expression`/`FullText expression:` texts, the nesting bound, and inference-prefix stripping (QL §8.5).
2. `evaluate` (QL §8.3, §8.6) lower-casing under the pinned locale; `isNot` and text forms (QI §4.2).
3. `LikePattern` (QL §8.4) over UTF-16 with escapes and bounds.
4. Copy `sql2-fulltext.txt` and run it; tests for every production and error text of QL §8.

- **Done when:** `cargo +stable test -p froe --lib query::language::fulltext` passes with every production and error text of QL §8 and every `sql2-fulltext.txt` vector.
