---
id: lay-out-the-query-phases
title: Lay Out The Query Phases
workstream: "0013"
kind: task
depends_on: [extend-the-query-probe]
gated: false
touches:
  - crates/froe-cli/tests/interop/query/phases/mod.rs
  - crates/froe-cli/tests/interop/query/phases/languages.rs
  - crates/froe-cli/tests/interop/query/phases/engine.rs
  - crates/froe-cli/tests/interop/query/phases/lucene.rs
  - crates/froe-cli/tests/interop/query/phases/scoring.rs
  - crates/froe-cli/tests/interop/query/phases/auxiliary.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe-cli --features interop --no-run'
status: done
merged_as: "a319aaf3"
---
# Lay Out The Query Phases

Declare the five query phases as empty modules and write the shared comparison every phase uses: run a case through the probe, stop Sling, copy the store, run `froe query` on the copy, and compare rows in order, columns, values (`jcr:score` as `Double.toString`), `EXPLAIN` text and exception text, reporting the first difference with both outputs.

**Steps:**

1. `phases/mod.rs`: the case type and the comparison.
2. Create the five phase modules empty, each naming its owner.
3. Build the interop test crate.

- **Done when:** `cargo +stable test -p froe-cli --features interop --no-run` builds with the comparison and the five phase modules present.
