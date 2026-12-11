---
id: expose-the-query-command
title: Expose The Query Command
workstream: "0013"
kind: task
depends_on: [lay-out-the-query-module, define-the-query-model]
gated: false
touches:
  - crates/froe-cli/src/query.rs
  - crates/froe-cli/src/query_output.rs
  - crates/froe-cli/src/command_line.rs
  - crates/froe-cli/src/main.rs
  - crates/froe-cli/tests/query_cli_tests.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe-cli --test query_cli_tests'
status: done
merged_as: "e497b45b"
---
# Expose The Query Command

`froe query` as SCOPE's command-line decision fixes it, over `froe::query::run`: options, read-only opening at the head without the lock, text and JSON sinks, exceptions on standard error with a distinct exit code after any rows already printed.

**Steps:**

1. Add the subcommand and options; dispatch it.
2. `query.rs`: open read-only, build `QueryRequest` (typed `--bind`), run, map errors to exit codes.
3. `query_output.rs`: text and JSON sinks with SCOPE's escaping and terminal sanitizing.
4. Tests: rendering of synthetic columns, rows, nulls, multi-values, `EXPLAIN` text and errors; a run creates no file and takes no lock.

- **Done when:** `cargo +stable test -p froe-cli --test query_cli_tests` passes with every output and error shape of SCOPE's decision covered.
