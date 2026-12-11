---
id: provide-simple-excerpts
title: Provide Simple Excerpts
workstream: "0013"
kind: task
depends_on: [parse-full-text-and-like, settle-the-open-questions-against-oak]
gated: false
touches:
  - crates/froe/src/query/language/fulltext/excerpt.rs
  - docs/analysis/query-excerpts.md
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::language::fulltext::excerpt'
status: done
merged_as: "45d5a7ca"
---
# Provide Simple Excerpts

Oak's `SimpleExcerptProvider` (QL §12.8), which the specification left unspecified byte for byte (QL open question 1): specify it from the 1.90.0 source and the observations the open-questions task recorded, then implement it.

**Steps:**

1. Write `docs/analysis/query-excerpts.md`: fragment selection, HTML escaping, highlighting (case-insensitive), the OAK-318 `rep:excerpt(.)` form, source-cited.
2. Implement it.
3. Tests from every example of the new specification.

- **Done when:** `cargo +stable test -p froe --lib query::language::fulltext::excerpt` passes with every example of `query-excerpts.md` reproduced.
