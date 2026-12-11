---
id: write-binary-values
title: Write Binary Values From Files
workstream: "0011"
kind: task
depends_on: [build-the-edit-tree-and-spine-rewriter]
gated: false
touches:
  - crates/froe/src/writer/content_edit/binary.rs
  - crates/froe/src/writer/record_writer/values.rs
status: done
merged_as: "9b63593"
---
# Write Binary Values From Files

**Steps:**

1. Stream a file or base64 source through `write_binary_stream` into small, medium or long-binary records at Oak's thresholds; never buffer the whole file.
2. Refuse writing a new binary into a store configured with an external blob store; carry existing external references by identity.
3. Record the binary's length and checksum in the outcome.

- **Done when:** binaries at each size class boundary (and one beyond the long-binary threshold) read back byte-identical through froe's reader, and peak resident memory for the largest is bounded by the block size in a test.
