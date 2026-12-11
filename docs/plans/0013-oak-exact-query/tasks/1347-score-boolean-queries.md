---
id: score-boolean-queries
title: Score Boolean Queries
workstream: "0013"
kind: task
depends_on: [compute-default-similarity]
gated: false
touches:
  - crates/froe/src/index/lucene/search/scoring/boolean/mod.rs
  - crates/froe/src/index/lucene/search/scoring/boolean/bs1.rs
  - crates/froe/src/index/lucene/search/scoring/boolean/bs2.rs
  - crates/froe/src/index/lucene/search/scoring/boolean/disjunction.rs
  - crates/froe/src/index/lucene/search/scoring/boolean/required.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib index::lucene::search::scoring::boolean'
status: done
merged_as: "f351f5c2"
---
# Score Boolean Queries

`BooleanWeight` (coord, clause normalization, sub-weights built through a factory the searcher passes in) and every scorer its selection can build (QI §5.5.2, §5.5.4–§5.5.5): BS1 with its bucket arithmetic, BS2, `DisjunctionSumScorer`, `ReqExclScorer`, `ReqOptSumScorer`, `disableCoord`, `minimumNumberShouldMatch`.

**Steps:**

1. `BooleanWeight` and the selection rule.
2. BS1.
3. BS2, disjunction, required/excluded/optional.
4. Tests with fake sub-scorers replaying the Boolean sum and coord vectors bit for bit.

- **Done when:** `cargo +stable test -p froe --lib index::lucene::search::scoring::boolean` passes with every Boolean sum and coord vector reproduced bit for bit.
