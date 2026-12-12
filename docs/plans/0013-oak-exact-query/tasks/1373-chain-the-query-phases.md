---
id: chain-the-query-phases
title: Chain The Query Phases
workstream: "0013"
kind: task
depends_on: [prove-the-languages-against-oak, prove-the-engine-and-property-indexes, prove-lucene-planning-and-full-text, prove-lucene-scoring, prove-the-auxiliary-features]
gated: false
touches:
  - crates/froe-cli/tests/interop/phase_recovery.rs
  - scripts/interop-fixture.sh
  - docs/interop.md
checks:
  - name: task
    command: 'bash -n scripts/interop-fixture.sh'
status: done
merged_as: "07c13324"
---
# Chain The Query Phases

Join the five query phases to `interop_full` after `lucene_reindex` and before `content_edit` (they only read), accept each in the script, and document the probe, fixtures and phases.

**Steps:**

1. Add the phases to `interop_full` and the run record.
2. Add them to the three phase lists of `scripts/interop-fixture.sh`.
3. Document them in `docs/interop.md`.
4. Run each query phase alone through the script.

- **Done when:** `scripts/interop-fixture.sh` accepts and passes each of the five query phases run on its own in the pinned image.
