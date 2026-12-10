# Clean-room provenance log

The coordinator keeps this log ([`process.md`](process.md) §3). Each work
package gets one row in the summary table and one detail section below it.
Record contamination incidents (§2.3) here as soon as they happen; do not
wait for the package to land.

## Summary

| WP | Implementer session(s) | Dates | §2.1 attestation | Questions | Probes and vectors | Similarity review (§6) |
|---|---|---|---|---|---|---|
| WP0 | Agent session, harness build | 2026-12-10 | Yes (see WP0 below) | None | `harness-example/` | Not applicable: no JDK-derived area |

## Detail template

Copy this section for each work package.

```markdown
### WPn — <scope>

- **Spec(s):** spec-....md
- **Implementer session(s) and dates:** ...
- **Attestation:** The implementer did not consult any input forbidden by
  process.md §2.1 for this area: no OpenJDK source, no froe port of it or its
  history, no quarantined document, no dirty-room tool, and no reflection
  into JDK internals in probes.
- **Questions asked:** `questions/wpn.md`: Qn, ... (or "none")
- **Probe programs:** `crates/froe/tests/fixtures/clean-room/<dir>/*.java`
- **Vector files:** each file with its manifest line, case count and seed
- **Contamination incidents:** none, or what happened, when, and the
  coordinator's decision
- **Similarity review:** analyst session, date, result ("clean", or the
  regions rewritten independently)
```

## WP0 — Differential harness

- **Spec:** process.md §4 and §8. This package has no `spec-*.md`.
- **Implementer session and date:** one clean-room agent session, 2026-12-10.
- **Attestation:** The implementer did not consult any input forbidden by
  process.md §2.1: no OpenJDK source, no R-entry port file or its history,
  no quarantined document, and no dirty-room tool. `inventory.md` was read
  only for its table of paths and names, to learn which files to avoid.
- **Incidental exposure:** The session read the module doc comment of
  `crates/froe/src/zlib/mod.rs`, while checking whether the kept inflate
  engine was reachable for decompressing vectors. That file is not an
  R-entry, but its doc comment describes the R12 and R13 drivers
  (`Inflater`, `Deflater`) at the level of their public Java behaviour. It
  shows no code from them. To be conservative, the coordinator should not
  assign WP6 (zip) to this session. No other area is affected.
- **Questions asked:** none.
- **Probe program:** `crates/froe/tests/fixtures/clean-room/harness-example/HarnessExampleProbe.java`.
  It is public API only, using `String.hashCode`, `Integer.toString(int,
  int)`, `Objects.checkIndex` and the identity of strings.
- **Vector files** (both produced by `harness-example/vectors.manifest`):
  - `harness-example.tsv`: 87 hand-picked cases;
  - `harness-example-fuzz-seed-20261210.tsv.gz`: 5,000 `String.hashCode`
    cases, seed 20261210.
- **Similarity review:** not applicable. WP0 replaces no R-entry.
