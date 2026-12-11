---
id: highlight-with-weighted-spans
title: Highlight With Weighted Spans
workstream: "0013"
kind: task
depends_on: [render-and-rewrite-lucene-queries]
gated: false
touches:
  - crates/froe/src/index/lucene/search/text/fallback_highlight/mod.rs
  - crates/froe/src/index/lucene/search/text/fallback_highlight/span_extractor.rs
  - crates/froe/src/index/lucene/search/text/fallback_highlight/memory_index.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib index::lucene::search::text::fallback_highlight'
status: done
merged_as: "95e6f6b2"
---
# Highlight With Weighted Spans

The fallback `Highlighter` (QI §6.2.2): `WeightedSpanTermExtractor` with phrase positions, the one-document in-memory index for multi-term rewrite, the fragmenter and `<strong>` formatter over the index analyzer's token streams with offsets.

**Steps:**

1. Span term extraction.
2. The in-memory index.
3. Fragmenting, scoring and formatting.
4. Tests for QI §8.5 #1–#2 shapes.

- **Done when:** `cargo +stable test -p froe --lib index::lucene::search::text::fallback_highlight` passes with QI §8.5 #1–#2 fragments reproduced.
