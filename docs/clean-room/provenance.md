# Clean-room provenance log

The coordinator keeps this log ([`process.md`](process.md) §3). Each work
package gets one row in the summary table and one detail section below it.
Record contamination incidents (§2.3) here as soon as they happen; do not
wait for the package to land.

## Summary

| WP | Implementer session(s) | Dates | §2.1 attestation | Questions | Probes and vectors | Similarity review (§6) |
|---|---|---|---|---|---|---|
| WP0 | Agent session, harness build | 2026-12-10 | Yes (see WP0 below) | None | `harness-example/` | Not applicable: no JDK-derived area |
| WP3 | Agent session, hash collections | 2026-12-10 | Yes (see WP3 below) | None asked; points settled by probe in `questions/wp3.md` | `wp3-hash-collections/` | Pending |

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

## WP3 — Hash collections

- **Spec:** spec-java-hash-collections.md.
- **Implementer session and date:** one clean-room agent session,
  2026-12-10, on base `fadc42c`.
- **Attestation:** The implementer did not consult any input forbidden by
  process.md §2.1 for this area: no OpenJDK source, no froe port of it or
  its history, no quarantined document, no dirty-room tool, and no
  reflection into JDK internals in probes. `inventory.md` was read only for
  the R6–R11 rows (paths, names, callers) and the §4 list of what to avoid.
  No cut-over commit existed on the base, so the session made it: the
  R6–R11 files and their quarantined tests were deleted with `git rm`
  unopened (`java_hash.rs`, `java_hash/{tree_bin,concurrent_set,immutable_set,tests}.rs`,
  `java_hash/concurrent_set/red_black.rs`, `tika/pdf/parser/java_map.rs` and
  `java_map/tests.rs`, `tika/pdf/font/java_hash.rs`, `tika/jlang/hash_map.rs`
  and `hash_map/tests.rs`). The API was rebuilt from the callers and the
  compiler's errors against them.
- **Incidental exposure:** `java_hash/long_tests.rs` (spec §10 names it as a
  test that must keep passing; inventory §4 does not quarantine it) was kept
  and never opened; two compiler errors showed three of its lines (a call
  to `was_treeified` and to `i64::hash_code`), which name an API, not JDK
  behaviour. The existing `java-concurrent-hash-set/*.ops`/`*.orders` and
  `pdf-parser.pack.zip` `hashmap.txt` vectors were used as data; their
  generators (`ChmProbe.java`, `gen_ops.py`, `GenPdfParser.java`) were not
  opened.
- **Questions asked:** none; the points settled by probe are in
  `questions/wp3.md`.
- **Probe programs:** `crates/froe/tests/fixtures/clean-room/wp3-hash-collections/`
  `HashOrderProbe.java`, `ConcurrentSetProbe.java`, `ImmutableSetProbe.java`,
  `ToStringProbe.java` (public API only; `ImmutableSetProbe` reads no
  start-up value, so §9.3's reflection variant was replaced by a
  consistency check).
- **Vector files** (all in `wp3-hash-collections/vectors.manifest`):
  - `hash-order.tsv.gz`: 1,033 hand-picked `HashMap`/`HashSet` scripts;
  - `hash-order-fuzz-seed-20261210.tsv.gz`: 5,000 seeded scripts, seed
    20261210 (`String`, `Long`, `Integer`, `COSObjectKey` keys; puts,
    removes, putAll/addAll, clear, presized and copy construction;
    5,824 treeifications, 11,664 tree removals, 91 tree-to-list reversions
    and 119 tree splits);
  - `concurrent-set.tsv.gz`: 78 hand-picked key-set scripts;
  - `concurrent-set-fuzz-seed-20261210.tsv.gz`: 5,000 seeded scripts, seed
    20261210 (932 crowded growths, 560 treeifications, 3,401 tree removals);
  - `concurrent-set-regressions.tsv.gz`: 1 case, seed 2001 index 8613;
  - `immutable-set-launch-{1,2}.tsv.gz`: 329 `Set.of`/`Set.copyOf` orders
    per JVM launch;
  - `to-string.tsv`: 9 `toString` cases.
- **Full local parity corpus (not committed):** `HashOrderProbe fuzz SEED
  50000` for seeds 1001–1020: 1,000,000 of 1,000,000 cases conform.
  `ConcurrentSetProbe fuzz SEED 50000` for seeds 2001–2020: 1,000,000 of
  1,000,000 conform after one model correction (the first model rebuilt a
  tree slot whose keys all moved to one half; case 2001/8613 diverged, now
  committed as a regression vector). 50 launches of `ImmutableSetProbe`:
  each launch's 329 orders explained by one start-up value under the §6
  model (23 even, 27 odd). Rerun with the ignored tests
  `java_hash::probe_tests::full_*` and
  `java_hash::immutable_set::tests::every_local_launch_*`.
- **Contamination incidents:** none.
- **Similarity review:** pending.
