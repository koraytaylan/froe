---
id: manage-users-and-groups
title: Manage Users And Groups
workstream: "0012"
kind: task
depends_on: [maintain-access-control]
gated: false
touches:
  - crates/froe/src/writer/content_edit/users.rs
  - crates/froe/src/writer/content_edit/users/password.rs
  - crates/froe/src/writer/content_edit/users/membership.rs
  - crates/froe/src/writer/content_edit/users/validators.rs
  - crates/froe/src/writer/content_edit/users/tests.rs
  - crates/froe/src/writer/content_edit/model.rs
status: done
merged_as: "faac45c"
---
# Manage Users And Groups

Implement `docs/analysis/write-user-management.md`: the twelve operations, passwords, membership with Java hash order, and the user, cache, token and external-identity validators.

**Steps:**

1. Implement the specification section by section, citing it in module documentation.
2. Add a unit test per specified behaviour and per Oak failure it mirrors, replacing the plan 0011 refusal tests the area lifts.
3. Run the plan's checks: format, clippy, tests, doc, the line gate and whitespace.

- **Done when:** each operation and each validator code has a test, and `cargo test -p froe` passes.
