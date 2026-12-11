---
id: document-the-edit-commands
title: Document The Edit Commands For Operators
workstream: "0011"
kind: task
depends_on: [expose-the-edit-commands]
gated: false
touches:
  - docs/content-edits.md
  - docs/cli-output.md
  - README.md
status: done
merged_as: "a966527"
---
# Document The Edit Commands For Operators

**Steps:**

1. Document `get`, `apply` and the one-shot commands in `docs/content-edits.md`, with a worked `get` → edit → `apply` example.
2. Document the index dispositions (synchronous maintained, asynchronous caught up by the lane) and every refusal with its reason.
3. Add the commands' reported steps to `docs/cli-output.md` and a quick-start entry to `README.md`.

- **Done when:** every command and refusal named in `SCOPE.md` appears in `docs/content-edits.md`, and each example in it runs as written against the test fixture.
