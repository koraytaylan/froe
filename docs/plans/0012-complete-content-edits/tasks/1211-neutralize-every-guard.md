---
id: neutralize-every-guard
title: Neutralize Every Guard
workstream: "0012"
kind: task
depends_on: [prove-the-areas-against-oak]
gated: false
touches:
  - docs/plans/0011-surgical-content-edits/ARCHITECTURE.md
  - docs/plans/0012-complete-content-edits/ARCHITECTURE.md
status: done
merged_as: "2dfc315"
---
# Neutralize Every Guard

For every guard of plans 0011 and 0012, disable only that guard in an isolated copy, run its regression, record the observed failure, and restore.

**Steps:**

1. List every guard of both plans with its regression.
2. For each, in an isolated copy with its own target directory, disable only that guard, run its regression, keep the labelled log, restore.
3. Record the neutralization and the observed failure in each plan's guard table.

- **Done when:** both plans' guard tables have a neutralization and an observed failing result in every row.
