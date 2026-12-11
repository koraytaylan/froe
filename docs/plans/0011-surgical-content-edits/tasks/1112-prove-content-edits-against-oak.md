---
id: prove-content-edits-against-oak
title: Prove Content Edits Against Oak's Own Commit
workstream: "0011"
kind: task
depends_on: [expose-the-edit-commands]
gated: false
touches:
  - crates/froe-cli/tests/interop/phase_content_edit.rs
  - crates/froe-cli/tests/interop/main.rs
  - crates/froe-cli/tests/interop/sling.rs
  - crates/froe-cli/tests/interop/judge
  - docs/interop.md
  - scripts/interop-fixture.sh
status: done
merged_as: "6166e59"
---
# Prove Content Edits Against Oak's Own Commit

**Steps:**

1. Add a `content_edit` phase: one edit batch covering every operation and value type, touching nodes covered by synchronous property, unique, node-type and reference indexes and by the fixture's Lucene definition.
2. Apply it with `froe apply` to one copy of the stopped fixture, and through Oak's own JCR session (the judge) to another; compare canonical digests, synchronous index content included, `:count_*` excluded.
3. Boot Oak on the froe copy: no reindex logged, no repair messages, queries through each synchronous index return exactly the edited nodes with the same plans, and after the async lane's cycle a fulltext query finds the edited text.
4. Prove each refusal class refuses with the head unmoved.
5. Record the phase in `docs/interop.md`.

- **Done when:** the phase passes inside the full interop chain, with the digest comparison showing no difference outside `:count_*`.
