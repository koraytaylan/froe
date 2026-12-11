# Plan 0011 — Surgical Content Edits — ✅ Done

The roll-up row in [../STATUS.md](../STATUS.md) must stay in sync with this file. Task-level truth lives in [tasks/](tasks/) frontmatter; Makina's integration coordinator updates both layers.

- **Status:** ✅ Done.
- **Goal:** `froe get` reads any node or property by path; `froe apply` and the one-shot `set`/`remove`/`move`/`copy` commands change content in a stopped repository in one head move per batch, keeping synchronous indexes exactly as Oak's commit would and leaving asynchronous ones to their lane.
- **Root cause:** froe can commit only through the library, only by child replacement, and runs none of Oak's commit hooks, so a direct write to indexed content leaves synchronous property indexes stale.
- **Approach:** safety case and hook-chain specification first; a typed JSON-lines edit format that round-trips with `get`; a path-trie spine rewriter that writes each touched node once; incremental property-family index maintenance proved equal to plan 0007's rebuild; the established prepare/apply skeleton; an interop phase whose oracle is Oak applying the same batch through JCR; frozen review.
- **Progress:** 14/14 tasks done; 0 blocked; 0 dropped.
- **Integration:** `done`; run —; base `develop` @ `c413a1ac8a9de41e77b1e247f54adf5677ad6e33`; validation base —; mode —; final integration `f7bfba54a3d28dcf7b5ab70d55b25b1da74cbd37`, together with plan 0012.
- **Exceptions:** The plan landed in fewer commits than tasks. `bc06ae9` carries 1101–1104 (the safety case, `docs/analysis/write-content-edits.md`, the format and `froe get`), `006c547` carries 1105, and `9b63593` carries 1106–1109 and 1111 and the code of 1110. Three tasks were completed by later work, and their `merged_as` names the commit that met the done-when criterion:
  - **1110.** The guard neutralizations were run by plan 0012's task 1211 (`2dfc315`). The plan's guard table now records a neutralization and an observed failure in every row.
  - **1112.** The `content_edit` phase passed alone on 2026-12-09 (`a966527`). It first passed inside a full `interop_full` chain on 2026-12-10, in plan 0012's task 1212 (`6166e59`).
  - **1113.** The review, interoperability record, verification report and known gaps are in `ARCHITECTURE.md` (`a966527`). The feature-map and `docs/index.md` updates of its step 3 landed with plan 0012's task 1209 (`e44fb2d`).

  The independent adversarial review covered `bc06ae9`, `006c547` and `9b63593`, checked against the pinned Oak source. It found four defects, all fixed in `b7f0223` with regressions:
  - a move of a node copied earlier in the batch lost its `:source-path`;
  - a node removed and re-placed at its own path was reported as a removal plus an addition;
  - a mixin whose residual definitions matched an item was removed without a check;
  - a rename took a hidden child as the next sibling.

  After the plan, `e901c30` made the dry run keep no binary content in memory and listed `content_edit` in `scripts/interop-fixture.sh`. The "refusals broader than Oak" in `ARCHITECTURE.md` § Known gaps were the starting point of plan 0012, which reproduces them or names Oak's own failure for each. That list describes this plan's range, not the current code.
- **Known gaps** (these are index-command gaps that content edits make visible; plan 0012's status records them in full):
  - **The offline reindex refuses nested definitions.** A content edit rebuilds a nested definition inside its commit, but `froe index reindex` does not. Reachable whenever such a definition is named with `--index` or flagged `reindex = true`. The refusal is by name.
  - **`froe index import` writes only under `/oak:index`.** It does not refuse a nested definition. Found in the record review; fix in progress. Reachable through `froe index dump` → `froe index import` of a nested asynchronous Lucene definition.
- **Outcome:** `froe get` reads any node or property by path. `froe apply` and the one-shot edit commands change a stopped repository in one head move per batch, keep the synchronous property-family indexes as Oak's commit would, and leave asynchronous indexes to their lane. Oak's own commit of the same batch is the oracle.

_Last updated: 2026-12-11, against `develop` @ `f7bfba5`._
