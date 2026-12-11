---
id: maintain-access-control
title: Maintain Access Control
workstream: "0012"
kind: task
depends_on: [version-changed-content]
gated: false
touches:
  - crates/froe/src/writer/content_edit/access_control.rs
  - crates/froe/src/writer/content_edit/access_control/permission_store.rs
  - crates/froe/src/writer/content_edit/access_control/policies.rs
  - crates/froe/src/writer/content_edit/access_control/tests.rs
  - crates/froe/src/writer/content_edit/model.rs
status: done
merged_as: "6dea34f"
---
# Maintain Access Control

Implement `docs/analysis/write-access-control.md`: `PermissionHook` for every edit shape, the access-control and principal-based operations, and the validator codes.

**Steps:**

1. Implement the specification section by section, citing it in module documentation.
2. Add a unit test per specified behaviour and per Oak failure it mirrors, replacing the plan 0011 refusal tests the area lifts.
3. Run the plan's checks: format, clippy, tests, doc, the line gate and whitespace.

- **Done when:** a move, copy and removal of a subtree with policies, and each access-control operation, write the permission store the spec specifies, and `cargo test -p froe` passes.
