---
id: count-facets
title: Count Facets
workstream: "0013"
kind: task
depends_on: [lay-out-the-lucene-auxiliary-modules, collect-sort-and-page-hits]
gated: false
touches:
  - crates/froe/src/query/indexes/lucene/auxiliary/facets.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib query::indexes::lucene::auxiliary::facets'
status: done
merged_as: "8fa0f773"
---
# Count Facets

Facets as a `LuceneFeature` (QI §6.3): `<p>_facet` sorted-set counts over all matches with global ordinals, label order (count descending, label byte order), the 10-entry cut, admin secure/statistical modes, JSON escaping.

**Steps:**

1. Planning and field naming (QI §6.3.1).
2. Counting and the column JSON (QI §6.3.2–§6.3.3).
3. Tests for QI §8.5 #6–#9.

- **Done when:** `cargo +stable test -p froe --lib query::indexes::lucene::auxiliary::facets` passes with QI §8.5 #6–#9 facet JSON.
