---
id: prove-the-engine-and-property-indexes
title: Prove The Engine And Property Indexes
workstream: "0013"
kind: task
depends_on: [wire-the-query-api, expose-the-query-command, lay-out-the-query-phases]
gated: false
touches:
  - crates/froe-cli/tests/interop/query/phases/engine.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe-cli --features interop --no-run'
status: done
merged_as: "2055221c"
---
# Prove The Engine And Property Indexes

Compare froe with Oak through the shared comparison for QE §14 cases 1–45 and QI §8.1 cases 1–19, one named case per specification case.

**Steps:**

1. Implement the `engine` phase's cases over the fixtures.
2. Run the phase in the pinned image; fix nothing outside this file — a difference is reported to the task owning the behaviour.
3. Record the result for `chain-the-query-phases`.

- **Done when:** The `query::phases::engine` phase passes in the pinned image with every listed case compared and none skipped.
