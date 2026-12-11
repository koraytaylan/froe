---
id: collect-sort-and-page-hits
title: Collect Sort And Page Hits
workstream: "0013"
kind: task
depends_on: [rewrite-multi-term-queries, score-terms-phrases-and-conjunctions, score-boolean-queries]
gated: false
touches:
  - crates/froe/src/index/lucene/search/scoring/searcher/mod.rs
  - crates/froe/src/index/lucene/search/scoring/searcher/collector.rs
  - crates/froe/src/index/lucene/search/scoring/searcher/comparator.rs
  - crates/froe/src/index/lucene/search/scoring/searcher/explanation.rs
  - crates/froe-cli/tests/interop/judge/SearchVectors.java
  - crates/froe/tests/fixtures/lucene-search-vectors.txt
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib index::lucene::search::scoring::searcher'
status: done
merged_as: "06c9c20f"
---
# Collect Sort And Page Hits

`IndexSearcher` (QI §5.1–§5.3, §5.7): weight creation over the query tree (rewrite, normalization), leaves in order with live docs, `TopScoreDocCollector` (in and out of order, doc-id ties), `TopFieldCollector` with score, doc, STRING (missing first/last, BytesRef order) and numeric (missing as 0) comparators, the doc-values type-mismatch failure, `search` and `searchAfter`. `explanation.rs` is created empty for `explain-lucene-scores`.

**Steps:**

1. Weight creation and the search loop.
2. Both collectors and `searchAfter`.
3. Comparators and the type-mismatch rule (QI §5.7.3).
4. `SearchVectors.java` (hand-run): a multi-segment index with deletions and doc values written as hex, and Lucene's top docs, score bits and sorted orders with `searchAfter` pages for a query corpus; replay it, including the Boolean per-document scores of the scoring vectors.

- **Done when:** Every query of `lucene-search-vectors.txt` returns Lucene's documents, order and score bits.
