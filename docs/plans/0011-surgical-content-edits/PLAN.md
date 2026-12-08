---
objective: "froe reads any node or property by path, and applies typed content edits (properties incl. binaries, nodes, move, copy, rename, reorder) to a stopped segment store in one head move per batch, keeping synchronous property-family indexes exactly as Oak's commit would and leaving asynchronous indexes to their lane, proved against Oak applying the same batch."
status: planned
toolchains: [cargo, git, bash]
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
# Plan 0011 — Surgical Content Edits

Read any node or property of an Oak segment store by path, and edit content in a stopped repository — properties of every JCR type including binaries, nodes, moves, copies, renames and reorders — in one head move per batch, keeping synchronous indexes exactly as Oak's commit would and leaving asynchronous indexes to their lane.

- **Scope:** [SCOPE.md](SCOPE.md)
- **Design, invariants and safety case:** [ARCHITECTURE.md](ARCHITECTURE.md)
- **Progress:** [STATUS.md](STATUS.md)
- **Tasks:** [tasks/](tasks/) — 1101 through 1114, dependency order in `ARCHITECTURE.md` § Task graph.
