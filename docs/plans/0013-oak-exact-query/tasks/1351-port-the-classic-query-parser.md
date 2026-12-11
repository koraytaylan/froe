---
id: port-the-classic-query-parser
title: Port The Classic Query Parser
workstream: "0013"
kind: task
depends_on: [render-and-rewrite-lucene-queries, settle-the-open-questions-against-oak]
gated: false
touches:
  - crates/froe/src/index/lucene/search/text/classic_parser/mod.rs
  - crates/froe/src/index/lucene/search/text/classic_parser/grammar.rs
  - crates/froe/src/index/lucene/search/text/classic_parser/build.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib index::lucene::search::text::classic_parser'
status: done
merged_as: "3b47d73c"
---
# Port The Classic Query Parser

The classic `QueryParser` for `native('lucene', …)` (QI §6.7): `QueryParserBase` defaults for `LUCENE_47`, the grammar, date range endpoints under the image's locale and time zone as pinned, and `ParseException` texts.

**Steps:**

1. Grammar and tokens with the nesting bound.
2. Query building with Oak's defaults.
3. Range endpoints and dates under the pinned locale.
4. Tests from QI §6.7 and §8.5 #15.

- **Done when:** `cargo +stable test -p froe --lib index::lucene::search::text::classic_parser` passes with QI §8.5 #15's query texts and refusal.
