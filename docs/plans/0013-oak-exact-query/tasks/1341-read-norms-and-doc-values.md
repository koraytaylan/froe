---
id: read-norms-and-doc-values
title: Read Norms And Doc Values
workstream: "0013"
kind: task
depends_on: [open-lucene-segments-for-search]
gated: false
touches:
  - crates/froe/src/index/lucene/search/reader/doc_values/mod.rs
  - crates/froe/src/index/lucene/search/reader/doc_values/norms.rs
  - crates/froe/src/index/lucene/search/reader/doc_values/numeric.rs
  - crates/froe/src/index/lucene/search/reader/doc_values/sorted.rs
  - crates/froe/src/index/lucene/search/reader/doc_values/tests.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib index::lucene::search::reader::doc_values'
status: done
merged_as: "f05af861"
---
# Read Norms And Doc Values

`Lucene42NormsProducer` (four encodings; froe's TABLE 1 / GCD 3 codes) and `Lucene45DocValuesProducer` (NUMERIC delta/GCD/table with the missing bitset; BINARY fixed, variable, prefix-compressed; SORTED with ordinal lookups; SORTED_SET with global ordinals), the `_Lucene45_0` suffix, and `byte315ToFloat` (QI §5.13 gaps 5–6).

**Steps:**

1. Norms and `byte315_to_float`.
2. NUMERIC and BINARY.
3. SORTED and SORTED_SET with `OrdinalMap`.
4. Round-trip tests against the writer's own output and the plan 0009 corpus.

- **Done when:** `cargo +stable test -p froe --lib index::lucene::search::reader::doc_values` passes with every encoding the writer produces read back exactly.
