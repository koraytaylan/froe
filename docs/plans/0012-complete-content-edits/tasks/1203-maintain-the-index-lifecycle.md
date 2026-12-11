---
id: maintain-the-index-lifecycle
title: Maintain The Index Lifecycle
workstream: "0012"
kind: task
depends_on: [complete-session-values-and-constraints]
gated: false
touches:
  - crates/froe/src/writer/content_edit/index_maintenance.rs
  - crates/froe/src/writer/content_edit/index_maintenance/lifecycle.rs
  - crates/froe/src/writer/content_edit/index_maintenance/hybrid.rs
  - crates/froe/src/writer/content_edit/index_maintenance/lifecycle_tests.rs
  - crates/froe/src/index/value_pattern.rs
  - crates/froe/src/index/lucene/term_lookup.rs
status: done
merged_as: "f0a9a67"
---
# Maintain The Index Lifecycle

Implement `docs/analysis/write-index-lifecycle.md`: definition edits, synchronous reindex in the commit, nested definitions, the disabler, counters, mounts, hybrid `:property-index` with a read-only Lucene term lookup, `valuePattern` through 1201, a synchronous Lucene definition rebuilt by plan 0010's reindex, and the failures F-1 to F-12 as refusals naming Oak's exception.

**Steps:**

1. Implement the specification section by section, citing it in module documentation.
2. Add a unit test per specified behaviour and per Oak failure it mirrors, replacing the plan 0011 refusal tests the area lifts.
3. Run the plan's checks: format, clippy, tests, doc, the line gate and whitespace.

- **Done when:** each of the spec's behaviours and failures has a test, the incremental-equals-rebuild equivalence test covers nested definitions, and `cargo test -p froe` passes.
