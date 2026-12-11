---
id: expose-the-edit-commands
title: Expose The Edit Commands
workstream: "0011"
kind: task
depends_on: [add-the-get-command, prepare-and-apply-the-edit]
gated: false
touches:
  - crates/froe-cli/src/content_edit.rs
  - crates/froe-cli/src/command_line.rs
  - crates/froe-cli/src/main.rs
  - crates/froe-cli/src/command_line/tests.rs
  - crates/froe-cli/tests/command_line_tests
status: done
merged_as: "9b63593"
---
# Expose The Edit Commands

**Steps:**

1. Add `froe apply <store> <file|->`, and the one-shot `froe set <store> <path> <name> <value> --type T [--multiple]`, `froe remove <store> <path>[/@name]`, `froe move`, `froe copy`, all sharing `--dry-run`, `--yes`, `--expect-head` and the confirmation every mutating command uses.
2. Report through the progress conventions of `docs/cli-output.md`; print the outcome, and `--output json` for scripts.

- **Done when:** command-line tests cover each command's dry-run, confirmed and refused paths, and a `get` → edit → `apply` → `get` round trip on a fixture shows exactly the intended change.
