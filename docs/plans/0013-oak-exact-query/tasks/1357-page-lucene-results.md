---
id: page-lucene-results
title: Page Lucene Results
workstream: "0013"
kind: task
depends_on: [walk-property-index-entries, explain-lucene-scores, plan-lucene-indexes, build-full-text-lucene-queries]
gated: false
touches:
  - crates/froe/src/query/indexes/lucene/cursor/mod.rs
  - crates/froe/src/query/indexes/lucene/cursor/batches.rs
  - crates/froe/src/query/indexes/lucene/cursor/hybrid.rs
  - crates/froe/src/query/indexes/lucene/cursor/compat.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::indexes::lucene::cursor'
status: done
merged_as: "c78aa85a"
---
# Page Lucene Results

`LucenePropertyIndex` as a `QueryIndex` over a list of `LuceneFeature`s (QI §3.6–§3.7, QE §6.5.5): plans, the description with its `luceneQuery:` line, `loadDocs` in batches of 50, 100, 200 … 100000 with `searchAfter`, a failure inside `loadDocs` as no rows, stored `:path`, path transformation, dedup, the hybrid `:property-index` rows first with score 0, `jcr:score` and `oak:scoreExplanation` columns, and each feature's hooks. `compat.rs` is created empty for `answer-compatibility-version-one`.

**Steps:**

1. `QueryIndex` impl and description.
2. Cursor and batches (QI §3.7, §5.2).
3. Path transformation and the synchronous property-index merge (QI §3.6.2–§3.6.3).
4. Feature hooks and the explanation column.
5. Tests over froe-written indexes for QI §8.2 #13–#17 and §8.4 #12–#14.

- **Done when:** `cargo +stable test -p froe --lib query::indexes::lucene::cursor` passes with QI §8.2 #13–#17 rows in order over froe-written indexes.
