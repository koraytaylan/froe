---
objective: "froe query answers every JCR-SQL2, XPath and JCR 1.0 SQL statement over a store exactly as Oak 1.90.0 answers it for an admin session in the pinned apache/sling:14 image — the same rows in the same order, the same columns and values (jcr:score, excerpts, facets, spellcheck, suggest), the same EXPLAIN and MEASURE text and the same exception class and message — read-only, using the store's own indexes as Oak's planner chooses them and traversal where Oak traverses, proved against Oak."
status: planned
toolchains: [cargo, git, bash]
preflight_checks:
  - name: baseline-build
    command: 'cargo +stable build --workspace --all-features'
checks:
  - name: format
    command: 'cargo +stable fmt --all -- --check'
  - name: clippy
    command: 'cargo +stable clippy --workspace --all-targets --all-features -- -D warnings'
  - name: test
    command: 'cargo +stable test --workspace --all-features --no-fail-fast'
  - name: doc
    command: 'RUSTDOCFLAGS="-D warnings" cargo +stable doc --workspace --all-features --no-deps'
  - name: oversized-files
    command: 'scripts/oversized-files.sh'
  - name: whitespace
    command: 'git diff --check'
---
# Plan 0013 — Oak-Exact Query

A read-only `froe query` and its library API (`froe::query`): the three query languages, Oak's query engine, every query index the pinned image offers (traversal, property, unique, node type, reference, both Lucene query indexes) and the Lucene 4.7.2 search layer beneath them, reproduced from three source-cited specifications so that a statement returns what Oak returns, byte for byte.

- **Scope:** [SCOPE.md](SCOPE.md)
- **Design, interfaces, invariants and safety case:** [ARCHITECTURE.md](ARCHITECTURE.md)
- **Progress:** [STATUS.md](STATUS.md)
- **Tasks:** [tasks/](tasks/) — 1301 through 1375, dependency order and waves in `ARCHITECTURE.md` § Task graph. Four interface tasks freeze every cross-track type and small layout tasks create the module trees first, so every later task owns at most six files and the tracks run as wide as their real prerequisites allow (up to ten at once).
