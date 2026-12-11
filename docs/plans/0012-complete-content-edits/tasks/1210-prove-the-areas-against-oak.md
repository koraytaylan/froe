---
id: prove-the-areas-against-oak
title: Prove The Areas Against Oak
workstream: "0012"
kind: task
depends_on: [expose-and-document-the-operations]
gated: false
touches:
  - crates/froe-cli/tests/interop/phase_content_edit.rs
  - crates/froe-cli/tests/interop/phase_content_edit_areas.rs
  - docs/interop.md
status: done
merged_as: "7cac8f1"
---
# Prove The Areas Against Oak

Extend the `content_edit` phase with each specification's interop cases: Oak runs the batch through the JCR API first, its generated values are passed to froe, and the digests are compared over content, version storage, the permission store, users and synchronous indexes.

**Steps:**

1. Add each specification's interop cases to the edit probe and the phase, Oak first, its generated values passed to froe.
2. Widen the digest scope to version storage, the permission store, `/home` and root-level definitions.
3. Run the phase in the pinned image and record the result in `docs/interop.md`.

- **Done when:** the phase passes in the pinned image with every specification's cases included.
