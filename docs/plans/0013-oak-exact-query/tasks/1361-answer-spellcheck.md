---
id: answer-spellcheck
title: Answer Spellcheck
workstream: "0013"
kind: task
depends_on: [lay-out-the-lucene-auxiliary-modules, collect-sort-and-page-hits]
gated: false
touches:
  - crates/froe/src/query/indexes/lucene/auxiliary/spellcheck.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::indexes::lucene::auxiliary::spellcheck'
status: done
merged_as: "6eb5cb98"
---
# Answer Spellcheck

`spellcheck()` as a `LuceneFeature` (QI §6.4): `DirectSpellChecker` over `:spellcheck` terms with Levenshtein candidates, the phrase re-check on `:fulltext`, row order.

**Steps:**

1. Candidates and scoring.
2. Re-check and virtual rows.
3. Tests for QI §8.5 #11 and QE §14 #33.

- **Done when:** `cargo +stable test -p froe --lib query::indexes::lucene::auxiliary::spellcheck` passes with QI §8.5 #11 rows.
