# Plan 0013 — Oak-Exact Query — 📝 Planned

The roll-up row in [../STATUS.md](../STATUS.md) must stay in sync with this file. Task-level truth lives in [tasks/](tasks/) frontmatter; Makina's integration coordinator updates both layers.

- **Status:** 📝 Planned.
- **Goal:** `froe query` returns, for every JCR-SQL2, XPath and SQL statement, exactly what Oak 1.90.0 returns to an admin session in the pinned Sling image — rows, order, columns, scores, excerpts, `EXPLAIN`/`MEASURE` and errors — read-only, from the store's own indexes as Oak chooses them.
- **Root cause:** froe reads, rebuilds and maintains every index Oak keeps but cannot answer a query from them.
- **Approach:** three source-cited specifications (`query-languages.md`, `query-engine.md`, `query-indexes.md`); four tasks freeze the cross-track interfaces and nine layout tasks create the module trees, then tasks of at most six owned files run in parallel tracks (languages, values, engine, property family, Lucene reader and scoring, Lucene query side, auxiliary features, CLI, interop), the open questions settled against Oak early, five interop phases, guard neutralization, the full chain and a frozen review.
- **Progress:** 0/75 tasks done; 0 blocked; 0 dropped.
- **Integration:** `planned`; run —; base `develop` @ `f3b6186`; validation base —; mode —; final integration —.
- **Exceptions:** none.

_Last updated: 2026-12-10._
