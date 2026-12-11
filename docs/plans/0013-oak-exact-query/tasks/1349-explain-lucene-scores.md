---
id: explain-lucene-scores
title: Explain Lucene Scores
workstream: "0013"
kind: task
depends_on: [collect-sort-and-page-hits]
gated: false
touches:
  - crates/froe/src/index/lucene/search/scoring/searcher/explanation.rs
  - crates/froe-cli/tests/interop/judge/ExplanationVectors.java
  - crates/froe/tests/fixtures/lucene-explanation-vectors.tsv
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib index::lucene::search::scoring::searcher'
status: done
merged_as: "63bbcd75"
---
# Explain Lucene Scores

`Weight.explain` for every scorer and `Explanation.toString` (QI §5.8, §6.8) — the `oak:scoreExplanation` column.

**Steps:**

1. `Explanation` and its text with `Float.toString`.
2. `explain` for term, phrase, Boolean (coord, BS1/BS2) and constant score.
3. `ExplanationVectors.java` (hand-run) printing `searcher.explain(query, doc).toString()` over the search fixture; replay it.

- **Done when:** Every explanation of `lucene-explanation-vectors.tsv` reproduces exactly.
