---
id: score-terms-phrases-and-conjunctions
title: Score Terms Phrases And Conjunctions
workstream: "0013"
kind: task
depends_on: [compute-default-similarity, assemble-the-leaf-reader]
gated: false
touches:
  - crates/froe/src/index/lucene/search/scoring/basic/mod.rs
  - crates/froe/src/index/lucene/search/scoring/basic/term.rs
  - crates/froe/src/index/lucene/search/scoring/basic/phrase.rs
  - crates/froe/src/index/lucene/search/scoring/basic/conjunction.rs
  - crates/froe/src/index/lucene/search/scoring/basic/constant.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib index::lucene::search::scoring::basic'
status: done
merged_as: "8999fca1"
---
# Score Terms Phrases And Conjunctions

`TermWeight`/`TermScorer` with norms, exact and sloppy phrase scorers (and the failure on a field without positions), `ConjunctionScorer`, constant-score and match-all (QI §5.5.1, §5.5.3, §5.5.6, §5.5.7).

**Steps:**

1. Term weight and scorer.
2. Phrase and multi-phrase scorers.
3. Conjunction scorer.
4. Constant score and match-all.
5. Replay the term, phrase and conjunction per-document scores of the scoring vectors over the scoring index, bit for bit.

- **Done when:** `cargo +stable test -p froe --lib index::lucene::search::scoring::basic` passes with the term, phrase and conjunction scores equal bit for bit to the vectors.
