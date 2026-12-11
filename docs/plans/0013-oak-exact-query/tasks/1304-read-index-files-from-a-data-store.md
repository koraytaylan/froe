---
id: read-index-files-from-a-data-store
title: Read Index Files From A Data Store
workstream: "0013"
kind: task
depends_on: []
gated: false
touches:
  - crates/froe/src/index/lucene/directory.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe --lib index::lucene::directory'
status: done
merged_as: "d697f05a"
---
# Read Index Files From A Data Store

Oak stores large Lucene index-file chunks as blobs; under a FileDataStore they live outside the segment store. `OakDirectory` today refuses them. Read them from the directory `--data-store` names (content-addressed, no symlink followed outside the root) and refuse S3 or Azure by name, `R-query-external-blob`.

**Steps:**

1. Thread an optional FileDataStore root into `OakDirectory::open`, reading a blob by its identifier as plan 0012's data-store layout defines it.
2. Refuse an index file whose blob is in another store with `R-query-external-blob`, naming the definition.
3. Tests: a directory with an external chunk reads identically through a FileDataStore fixture; an unknown store is refused by name.

- **Done when:** `cargo +stable test -p froe --lib index::lucene::directory` passes with the FileDataStore read and the named refusal covered.
