---
id: expose-and-document-the-operations
title: Expose And Document The Operations
workstream: "0012"
kind: task
depends_on: [maintain-the-index-lifecycle, write-file-data-store-binaries, version-changed-content, manage-users-and-groups]
gated: false
touches:
  - crates/froe-cli/src/content_edit.rs
  - crates/froe-cli/src/command_line.rs
  - crates/froe-cli/tests/command_line_tests/edits.rs
  - docs/content-edits.md
  - docs/oak-segment-tar-feature-map.md
  - README.md
status: done
merged_as: "e44fb2d"
---
# Expose And Document The Operations

Expose every new operation and option in `froe apply` and the dry-run and JSON outcomes (generated values included), and rewrite the guide's refusal section as the list of Oak failures froe mirrors.

**Steps:**

1. Add each operation to the format's decoder and printer and each option to `EditFlags`.
2. Print generated values, version, permission-store and data-store effects in text and JSON outcomes.
3. Rewrite `docs/content-edits.md`, the feature map and the README paragraph; add command-line tests.

- **Done when:** the command-line tests cover each new option, and the guide names no refusal that is not an Oak failure or a SCOPE decision.
