---
id: compute-default-similarity
title: Compute Default Similarity
workstream: "0013"
kind: task
depends_on: [lay-out-the-scoring-modules]
gated: false
touches:
  - crates/froe/src/index/lucene/search/scoring/similarity/mod.rs
  - crates/froe/src/index/lucene/search/scoring/similarity/normalization.rs
  - crates/froe-cli/tests/interop/judge/ScoringVectors.java
  - crates/froe/tests/fixtures/lucene-scoring-vectors.tsv
  - crates/froe/tests/fixtures/lucene-scoring-index.txt
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib index::lucene::search::scoring::similarity'
status: done
merged_as: "394c2e40"
---
# Compute Default Similarity

`DefaultSimilarity` and the normalization of `createNormalizedWeight` in Java `float`/`double` order (QI §5.3–§5.4): `idf` with `Math.log`, phrase idf, `tf` as `sqrt`, `lengthNorm` and byte-315, `queryNorm`, `coord`, `getValueForNormalization`/`normalize`, boosts; and the Java vectors every scoring task replays.

**Steps:**

1. Similarity functions with Java's operand types and order.
2. Normalization helpers the weights call (QI §5.3.2).
3. `ScoringVectors.java`, a hand-run generator in the pinned image (the `CodecVectors` convention): Lucene's own values for a corpus of statistics, lengths, boosts; the float sums and coord products `BooleanScorer`/`BooleanScorer2` form for given sub-scores; per-document scores of term, phrase and Boolean queries over a small index it writes as hex into `lucene-scoring-index.txt`.
4. Replay the formula vectors bit for bit.

- **Done when:** Every formula row of `lucene-scoring-vectors.tsv` reproduces bit for bit.
