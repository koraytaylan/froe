# Plan 0012 — Complete Content Edits — 📝 Planned

The roll-up row in [../STATUS.md](../STATUS.md) must stay in sync with this file. Task-level truth lives in [tasks/](tasks/) frontmatter; Makina's integration coordinator updates both layers.

- **Status:** 📝 Planned.
- **Goal:** every edit Oak 1.90.0 accepts through an admin JCR session is reproduced by `froe apply`, every edit it rejects is refused with Oak's failure, and a change to a versionable node creates a new version.
- **Root cause:** plan 0011 refused, by name, every commit-hook effect it did not reproduce.
- **Approach:** seven source-cited specifications (commit `a07ba1d`), then one task per area in dependency order, the interop phase extended with each specification's cases, every guard of plans 0011 and 0012 neutralized, the full chain run, and a frozen review.
- **Progress:** 0/13 tasks done; 0 blocked; 0 dropped.
- **Integration:** `planned`; run —; base `develop` @ `a07ba1d`; validation base —; mode —; final integration —.
- **Exceptions:** none.

_Last updated: 2026-12-09._
