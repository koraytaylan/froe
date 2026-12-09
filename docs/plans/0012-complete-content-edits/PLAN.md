---
objective: "Every content edit Oak 1.90.0 accepts through an admin JCR session under the pinned Sling wiring is reproduced by froe apply in one head move — versioning (a change to a versionable node creates a new version), access control and the permission store, users and groups, index-definition lifecycle, /jcr:system registration, file data store binaries, the full session layer and exact java.util.regex — and only commits Oak itself rejects stay refused, proved against Oak."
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
# Plan 0012 — Complete Content Edits

Close every gap plan 0011 left: each refusal of a commit Oak would accept becomes a reproduction, every refusal that remains names the Oak failure it mirrors, and the open verification points (guard neutralization, the full interop chain) are done.

- **Scope:** [SCOPE.md](SCOPE.md)
- **Design, invariants and safety case:** [ARCHITECTURE.md](ARCHITECTURE.md)
- **Progress:** [STATUS.md](STATUS.md)
- **Tasks:** [tasks/](tasks/) — 1201 through 1213, dependency order in `ARCHITECTURE.md` § Task graph.
