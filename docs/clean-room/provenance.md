# Clean-room provenance log

The coordinator keeps this log ([`process.md`](process.md) §3). Each work
package gets one row in the summary table and one detail section below it.
Record contamination incidents (§2.3) here as soon as they happen; do not
wait for the package to land.

## Summary

| WP | Implementer session(s) | Dates | §2.1 attestation | Questions | Probes and vectors | Similarity review (§6) |
|---|---|---|---|---|---|---|
| WP0 | Agent session, harness build | 2026-12-10 | Yes (see WP0 below) | None | `harness-example/` | Not applicable: no JDK-derived area |
| WP4a | Agent session, charsets part A | 2026-12-10 | Yes, with incidental exposures (see WP4a below) | None; one correction (`questions/wp4a.md`) | `wp4a-charsets/` | Pending (analyst) |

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

## WP4a — Charsets part A

- **Spec:** spec-java-charsets.md, part A (single-byte charsets, the
  Unicode family, REPLACE/REPORT, name resolution, the
  `InputStreamReader`/`BufferedReader` model; inventory R16–R17).
- **Implementer session and date:** one clean-room agent session,
  2026-12-10.
- **Sources consulted:** the spec; process.md, harness.md and the WP0
  harness code; the Java SE 21 Javadoc of `Charset`, `CharsetDecoder`,
  `CoderResult`, `InputStreamReader` and `BufferedReader`, the Unicode
  Standard ch. 3, RFC 3629, RFC 2781 and Unicode TR #26 (all from general
  knowledge, none fetched); black-box probes of the pinned image (below).
  `inventory.md` was read for paths, names and callers of R16–R17 and of
  the charset entries, including the rows and caller lists past the spec's
  table. The callers of the replaced modules were read in full (allowed
  by the brief): the Hunspell, custom-analyzer, Tika charset, Tika text,
  MIF, Tika XML (`input.rs`, `entity.rs`, `mod.rs`, `encodings.rs`,
  `decoder_tests.rs`), hyphenation-XML and RTF callers.
- **Attestation:** The implementer did not consult any input forbidden by
  process.md §2.1, apart from the incidental exposures listed next: no
  OpenJDK source, no body of an R-entry port file or its history, no
  quarantined document, no dirty-room tool, and no reflection into JDK
  internals in probes (the probes pass `lint-probes.sh`).
- **Incidental exposure:**
  - The old charset module was kept, unread, as a black box for the WP4b
    families (moved by `git mv` to `crate::java_charset_legacy`, with one
    blind path rewrite of `crate::java_charset` inside it). Its API was
    learned only from rustdoc JSON signatures (`cargo rustdoc
    --output-format json`, filtered with `jq`). One `jq` run listed the
    names (not bodies) of crate-visible fields, constants and functions
    across the module, WP4b files included.
  - One `grep` over the tree printed two single lines of R-entry files:
    the old `java_charset/stream.rs` line 108 (`past_end.set(true);`) and
    the old `tika/xml/decoder.rs` line 42 (`fn available(&mut self) ->
    i64;`, a trait signature the caller code also shows). Neither shapes
    the new code beyond what the probes and callers show.
  - The coordinator should weigh these when assigning WP4b; the exposure
    to WP4b bodies is names only.
- **Questions asked:** none. One correction (spec §2.1.2, `utf_8`), logged
  in `questions/wp4a.md`.
- **Probe programs:** `crates/froe/tests/fixtures/clean-room/wp4a-charsets/CharsetTablesProbe.java`
  (modes `names`, `single-byte`, `unicode`, `fuzz SEED COUNT`) and
  `ReaderProbe.java`; public API only.
- **Vector and data files** (all from `wp4a-charsets/vectors.manifest`):
  - `src/java_charset/data/names.tsv`: 2,559 cases (names and aliases,
    1,983 `forName` and 57 `InputStreamReader` lookups, replacements,
    `maxCharsPerByte`);
  - `src/java_charset/data/single-byte.tsv`: 173 cases (104 tables, 69
    multi-byte classifications);
  - `unicode.tsv.gz`: 18,351 cases (11 UTF charsets, hand-picked inputs,
    every single byte, a UTF-8/CESU-8 two-byte sweep);
  - `unicode-fuzz-seed-20261211.tsv.gz`: 20,000 cases, seed 20261211;
  - `reader.tsv.gz`: 22,176 cases (14 charsets, `InputStreamReader` and
    `BufferedReader`, REPLACE and REPORT, four stream behaviours, logged
    stream calls).
- **Full fuzz run (not committed):** `CharsetTablesProbe fuzz 7340711 1000000` (1,000,000
  cases, seed 7340711, 16 MB gzipped) compared through
  `FROE_WP4A_FUZZ` on 2026-12-10: 0 divergences.
- **Similarity review:** pending (analyst).
