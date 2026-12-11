---
id: write-the-content-edit-safety-case
title: Write The Content Edit Safety Case
workstream: "0011"
kind: task
depends_on: []
gated: false
touches:
  - docs/plans/0011-surgical-content-edits/ARCHITECTURE.md
status: done
merged_as: "bc06ae9"
---
# Write The Content Edit Safety Case

`docs/high-risk-changes.md` asks for the safety case before the code. Write the `### Safety case` subsections of this plan's `ARCHITECTURE.md` in the form tasks 0701 and 1011 used, as the living record tasks 1110 and 1113 fill.

**Steps:**

1. **Scope and retention.** Default-safe work: a batch changes exactly the nodes and properties its operations name, the synchronous index entries those changes imply, and the `:count_*` properties Oak's editor would adjust. What must survive unconditionally: every untouched record (by identity), every checkpoint, `/:async` and every lane checkpoint, every async definition's hidden state, every definition the batch's changes cannot reach, `journal.log` history and every archive. What is deliberately made unreachable from the new head: the replaced spine and replaced index records, still reachable from the previous journal entry until `froe compact`.
2. **Authoritative state.** The lockless plan is advisory; `prepare` takes `repo.lock`, replans every operation against the locked head, re-evaluates every `test` precondition and `--expect-head`, re-reads the node-type registry and the definition set, and fingerprints the directory; `apply` rechecks the fingerprint and path identity. No record identity from the lockless plan survives the replan.
3. **Mutation and publication order.** Cite the table under `### Mutation and publication order` by heading and add, per row, the named regression test task 1110 will add.
4. **Interruption prefixes.** For returned errors and abrupt death at each boundary: old head plus unreferenced archives, or new head with every new subtree verified; no third state. State that the compare-and-set is in-memory and the flush fsyncs archives before the single journal append.
5. **Observed outcomes.** `EditOutcome` reports, from observed operations: head before and after, nodes added/changed/removed, properties set/removed, binaries written with bytes, per synchronous definition the entries added and removed, the async definitions that will catch up on their next cycle, and `NothingToDo` when every operation is a no-op (head not moved).
6. **Resources, and stubs.** Memory: the edit tree (operations × path depth), the per-definition delta sets (changed nodes × keys), one child list per rewritten many-child node; the walk of a removed, moved or copied subtree is only taken when a synchronous definition can reach it, with depth-bounded state; binaries are streamed from file, never buffered whole. State the worst case (a `remove-node` of a large subtree under the `nodetype` index) and its bound. Leave stubs for guards, fault tests, interoperability, verification report, known gaps and review, with the headers the guide prescribes.

- **Done when:** every subsection `docs/high-risk-changes.md` names exists under `### Safety case` with content or a named owning task, each mutation-table row names its regression, and `git diff --check` is clean.
