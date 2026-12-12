---
id: prove-the-languages-against-oak
title: Prove The Languages Against Oak
workstream: "0013"
kind: task
depends_on: [wire-the-query-api, expose-the-query-command, lay-out-the-query-phases]
gated: false
touches:
  - crates/froe-cli/tests/interop/query/phases/languages.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe-cli --features interop --no-run'
status: done
merged_as: "3b6666b9"
---
# Prove The Languages Against Oak

Compare froe with Oak through the shared comparison for QL §14 cases 1–38, one named case per specification case.

**Steps:**

1. Implement the `languages` phase's cases over the fixtures.
2. Run the phase in the pinned image; fix nothing outside this file — a difference is reported to the task owning the behaviour.
3. Record the result for `chain-the-query-phases`.

- **Done when:** The `query::phases::languages` phase passes in the pinned image with every listed case compared and none skipped.
