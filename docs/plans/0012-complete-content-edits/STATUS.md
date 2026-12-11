# Plan 0012 — Complete Content Edits — 🚧 In progress

The roll-up row in [../STATUS.md](../STATUS.md) must stay in sync with this file. Task-level truth lives in [tasks/](tasks/) frontmatter; Makina's integration coordinator updates both layers.

- **Status:** 🚧 In progress. Every task except 1212 is done. 1212 stays open because its frozen review is not recorded: `ARCHITECTURE.md` § Review is still empty (see Exceptions).
- **Goal:** every edit Oak 1.90.0 accepts through an admin JCR session is reproduced by `froe apply`, every edit it rejects is refused with Oak's failure, and a change to a versionable node creates a new version.
- **Root cause:** plan 0011 refused, by name, every commit-hook effect it did not reproduce.
- **Approach:** seven source-cited specifications (commit `a07ba1d`), then one task per area in dependency order, the interop phase extended with each specification's cases, every guard of plans 0011 and 0012 neutralized, the full chain run, and a frozen review.
- **Progress:** 12/13 tasks done; 0 blocked; 0 dropped.
- **Integration:** `in progress`; run —; base `develop` @ `a07ba1d3474b446b77c14a1297ebabdb48da1f9b`; validation base —; mode —; final integration —. All the code is merged into `develop` up to `f7bfba54a3d28dcf7b5ab70d55b25b1da74cbd37`.
- **Exceptions:**
  - **1212 is not done.** Its done-when needs `interop_full` to pass, the review's findings to be fixed or recorded, and both plans' records to show done.
    - `interop_full` passed on 2026-12-10 (`6166e59`): a fresh `generate`, then all 21 phases.
    - The review ran, and its fixes landed with regressions: F1, F3 and F4 in `a3ae42c`, and the Lucene merge, suggester and `dirListing` fixes in `99622bc`. The guard table cites some of them ("plan 0012 review, F3", the "Review fix" rows).
    - `ARCHITECTURE.md` § Review is still empty. It does not record the frozen range, the full list of findings, or what was done with each, so this record cannot show that every finding was fixed or recorded. Writing that section closes the task.
    - The chain has not been rerun in full since 2026-12-10. The later fixes were proved by `content_edit` and `lucene_reindex` phase runs (below).
  - **Tasks that share a commit, and tasks completed later.** 1110 of plan 0011 and 1211 share `2dfc315`, the neutralization of both plans' guards. 1210 (`7cac8f1`) carried the remaining synchronous Lucene features with the area cases. The phase grew afterwards, from 221 cases to 304.
  - **Findings of the close-out runs.** Each was fixed with a regression, and each is recorded in `ARCHITECTURE.md` § Verification report and `docs/interop.md`:
    - froe ran the security validators before the synchronous indexes, so `U-refused-copy` named `UserValidator` where Oak names `OakConstraint0030`.
    - Three refusals named Oak's failure differently from Oak (`R-refused-permission-store`, `I-5c`, `L19`).
    - Two decided refusals turned out to be deterministic and are now reproduced (`R-ac-root`, `R-ac-collision`).
    - Three differences: a query flushing the session (`U16`), a zero-interval suggester rebuilt per commit (`LI-large-segment`), and the reindex commit's missing `seed` (`FDS-2`).
    - A harness defect: Oak's `PropertyIndexCleaner` switched a hybrid bucket under host load (`a61154d`).
    - Thread-scheduling races in the Lucene path now write one real Oak interleaving instead of being refused (`d67810e`).
    - Lucene document order. Oak numbers a rebuild's documents post-order, children in stored order. froe walked pre-order by name, and the comparisons re-keyed by `:path` hid it. Fixed for the in-commit reindex (`067802e`) and the offline reindex (`a75b6a2`), and the comparisons now require the same document order.
    - A rebuilt synchronous Lucene definition now draws a new `:status` `uid` (`c0e9841`).
  - **Final interop evidence.**
    - On develop `5d07378c`, `content_edit` passed: 301 cases, 211 saved and 93 refused by both, no refusal by froe alone; 16,278 digest lines, 414,601 synchronous Lucene lines and 8,983 data-store lines identical.
    - After the document-order work (merge `f7bfba5`), `content_edit` passed: 304 cases, 214 saved and 93 refused by both; 16,423 digest lines, 414,897 Lucene lines (identical in document order) and 8,999 data-store lines identical. `lucene_reindex` passed, with froe's document order equal to Oak's.
    - `docs/interop.md` does not record these two runs yet.
- **Known gaps:**
  - **The offline reindex refuses nested definitions.** `froe index reindex` refuses every definition that is not a direct child of `/oak:index` (`writer::index::selection::refuse_by_shape`, `NestedDefinition`; `docs/index.md` §5). A content edit does rebuild a nested definition inside its own commit (`write-index-lifecycle.md` §4, interop case `LD-nested-start`). Reachable whenever a nested definition is named with `--index`, or is flagged `reindex = true` in an unnamed run. The refusal is by name and nothing is written.
  - **`froe index import` writes only under `/oak:index`.** The plan accepts any asynchronous Lucene definition that `index-details.txt` names, nested ones included (`lucene_import::plan::plan_one` has no nesting check). The apply then installs each rebuilt definition as the child of `/oak:index` with the path's last name (`lucene_import::apply::rewrite_the_spine`). The reopen check reads the original nested path, which is still there, so it passes. Reachable: `froe index dump` lists nested Lucene definitions, so dump → import of a nested asynchronous definition would leave the nested definition unchanged and write a new or replaced `/oak:index/<name>`. `docs/index.md` §7.4 names no such refusal. Found by reading the code; no test exercises it.
- **Outcome:** `froe apply` reproduces the content edits Oak 1.90.0 accepts through an admin JCR session in one head move. That covers the session layer, the index lifecycle, `/jcr:system` registration, file data store binaries, versioning, access control and users. It refuses only Oak's own failures and the decided refusals, and Oak's own commit of the same batch is the oracle. The record closes when the frozen review is written up.

_Last updated: 2026-12-11, against `develop` @ `f7bfba5`._
