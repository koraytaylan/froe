---
id: prepare-and-apply-the-edit
title: Prepare And Apply The Edit Under The Lock
workstream: "0011"
kind: task
depends_on: [write-the-content-edit-safety-case, implement-structural-operations, write-binary-values, validate-node-types-and-hooks, maintain-synchronous-indexes]
gated: false
touches:
  - crates/froe/src/writer/content_edit/plan.rs
  - crates/froe/src/writer/content_edit/prepared.rs
  - crates/froe/src/writer/content_edit/apply.rs
  - crates/froe/src/writer/content_edit/tests.rs
  - crates/froe/src/writer/fault_injection/mod.rs
  - docs/plans/0011-surgical-content-edits/ARCHITECTURE.md
status: done
merged_as: "2dfc315"
---
# Prepare And Apply The Edit Under The Lock

**Steps:**

1. Lockless `plan` producing the dry-run report (resolved changes, index entries added/removed per definition, async definitions to catch up, refusals).
2. `PreparedEdit::prepare` following the plan 0007 skeleton: repository-shape check, lock, replan, re-evaluate preconditions and `--expect-head`, fingerprint.
3. `apply`: write into fresh archives, verify new subtrees in session, one compare-and-set, flush, reopen and verify.
4. Arm a fault cutpoint at each boundary of the mutation table and a process-death test for the flush; assert each documented prefix.
5. Fill the guards table (with neutralization evidence) and the fault table in `ARCHITECTURE.md`.

- **Done when:** every mutation-table row has a passing named regression asserting its prefix, and every guard has a neutralization test showing the failure it prevents.
