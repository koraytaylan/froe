---
id: prove-lucene-planning-and-full-text
title: Prove Lucene Planning And Full Text
workstream: "0013"
kind: task
depends_on: [wire-the-query-api, expose-the-query-command, lay-out-the-query-phases]
gated: false
touches:
  - crates/froe-cli/tests/interop/query/phases/lucene.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe-cli --features interop --no-run'
status: done
merged_as: "bcdc63ca"
---
# Prove Lucene Planning And Full Text

Compare froe with Oak through the shared comparison for QI §8.2 cases 1–18 and §8.3 cases 1–16, one named case per specification case.

**Steps:**

1. Implement the `lucene` phase's cases over the fixtures.
2. Run the phase in the pinned image; fix nothing outside this file — a difference is reported to the task owning the behaviour.
3. Record the result for `chain-the-query-phases`.

- **Done when:** The `query::phases::lucene` phase passes in the pinned image with every listed case compared and none skipped.
