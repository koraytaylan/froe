# Plan 0012 — Complete Content Edits — ✅ Done

The roll-up row in [../STATUS.md](../STATUS.md) must stay in sync with this file. Task-level truth lives in [tasks/](tasks/) frontmatter; Makina's integration coordinator updates both layers.

- **Status:** ✅ Done.
- **Goal:** every edit Oak 1.90.0 accepts through an admin JCR session is reproduced by `froe apply`, every edit it rejects is refused with Oak's failure, and a change to a versionable node creates a new version.
- **Root cause:** plan 0011 refused, by name, every commit-hook effect it did not reproduce.
- **Approach:** seven source-cited specifications (commit `a07ba1d`), then one task per area in dependency order, the interop phase extended with each specification's cases, every guard of plans 0011 and 0012 neutralized, the full chain run, and a frozen review.
- **Progress:** 13/13 tasks done; 0 blocked; 0 dropped.
- **Integration:** `done`; run `interop_full` 2026-12-11; base `develop` @ `a07ba1d3474b446b77c14a1297ebabdb48da1f9b`; validation base `6ccf75e5`; mode local; final integration `develop` @ `29d91121`.
- **Exceptions:**
  - **1212 closed on 2026-12-11.** Its done-when — `interop_full` passing, the review's findings fixed or recorded, both plans' records done — is met.
    - `interop_full` passed on 2026-12-10 (`6166e59`): a fresh `generate`, then all 21 phases.
    - The frozen review of `a07ba1d..6166e59` is now written up in `ARCHITECTURE.md` § Review, reconstructed from the fix commits because the review's own report is not in the repository. Findings F1 to F5 are fixed with regressions: F1, F3 and F4 in `a3ae42c`; F2 and F5 in `f8892de5`. The Lucene merge, suggester and `dirListing` fixes are in `99622bc`. The section also records the later findings against Oak (`a61154d`, `067802e`, `a75b6a2`, `c0e9841`).
    - The nested-import finding is fixed (`1759515b`, merged in `d11b4568`); see Known gaps.
    - The full chain was rerun from a fresh `generate` on `6ccf75e5` (develop `5856dcf2` plus one harness fix) and passed every phase; see Final interop evidence. Its first pass found a harness race — 17 phase boots gave the bootstrap Sling a fixed 20 s to lay out its segment store — fixed in `6ccf75e5` by polling for `segmentstore/data*.tar` as `lucene_reindex` already did; no comparison changed.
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
    - At `5d07378`, `content_edit` passed: 301 main cases, 208 saved and 93 refused by both, and FDS-1 to FDS-3 saved. No case was refused by froe alone. 16,278 digest lines, 414,601 synchronous Lucene lines and 8,983 data-store lines were identical.
    - At `f7bfba5`, after the document-order work, `content_edit` passed: 304 main cases, 211 saved and 93 refused by both, and FDS-1 to FDS-3 saved. 16,423 digest lines, 414,897 Lucene lines (identical in document order) and 8,999 data-store lines were identical. `lucene_reindex` passed, with froe's document order equal to Oak's.
    - Both runs are recorded in `docs/interop.md` (`content_edit`, "Close-out runs").
    - **Final `interop_full`, 2026-12-11, on `6ccf75e5`:** all 22 phases passed from a fresh `generate` in 8,204 s of test time. `content_edit`: 304 main cases, 211 saved and 93 refused by both, FDS-1 to FDS-3 saved, no case refused by froe alone; 16,426 digest lines, 414,897 synchronous Lucene lines (in document order) and 9,004 data-store lines identical. `lucene_reindex`: `/oak:index/lucene` (8,372 documents), `interopLucene` (24) and the nested `froeNested` (86) identical in Oak's document order. Recorded in `docs/interop.md`.
- **Known gaps:**
  - None open. The two nested-definition gaps recorded here were closed on 2026-12-11: `froe index import` installs a nested Lucene definition at its own path (`1759515b`), and `froe index reindex` rebuilds a nested definition over its owner instead of refusing it (`3b84a0ba`), both merged in `d11b4568` and proved by the `lucene_import` and `lucene_reindex` phases (`382661d3`). An unnamed reindex now finds a flagged nested definition by walking the tree as Oak's `IndexUpdate` does, whatever the `nodetype` index declares (follow-up commits; `docs/index.md` §5).
- **Outcome:** `froe apply` reproduces the content edits Oak 1.90.0 accepts through an admin JCR session in one head move. That covers the session layer, the index lifecycle, `/jcr:system` registration, file data store binaries, versioning, access control and users. It refuses only Oak's own failures and the decided refusals, and Oak's own commit of the same batch is the oracle.

_Last updated: 2026-12-11, against `develop` @ `29d91121`._
