---
id: prove-lucene-scoring
title: Prove Lucene Scoring
workstream: "0013"
kind: task
depends_on: [wire-the-query-api, expose-the-query-command, lay-out-the-query-phases]
gated: false
touches:
  - crates/froe-cli/tests/interop/query/phases/scoring.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe-cli --features interop --no-run'
status: done
merged_as: "856e0902"
---
# Prove Lucene Scoring

Compare froe with Oak through the shared comparison for QI §8.4 cases 1–15, one named case per specification case. Cases 2 and 3 use the staged fixture (a deletion without reindex, two async cycles).

**Steps:**

1. Implement the `scoring` phase's cases over the fixtures.
2. Run the phase in the pinned image; fix nothing outside this file — a difference is reported to the task owning the behaviour.
3. Record the result for `chain-the-query-phases`.

- **Done when:** The `query::phases::scoring` phase passes in the pinned image with every listed case compared and none skipped.
