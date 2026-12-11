---
id: settle-the-open-questions-against-oak
title: Settle The Open Questions Against Oak
workstream: "0013"
kind: task
depends_on: [build-the-query-fixtures]
gated: false
touches:
  - crates/froe-cli/tests/interop/query/oracle.rs
  - docs/analysis/query-languages.md
  - docs/analysis/query-engine.md
  - docs/analysis/query-indexes.md
checks:
  - name: task
    command: 'cargo +stable test -p froe-cli --features interop --no-run'
status: done
merged_as: "30e5a75a"
---
# Settle The Open Questions Against Oak

Run through Oak alone the cases that decide each specification's open questions, and pin the facts of the image the specifications list as unknowable from the store; record every answer in its specification so the implementing tasks build against observed behaviour.

**Steps:**

1. QL open questions 1 (excerpt observations), 2 (`mergeSorted` ties), 4 (JDK version and its `NumberFormatException`/`BigDecimal` texts), 5 (`MEASURE` counts).
2. QE open questions 2 (Lucene sort of missing values), 3 (mixed outer and inner joins: the executed tree and plan), 4 (`compareTo`-equal values with different strings under `DISTINCT`).
3. Image facts: `user.language`, `user.country`, `user.timezone`, JVM arguments, `booleanClauseLimit`, sample `Math.log`/`Math.pow` results (QI §7).
4. Record each answer, with its case and Oak's output, in the owning specification and mark the question settled.

- **Done when:** Every open question of the three specifications is marked settled with the Oak output that settles it.
