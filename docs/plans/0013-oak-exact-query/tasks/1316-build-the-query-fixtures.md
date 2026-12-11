---
id: build-the-query-fixtures
title: Build The Query Fixtures
workstream: "0013"
kind: task
depends_on: [extend-the-query-probe]
gated: false
touches:
  - crates/froe-cli/tests/interop/query/fixtures.rs
checks:
  - name: task
    command: 'cargo +stable test -p froe-cli --features interop --no-run'
status: done
merged_as: "80205967"
---
# Build The Query Fixtures

Builders for every fixture the three specifications name — QL §14 S1, QE §14 F1–F6, and the QI §8.1–§8.5 stores — through Sling POST and the edit probe, each followed by the async-lane wait QE §14 prescribes, idempotent so a phase re-runs alone.

**Steps:**

1. One builder per fixture, with its definitions and content exactly as the specification states.
2. The async-lane wait and the staged builds QI §8.4 #2–#3 need (a deletion without reindex, two async cycles).
3. A test that builds each fixture once in the pinned image and checks its node count.

- **Done when:** Every fixture builder runs in the pinned image and its node-count check passes.
