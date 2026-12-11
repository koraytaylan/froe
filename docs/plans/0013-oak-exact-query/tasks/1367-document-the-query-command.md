---
id: document-the-query-command
title: Document The Query Command
workstream: "0013"
kind: task
depends_on: [expose-the-query-command]
gated: false
touches:
  - docs/query.md
  - docs/cli-output.md
  - docs/oak-segment-tar-feature-map.md
  - README.md
checks:
  - name: task
    command: 'git diff --check'
status: done
merged_as: "9c428500"
---
# Document The Query Command

The user-facing documentation the capability needs (CONTRIBUTING: documentation moves with the code): a query guide, the output contract's row, the feature map, the README entry.

**Steps:**

1. `docs/query.md`: languages, options, output, errors, what is assumed about the JVM, the refusals and deviations.
2. `docs/cli-output.md` row for `query`.
3. Feature map and README entries.

- **Done when:** `docs/query.md` exists and the README, feature map and output contract each name `froe query`.
