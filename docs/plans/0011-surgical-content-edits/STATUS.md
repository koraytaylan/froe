# Plan 0011 — Surgical Content Edits — 📝 Planned

The roll-up row in [../STATUS.md](../STATUS.md) must stay in sync with this file. Task-level truth lives in [tasks/](tasks/) frontmatter; Makina's integration coordinator updates both layers.

- **Status:** 📝 Planned.
- **Goal:** `froe get` reads any node or property by path; `froe apply` and the one-shot `set`/`remove`/`move`/`copy` commands change content in a stopped repository in one head move per batch, keeping synchronous indexes exactly as Oak's commit would and leaving asynchronous ones to their lane.
- **Root cause:** froe can commit only through the library, only by child replacement, and runs none of Oak's commit hooks, so a direct write to indexed content leaves synchronous property indexes stale.
- **Approach:** safety case and hook-chain specification first; a typed JSON-lines edit format that round-trips with `get`; a path-trie spine rewriter that writes each touched node once; incremental property-family index maintenance proved equal to plan 0007's rebuild; the established prepare/apply skeleton; an interop phase whose oracle is Oak applying the same batch through JCR; frozen review.
- **Progress:** 0/14 tasks done; 0 blocked; 0 dropped.
- **Integration:** `planned`; run —; base `develop` @ `c413a1a`; validation base —; mode —; final integration —.
- **Exceptions:** none.

_Last updated: 2026-12-08._
