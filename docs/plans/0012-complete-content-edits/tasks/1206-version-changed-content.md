---
id: version-changed-content
title: Version Changed Content
workstream: "0012"
kind: task
depends_on: [maintain-the-index-lifecycle, register-and-edit-jcr-system]
gated: false
touches:
  - crates/froe/src/writer/content_edit/version.rs
  - crates/froe/src/writer/content_edit/version/storage.rs
  - crates/froe/src/writer/content_edit/version/checkin.rs
  - crates/froe/src/writer/content_edit/version/frozen.rs
  - crates/froe/src/writer/content_edit/version/tests.rs
  - crates/froe/src/writer/content_edit/model.rs
status: done
merged_as: "2ac3d72"
---
# Version Changed Content

Implement `docs/analysis/write-versioning.md`: version histories, automatic check-in (default on, `--no-auto-version` off), the frozen node for every on-parent-version action, labels, removal, restore, orphan cleanup, versionable paths, and the explicit version operations.

**Steps:**

1. Implement the specification section by section, citing it in module documentation.
2. Add a unit test per specified behaviour and per Oak failure it mirrors, replacing the plan 0011 refusal tests the area lifts.
3. Run the plan's checks: format, clippy, tests, doc, the line gate and whitespace.

- **Done when:** each of the spec's 24 cases has a unit test, a change to a checked-in versionable node creates a new version and leaves it checked in, and `cargo test -p froe` passes.
