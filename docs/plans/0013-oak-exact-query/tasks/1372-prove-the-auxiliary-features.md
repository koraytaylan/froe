---
id: prove-the-auxiliary-features
title: Prove The Auxiliary Features
workstream: "0013"
kind: task
depends_on: [wire-the-query-api, expose-the-query-command, lay-out-the-query-phases]
gated: false
touches:
  - crates/froe-cli/tests/interop/query/phases/auxiliary.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe-cli --features interop --no-run'
status: done
merged_as: "f6df5b8f"
---
# Prove The Auxiliary Features

Compare froe with Oak through the shared comparison for QI §8.5 cases 1–18, one named case per specification case. Case 18 compares against Oak after the async cycle and a restart, as SCOPE decides.

**Steps:**

1. Implement the `auxiliary` phase's cases over the fixtures.
2. Run the phase in the pinned image; fix nothing outside this file — a difference is reported to the task owning the behaviour.
3. Record the result for `chain-the-query-phases`.

- **Done when:** The `query::phases::auxiliary` phase passes in the pinned image with every listed case compared and none skipped.
