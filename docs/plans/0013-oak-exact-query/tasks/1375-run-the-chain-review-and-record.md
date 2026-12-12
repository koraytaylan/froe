---
id: run-the-chain-review-and-record
title: Run The Chain Review And Record
workstream: "0013"
kind: task
depends_on: [neutralize-every-query-guard]
gated: false
touches:
  - docs/plans/STATUS.md
  - docs/plans/0013-oak-exact-query/STATUS.md
  - docs/plans/0013-oak-exact-query/ARCHITECTURE.md
checks:
  - name: task
    command: 'git diff --check'
status: done
merged_as: "d6cdf7c4, 8e38d386, e9c560fa, b684b109, 7bffd0ff"
---
# Run The Chain Review And Record

Run the full `interop_full` chain, run a frozen independent review against the pinned Oak 1.90.0 and Lucene 4.7.2 sources and fix its findings, and record the plan done.

**Steps:**

1. Run `interop_full` from a fresh `generate`; record the result in the verification report.
2. Run a frozen independent review; fix its findings with regressions, recording each.
3. Confirm `QueryError::not_built` is unreachable.
4. Record the tasks, `STATUS.md` and the roll-up row as done.

- **Done when:** `interop_full` passes, the review's findings are fixed or recorded, and the plan records show plan 0013 done.
