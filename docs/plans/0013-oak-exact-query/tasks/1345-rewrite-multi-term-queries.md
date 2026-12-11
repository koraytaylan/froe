---
id: rewrite-multi-term-queries
title: Rewrite Multi-Term Queries
workstream: "0013"
kind: task
depends_on: [lay-out-the-scoring-modules, read-terms-and-postings]
gated: false
touches:
  - crates/froe/src/index/lucene/search/scoring/multi_term/mod.rs
  - crates/froe/src/index/lucene/search/scoring/multi_term/automaton.rs
  - crates/froe/src/index/lucene/search/scoring/multi_term/levenshtein.rs
  - crates/froe/src/index/lucene/search/scoring/multi_term/numeric_range.rs
  - crates/froe/src/index/lucene/search/scoring/multi_term/rewrite.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib index::lucene::search::scoring::multi_term'
status: done
merged_as: "7c843982"
---
# Rewrite Multi-Term Queries

Multi-term queries (QI §5.6): terms accepted by Prefix, Wildcard (automaton over code points), TermRange, NumericRange (split ranges) and Fuzzy (Levenshtein automata, distance 1–2, transpositions), and the constant-score auto rewrite with `booleanClauseLimit` 1024 and `TooManyClauses`.

**Steps:**

1. Wildcard and prefix automata.
2. Numeric range splitting.
3. Levenshtein automata (shared with spellcheck).
4. Auto rewrite and scoring rewrites, `TooManyClauses` at 1025.
5. Tests over fixture term dictionaries for QI §8.4 #8 shapes.

- **Done when:** `cargo +stable test -p froe --lib index::lucene::search::scoring::multi_term` passes with each class's accepted terms and rewrite choice matching QI §5.6.
