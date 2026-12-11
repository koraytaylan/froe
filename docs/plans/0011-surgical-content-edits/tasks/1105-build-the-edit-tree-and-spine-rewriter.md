---
id: build-the-edit-tree-and-spine-rewriter
title: Build The Edit Tree And Spine Rewriter
workstream: "0011"
kind: task
depends_on: [define-the-edit-model-and-format, add-the-get-command]
gated: false
touches:
  - crates/froe/src/writer/content_edit/tree.rs
  - crates/froe/src/writer/content_edit/mod.rs
  - crates/froe/src/writer/commit.rs
status: done
merged_as: "006c547"
---
# Build The Edit Tree And Spine Rewriter

Generalize `writer::commit`'s child-only rewrite into a property-and-child rewrite driven by a path trie, so a batch rewrites each touched node exactly once.

**Steps:**

1. Build `EditTree`: operations resolved in order against an overlay of the head, so later operations read earlier ones' effects; `test` preconditions evaluated against the overlay at their position.
2. Extend `read_node_parts` / `rewrite_node_with_child_edits` into a rewrite that also sets, replaces and removes properties and changes primary type and mixins, preserving every untouched slot by `PreservedSlot`, and passing properties through `sort_properties_for_template`.
3. Write the tree bottom-up so each touched node is written once and each untouched sibling, map and value is preserved by identity; produce the per-node `ContentChange { before, after }` list the index stage consumes.
4. Emit `NothingToDo` when the resolved tree equals the head (every set writes the existing value).

- **Done when:** a test applying N edits under one parent writes that parent once (writer record counter), untouched records keep their identities, and a reader over the result returns exactly the edited content.
