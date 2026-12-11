---
id: extend-the-query-probe
title: Extend The Query Probe
workstream: "0013"
kind: task
depends_on: []
gated: false
touches:
  - crates/froe-cli/tests/interop/main.rs
  - crates/froe-cli/tests/interop/query/mod.rs
  - crates/froe-cli/tests/interop/probe/query_probe.jsp
  - crates/froe-cli/tests/interop/query/fixtures.rs
  - crates/froe-cli/tests/interop/query/oracle.rs
  - crates/froe-cli/tests/interop/query/phases/mod.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe-cli --features interop --no-run'
status: done
merged_as: "55edd286"
---
# Extend The Query Probe

The probe QL §14 asks for, in the `edit_probe.jsp` convention: a JSP that runs a statement in any language (**L**), prints column names then every row's values with an explicit, escaped null token (**C**), prints the exception class, message and cause chain instead of a 500 (**E**), and the plan for `EXPLAIN`; with `limit`, `offset` and bind parameters. `query/fixtures.rs`, `query/oracle.rs` and `query/phases/mod.rs` are created empty for their owners.

**Steps:**

1. `probe/query_probe.jsp` with `language`, `limit`, `offset`, `bind` and mode parameters; values escaped so any string round-trips.
2. `query/mod.rs`: install the probe, run it, parse rows, columns or an exception; declare `fixtures`, `oracle`, `phases`.
3. Declare `mod query;` in `main.rs`.
4. A smoke test proving each mode answers in the pinned image (a known row, a known column set, a known exception, an explain plan).

- **Done when:** The probe smoke test passes in the pinned image with each of the language, column, exception and explain modes answering.
