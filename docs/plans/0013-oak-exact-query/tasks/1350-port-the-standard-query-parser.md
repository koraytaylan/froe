---
id: port-the-standard-query-parser
title: Port The Standard Query Parser
workstream: "0013"
kind: task
depends_on: [render-and-rewrite-lucene-queries]
gated: false
touches:
  - crates/froe/src/index/lucene/search/text/standard_parser/mod.rs
  - crates/froe/src/index/lucene/search/text/standard_parser/syntax.rs
  - crates/froe/src/index/lucene/search/text/standard_parser/processors.rs
  - crates/froe/src/index/lucene/search/text/standard_parser/builders.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib index::lucene::search::text::standard_parser'
status: done
merged_as: "8abb673f"
---
# Port The Standard Query Parser

The slice of `lucene-queryparser` 4.7.2 Oak drives (QI §4.5.2, §4.5.5–§4.5.9, §5.10): `StandardSyntaxParser`, the processor pipeline in order (exact remove/root flattening and deleted-node cleanup), term analysis through froe's analyzers with the definition analyzer, and the builders with occur flags, `disableCoord` and boosts.

**Steps:**

1. Syntax parser with Oak's configuration and the nesting bound.
2. Processor pipeline, lower-casing expanded terms under the pinned locale.
3. Term analysis and texts that analyze to nothing.
4. Builders.
5. Tests: every QI §4.8 worked example and QI §8.3 #1–#14 query text.

- **Done when:** `cargo +stable test -p froe --lib index::lucene::search::text::standard_parser` passes with every QI §4.8 example's query text.
