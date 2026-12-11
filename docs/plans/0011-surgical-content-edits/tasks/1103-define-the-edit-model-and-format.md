---
id: define-the-edit-model-and-format
title: Define The Edit Model And JSON-Lines Format
workstream: "0011"
kind: task
depends_on: []
gated: false
touches:
  - crates/froe/src/writer/content_edit/mod.rs
  - crates/froe/src/writer/content_edit/model.rs
  - crates/froe/src/writer/content_edit/format.rs
  - crates/froe/src/writer/content_edit/format
  - crates/froe/src/writer/mod.rs
  - docs/content-edits.md
status: done
merged_as: "bc06ae9"
---
# Define The Edit Model And JSON-Lines Format

The operations and value encoding are the public contract of the plan; settle them before any writer depends on them.

**Steps:**

1. Define `Operation` (`set`, `remove-property`, `add-node` with nested children, `remove-node`, `move`, `copy`, `rename`, `order-before`, `set-mixins`, `test`), `TypedValue` for all twelve JCR types single and multi-valued, `BinarySource` (file path, base64, preserved record), and `Precondition`.
2. Implement the JSON-lines parser and printer, with typed errors naming the line and field; reject unknown fields, absolute-path violations, `..` segments, hidden names and type/value mismatches (a non-parsing DATE, DECIMAL or DOUBLE text) at parse time.
3. Make printing a node or property the exact inverse of parsing (the format `froe get` will emit), and property-test the round trip over every type, including NaN/infinite doubles and empty multi-values.
4. Document the format in `docs/content-edits.md`.

- **Done when:** a round-trip property test over generated operations of every kind and value type passes, and every malformed-input class above has a test asserting its typed error.
