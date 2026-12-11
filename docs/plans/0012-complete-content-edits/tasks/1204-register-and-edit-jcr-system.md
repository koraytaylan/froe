---
id: register-and-edit-jcr-system
title: Register And Edit Jcr System
workstream: "0012"
kind: task
depends_on: [complete-session-values-and-constraints]
gated: false
touches:
  - crates/froe/src/writer/content_edit/system.rs
  - crates/froe/src/writer/content_edit/system/namespaces.rs
  - crates/froe/src/writer/content_edit/system/node_types.rs
  - crates/froe/src/writer/content_edit/system/cnd.rs
  - crates/froe/src/writer/content_edit/system/privileges.rs
  - crates/froe/src/writer/content_edit/model.rs
status: done
merged_as: "972c4d8"
---
# Register And Edit Jcr System

Implement `docs/analysis/write-registration-and-blobs.md` §1–§4 and §6: the admin-editable items under `/jcr:system`, namespace, node-type (CND and JSON, Java `StreamTokenizer` ported) and privilege registration with Oak's compiled registry, repository re-validation, `jcr:all` and `rep:nsdata`.

**Steps:**

1. Implement the specification section by section, citing it in module documentation.
2. Add a unit test per specified behaviour and per Oak failure it mirrors, replacing the plan 0011 refusal tests the area lifts.
3. Run the plan's checks: format, clippy, tests, doc, the line gate and whitespace.

- **Done when:** a registered type, namespace and privilege read back byte-for-byte as the spec's examples, later operations in the batch use them, and `cargo test -p froe` passes.
