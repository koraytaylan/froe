---
id: complete-session-values-and-constraints
title: Complete Session Values And Constraints
workstream: "0012"
kind: task
depends_on: [complete-the-session-layer]
gated: false
touches:
  - crates/froe/src/writer/content_edit/session.rs
  - crates/froe/src/writer/content_edit/session/constraints.rs
  - crates/froe/src/writer/content_edit/session/locks.rs
  - crates/froe/src/writer/content_edit/session/counters.rs
  - crates/froe/src/writer/content_edit/tree/session.rs
  - crates/froe/src/writer/content_edit/hooks/type_editor.rs
status: done
merged_as: "c2c5057"
---
# Complete Session Values And Constraints

Implement the value half of `docs/analysis/write-session-semantics.md`: protected-item checks and value conversion, autocreated values with `--user`, `--now` and `--time-zone`, mixin removal, `set-primary-type`, default primary types, `lock`/`unlock`, atomic counters, and every value constraint through task 1201's engine.

**Steps:**

1. Protection and conversion on every generic operation; the generated-value log.
2. Autocreate, mixin removal, primary-type change and default type, as the specification's §1–§3 and §8.
3. Locks, atomic counters and value constraints (§6, §7, §9), each lifted refusal's test replaced by a reproduction test.

- **Done when:** every behaviour in the specification has a unit test, no refusal of plan 0011 that the specification lifts remains, and `cargo test -p froe` passes.
