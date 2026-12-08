---
id: add-the-get-command
title: Add The Get Command For Surgical Reads
workstream: "0011"
kind: task
depends_on: [define-the-edit-model-and-format]
gated: false
touches:
  - crates/froe-cli/src/content_display.rs
  - crates/froe-cli/src/command_line.rs
  - crates/froe-cli/src/main.rs
  - crates/froe-cli/src/command_line/tests.rs
  - crates/froe-cli/tests/command_line_tests
status: planned
merged_as: ""
---
# Add The Get Command For Surgical Reads

`froe get` is read-only and safe against a live repository, so it lands first and is useful on its own.

**Steps:**

1. Add `froe get <store> <path>` printing the node (properties, child names, primary type, mixins) as one JSON object in the edit format, and `<path>/@<name>` printing one property; `--depth N` for nested children in `add-node` shape.
2. Add `--checkpoint <name>` and `--revision <record-id>` to read a retained state; never take the lock, never write.
3. Resolve the path through child maps only; add a test asserting the visited-record count is proportional to depth on a wide fixture.
4. Exit non-zero with a typed message for a missing node or property.

- **Done when:** `froe get` output for every property type parses back with task 1103's parser to an identical value, and the depth-proportional lookup test passes.
