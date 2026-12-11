---
id: write-file-data-store-binaries
title: Write File Data Store Binaries
workstream: "0012"
kind: task
depends_on: [complete-session-values-and-constraints]
gated: false
touches:
  - crates/froe/src/writer/content_edit/tree/data_store.rs
  - crates/froe/src/writer/content_edit/tree/binary.rs
  - crates/froe/src/writer/content_edit/operation.rs
  - crates/froe/src/writer/fault_injection/content_edit.rs
status: done
merged_as: "271f00a"
---
# Write File Data Store Binaries

Implement `docs/analysis/write-registration-and-blobs.md` §5: FileDataStore records for new binaries, written and fsynced before the head moves, with the cutpoint `content-edit.after-data-store-write`.

**Steps:**

1. Implement the specification section by section, citing it in module documentation.
2. Add a unit test per specified behaviour and per Oak failure it mirrors, replacing the plan 0011 refusal tests the area lifts.
3. Run the plan's checks: format, clippy, tests, doc, the line gate and whitespace.

- **Done when:** a binary above the minimum record length lands at its SHA-256 path with Oak's id in the segment, a small one gets a `0x` id, and a crash after the data-store write leaves the head unmoved.
