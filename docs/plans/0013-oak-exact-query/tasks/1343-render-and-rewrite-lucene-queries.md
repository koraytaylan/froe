---
id: render-and-rewrite-lucene-queries
title: Render And Rewrite Lucene Queries
workstream: "0013"
kind: task
depends_on: [lay-out-the-text-modules]
gated: false
touches:
  - crates/froe/src/index/lucene/search/text/query_text/mod.rs
  - crates/froe/src/index/lucene/search/text/query_text/to_string.rs
  - crates/froe/src/index/lucene/search/text/query_text/rewrite.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib index::lucene::search::text::query_text'
status: done
merged_as: "a0f278d0"
---
# Render And Rewrite Lucene Queries

Lucene 4.7.2 `Query.toString(field)` for every class Oak builds (QI §4.7) with `Float.toString` boosts, and the rewrites that change the tree before weighting (QI §5.3.1).

**Steps:**

1. `to_string` for every query class, occur prefixes, nesting and boosts.
2. `rewrite` for single-clause Boolean, MatchAll and MultiPhrase as QI §5.3.1 lists.
3. Tests from QI §4.7–§4.8.

- **Done when:** `cargo +stable test -p froe --lib index::lucene::search::text::query_text` passes with every `toString` form of QI §4.7.
