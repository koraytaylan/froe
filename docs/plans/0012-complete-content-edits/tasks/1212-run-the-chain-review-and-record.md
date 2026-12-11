---
id: run-the-chain-review-and-record
title: Run The Chain Review And Record
workstream: "0012"
kind: task
depends_on: [neutralize-every-guard]
gated: false
touches:
  - docs/plans/STATUS.md
  - docs/plans/0011-surgical-content-edits/STATUS.md
  - docs/plans/0012-complete-content-edits/STATUS.md
  - docs/plans/0012-complete-content-edits/ARCHITECTURE.md
status: done
merged_as: "29d91121"
---
# Run The Chain Review And Record

Run the full `interop_full` chain, run a frozen independent review against the pinned Oak source and fix its findings, and record plans 0011 and 0012 as done.

**Steps:**

1. Run `interop_full` from a fresh `generate` and record the result.
2. Run a frozen independent review against the pinned Oak source; fix its findings with regressions.
3. Record both plans' tasks, status files and roll-up rows as done.

- **Done when:** `interop_full` passes, the review's findings are fixed or recorded, and the plan records show both plans done.
