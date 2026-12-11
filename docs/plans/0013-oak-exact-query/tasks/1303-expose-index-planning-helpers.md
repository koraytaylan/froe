---
id: expose-index-planning-helpers
title: Expose Index Planning Helpers
workstream: "0013"
kind: task
depends_on: []
gated: false
touches:
  - crates/froe/src/index/path_filter.rs
  - crates/froe/src/index/value_pattern.rs
  - crates/froe/src/index/counter/mod.rs
  - crates/froe/src/index/definition.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib index::'
status: done
merged_as: "10c13700"
---
# Expose Index Planning Helpers

The query planners read what plans 0006–0010 parse, with the planner's strictness (QI §9.1).

**Steps:**

1. `path_filter.rs`: `are_all_descendants_included(path)` with the excluded-descendant clause (QI §2.2).
2. `value_pattern.rs`: `matches_all_values`, `matches_prefix` (a regex pattern answers false), and ports of `ValuePatternUtil.getLongestPrefix`/`getPrefixForLikeRestriction`.
3. `counter/mod.rs`: expose the approximate count (`max(added / 2, added - removed)`) and map `estimated_node_count` to Oak's numbers (fallback 2000 as maximum, 0 as expected, unknown as no scaling; QE §5.6, QI §2.7).
4. `definition.rs`: keep "present but unreadable" distinct from "absent" under the planner's strict reads, and enumerate definitions in raw `/oak:index` child order.
5. Unit tests for each helper from the QI §2 and §8.1 #6–#10 shapes.

- **Done when:** `cargo +stable test -p froe --lib index::` passes with a test for every helper added.
