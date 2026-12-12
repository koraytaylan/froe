---
id: neutralize-every-query-guard
title: Neutralize Every Query Guard
workstream: "0013"
kind: task
depends_on: [chain-the-query-phases]
gated: false
touches:
  - docs/plans/0013-oak-exact-query/ARCHITECTURE.md
checks:
  - name: task
    command: 'git diff --check'
status: done
merged_as: "1a314683"
---
# Neutralize Every Query Guard

For every guard of the guard table, disable only that guard in an isolated copy, run its regression, record the observed failure, and restore.

**Steps:**

1. Confirm the table lists every guard the tasks added, with its regression.
2. For each, in an isolated copy with its own target directory, disable only that guard, run its regression, keep the labelled log, restore.
3. Record the neutralization and observed failure in the table.

- **Done when:** Every row of the guard table has a neutralization and an observed failing result.
