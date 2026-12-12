# Clean-room provenance log

The coordinator keeps this log ([`process.md`](process.md) §3). Each work
package gets one row in the summary table and one detail section below it.
Record contamination incidents (§2.3) here as soon as they happen; do not
wait for the package to land.

## Summary

**Programme complete (2026-12-11).** All 20 packages, plus the kept-file audit rewrites, have landed and been reviewed clean. The close-out audit found no leftover of the old ports that needs an independent rewrite (inventory §7). The quarantined `docs/analysis` sections are withdrawn (process.md §5 step 4). The whole-programme interop run (process.md §8.1, Wave 3) passed on 2026-12-11: `interop_full`, all 22 phases from a fresh `generate`, on `6ccf75e5` (merged in `29d91121`), recorded in `docs/interop.md`.

| WP | Implementer session(s) | Dates | §2.1 attestation | Questions | Probes and vectors | Similarity review (§6) |
|---|---|---|---|---|---|---|
| WP0 | Agent session, harness build | 2026-12-10 | Yes (see WP0 below) | None | `harness-example/` | Not applicable: no JDK-derived area |
| WP1 | Agent session, Unicode foundation | 2026-12-10 | Yes, with two incidental exposures (see WP1 below) | None (`questions/wp1.md`) | `wp1-unicode/` | Clean (dirty-room analyst, 2026-12-10) |
| WP4a | Agent session, charsets part A | 2026-12-10 | Yes, with incidental exposures (see WP4a below) | None; one correction (`questions/wp4a.md`) | `wp4a-charsets/` | Clean (dirty-room analyst, 2026-12-10), after the `buffered.rs` finding was resolved by a fresh session's rewrite (see "WP4a follow-up") |
| WP7 | Agent session, regex (stopped) | 2026-12-10 | **No: contaminated, stopped at once** (see WP7 below) | None | None | Not applicable: no code written |
| WP7 | Agent session, regex (second session) | 2026-12-10 | Yes (see "WP7 — Regex (R1–R5), second session") | None put to an analyst (`questions/wp7.md`) | `wp7-regex/` | Clean (dirty-room analyst, 2026-12-11; see WP7 second session) |
| WP2 | Agent session, number text | 2026-12-10 | Yes (see WP2 below) | None asked; 6 probe corrections in `questions/wp2.md` | `wp2-number-text/` | Clean (dirty-room analyst, 2026-12-10) |
| WP3 | Agent session, hash collections | 2026-12-10 | Yes (see WP3 below) | None asked; points settled by probe in `questions/wp3.md` | `wp3-hash-collections/` | Clean (dirty-room analyst, 2026-12-10) |
| WP4b | Agent session, charsets part B | 2026-12-10 | Yes, with one incidental exposure (see WP4b below) | None asked; 2 corrections, 2 open points in `questions/wp4b.md` | `wp4b-charsets/` | Clean (dirty-room analyst, 2026-12-10) |
| WP5 | Agent session, `StreamTokenizer` | 2026-12-10 | Yes (see WP5 below) | None asked; points settled by probe in `questions/wp5.md` | `wp5-stream-tokenizer/` | Clean (dirty-room analyst, 2026-12-10) |
| WP16 | Agent session, AWT geometry (same session as WP5) | 2026-12-10 | Yes, with one incidental exposure (see WP16 below) | None asked; points settled by probe in `questions/wp16.md` | `wp16-awt-geom/` | Clean (dirty-room analyst, 2026-12-10) |
| WP13 | Agent session, `jdk.xml` limits and SJSXP | 2026-12-10 | Yes, with incidental exposures (see WP13 below) | None asked; 4 corrections in `questions/wp13.md` | `wp13-jdk-xml/` | Clean for the WP13 code (dirty-room analyst, 2026-12-10); the pool-tracking region (inventory R41b) cut blind and rewritten in the follow-up session, and that rewrite and the C4 limit code reviewed clean (dirty-room analyst, 2026-12-11; see WP13) |
| WP14 | Agent session, class names and platform resources | 2026-12-10 | Yes (see WP14 below) | None asked; 3 corrections in `questions/wp14.md` | `wp14-jdk-classloading/` | Clean (dirty-room analyst, 2026-12-10) |
| WP8 | Two agent sessions, break iteration and casing | 2026-12-10 | Yes, with one minor exposure in the first session and one near miss (see WP8 below) | None asked; corrections in `questions/wp8.md` | `wp8-break-casing/` | Clean (dirty-room analyst, 2026-12-10) |
| WP17 | Agent session, Java Sound | 2026-12-10 | Yes (see WP17 below) | None asked; points settled by probe and 4 corrections in `questions/wp17.md` | `wp17-sound/` | Clean (dirty-room analyst, 2026-12-10) |
| WP12 | Agent session, `java.net` URI/URL and `File` paths | 2026-12-10 | Yes (see WP12 below) | None asked; points settled by probe and 4 corrections in `questions/wp12.md` | `wp12-java-net/` | One finding (dirty-room analyst, 2026-12-11): rewrite the IPv6 literal parser in `java/net/uri.rs` independently; the rest is clean (see WP12). Region rewritten by a fresh session, 2026-12-11, and the rewrite reviewed clean (dirty-room analyst, 2026-12-11; see "WP12 follow-up"); the `HX/jrt.rs` question closed |
| WP9 | Agent session, `java.text.Collator` | 2026-12-10 – 2026-12-11 | Yes, with two near misses and no content seen (see WP9 below) | None asked; 17 corrections in `questions/wp9.md` | `wp9-collator/` | One finding (dirty-room analyst, 2026-12-11): rewrite `collator.rs` `Collator::key` independently (inventory R23b); the rest is clean (see WP9). R23b rewritten by a fresh session, 2026-12-11, and the rewrite reviewed clean (dirty-room analyst, 2026-12-11; see WP9 follow-up) |
| WP6 | Agent session, `java.util.zip` drivers | 2026-12-11 | Yes (see WP6 below) | None asked; points settled by probe and 3 corrections in `questions/wp6.md` | `wp6-zip/` | Clean (dirty-room analyst, 2026-12-11; see WP6) |
| WP6 follow-up | The WP6 agent session, the zip stream under the image's callers and past 4 GiB | 2026-12-11 | Yes (see "WP6 follow-up" below) | None asked; 4 points settled by probe in `questions/wp6.md` | `wp6-zip/` (`TikaZipProbe.java`) | Clean (dirty-room analyst, 2026-12-11; see "WP6 follow-up") |
| Kept-audit R57, R58, R29b | Agent session, kept-file audit rewrites | 2026-12-11 | Yes (see "Kept-file audit rewrites" below) | None asked; 2 probe-settled points in `questions/kept-audit-r57-r58-r29b.md` | `r57-properties/`, `r58-random/`, `r29b-mapping-hex/` | Clean (dirty-room analyst, 2026-12-11; see "Kept-file audit rewrites") |
| WP11 | Agent session, legacy `java.util` date/time | 2026-12-11 | Yes (see WP11 below) | None asked; points settled by probe and 10 corrections in `questions/wp11.md` | `wp11-legacy-datetime/` | Clean (dirty-room analyst, 2026-12-11; see WP11), and the week-based follow-up reviewed clean (see "WP11 follow-up") |
| WP10 | Agent session, `java.text.Bidi` | 2026-12-11 | Yes (see WP10 below) | None asked; points settled by probe, 8 corrections and 1 open point, closed by a follow-up grid, in `questions/wp10.md` | `wp10-bidi/` | Clean (dirty-room analyst, 2026-12-11; see WP10) |
| WP15 | Agent session, JPEG via `javax.imageio` | 2026-12-10 – 2026-12-11 | Yes (see WP15 below) | None asked; points settled by probe, 4 corrections and known divergences (none reachable through `DCTFilter`) in `questions/wp15.md` | `wp15-imageio-jpeg/` | Clean (dirty-room analyst, 2026-12-11; see WP15) |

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

## WP1 — Unicode foundation (`Character`, `Normalizer`; R24)

- **Specs:** spec-java-string-character.md (§2, §8 S1) and
  spec-java-normalizer.md. The API is described in
  [`unicode-foundation.md`](unicode-foundation.md).
- **Implementer session and date:** one clean-room agent session,
  2026-12-10.
- **Public references:**
  - the Java SE 21 Javadoc of `Character`, `Character.UnicodeScript`,
    `Character.UnicodeBlock`, `java.text.Normalizer` and
    `Normalizer.Form`;
  - UAX #15 (Unicode 15.0) and UAX #44;
  - the Unicode 15.0 UCD, fetched from
    `https://www.unicode.org/Public/15.0.0/ucd/`:
    - `UnicodeData.txt` (sha256 `806e9aed…6f376a73`);
    - `CompositionExclusions.txt` (`3b019c0a…7c70b6a3`);
    - `NormalizationTest.txt` (`fb9ac8cc…1d57f326`);
    - `DerivedNormalizationProps.txt` and `PropList.txt`, downloaded but
      not used.
- **Attestation:** The implementer did not open any of the following:
  - OpenJDK source;
  - the R24 port (`filters/collation/normalizer.rs`), its tests or its
    history (it was deleted unread with `git rm`);
  - a quarantined document;
  - `collation/tests.rs`;
  - the dirty-room generators `CollationData.java`, `StemmersJudge.java`
    or `PdfFontDataTables.java`.

  Probes use public API only, and the lint passes. `inventory.md` was
  read only for paths, names and callers.
- **What the session did read:**
  - **Callers**, to keep their API (process.md §2.2.6):
    - in R21–R23 and the collation `mod.rs`, `locales.rs` and
      `collator.rs`: the import lines and the lines that call the
      normaliser;
    - in `quotation.rs` (R21), lines 355–456 (`describe` and the
      rule-decomposition loop).
  - **Keep-classified modules:**
    - `custom/jdk_character.rs`;
    - `regex/normalization.rs` and `regex/unicode/mod.rs`;
    - the header lines of the data files `regex/unicode/decomposition.rs`
      and `composition.rs`;
    - the PDF `font_data/unicode/` module and the headers of its
      generated tables.
- **Incidental exposures:**
  1. **R21 caller code.** The session read R21 caller code
     (`quotation.rs`, about 100 lines) to see how
     `canonical_decomposition` and `combining_class` are used. That file
     belongs to WP9's area.
     - **Recommendation:** do not assign WP9 (collator) to this session.
  2. **Dirty-room tool, by grep.** After the normaliser was written and
     had passed every probe, the session ran a `grep` that included
     `scripts/GenerateRegexTables.java`, a dirty-room tool (inventory
     §4). The output was about 20 matching lines from that tool. They
     showed:
     - its output file names (`decomposition.rs`, `composition.rs`);
     - two helper method names;
     - one comment fragment about choosing a composition pair.

     They showed no JDK internals, and none of it was used. The
     normaliser was unchanged afterwards.
     - **Recommendation:** the coordinator may prefer not to assign WP7
       (regex) to this session.
- **Questions asked:** none. `questions/wp1.md` records the
  probe-confirmed spec items and the spec amendments requested for
  superseded data.
- **Probe programs** (`crates/froe/tests/fixtures/clean-room/wp1-unicode/`):
  - `CharacterProbe.java` (`table`, `checks`);
  - `NormalizerProbe.java` (`points`, `order`, `checks`, `fuzz SEED COUNT`).
- **Data generators:**
  - `make-character-table.sh` (probe output → `src/java/unicode/character.txt`);
  - `make-normalization-table.sh` (UCD 15.0 →
    `src/java/unicode/normalization.txt`).
- **Vector files** (`vectors.manifest`):

  | File | Rows | Content |
  |---|---|---|
  | `character-table.tsv.gz` | 28,669 | Run and mapping rows covering all 1,114,112 code points: 32 properties, mappings and digit |
  | `character-checks.tsv` | 134 | Digit radixes, overload agreement, out-of-range `int`s |
  | `normalizer-points.tsv.gz` | 36,310 | N1: every code point, all four forms. Only changed rows are kept: NFC 1,120, NFD 13,233, NFKC 4,928, NFKD 17,029 |
  | `normalizer-order.tsv.gz` | 1,867 | Combining-class order sweep against 55 reference marks |
  | `normalizer-checks.tsv` | 440 | 110 hand-picked strings × 4 forms |
  | `normalizer-fuzz-seed-20261211.tsv.gz` | 40,000 | 10,000 seeded strings × 4 forms, seed 20261211; the committed subset |
- **Local parity runs (not committed):**
  - **Full fuzz corpus:** `NormalizerProbe.java fuzz 1 250000` gave
    1,000,000 rows (250,000 strings × 4 forms), seed 1. All conform
    (`full_fuzz_corpus_normalizes_as_java_does`, `FROE_WP1_FUZZ`, ignored
    by default).
  - **N2:** `NormalizationTest.txt` 15.0 passes all 19,074 test lines
    under the UAX #15 invariants (`unicode_conformance_file_passes`,
    `FROE_UCD_NORMALIZATION_TEST`, ignored by default). The Java side of
    N2 was not run: the probe runner cannot mount the file. N1 and the
    fuzz corpus pin the JDK directly.
- **Divergences:** none, in any committed or local corpus.
- **Replaced and deleted:**
  - **Deleted:**
    - R24 `filters/collation/normalizer.rs`;
    - `custom/data/jdk/collation-normalization.bin` and
      `jdk21-character.bin`;
    - `tests/fixtures/lucene-custom-analysis/CharacterTable.java`;
    - `regex/unicode/{composition,decomposition}.rs`;
    - `tika/pdf/font_data/unicode/{hex_digits,presentation_forms,diacritics}.rs`;
    - the `CHARACTER` table of `directionality.rs`.
  - **Added:**
    - `filters/collation/decomposition.rs`, which keeps the collator's API;
    - `jdk_character.rs` became a façade.
- **Coordinator decision on the exposures:** this session is not
  assigned WP7 (regex) or WP9 (collator). Both exposures were minor:
  about 100 lines of `quotation.rs` caller code, and about 20 lines of
  `scripts/GenerateRegexTables.java` grep output.
- **Similarity review (process.md §6):** clean. Done on 2026-12-10 by the
  dirty-room analyst session that wrote the inventory and did WP-L.
  - **Reviewed:** `src/java/unicode/{mod,character,normalizer}.rs`,
    `filters/collation/decomposition.rs`, and the new
    `regex/normalization.rs`, `custom/jdk_character.rs` and
    `tika/pdf/font_data/unicode/mod.rs`.
  - **Compared against:** the deleted or replaced ports as of `7c92647`
    (R24 and the old regex, custom-analysis and PDF lookups), and the
    OpenJDK `jdk-21.0.10+7` sources of the normaliser and of `Character`.
  - **Result:** no region needs an independent rewrite. The identifiers
    shared with the old ports are the callers' API (§2.2.6) or names from
    the keep-classified regex module the session was allowed to read. All
    data comes from the UCD files, the public-API probe or the Javadoc.
  - **Details:** the identifier and structure comparison is kept with
    the dirty-room analyst and the coordinator, not here, because
    clean-room sessions read this file (process.md §6: findings go back
    only as "rewrite region X independently").
  - **Behavioural note (not a similarity finding).** The new
    `composed_characters` list includes every canonically decomposable
    code point. The old port's list was narrower and differs only at
    U+11938, whose decomposition is supplementary. Probed in the image, a
    custom `RuleBasedCollator` gives U+11938 no order from its
    decomposition under `NO_DECOMPOSITION`, and froe agrees, so there is
    no observable difference. WP9 should keep that behaviour covered.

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
- **Follow-up after merge (dirty-room analyst, 2026-12-10):**
  - **`spec-java-charsets.md` amended:**
    - §2.1.2 now says `utf_8` does not resolve (the WP4a correction);
    - §2.2 records the probed order of "error versus full output" under
      REPORT, and notes that WP4b must probe it for its families;
    - the stale paths in §1, §2.3.14, §4, §5 and §6 now point at
      `tika/xml/java_reader.rs`, `hyphenation/xml/jdk_reader.rs`,
      `java_charset/tests/` and `java_charset_legacy/data/charsets.bin`.
  - **`crate::java_charset_legacy` pruned.** Only the multi-byte decoder
    classes are reachable through `java_charset/legacy.rs`, as a test that
    lists the decoder class of every legacy-routed charset confirmed. The
    pruning:
    - deleted `complete.rs`, `stream.rs`, `unicode.rs` and `tests.rs`;
    - cut `single_byte.rs` down to the `SingleByte` lookup that the EUC-JP
      decoders use, plus `UNMAPPABLE`;
    - dropped the single-byte and Unicode arms of `decoder_for`;
    - replaced `Charset` with one constructor, `decoder(name, report)`;
    - moved `push_supplementary` into `hkscs.rs`;
    - removed the `#[allow(dead_code, unreachable_pub, unused_imports)]`
      on the module (clippy is clean without it).

    The deleted `tests.rs` ran the same three corpora that
    `java_charset/tests/fixtures.rs` now runs through the new driver. The
    checks in the deleted `complete.rs` (Shift_JIS truncation, a GB18030
    supplementary character, and ISCII91's flush against its stream drop)
    moved to `java_charset/tests/mod.rs`.
- **Similarity review (process.md §6): one finding.** Done on 2026-12-10
  by the dirty-room analyst session.
  - **Reviewed:**
    `java_charset/{mod,names,decoder,legacy,table,utf8,utf16,utf32,reader,buffered,stream}.rs`,
    `tika/xml/java_reader.rs` and `hyphenation/xml/jdk_reader.rs`.
  - **Compared against:** the deleted R16/R17 bodies as of `7b60d42^`,
    and the OpenJDK `jdk-21.0.10+7` sources of the decoders,
    `InputStreamReader`, `BufferedReader` and `Charset`.
  - **Clean:** everything except `buffered.rs`. The single-byte data is
    probe-generated. The UTF decoders follow the Unicode Standard and the
    RFCs, with error order as probed. `reader.rs` follows spec §2.4. The
    adapters keep only the callers' API.
  - **Finding: rewrite `java_charset/buffered.rs` independently.** Its
    identifiers and control structure follow the JDK's beyond what spec
    §2.5 and the Javadoc give. No observable behaviour is known to be
    wrong, and the production paths do not exercise the affected part
    today.
  - **Details:** the identifier and structure comparison is kept with
    the dirty-room analyst and the coordinator, not here, because
    clean-room sessions read this file (process.md §6: findings go back
    only as "rewrite region X independently").
  - **Action:** a fresh clean-room session that has not read
    `buffered.rs` rewrites it from spec §2.5 and the Javadoc, pinning
    `readLine` and `ready()` around line terminators by probe first. The
    remaining WP4a code stands.

### WP4a follow-up — `BufferedReader` rewrite (`java_charset/buffered.rs`)

- **Spec:** spec-java-charsets.md §2.5. Base: `develop` at `16dd51c`.
- **Implementer session and date:** one fresh clean-room agent session,
  2026-12-10, that had never seen the replaced file.
- **Sources consulted:** the spec (§1, §2.4, §2.5, §4–§7); process.md,
  harness.md, the WP0 harness example probe (its `Vectors` class);
  `questions/wp4a.md`; this log in its current form only; `inventory.md`
  for paths of R16–R17; the Java SE 21 Javadoc of `BufferedReader` and
  `Reader` (general knowledge, not fetched); black-box probes (below).
  The API was learned from the compiler errors after deleting the file
  and from its callers, opened by explicit path:
  `java_charset/{mod,stream,reader}.rs`, `java_charset/tests/{mod,reader,probes}.rs`,
  `tika/xml/java_reader.rs`, `tika_text/mod.rs`, `tika_text/csv_sniffer.rs`;
  also `wp4a-charsets/ReaderProbe.java` (a clean WP4a probe).
- **Attestation:** The implementer did not consult any input forbidden by
  process.md §2.1: the old `buffered.rs` was deleted with `git rm` before
  anything else (commit "remove BufferedReader model for clean-room
  rewrite") without being opened, and neither its body nor its git
  history was read; no OpenJDK source, no quarantined document, no
  dirty-room tool, no recursive search over `crates/froe/src`; the probes
  pass `lint-probes.sh`.
- **Questions asked:** none; behaviour settled by probe and one
  correction to §2.5.3 in `questions/wp4a.md`.
- **Probe program:** `wp4a-charsets/BufferedReaderProbe.java` (a scripted
  `Reader` that plays given `read`/`ready()` answers, including 0 counts,
  short counts and throws, and logs every call; hand-picked mode and
  `fuzz SEED COUNT`).
- **Vector files** (`wp4a-charsets/vectors.manifest`):
  - `buffered-reader.tsv.gz`: 25,554 hand-picked cases (33 texts × 13
    read/ready scripts × 59 operation scripts, plus 243 cases whose
    reader throws);
  - `buffered-reader-fuzz-seed-20261212.tsv.gz`: 5,000 cases, seed
    20261212.
  - Both pass, as do the unchanged `reader.tsv.gz` `br`/`br-report` cases
    and every caller's tests.
- **Full fuzz run (not committed):** `BufferedReaderProbe fuzz 9182736
  200000` (200,000 cases, seed 9182736) compared through
  `FROE_WP4A_BUFFERED_FUZZ` on 2026-12-10: 0 divergences.
- **Not modelled** (unrepresentable in froe's API, or unused): negative
  `skip` (`IllegalArgumentException: skip value is negative`) and `mark`
  (`IllegalArgumentException: Read-ahead limit < 0`), out-of-range
  `read` offsets, `close()` (`IOException: Stream closed` after it); seen
  once by a scratch probe, not committed.
- **Spec follow-up:** the dirty-room analyst folded this session's points
  and its §2.5.3 correction into `spec-java-charsets.md` §2.5 (items 1–5)
  on 2026-12-10.
- **Similarity review (process.md §6):** clean. Done on 2026-12-10 by the
  dirty-room analyst session.
  - **Reviewed:** the new `java_charset/buffered.rs`.
  - **Compared against:** the OpenJDK `jdk-21.0.10+7` source of
    `java.io.BufferedReader`, on the points the earlier finding raised.
  - **Result:** the finding against the first `buffered.rs` is resolved,
    and no region needs an independent rewrite. The identifiers and the
    decomposition are the session's own. The orderings the model keeps
    are the ones the logged-call probes pin.
  - **Details:** kept with the dirty-room analyst and the coordinator, not
    here, because clean-room sessions read this file (process.md §6).

## WP7 — Regex (R1–R5): contamination incident, session stopped

- **Spec:** spec-java-regex.md. Base: `develop` at `7df531d`.
- **Implementer session and date:** one clean-room agent session,
  2026-12-10. The session wrote no regex code, probes or vectors.
- **What it read legitimately:** process.md, harness.md,
  unicode-foundation.md, spec-java-regex.md, provenance.md, inventory.md
  §1 rows R1–R5 and §3–§5 (paths, data and quarantine lists), and the
  callers of `crate::regex` (constraints, value and name patterns, Lucene
  rules and document maker, the Lucene pattern filters and
  `java_pattern.rs`, Hunspell dictionary and stemmer, Tika MIME).
- **Contamination incident (§2.3):** while listing the callers' uses of
  `RegexError`, the session ran a recursive `grep` over `crates/froe/src`
  whose exclusion filter for `regex/` did not match the printed paths. The
  output therefore included matching lines from the R-entry files
  themselves:
  - about 150 single lines, each a function signature, a `use` line or a
    one-line doc comment, from `regex/mod.rs` (API and its module doc
    bullets on the `RegexError` variants), `java_matcher.rs`,
    `replacement.rs`, `study.rs`, `parser/{mod,escape,class,group,property}.rs`,
    `matcher/{mod,assertion,repetition}.rs`, `tests.rs` and
    `matcher_tests.rs`. They expose internal function and type names and
    therefore part of the old port's decomposition; no function body was
    shown.
  - Earlier, a narrower `grep` printed one comment line each of the
    quarantined `regex/tests.rs` and `regex/matcher_tests.rs` (which file
    the corpus comes from); that alone carried no technical content.
- **Action:** per process.md §2.3 the session stopped as soon as it
  noticed, made no implementation, and records the incident here. The
  coordinator should reassign WP7 to a fresh session that has not seen
  that output. That session should search callers with a pattern that
  cannot reach `crates/froe/src/regex/` (for example by listing caller
  files explicitly, or by deleting the R-entry files first as process.md
  §5 step 2 prescribes).
- **Coordinator decision (2026-12-11):** the stopped session's work was discarded and WP7 was reassigned to a fresh session whose context never contained that grep output (its brief was rewritten from scratch and carried no part of the transcript). The private names the analyst found shared with the deleted port (`Carried`, `Program`, `append_position` and similar) and the `substitution.rs` decomposition are judged convergence on spec-fixed behaviour, per the WP7 §6 review; no rewrite required.

## WP7 — Regex (R1–R5), second session

- **Spec:** spec-java-regex.md. Base: `develop` at `e4136d9`. The API kept
  for callers is the one the coordinator's brief lists (`Pattern`,
  `Matcher`, `RegexError`, `SyntaxError`, `Limit`).
- **Implementer session and date:** one fresh clean-room agent session,
  2026-12-10. It had not seen the output behind the incident above.
- **First action:** the session deleted the old engine unread with
  `git rm` (commit `b1aad9c`, `refactor: remove the JDK-derived regex port
  ahead of WP7`): 28 files under `crates/froe/src/regex/`, 8,845 lines.
  The session then restored one of those files as data only:
  `corpus.tsv`, the 524 black-box verdicts recorded from the pinned JDK
  (sha256 `d7c6e1fcf3e5009a61355457d33ea519f325e69db97c354b58c56c940911a89e`).
  It is replayed unchanged by `regex/tests/corpus.rs`; no other old file
  was opened.
- **Public references:** the Java SE 21 Javadoc of `Pattern`, `Matcher`
  and `PatternSyntaxException`; UAX #29 (grapheme clusters, through the
  WP1 foundation) and UAX #44.
- **Attestation:** The implementer did not consult any input forbidden by
  process.md §2.1 for this area: no OpenJDK source, no froe port of it or
  its history (no `git log`, `blame` or diff of the deleted files), no
  quarantined document (`docs/analysis/java-regex.md`,
  `scripts/GenerateRegexTables.java`, inventory §4), no dirty-room tool,
  and no reflection into JDK internals in probes. The session ran no
  recursive search over `crates/froe/src` or over history. The probe lint
  passes.
- **What the session read:** process.md, harness.md, spec-java-regex.md,
  unicode-foundation.md and the WP1 module `crates/froe/src/java/unicode/`;
  the twelve caller files the brief lists (the Lucene pattern filters and
  `java_pattern.rs`, the Hunspell dictionary, the Lucene document name
  pattern and rules, `value_pattern.rs`, the Tika detectors and MIME
  modules, and the content-edit constraints).
- **Questions asked:** none put to an analyst. `questions/wp7.md` records
  the spec statements the probes contradicted or sharpened, and the
  residual divergences.
- **Probe programs** (`crates/froe/tests/fixtures/clean-room/wp7-regex/`):
  - `RegexProbe.java` (`cases`, `case`, `props`, `lookbehind`,
    `followup`, `grids`, `fuzz SEED COUNT`);
  - `RegexDataProbe.java` (`scripts`, `blocks`, `names`, `lookups`,
    `casing`, `graph`, `graph-fuzz SEED COUNT`): the data the engine is
    built from.
- **Data generator:** `make-regex-tables.py` (the `RegexDataProbe` outputs
  → `src/regex/data/*.txt`: script and block names, character names,
  special upper-casing, grapheme-break data).
- **Vector files** (`vectors.manifest`, `data.manifest`):

  | File | Rows | Content |
  |---|---|---|
  | `cases.tsv.gz` | 87,690 | Javadoc edge cases, syntax sweeps and error sweeps in 25 families (`err`, `quote`, `class`, `flags`, `look`, `look-c`, `bg`, `fixed`, `back`, `prop`, `stack`, …) |
  | `case.tsv.gz` | 11,762 | Case-insensitive partner sets (`ci-*`) |
  | `props.tsv.gz` | 255 | Membership dumps of every property and shorthand |
  | `lookbehind.tsv.gz` | 133,342 | Which lookbehind bodies have an obvious maximum: 22 quantifiers × 11 units, alone, in pairs, nested and in alternations |
  | `followup.tsv` | 238 | Questions the seeded fuzz raised: quotes, `&&`, lookbehind measuring, `(?c)`, empty iterations |
  | `grids.tsv.gz` | 56,819 | Follow-up grids that pinned the full-fuzz residue: `&&` operands, nested lookbehind maxima, repeated captures, `\b{g}` anchors, `(?c)` over decomposed input, `find`'s minimum length, code-point lookbehind windows, lazy lookarounds, class escapes, code-point stepping |
  | `fuzz-seed-20261212.tsv.gz` | 16,582 | 1,500 seeded patterns over several subjects, seed 20261212; the committed subset |
  | `data-scripts.tsv`, `data-blocks.tsv.gz`, `data-names.tsv.gz`, `data-lookups.tsv`, `data-casing.tsv`, `data-graph.tsv.gz` | 619; 2,207; 34,903; 749; 309; 2,708 | The data dumps |
  | `data-graph-fuzz-seed-20261213.tsv.gz` | 20,000 | Seeded grapheme-cluster strings, seed 20261213 |

  The engine also replays the existing `Matcher` API vectors
  (`tests/fixtures/java-regex-matcher/java-regex-matcher.tsv`, 18,252
  lines) and `corpus.tsv`.
- **Local parity run (not committed):** `RegexProbe.java fuzz 1 95000`,
  seed 1, gave 1,035,980 rows (sha256 `0452e0dd…77db42a32`).
  `RegexProbe.java fuzz 2 95000`, seed 2, gave 1,036,095 rows (sha256
  `8206745d…d70b9ae0`). froe agrees on every row of both (2026-12-11).
  (`full_fuzz_agrees_with_the_jdk`, `FROE_REGEX_FUZZ_FULL`, ignored by
  default.)
- **Decided refusals** (`RegexError::TooComplex(Limit::…)`, spec §9):
  - `Limit::Depth`: a backtracking path deeper than 1,000 units, counted
    as one per pattern element entered and one per iteration of a group
    with choices. Below that the engine answers on the caller's thread up
    to 96 units and on a 512 MiB-stack thread beyond. Refusals occur only in
    the probe families that measure the JVM's stack (`stack`,
    `stack-class`, `stack-nest`); no other committed row is refused.
  - `Limit::Nesting`: groups or classes nested deeper than 100.
  - `Limit::Length`: an input longer than a Java string can be.
- **Divergences:** none in any committed or local corpus. Patterns with
  lone surrogates compile (`Pattern::compile_utf16`), but a syntax error
  in one is not compared: froe's message text is a Rust string and shows
  the surrogate as U+FFFD.
- **Replaced and deleted:**
  - **Deleted:** the old engine, as above.
  - **Added:** `crates/froe/src/regex/` (parser, analysis, backtracking
    interpreter, `Matcher`, replacement strings and data tables), and the
    probes and vectors above.
- **Similarity review (process.md §6):** clean. Done on 2026-12-11 by the
  dirty-room analyst session.
  - **Reviewed:** every file under `crates/froe/src/regex/` (parser,
    analysis, engine, `Matcher`, replacement strings, character classes,
    properties, grapheme clusters, character names), its `data/` tables
    and `corpus.tsv`.
  - **Compared against:** the deleted engine as of `b1aad9c8^`, and the
    OpenJDK `jdk-21.0.10+7` sources of the classes in the R1–R5 rows.
  - **Result:** no region needs an independent rewrite. The parser,
    tree-walking engine, analysis and matcher state are the session's own
    design. The data tables come from public-API dumps. Behaviour shared
    with the reference follows the spec, the probes or the Javadoc.
  - **Details:** kept with the dirty-room analyst and the coordinator, not
    here (process.md §6).
- **Spec follow-up (dirty-room analyst, 2026-12-11):** the corrections in
  `questions/wp7.md` folded into spec-java-regex §15, with pointers from
  the sections they amend.

## WP2 — Number text

- **Spec:** `spec-java-number-text.md`.
- **Implementer session and date:** one clean-room agent session,
  2026-12-10.
- **Attestation:** The implementer did not consult any input forbidden by
  process.md §2.1 for this area: no OpenJDK source, no R28/R29 port body or
  its history, no quarantined document, no dirty-room tool, and no
  reflection into JDK internals in the probe. `inventory.md` was read only
  for its tables of paths, names and callers (R28, R29, the keep rows for
  the number helpers, §3's data line and the §4 quarantine list).
- **How the R-entry code was removed without reading it:** the three R
  functions (`custom/java.rs` `parse_int`, `jlang/mod.rs` `parse_int`,
  `java/numbers.rs` `parse_java_i32`), and the keep-classified
  `float_to_string`/`double_to_string` that share `jlang/mod.rs`, were cut
  by a script that located each item by its signature line (found with
  `grep` for the function name, which shows only that line) and its doc
  comment, and replaced the span with a delegation to the new module,
  printing only line counts. A now-unused import the compiler named was
  deleted the same way. The bodies, and the module doc comments of those
  three files, were not displayed. The coordinator should check those
  module doc comments for prose that still describes the removed code.
- **Incidental exposure:** the keep-classified `tika/javanum/mod.rs` (read
  as a caller, permitted by §2.2.6) had a module doc comment naming two
  JDK-internal identifiers of the `toString` algorithm. Nothing from it was
  used; the new module was already written and its two-digit rule comes
  from spec §2.2. That doc comment was replaced, since the `toString` code
  it described now delegates to the new module.
- **Public references:** the Java SE 21 Javadoc listed in spec §6; Rust
  `core::fmt` documentation (`{:e}`, `{:.1e}`) and `str::parse::<f32|f64>`;
  Unicode 15.0 `Nd` digit runs, taken from the probe's own digit table.
- **Questions asked:** none; probe corrections are in `questions/wp2.md`.
- **New module:** `crates/froe/src/java_number/` (public as
  `froe::java_number`). It serves every `Double`/`Float.toString` consumer
  except the segment store (see the residual divergence below), and
  R28/R29. The other independent `parseInt`/`parseDouble`/`BigDecimal`
  helpers (keep-classified) were not re-pointed.
- **Probe program:** `crates/froe/tests/fixtures/clean-room/wp2-number-text/NumberTextProbe.java`.
- **Vector files** (all produced by `wp2-number-text/vectors.manifest`;
  seeded files use seed 20261210):
  - `hand.tsv`: 3,525 hand-picked cases (toString specials and the spec's
    subnormal lists, `valueOf(double)`, the parse grammar list, integer
    boundaries and radices, the digit tables over all BMP units,
    `BigDecimal` constructor, `compareTo` and layout sweeps);
  - `double-sweep.tsv.gz`: 20,795 cases (significands 0–4096 of exponent
    fields 0 and 1, ±; every power of ten 1e-325…1e308 ±3 ulp; 1e-3 and
    1e7 ±5 ulp);
  - `float-sweep.tsv.gz`: 16,959 cases (the same shape for `float`);
  - `double-fuzz-seed-20261210.tsv.gz`, `float-fuzz-seed-20261210.tsv.gz`:
    20,000 random bit patterns each;
  - `parse-fuzz-seed-20261210.tsv.gz`: 10,000 inputs × (`parseDouble`,
    `parseFloat`) = 20,000 cases (random decimals of 1–40 digits, exact
    `double`/`float` halfway points ± one unit in the 40th digit, grammar
    soup, hexadecimal literals);
  - `int-fuzz-seed-20261210.tsv.gz`: 10,000 inputs × (`parseInt`,
    `parseLong`) = 20,000 cases;
  - `bigdecimal-fuzz-seed-20261210.tsv.gz`: 10,000 cases;
  - `valueof-fuzz-seed-20261210.tsv.gz`: 10,000 cases;
  - `float-digest-{000-064,064-128,128-192,192-256}.tsv`: 256 FNV-1a
    digests, one per block of 2^24 `float` bit patterns, covering all 2^32.
    CI checks block 0 (every subnormal); the ignored test
    `every_float_bit_pattern_prints_as_java_prints_it` checks all 256 in
    release (run 2026-12-10: all match, 83 s).
- **Full local parity run** (uncommitted; `the_local_parity_corpora_match_java`
  with `FROE_WP2_PARITY_CORPUS`), 2026-12-10, every case conforms:
  10 × `double-fuzz SEED 1000000` (seeds 20261211–20261220, 10^7 random
  doubles); `float-fuzz 20261211 1000000`; `parse-fuzz 20261211 1000000`
  (2 × 10^6 cases); `int-fuzz 20261211 1000000` (2 × 10^6 cases);
  `bigdecimal-fuzz 20261211 1000000`; `valueof-fuzz 20261211 100000`.
- **Residual divergence, segment store (needs the owner's decision):**
  `content/property.rs` `double_to_text`, the segment store's independent
  `Double.toString`, was left untouched because the brief allows unifying
  it only if its output stays byte-identical. It does not: it takes Rust's
  tie-break (upwards) where Java takes the even candidate, and differs
  from the image's `Double.toString` on 2,431 of the 10^7 random doubles
  above (for example `43157a64a4d2830d`: froe `1.5113867978753953E15`,
  Java `1.5113867978753952E15`; also `dtoa/430c6bf526340002` in
  `double-sweep.tsv.gz`). Delegating it to
  `froe::java_number::double_to_string` fixes this, but changes the bytes
  froe writes for those values (towards what Oak writes).
  **Resolved** by the coordinator in `1e4eaba`: `double_to_text` now
  delegates to `java_number::double_to_string` (Oak writes Java's text).
- **Contamination incidents:** none.
- **Follow-up after merge:**
  - The coordinator resolved the residual divergence: `content/property.rs`
    `double_to_text` now delegates to `java_number::double_to_string`
    (`1e4eaba`).
  - The dirty-room analyst re-pointed two more independent `Double.toString`
    copies:
    - `tika/pdf/font_data/cmap/java_text.rs`, which `CMapParser`'s real
      numbers and versions go through. It had neither the even-tie rule nor
      the two-digit subnormal rule (`Double.MIN_VALUE` gave `5.0E-324`).
      Two probed vectors are added to its test.
    - the test helper `java_double_string` in
      `index/lucene/analysis/custom/tests/harness.rs`.
  - Every double that `content/` and `writer/` render now goes through
    `double_to_text`, so `java_number` is the only place in the crate that
    implements `Double.toString` or `Float.toString`.
  - The module doc comments of `tika/jlang/mod.rs` and `java/numbers.rs`
    are rewritten. They had described the removed bodies, and
    `java/numbers.rs` had called a step "the JDK's own shortcut".
  - `tika/jlang/mod.rs` holds no JDK-derived code. The 77 lines that
    develop added there are WP-L's test vectors, `Float.toString` and
    `Double.toString` of float bit patterns 1–80 and double bit patterns
    1–30 as probed in the image, and they now test `java_number` through
    the re-export.
- **Similarity review (process.md §6):** clean. Done on 2026-12-10 by the
  dirty-room analyst session.
  - **Reviewed:** `java_number/{mod,digits,integer,error,to_string,parse,big_decimal}.rs`,
    and the façades in `tika/jlang/mod.rs`, `java/numbers.rs`,
    `tika/javanum/mod.rs`, `tika/pdf/cos.rs` and
    `index/lucene/analysis/custom/java.rs`.
  - **Compared against:** the removed R28/R29 bodies and the old `jlang`
    `toString` as of `7df531d`, and the OpenJDK `jdk-21.0.10+7` sources
    of `Double`/`Float` text conversion, `Integer`, `Long` and
    `BigDecimal`.
  - **Result:** no region needs an independent rewrite.
    - Every constant and message is justified by the spec or the probe
      vectors. For example, the input length at which `BigDecimal`'s two
      stray-character messages switch is covered at lengths 1–8 and 18
      for one message and 19–21 for the other.
    - The hexadecimal digit reader closely follows `parse_hex` in the
      keep-classified `tika/javanum`, which the implementer read as a
      caller (§2.2.6). That is permitted input.
  - **Details:** the identifier and structure comparison is kept with
    the dirty-room analyst and the coordinator, not here, because
    clean-room sessions read this file (process.md §6: findings go back
    only as "rewrite region X independently").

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
- **Follow-up after merge:**
  - The WP3 commits `8c9b54e` and `4810ab6` changed the test include lines
    of WP1 and WP4a to share the one `crate::clean_room` harness module.
    That is test wiring only; no WP1 or WP4a code changed.
  - The dirty-room analyst folded `questions/wp3.md` into
    `spec-java-hash-collections.md` (§3.1, §3.2, §4.3, §4.5, §5, §6) and
    replaced §9.3's reflection probe with the per-launch consistency check.
    §6 now states that froe's salt-0 `Set.of` order is one valid outcome of
    the image's JVM, under the owner's race policy. §3.6, §4.1 and §10 no
    longer cite the deleted R-entry tests.
  - `docs/analysis/tika-media.md` and `tika-parsers.md` now name
    `crate::java_hash` instead of the deleted hash modules.
- **Similarity review (process.md §6):** clean. Done on 2026-12-10 by the
  dirty-room analyst session.
  - **Reviewed:** `java_hash.rs`,
    `java_hash/{table,tree_slot,red_black,concurrent_set,immutable_set,keys,to_string}.rs`,
    and the re-pointed callers.
  - **Compared against:** the deleted R6–R11 ports as of `fadc42c`, and
    the OpenJDK `jdk-21.0.10+7` sources of `HashMap`, `HashSet`,
    `ConcurrentHashMap`, `ImmutableCollections`, `AbstractMap` and
    `AbstractCollection`.
  - **Result:** no region needs an independent rewrite.
    - The shared names come from the public API, from CLRS, or from the
      spec's own wording.
    - Constants and growth rules follow spec §3–§6.
    - The data structures are the implementer's own.
  - **Details:** the identifier and structure comparison is kept with the
    dirty-room analyst and the coordinator, not here, because clean-room
    sessions read this file (process.md §6: findings go back only as
    "rewrite region X independently").

## WP4b — Charsets part B

- **Spec:** spec-java-charsets.md, part B (§2.3.4–§2.3.17: the
  double-byte, EUC, ISO-2022, GB18030, HKSCS, IBM-EUC, ISCII, JIS X 0213
  and `x-JISAutoDetect` families; REPLACE/REPORT, flush, and the order of
  "error versus full output" under REPORT).
- **Implementer session and date:** one clean-room agent session,
  2026-12-10.
- **Cut-over:** the first commit `git rm`'d `crates/froe/src/java_charset_legacy/`
  (with `data/charsets.bin`), unread, and stubbed `java_charset/legacy.rs`.
  The second commit deleted that stub and routed every multi-byte charset
  to the new decoders.
- **Sources consulted:**
  - the spec, process.md, harness.md and the WP0 harness code;
  - `questions/wp4a.md`, the WP4a section of this file (current form
    only), and inventory §1 rows R16–R17 and §4 (for paths only);
  - the WP4a module (`java_charset/`), which WP4b builds on, and the
    WP4a probes (`CharsetTablesProbe.java`, `ReaderProbe.java`). The
    scenario code of `ReaderProbe.java` is copied into
    `MultiByteReaderProbe.java`;
  - the Java SE 21 Javadoc of `Charset`, `CharsetDecoder`, `CoderResult`
    and `InputStreamReader`, and the public descriptions of ISO-2022
    (RFC 1468, RFC 1922, RFC 1557), EUC and GB18030 (from general
    knowledge, none fetched);
  - black-box probes of the pinned image (listed below).
- **Attestation:** the implementer consulted no input forbidden by
  process.md §2.1, apart from the incidental exposure listed next:
  - no OpenJDK source;
  - no body or history of an R-entry file (`java_charset_legacy/**` was
    deleted unopened);
  - neither `GenerateCharsetTables.java` nor any quarantined document;
  - no dirty-room tool;
  - no reflection in probes (both pass `lint-probes.sh`).
- **Incidental exposure:**
  - To update a stale path, the implementer read
    `crates/froe/tests/fixtures/java_charset/README.md`. Its old
    mapping-table section names JDK decoder fields and classes, as the
    reflection generator dumped them.
  - The read came after the decoders were written and passing, so it
    shaped nothing. The section was replaced with a short "retired" note.
- **Questions asked:** none. Two corrections (§2.3.12 katakana range,
  §2.3.14 ISCII unmapped and `EF`/`F0` bytes) and two open points (ISCII
  `reset()`; `Big5` after `x-Big5-Solaris`) are logged in `questions/wp4b.md`.
- **Design (the implementer's own):**
  - Every charset is a set of per-state step tables. A table maps each
    byte path to "need more", "mapped to these units", "malformed or
    unmappable n", or "shift", each with a flag for overflow-first.
  - The tables are walked by one loop (`java_charset/steps.rs`). Small
    state models give the shifting families their state: EBCDIC SO/SI,
    ISO-2022-JP, -CN and -KR (`multi_byte.rs`).
  - x-ISCII91 is the probed state machine (`iscii.rs`).
  - x-JISAutoDetect follows spec §2.3.15 over the ISO-2022-JP, EUC-JP and
    Shift_JIS step tables (`jis_auto.rs`).
- **Probe programs:**
  - `crates/froe/tests/fixtures/clean-room/wp4b-charsets/MultiByteProbe.java`
    (modes `trie`, `gb18030`, `machine`, `cases`, `iscii`, `fuzz`, and
    exploration modes);
  - `MultiByteReaderProbe.java`.

  Both use public API only.
- **Vector and data files** (all from `wp4b-charsets/vectors.manifest`):
  - `src/java_charset/data/multi-byte.tsv`: 6,978 rows. These are the
    step tables of 58 charsets: every state of the shifting families, and
    paths up to 4 bytes. About 2.4 MB, included in the binary.
  - `src/java_charset/data/gb18030.tsv`: 354 rows (the GB18030 trie, and
    its four-byte forms by linear index);
  - `src/java_charset/data/iscii.tsv`: 217 states of x-ISCII91;
  - `cases.tsv.gz`: 12,301 cases (hand-picked inputs for every charset,
    each split at every point);
  - `iscii-pairs.tsv.gz`: 65,792 cases (every x-ISCII91 byte and byte
    pair, with the `InputStreamReader` result);
  - `fuzz-seed-20261212.tsv.gz`: 20,000 cases, seed 20261212;
  - `reader.tsv.gz`: 20,680 cases (15 charsets, `InputStreamReader` and
    `BufferedReader`, REPLACE and REPORT, errors and sequences cut by the
    8192-byte buffer, logged stream calls).
- **Full fuzz run (not committed):** `MultiByteProbe fuzz 8812026 1000000`
  (1,000,000 cases, seed 8812026, 32 MB gzipped), compared through
  `FROE_WP4B_FUZZ` on 2026-12-10.
  - **Result:** 24 divergences, all in `Big5`; the other 982,731 cases
    match.
  - **Cause:** in each of the 24 cases the image decoded one of
    `F9 D6`–`F9 DC` to a character. That happens only after the same JVM
    has decoded with `x-Big5-Solaris`; the fuzz run had done so by case
    118.
  - **froe's choice:** it implements a fresh JVM's `Big5`, which matches
    the step tables, `hashes.tsv` and the other 17,245 `Big5` fuzz cases.
    The cases are listed in `questions/wp4b.md` (O2).
- **Existing fixtures:** unchanged and passing. These are `hashes.tsv`,
  `malformed.tsv`, `roundtrip.tsv`, the WP4a corpora, `jdk-decoders.txt`,
  and the Hunspell, Tika and hyphenation suites.
- **Contamination incidents:** none.
- **Similarity review (process.md §6):** clean. Done on 2026-12-10 by the
  dirty-room analyst session.
  - **Reviewed:** `java_charset/trie.rs`, `steps.rs`, `multi_byte.rs`,
    `iscii.rs` and `jis_auto.rs`.
  - **Compared against:** the deleted earlier port
    (`java_charset_legacy/`, as of `23ca5f0^`), and the OpenJDK
    `jdk-21.0.10+7` sources of the multi-byte decoder classes the spec's
    part B covers.
  - **Result:** no region needs an independent rewrite.
    - The decoders replay probe-recorded tables and a probe-explored
      state machine; the guessing order of `x-JISAutoDetect` is the
      one spec §2.3.15 states.
    - Its decomposition and names are its own; the names it shares
      with either source are charset names and the decoding API.
    - The incidental exposure above shaped nothing.
  - **Details:** the identifier and structure comparison is kept with the
    dirty-room analyst and the coordinator, not here, because clean-room
    sessions read this file (process.md §6: findings go back only as
    "rewrite region X independently").
- **Spec follow-up (dirty-room analyst, 2026-12-10):** both corrections of
  `questions/wp4b.md` folded into spec §2.3.12 and §2.3.14; O1 recorded
  in §2.3.14; coordinator decision O2 (froe reproduces a fresh JVM's
  `Big5`) recorded in §2.3.4 and plan 0012's SCOPE.md. The retired
  reflection generator `tests/fixtures/java_charset/GenerateCharsetTables.java`
  and the Hunspell `CharsetTries.java` and `pack_charsets.py`, which fed
  only the retired tables, were deleted.

## WP5 — `StreamTokenizer` for the CND lexer (R18)

- **Spec:** spec-java-io-text.md §2.3 (the `Properties` and `URLEncoder`
  parts of that spec are not R-entries and were not touched).
- **Implementer session and date:** one clean-room agent session,
  2026-12-10, on base `16dd51c`. The same session then did WP16.
- **Attestation:** The implementer did not consult any input forbidden by
  process.md §2.1 for this area: no OpenJDK source, no froe port of it or
  its history, no quarantined document, no dirty-room tool, and no
  reflection into JDK internals in probes. `inventory.md` was read only
  for the R18 row (path, name, callers). No cut-over commit existed on the
  base, so the session made it: `writer/content_edit/system/stream_tokenizer.rs`
  (with its in-file tests) was deleted with `git rm` unopened. The API
  (`StreamTokenizer::new(&str)`, `next_token()`, `Token::{End, Word,
  Quoted, Number, Ordinary}`) was taken from the one caller, `cnd.rs`.
  `Token::Quoted` now also carries the quote character (Java's `ttype`),
  and `cnd.rs` was adapted to match.
- **Incidental exposure:** none.
- **Questions asked:** none; the points settled by probe are in
  `questions/wp5.md`.
- **Probe program:** `crates/froe/tests/fixtures/clean-room/wp5-stream-tokenizer/StreamTokenizerProbe.java`.
  It is public API only: a `StreamTokenizer` over a `StringReader` with
  the Jackrabbit `Lexer` configuration, its public `ttype`/`sval`/`nval`,
  and `Double.doubleToRawLongBits`.
- **Vector files** (all in `wp5-stream-tokenizer/vectors.manifest`):
  - `stream-tokenizer.tsv.gz`: 111 hand-picked texts (the spec's
    examples, number overflow, escapes, comment quirks, wide units);
  - `stream-tokenizer-sweep.tsv.gz`: 23,143 systematic cases. These are
    every unit U+0000–U+0120 in 11 contexts; numbers of 1–40 digits with
    every dot position; and every string up to length 4 (comments: 5)
    over five small alphabets for comments, numbers, quotes, octal
    escapes and a mix;
  - `stream-tokenizer-fuzz-seed-20261210.tsv.gz`: 20,000 seeded random
    CND-like texts, seed 20261210.
- **Full local parity corpus (not committed):** `fuzz SEED 250000` for
  seeds 1001–1004, plus `sweep 6`, which takes the exhaustive strings to
  length 6 (comments: 7), 691,829 cases. All 1,691,829 of 1,691,829
  cases conform. Rerun with the ignored test
  `stream_tokenizer::tests::full_parity_corpus_matches_the_image` and
  `FROE_WP5_FUZZ_DIRECTORY`.
- **Divergence handled in the probe:** the raw bits of a NaN `nval` depend
  on the host CPU (`0xfff8…` on the image's amd64, `0x7ff8…` on aarch64).
  The probe prints `nan` for every NaN, and its `String.valueOf` is
  still compared.
- **Tests replaced:** the deleted file's in-file tests went with it
  unopened (spec §5 lists them). They are replaced by the vector tests and
  the spec's own examples in `stream_tokenizer/tests.rs`. The `cnd.rs`
  tests and the node-type import tests pass unchanged.
- **Contamination incidents:** none.
- **Follow-up after merge:** the dirty-room analyst folded `questions/wp5.md`
  into `spec-java-io-text.md` §2.3, and §5 now names
  `stream_tokenizer/tests.rs` instead of the deleted port's tests.
- **Similarity review (process.md §6):** clean. Done on 2026-12-10 by the
  dirty-room analyst session.
  - **Reviewed:** `writer/content_edit/system/stream_tokenizer.rs` and the
    `Token::Quoted` change in `cnd.rs`.
  - **Compared against:** the deleted R18 port as of `8b72dff^`, and the
    OpenJDK `jdk-21.0.10+7` source of `java.io.StreamTokenizer`.
  - **Result:** no region needs an independent rewrite.
    - The quirks it keeps are the ones spec §2.3 and the probes pin.
    - Its decomposition and names are its own.
    - The names it shares with the old port are the CND caller's API.
  - **Details:** the identifier and structure comparison is kept with the
    dirty-room analyst and the coordinator, not here, because clean-room
    sessions read this file (process.md §6: findings go back only as
    "rewrite region X independently").

## WP16 — AWT geometry (R52–R53)

- **Spec:** spec-java-awt-geom.md.
- **Implementer session and date:** one clean-room agent session,
  2026-12-10, on base `16dd51c`, after it finished WP5. The two areas
  share no source.
- **Attestation:** The implementer did not consult any input forbidden by
  process.md §2.1 for this area: no OpenJDK source, no froe port of it or
  its history, no quarantined document, no dirty-room tool, and no
  reflection into JDK internals in probes. `inventory.md` was read only
  for the R52–R53 rows (paths, names, callers). No cut-over commit
  existed on the base, so the session made it:
  - `tika/pdf/font/affine.rs` (R52, with its test) was deleted with
    `git rm` unopened.
  - R53 is a region of a kept file, `Shape` in `tika/pdf/font/charstring.rs`.
    The region was found from a map of line kinds (doc, item, body, close,
    blank, by line number, no text shown) plus the line numbers of the
    top-level items named `Shape`. Its doc comment, struct and `impl` (lines
    150–224 as of `16dd51c`) were deleted with `sed` unread.
  - The API (`transformed_width(f32, &[f32; 6]) -> f32`; `Shape` with
    `Default`, `Copy`, `move_to`, `draw`, `draw_or_move`, `close`,
    `has_current_point`, `append`, `append_itself`) was rebuilt from the
    compiler's errors and the callers: `charstring.rs` (the FontBox port,
    kept), `type1.rs`, `type1c.rs` and `mapper.rs`.
- **Incidental exposure:** opening the rest of `charstring.rs` as the
  caller showed two things just outside the deleted region:
  - an 11-line enum of segment kinds (`Move`, `Draw`, `Close`, each with
    a doc naming the `PathIterator` constant), which was probably part of
    the R53 port. The session deleted it and wrote its own `Kind` enum in
    `geom.rs`. That enum's three kinds are the ones spec §2.2 names
    (MOVE, DRAW, CLOSE).
  - the module doc comment, which states the self-append outcome in
    behavioural terms, as the spec does.

  No code from the port's struct or `impl` was seen. The coordinator
  should weigh the exposure in the similarity review.
- **Questions asked:** none; the points settled by probe are in
  `questions/wp16.md`.
- **New module:** `crates/froe/src/tika/pdf/font/geom.rs` (with
  `geom/tests.rs`), which holds both `transformed_width` and `Shape`.
  `charstring.rs`, `mapper.rs` and `type1c.rs` were re-pointed to it.
- **Probe program:** `crates/froe/tests/fixtures/clean-room/wp16-awt-geom/GeomProbe.java`.
  It is public API only: `AffineTransform` (constructor, `scale`,
  `transform`, `getType`), `Point2D.Float`, `GeneralPath` (`moveTo`,
  `lineTo`, `curveTo`, `closePath`, `getCurrentPoint`, `append`,
  `getPathIterator`) and `PathIterator`.
- **Vector files** (all in `wp16-awt-geom/vectors.manifest`):
  - `affine-width.tsv.gz`: 16,866 cases. These are 27 hand-picked
    matrices (the spec's examples, signed zeros, NaN, infinities and
    overflow) with their `getType()`; each entry over 22 special values
    against 5 base matrices and 15 widths (9,900); and ±0, 1 and NaN in
    every entry at once (6,912);
  - `affine-width-fuzz-seed-20261210.tsv.gz`: 20,000 seeded random
    matrices and widths, seed 20261210;
  - `path2d.tsv.gz`: 8,919 cases. These are 20 hand-picked op pairs;
    self-append over 9 segment patterns × 0–120 repeats; and every op
    string up to length 5, both appended to and appending a line path;
  - `path2d-fuzz-seed-20261210.tsv.gz`: 10,000 seeded random path pairs,
    seed 20261210.
- **Full local parity corpus (not committed):** `width-fuzz SEED 250000`
  for seeds 1001–1004, and `path-fuzz SEED 100000` for seeds 2001–2002.
  All 1,200,000 of 1,200,000 cases conform. Rerun with the ignored test
  `geom::tests::full_parity_corpus_matches_the_image` and
  `FROE_WP16_FUZZ_DIRECTORY`.
- **Divergence handled in the probe:** NaN bits are host-dependent, so
  the probe prints `nan` for any NaN result (spec §6 asks for
  payload-agnostic NaN).
- **Tests replaced:** spec §5 asked to move the `affine.rs` test
  `states_pick_the_terms` into the new module. It was deleted unopened
  with its file and could not be moved. The spec's own §2.1 examples and
  the vectors cover it, in `geom/tests.rs`. The `charstring.rs` tests
  (`seac_of_itself`, `width_comes_from_hsbw_sbw_and_div`), the in-crate
  font tests and `tika_pdf_tests` (the pdf-font and pdf-text packs) pass
  unchanged.
- **Contamination incidents:** none beyond the incidental exposure above.
- **Follow-up after merge:**
  - The dirty-room analyst folded `questions/wp16.md` into
    `spec-java-awt-geom.md` §2.1–§2.2. §5 now names `geom/tests.rs` and
    the `charstring.rs` self-append tests instead of the deleted port's
    test.
  - **The exposure, weighed.** The `Segment` enum the session saw carried
    nothing beyond the three kinds that spec §2.2 names.
  - **The `charstring.rs` module doc.** It was written with the R53 port
    and explained the self-append failure through the JDK's internals. It
    is rewritten in observable terms, pointing at spec §2.2. Nothing else
    left in `charstring.rs` is R53-derived: the rest is the FontBox
    handler (keep-classified), which calls the `Shape` API.
- **Similarity review (process.md §6):** clean. Done on 2026-12-10 by the
  dirty-room analyst session.
  - **Reviewed:** `tika/pdf/font/geom.rs`, and the callers
    `charstring.rs`, `mapper.rs` and `type1c.rs`.
  - **Compared against:** the deleted R52 port and the R53 region as of
    `ee40875^`, and the OpenJDK `jdk-21.0.10+7` sources of
    `AffineTransform` and `Path2D`.
  - **Result:** no region needs an independent rewrite.
    - The width mapping implements spec §2.1's classes and term table.
    - The segment model implements spec §2.2's rules, including the
      append count formula. Its likeness to the old `Shape` is the spec's
      model and the callers' method names, not copied structure.
  - **Details:** the identifier and structure comparison is kept with the
    dirty-room analyst and the coordinator, not here, because clean-room
    sessions read this file (process.md §6: findings go back only as
    "rewrite region X independently").

## WP13 — `jdk.xml` limits and the SJSXP reader (R41–R42)

- **Spec:** spec-jdk-xml.md.
- **Implementer session and date:** one clean-room agent session,
  2026-12-10, on base `16dd51c`.
- **Attestation:** The implementer did not consult any input forbidden by
  process.md §2.1 for this area: no OpenJDK source, no froe port of it or
  its history, no quarantined document, no dirty-room tool, and no
  reflection into JDK internals in probes. `inventory.md` was read only for
  the R41–R44 rows (paths, names, callers) and §4.
- **Cut-over (`4b76207`):** the Xerces ports are kept (Apache-2.0); only
  the R41–R42 regions were cut, unread, by a script that located items by
  signature line and printed only line spans and counts:
  - `tika/xml/state.rs`: the `Limits` struct, its seven constants, the
    `stax` field and its initialiser;
  - `tika/xml/entity.rs`: the limit enum and the four limit checks, and
    the `stax` branches (eight spans);
  - `tika/xml/sax.rs` `parse_stax`; `tika/xml/document.rs`
    `refuse_external_dtd`; the two name let-else bodies each in
    `element.rs` and `document11.rs`; the UCS-2 odd-byte span of
    `tika/xml/input.rs`;
  - `HX/reads.rs`: the two recycled-buffer spans; `HX/loads.rs`: the name
    limit constant, `grouped`, `check_name_limit` and
    `check_name_before_load`.

  The API was rebuilt from compiler errors and from callers opened by
  path (`tika/pdf/extract/xfa.rs`, `tika/xml/dtd.rs`, `document.rs`,
  `HX/content.rs`, `HX/input.rs`, `HX/reader_cases.rs`,
  `HX/vector_cases.rs`).
- **Rebuild commit:** `28f141d`.
- **New code:** `tika/xml/limits.rs`, `tika/xml/stax.rs` and
  `HX/limits.rs`, plus the call sites in the kept Xerces files
  (`entity.rs`, `element.rs`, `document11.rs`, `document.rs`, `input.rs`,
  `sax.rs`, `HX/{content,declarations,entities,input,reads}.rs`).
- **Incidental exposure:**
  - The kept `HX/reads.rs` module doc (Apache side, readable) has a
    paragraph describing the recycled-buffer refusal. It was seen while
    reading the kept file around the cut spans.
  - The R41–R42 rows' "JDK origin" column names JDK classes. These are
    class names only.
  - The UCS reader choice in `entity.rs` `set_encoding` (a UCS-4 or UCS-2
    declaration in a UTF-16 document) was rebuilt from public Apache
    Xerces 2 behaviour, which is an allowed base.
- **Kept, not part of R41:** `tika/xml/state.rs`'s `Entity` buffer fields
  (`written`, `fresh`), the pooled character buffer the UCS-2 refusal
  reads. Inventory lists only `Limits` from `state.rs` under R41, so these
  stayed in place unread beyond their names. The coordinator should
  confirm.
- **Questions asked:** none. Probe findings and four corrections are in
  `questions/wp13.md`.
- **Probe program:**
  `crates/froe/tests/fixtures/clean-room/wp13-jdk-xml/XmlLimitsProbe.java`
  (Tika 1.28.5 through a `URLClassLoader`, public API only).
- **Vector files** (all in `wp13-jdk-xml/vectors.manifest`):
  - `values.tsv`, `values-reduced.tsv`: 30 limit and factory values each,
    under the defaults and under the lowered system properties;
  - `cases.tsv.gz`: 264 hand-picked documents (86 `c1`, 92 `c3`, 86 `c4`):
    expansions, attributes, names, the `StAX` differences, UCS-2 and the
    C4 size limits;
  - `reduced.tsv.gz`: 778 documents under lowered limits (expansions 40,
    total size 600, parameter entity 150, replacement 25);
  - `pool.tsv`: 8 two-parse sequences on one thread;
  - `fuzz-seed-20261210.tsv.gz`: 5,000 random entity documents, seed
    20261210, lowered limits.
- **Full local parity corpus (not committed):** `XmlLimitsProbe fuzz SEED
  25000` for seeds 20261211–20261214. 100,000 of 100,000 cases conform
  (`c1` and `c3`, event counts and limit code). Rerun with the ignored
  test `tika::xml::limits_probe_tests::the_local_parity_corpus_matches_the_image`
  (`FROE_WP13_PARITY_CORPUS`).
- **Refusals (`Undecidable`), each pinned by a vector:**
  - The `StAX` reader opening an external DTD or entity: `Deployment`.
  - A UCS-2 document of odd length in the pooled parser: `JvmHistory`.
  - (Removed in the follow-up session below: hyphenation grammars past
    the C4 size and node limits, formerly `Unsupported`, now fail as the
    image fails.) Expansions, attributes, names, sizes and nodes in C4
    are reproduced exactly, message and location included.
- **Contamination incidents:** none.
- **Similarity review (process.md §6):** clean for the WP13 code. Done on
  2026-12-10 by the dirty-room analyst session.
  - **Reviewed:** `tika/xml/limits.rs`, `tika/xml/stax.rs`, `HX/limits.rs`
    and the rebuilt call sites in the kept Xerces files.
  - **Compared against:** the R41–R42 regions as of `4b76207^`, and the
    OpenJDK `jdk-21.0.10+7` sources of the classes in the R41–R42 rows.
  - **Result:** no region of the WP13 code needs an independent rewrite.
    - The counting and comparison follow spec §2.2 and the probes; the
      scanners' call sites and the function names and signatures they
      use are the kept callers' API.
    - Where the code resembles the earlier port, the likeness is that
      API, the spec's counting rules, or a generic integer-grouping
      helper for a public `MessageFormat` behaviour.
  - **Details:** the identifier and structure comparison is kept with the
    dirty-room analyst and the coordinator, not here, because clean-room
    sessions read this file (process.md §6: findings go back only as
    "rewrite region X independently").
- **Kept `Entity` buffer fields (coordinator's question):** they are
  R41-derived. Rewrite region independently: the tracking of what the
  current parse wrote into pooled buffers, that is `tika/xml/state.rs`
  `Entity::written` and `Entity::fresh` with the checks that read them,
  their initialisers in `entity.rs`, and the UCS reader's `written`,
  `fresh` argument and byte-store helper in `tika/xml/input.rs`, from
  spec-jdk-xml §3.4 and §4 and the `pool.tsv` vectors.
  - **Correction (dirty-room analyst, 2026-12-10, follow-up):** the same
    region has a kept counterpart in the hyphenation grammar reader:
    `HX/reads.rs`'s `odd` per-byte map, its updates in `read_ucs2`, and
    the module doc's buffer-pool paragraph (the paragraph this entry's
    incidental exposure names). The WP13 cut-over removed only its
    refusal line. Both parts are now inventory row R41b, with the rewrite
    scope in spec-jdk-xml §4; the HX part goes to the same blind
    rewrite.
- **Spec follow-up (dirty-room analyst, 2026-12-10):** the four
  corrections and the probe findings of `questions/wp13.md` folded into
  spec-jdk-xml §2.1–§2.4, §3.1, §3.2, §3.4, §4 and §6.
- **Follow-up session (same clean-room implementer, 2026-12-10 to
  2026-12-11, branch from `fea4101`, develop merged at `01d0145`):**
  - **Attestation:** as above; inputs were spec-jdk-xml (§2, §3.4, §4,
    §6, including the R41b rewrite scope), the probes below, and the
    kept froe files outside R41b. No OpenJDK source, no quarantined file,
    history, blame or diff.
  - **C4 size and node limits, now reproduced (no refusal):** the
    `Unsupported` refusals of grammars whose general entities start more
    than 3,000,000 units, whose parameter entity passes 1,000,000 or
    whose declared values pass 50,000,000 are removed. `HX/limits.rs`
    counts the accumulated size (`JAXP00010004`), the parameter entity
    size (`JAXP00010003`, the entity named `%name`) and the nodes in
    entity references (`JAXP00010007`) the way the probes show the
    image's scanners report what they read (questions/wp13.md, the §6
    rows), with the image's message and location; the hooks are in
    `HX/{input,loads,content,declarations,document,reads}.rs`.
  - **Probe runs added to `XmlLimitsProbe.java` (all in
    `vectors.manifest`):** `reduced` now covers C4 (1,526 documents);
    `large` (7 documents at the real limits: 50,000,000-unit totals,
    nested expansions, 1,000,000-unit parameter entities); `nodes` (297
    node-count shapes); `literal-end` (33 entity values the stream ends
    in); `c4fuzz 20261213 5000` (`c4-fuzz-seed-20261213.tsv.gz`, the
    committed seeded subset, lowered limits). A `hex DOCUMENT...` mode
    runs given documents, for local reduction only.
  - **Local fuzz (not committed):** `c4fuzz 777001 100000`, run through
    `limit_cases::local_fuzz_run` (`HX_C4_FUZZ`): first 99,959 of 100,000
    conformed; 41 failed with the right code and value but a column 1–2
    off (twice more). Closed in the second follow-up below.
  - **Second follow-up (same implementer, 2026-12-11, from develop
    `8cfec10`): the 41-case column residual.** An earlier reduction had
    misread the case: entity values resolve `&#65;` when declared, so the
    replacement text held `A<a b=...`, and the step at issue was the space
    after the element name, not the reference.
    - **Probe grid `align`** (new mode of `XmlLimitsProbe.java`). It puts
      each of 23 snippets after 0 to 130 units of text, so every
      alignment to the 64-unit loads is covered twice. The snippets are:
      a space and spaces after a name; LF, CR and CRLF runs of 1–4;
      decimal and hexadecimal character references; a named reference
      and two in a row; built-in references; PI, comment, CDATA and end
      tag; a reference in an attribute value. For each snippet the grid
      sweeps two counts so the limit trips at every step through it: the
      size total, through a filler whose least failing length the probe
      finds by bisection, and the node count (14–25 elements before).
      Parameter-entity references cannot stand in content, so the grid
      has none; declared values are covered by `reduced`.
    - **The rules the grid gave**, all in `HX/{input,content,limits}.rs`:
      - a skipped space is checked once it is taken, not before;
      - a `characters` event that a second `scanContent` call ended
        (text of 65–128 units in an entity) is counted at once, even
        before markup;
      - a text event that reached an entity's end, continued in the
        parent, is counted at the parent's next text call, or before the
        parent's `&` is taken.

      The column counter itself was right throughout: every difference
      was when a count was checked.
    - **Results.**
      - Full local grid `align all`: 281,519 of 281,519 conform.
      - Committed sample `align.tsv.gz` (`align all 15`, every 15th
        case): conforms.
      - `c4fuzz 777001 100000`: 100,000 of 100,000 conform.
      - New seed `c4fuzz 20261211 100000`: 100,000 of 100,000 conform.
    - **HX pooled-UCS-2 refusal:** same cause as `tika/xml`'s. The
      analysis layer's `AnalysisError` has one refusal kind,
      `Unsupported(String)`, with no typed cause. The message now names
      `Undecidable::JvmHistory`'s description instead of adding a typed
      variant to that public enum.
    - **Typed cause (coordinator decision, 2026-12-11):** `AnalysisError`
      gained `Undecidable(crate::tika::Undecidable, String)`. The HX
      refusal travels as `Loaded::Undecidable` and `XmlError::Undecidable`,
      replacing `Loaded::Refused`, which had no other producer. It reaches
      callers as `AnalysisError::Undecidable(JvmHistory, …)`. Its display
      text is unchanged, and every caller treats it as it treats
      `Unsupported`. New test:
      `reader_cases::an_odd_ucs2_grammar_is_refused_as_decided_by_the_jvm_history`.
      No new sources.
  - **C3 (`StAX`) error messages (keys only):** unobservable, so not
    reproduced. The only `StAX` caller is the PDF XFA extraction
    (`tika/pdf/extract/xfa.rs`); its failure text goes only into the
    `EXCEPTION_WARNING` metadata value (`tika/pdf/extract/xmp` `record`).
    The extraction head output keeps the number of values per metadata
    name, not their text, and indexing reads back only `Content-Type`,
    so the text reaches no Lucene field, extracted text, segment-store
    property or stored log.
  - **R41b rewrite (pooled-buffer tracking):** cut blind by scripts that
    located the items by field, signature and line shape and printed
    only line numbers, kinds and counts, never content:
    - `tika/xml/state.rs` (26 lines), `entity.rs` (6), `input.rs` (32),
      `scanner.rs` (2), `scanner11.rs` (1), `document.rs` (1), `sax.rs`
      (1 doc line): the `written`/`fresh` fields, their checks,
      initialisers, the `fresh` argument of `Reader::ucs` and the UCS
      reader's byte-store code. The word match also took two lines outside
      R41b (a `sax.rs` field doc and an `entity.rs` comment line about
      Java encoding names); both were rewritten from their context;
    - `HX/reads.rs` (55 lines): the `odd` map with its doc, its
      initialisers, `read_ucs2` whole, the refusal-message constant, the
      module doc's buffer-pool paragraph and one module-doc line, and
      doc lines naming the map.

    Rebuilt from spec-jdk-xml §3.4 and §4 and `pool.tsv` with a new
    design: `tika/xml/state.rs` `Contents` (per entity character buffer:
    the prefix this parse wrote, the extent an earlier parse left, a
    pooled buffer for C1/C2 and a new zeroed one for C3), checked by
    `Entity::at`, `slice`, `copy_within` and the new `Entity::grow`; the
    UCS reader's `filled` high-water mark and `ReadContext::pooled` in
    `tika/xml/input.rs`; `HX/reads.rs` `Pairing` (a mirror of the UCS-2
    reader's byte buffer as this parse's reads stored it) and a new
    `read_ucs2`. A stale position becoming visible is refused (`tika`:
    `JvmHistory`; HX: `Unsupported`, since typed `JvmHistory`). `pool.tsv`, the decoder corpus and
    the HX reader vectors pass unchanged.
- **Similarity review of the follow-up (process.md §6):** clean. Done on
  2026-12-11 by the dirty-room analyst session.
  - **Reviewed:** the R41b rewrite (`tika/xml/{state,entity,input}.rs`
    `Contents`, `filled`, `pooled`; `HX/reads.rs` `Pairing`, `read_ucs2`)
    and the C4 size and node limit code (`HX/limits.rs` and its hooks in
    `HX/{input,loads,content,declarations,document,reads}.rs`).
  - **Compared against:** the removed R41b region as of `8cfec10^`, and
    the OpenJDK `jdk-21.0.10+7` sources of the classes in the R41 rows.
  - **Result:** no region needs an independent rewrite. The pool tracking
    is a new design from spec-jdk-xml §3.4 and §4; the limit code follows
    the probe findings (questions/wp13.md, §6 rows) and spec §2.2–§2.4.
  - **Details:** kept with the dirty-room analyst and the coordinator, not
    here (process.md §6).
- **Spec follow-up (dirty-room analyst, 2026-12-11):** the §6 and §3.2
  rows of `questions/wp13.md` folded into spec-jdk-xml §2.1 (table),
  §2.3, §2.4 and §6: the C4 sizes and node count are modelled, with their
  messages, counting points and the known location residual; C3 messages
  stay keys (unobservable).

## WP14 — Class-name validation and platform-loader resources (R43–R44)

- **Spec:** spec-jdk-classloading.md.
- **Implementer session and date:** the same clean-room agent session as
  WP13, 2026-12-10, after the WP13 commit.
- **Attestation:** The implementer did not consult any input forbidden by
  process.md §2.1 for this area: no OpenJDK or HotSpot source, no froe port
  of it or its history, no quarantined document, no dirty-room tool, and no
  reflection into JDK internals in probes. Only the spec, the JVMS and
  Javadoc named in it, and black-box probes were used.
- **Cut-over (`30be8fc`):** `osgi/class_name.rs` and its tests were deleted
  with `git rm` unopened. `builtin_resource` was cut from `osgi/mod.rs` by
  the blind script (19 lines, span and count only) before the file was
  opened. The API (`check`, `Checked::{Rejected, Instance, Array}`,
  `Element::{Primitive, Class}`, `builtin_resource(name, loaders)`) was
  rebuilt from the compiler errors and the Felix-side callers in
  `osgi/mod.rs`.
- **Rebuild commit:** `5bc0282`.
- **New code:**
  - `osgi/class_name.rs` and its tests in `osgi/class_name/tests.rs`;
  - `osgi/platform.rs` (`builtin_resource`, over the recorded tables) and
    its tests in `osgi/platform/tests.rs`.
- **Questions asked:** none. Probe findings and three corrections are in
  `questions/wp14.md`.
- **Probe program:**
  `crates/froe/tests/fixtures/clean-room/wp14-jdk-classloading/ClassNameProbe.java`
  (public API only: a recording `ClassLoader`, `URLClassLoader` over the
  platform loader, and the `jrt:/` file system).
- **Vector files** (all in `wp14-jdk-classloading/vectors.manifest`):
  - `names.tsv.gz`: 1,441 hand-picked names (every unit 0–255 and 15 others
    in four positions, dot and separator shapes, every descriptor letter,
    1–300 dimensions, NUL forms, lengths around 65,535 bytes at every cut
    position);
  - `fuzz-seed-20261210.tsv.gz`: 20,000 seeded random names, seed
    20261210;
  - `resources.tsv.gz`: 30,547 platform-loader lookups (every file of
    every run-time module, 891 package directories with and without `/`,
    294 leading-slash names, 25 odd names).
- **Full local parity corpus (not committed):** `ClassNameProbe fuzz
  20261211 1000000`, split into ten files of 100,000 cases. 1,000,000 of
  1,000,000 conform. Rerun with the ignored test
  `osgi::class_name::tests::the_local_parity_corpus_matches_the_image`
  (`FROE_WP14_PARITY_CORPUS`).
- **Divergences kept:**
  - `java.base`'s `META-INF/services/java.nio.file.spi.FileSystemProvider`:
    the platform loader finds it, but froe does not carry it. A test pins
    that `oak-lucene`'s loader cannot reach it.
  - Class files of JDK packages the table does not record (e.g.
    `javax.crypto`) are outside the comparison. None of them is reachable
    from `oak-lucene`'s loader, and the test checks this.
  - The application loader's side (`Loader::App`, through the system
    bundle) was not probed separately. It follows the same rules over the
    table and is covered end to end by the `classpath-resolution`
    fixtures.
- **Contamination incidents:** none.
- **Similarity review (process.md §6):** clean. Done on 2026-12-10 by the
  dirty-room analyst session, strictly, given the GPLv2-only origin.
  - **Reviewed:** `osgi/class_name.rs` and `osgi/platform.rs`, with their
    tests.
  - **Compared against:** the deleted R43 port and the R44 region as of
    `30be8fc^`, and the OpenJDK `jdk-21.0.10+7` sources of the R43–R44
    rows (the class-name checks in `java.base`'s native code and
    HotSpot, and the built-in loader's resource lookup).
  - **Result:** no region needs an independent rewrite.
    - The checks follow spec §2.1, the JVMS and the probes; the
      truncated-sequence rule is the probe's, and the checks are
      expressed independently of either source.
    - The resource lookup is a lookup over the recorded tables under
      spec §2.2's encapsulation rules (JEP 261).
    - The names shared with the deleted port are the callers' API.
  - **Details:** the identifier and structure comparison is kept with the
    dirty-room analyst and the coordinator, not here, because clean-room
    sessions read this file (process.md §6: findings go back only as
    "rewrite region X independently").
- **Spec follow-up (dirty-room analyst, 2026-12-10):** the three
  corrections and the probe findings of `questions/wp14.md` folded into
  spec-jdk-classloading §2.1 and §2.2.

## WP8 — Break iteration and casing (R25–R27)

- **Specs:** `spec-java-breakiterator.md`, `spec-java-string-character.md`
  §3. Built on WP1 (`unicode-foundation.md`, `crate::java::unicode`).
- **Implementer sessions and dates:** two clean-room agent sessions,
  2026-12-10. The first worked black-box only and stopped part-way; the
  second (this entry's author) verified and reused its black-box products,
  finished the Thai model and landed the code. Base: `develop` at
  `7891544`.
- **Sources consulted:** the two specs; process.md, harness.md,
  unicode-foundation.md and the WP0/WP1 harness and `crate::java::unicode`
  API; `inventory.md` for R25–R27 paths, names and caller lists only; the
  Java SE 21 Javadoc of `java.text.BreakIterator` (`getWordInstance`,
  `setText`, `next`, `current`, `following`, `isBoundary`, `DONE`),
  `String.toLowerCase(Locale)` and `Character.toLowerCase(int)` (general
  knowledge, none fetched); `LICENSES/thai-dictionary.txt`; black-box
  probes of the pinned image (below). The callers were opened by explicit
  path: `custom/filters/thai/mod.rs`, `custom/filters/mod.rs`,
  `language/thai/{mod,tests}.rs`, the stemmers `brazilian.rs`,
  `dutch_stemmer.rs`, `german_stemmer.rs`, `french_stemmer.rs`,
  `french.rs`, `vectors.rs`, `mod.rs`, the legacy analyzers `mod.rs`,
  `dutch.rs`, `french.rs`, `hunspell/dictionary.rs`, and `java/mod.rs`.
- **Attestation:** The implementers did not consult any input forbidden by
  process.md §2.1, apart from the exposures listed under incidents: no
  OpenJDK source, no body of an R25–R27 file or its history, no
  quarantined document, no dirty-room tool (`ThaiJudge.java`,
  `ThaiBreakData.java`, `WordBreakData.java`, `StemmersJudge.java` were
  never opened), and no reflection or internal API in probes (the probes
  pass `lint-probes.sh`).
- **How the R-entry code was removed without reading it:** the R25–R27
  files and the old data (`custom/data/jdk/WordBreakIteratorData`,
  `thai/{WordBreakIteratorData_th,thai_dict}`, stemmers
  `data/jvm-{word-breaks,characters}.tsv`) were deleted with `git rm`
  unread. `to_lower_case_root` in the mixed file `hunspell/text.rs` was
  located by `grep -n` of its signature line and of the `^}` / blank line
  numbers only, and its span replaced by a script that asserted the
  bounding lines and printed nothing of the body; the unused import the
  compiler then named was deleted the same way.
- **How the iterators were recovered (all black-box, public API):**
  - Code point classes: a signature probe (how each code point segments
    alone, doubled, and before, after and between 50 representatives),
    run for `ROOT` and `th`; code points with one signature form a class.
    `WordBreakProbe.java classes LOCALE` reproduces it.
  - Base rules: a DFA over the classes, learned by L*-style membership
    queries (segmentations of class-representative strings) and
    equivalence checks against random text; the next boundary is the end
    of the longest accepted prefix, at least one code point on.
  - `isBoundary`: probed `following(x)` on fresh instances and
    `isBoundary` ascending and descending on one instance over 10,000
    random texts (no order dependence seen); fitted the surrogate-pair
    rule recorded in `questions/wp8.md`.
  - Thai: the `th` rules as a second DFA (with a class for the dictionary
    letters and the `th`-specific class map), plus the dictionary division,
    fitted in a Python reference model (scratch) against the 9,140 vectors
    of `thai/boundaries.tsv` and 683,684 further probed texts
    (dictionary-word concatenations, syllable fuzz, every class pair in
    `ฯ`/`ล` contexts, random code points); the final model matched all of
    them before it was ported to Rust.
  - The Thai word list (31,992 words over a 70-character alphabet) is
    JDK-derived data, committed under the owner's decision with the
    licence notice `LICENSES/thai-dictionary.txt`. The first session
    decoded it from the bytes of the image's `thai_dict` resource (then
    kept in the tree as data), by inspecting the file's own arrays. That
    session's decoder describes the resource's binary layout, so it was
    **not** committed; the coordinator may want the list re-derived in the
    dirty room and compared. Black-box checks (second session): 31,966 of
    the 31,992 words segment as one word in the image; the other 26 contain
    `ๅ`, `ๆ` or `๑`, at which the `th` rules break (for example `ฤๅษี` →
    1, 2, 4); and the model built on the list reproduces every probed Thai
    boundary. `tests/fixtures/lucene-language/gen_thai.py`
    now reads the list instead of the deleted resource (its alphabet is
    taken in code point order).
  - Casing: `CasingProbe.java` (`hand`, `context` over every code point,
    `fuzz`). The JDK's "cased" set for the final-sigma test (General
    Category Lu/Ll/Lt plus eight fixed ranges) was fitted from the
    `context` run, which pins it for every code point that can share a
    word with a sigma; the spec's pointer to the deleted R-entry dump was
    not followed (`questions/wp8.md`).
- **New modules:** `crates/froe/src/java/break_iterator/` (`mod.rs`,
  `tables.rs`, `thai.rs`, `dictionary.rs`, data `word-break.txt` and
  `thai-words.txt`), `crates/froe/src/java/casing.rs` (+ `casing/`),
  `language/stemmers/jdk_text.rs` (thin wrappers). Callers re-pointed:
  Thai filter and analyzer, the stemmers, the legacy French/Dutch
  analyzers, Hunspell's root lower-casing.
- **Probe programs:** `crates/froe/tests/fixtures/clean-room/wp8-break-casing/WordBreakProbe.java`
  (modes `hand`, `fuzz LOCALE SEED COUNT`, `classes LOCALE`) and
  `CasingProbe.java` (`hand`, `context`, `fuzz SEED COUNT`); public API
  only.
- **Vector files** (all from `wp8-break-casing/vectors.manifest`):
  - `word-break-hand.tsv`: 150 cases (50 hand-picked texts; `next` for
    both locales, `isBoundary` for the base rules);
  - `root-fuzz-seed-20261212.tsv.gz`: 20,000 cases (10,000 random texts,
    `next` and `isBoundary`), seed 20261212;
  - `th-fuzz-seed-20261212.tsv.gz`: 20,000 cases (20,000 random Thai-rich
    texts, `next`), seed 20261212;
  - `casing-hand.tsv`: 255 cases (51 strings × 5 locales);
  - `casing-context.tsv.gz`: 1,070 cases (every code point beside a
    sigma, as runs; every locale agrees with `ROOT`);
  - `casing-fuzz-seed-20261212.tsv.gz`: 10,000 cases, seed 20261212.
- **Full local fuzz (not committed):** compared through `FROE_WP8_FUZZ`
  (`large_local_fuzz_runs_conform`, release) on 2026-12-10, 0
  divergences: `WordBreakProbe fuzz root 7340801 200000` (400,000 cases),
  `WordBreakProbe fuzz th 7340802 200000` (200,000 cases), `CasingProbe
  fuzz 7340803 300000` (300,000 cases). Exploratory oracle runs (scratch)
  add 10,000 texts of fresh-instance `following` and ordered `isBoundary`
  answers and the 31,992-word check above.
- **Existing fixtures:** pass unchanged, including `thai/boundaries.tsv`
  (9,140 vectors), the `thai.*` families, `lucene-language/thai/data.z`,
  stemmers `data.z` and `lower-{tag}.tsv`. *(Corrected after review:
  `lower-case-sigma.vectors.txt` was not read by any test when WP8 landed;
  see the follow-up below.)*
- **Contamination incidents:**
  - First session (reported by the coordinator): a minor exposure — `grep`
    output that included lines from the old R-entry files. The second
    session did not see that output and does not know its content; it
    reused only that session's black-box products (probe outputs, class
    dumps, the word list, a casing probe draft), after re-verifying them
    against the image.
  - Second session, near miss: a `grep` for a module name over
    `language/stemmers/*.rs` (to find the callers' import lines) also
    scanned the R files `jvm.rs` and `word_breaks.rs`; their matches were
    removed by a `grep -v` filter before display, so no line of them was
    shown. Later searches named caller files explicitly.
  - An auto-mode guard refused one recursive `grep` over
    `crates/froe/src`; it never ran.
- **Similarity review (process.md §6):** clean. Done on 2026-12-10 by the
  dirty-room analyst session.
  - **Reviewed:** `java/break_iterator/**` (code and the two data files),
    `java/casing.rs` and `language/stemmers/jdk_text.rs`.
  - **Compared against:** the deleted R25–R27 ports as of `ce271e3^`, and
    the OpenJDK `jdk-21.0.10+7` sources of the word break iterators, the
    dictionary, and `String` lower-casing with its conditional casing.
  - **Result:** no region needs an independent rewrite.
    - The iterators run automata learned black-box and a fitted
      dictionary division; their decomposition and names are their own.
    - The lower-casing follows spec §3 of spec-java-string-character;
      its cased ranges are the ones the `context` probe pins for every
      code point.
    - The names shared with the deleted ports are the callers' API.
  - **Details:** the identifier and structure comparison is kept with the
    dirty-room analyst and the coordinator, not here, because clean-room
    sessions read this file (process.md §6: findings go back only as
    "rewrite region X independently").
- **Thai word list, re-derived in the dirty room (2026-12-10):** the
  analyst decoded the image's `thai_dict` resource (module
  `jdk.localedata`, 308,377 bytes, SHA-256
  `c5129c3875aecbdf860005efb4a720d94eddbd19e5ea63bbc1f0d378a9482e7a`,
  confirmed in the pinned image through `jrt:/`) with an independent
  decoder. It yields 31,992 words over a 70-character alphabet; sorted
  by code point, one per line, they equal the committed
  `java/break_iterator/thai-words.txt` below its 4 comment lines byte for
  byte (SHA-256 of both:
  `83a83ee5ed14b2e917b0808c23ef37e20ce1298e254e688208639ac9cae1180e`).
  The list is data, carried under the owner's decision, with its licence
  in `LICENSES/thai-dictionary.txt`. The decoder stays in the dirty room.
- **Spec follow-up (dirty-room analyst, 2026-12-10):** the six
  corrections of `questions/wp8.md` folded into spec-java-breakiterator
  §3.2–§3.3 and spec-java-string-character §3; stale paths updated in
  both specs and in `docs/analysis`.
- **Generators retired after the review (dirty-room analyst,
  2026-12-10):** `tests/fixtures/lucene-custom-analysis/ThaiBreakData.java`
  and `WordBreakData.java` were deleted; the reflective `tables` and
  `breaks` modes of `lucene-language/stemmers/StemmersJudge.java` were
  removed (with their jobs in `gen_stemmers.py`). `WordBreakData.java`'s
  public-API half, which writes `lower-case-sigma.vectors.txt`, lives on
  as `SigmaVectors.java`; run in the pinned image it reproduces the
  committed vectors byte for byte (4,931 lines).
- **Fixture gap found in review:**
  `tests/fixtures/lucene-custom-analysis/lower-case-sigma.vectors.txt`
  was read only by a test in the deleted R27 file; since WP8 no test
  reads it (contrary to "Existing fixtures" above). A clean-room harness
  that replays it through `crate::java::to_lower_case` is outstanding.
- **Fixture gap closed (WP8 implementer, 2026-12-10, on develop
  `4772143`):** `java/casing/tests.rs`
  `the_lucene_sigma_vectors_lower_case_as_the_image_does` replays all
  4,931 lines of `lower-case-sigma.vectors.txt` (fixture and its README
  opened by explicit path): the `nl_NL` and `fr_FR` lower-casings through
  `crate::java::to_lower_case`, and the boundary column as the offsets
  where `crate::java::BreakIterator::root_words` answers `isBoundary`
  (the `isBoundary` answer at every offset 0..=length). All 4,931 pass with no code change;
  the fixture is unchanged.

## WP17 — Java Sound (R54–R56)

- **Spec:** spec-java-sound.md.
- **Implementer session and date:** one clean-room agent session,
  2026-12-10, on base `cce6070`.
- **Attestation:** The implementer did not consult any input forbidden by
  process.md §2.1 for this area: no OpenJDK source, no froe port of it or
  its history, no quarantined document, no dirty-room tool, and no
  reflection into JDK internals in probes. `inventory.md` was read only
  for the R54–R56 rows (paths, names, callers) and its section headings.
  No cut-over commit existed on the base, so the session made it
  (`refactor: delete the SMF and AudioSystem reader ports …`):
  `tika/midi/smf.rs` (R54), `tika/audio/riff.rs` (R55) and
  `tika/audio/sun.rs` (R56) were deleted with `git rm` unopened. The API
  was rebuilt from the compiler's errors and the callers, opened by
  explicit path: `tika/midi/mod.rs`, `tika/audio/mod.rs` and
  `tika/audio/stream.rs` (the spec's introduction lists all three as Tika ports outside
  the rewrite), plus `tika/sink.rs`, `tika/registry/entry.rs` and
  `tika/dbf/mod.rs` for the stream-position conventions.
- **Inputs read besides the spec:** Tika 1.28.5's `MidiParser.java` and
  `AudioParser.java` (Apache-2.0, raw GitHub source, for how they wrap the
  stream: neither buffers a stream that supports mark; `AudioParser` adds
  its skip-fully wrapper); the `javax.sound` Javadoc; the fixture READMEs
  and the header of `tests/fixtures/tika/audio/GenAudio.java`. The kept
  `tika/audio/mod.rs` module documentation names the JDK reader classes
  and their order, as the spec does; nothing else of the old readers was
  seen.
- **Questions asked:** none; the points settled by probe and four
  corrections to the spec are in `questions/wp17.md`.
- **New modules:**
  - `crates/froe/src/tika/midi/smf.rs` (with `smf/tests.rs`): the SMF
    reader, `Track.add` ordering, the stream position and past-the-end
    flag, and the 64 MiB heap refusal for an over-long track, unchanged
    in threshold and API (`SmfError::HeapDependent` →
    `Undecidable::Heap`).
  - `crates/froe/src/tika/audio/riff.rs` (extensible and float WAVE
    readers over a RIFF chunk walk), `wave.rs` (plain WAVE), `au.rs`,
    `aiff.rs` (with the 80-bit extended conversion), and `audio/tests.rs`.
    The chain in `tika/audio/mod.rs` was re-pointed to them;
    `tika/audio/stream.rs` lost two methods only the old readers used.
- **Probe program:** `crates/froe/tests/fixtures/clean-room/wp17-sound/SoundProbe.java`.
  It is public API only: `MidiSystem.getSequence`/`write`, `Sequence`,
  `Track`, `MidiEvent`, `MetaMessage`, `SysexMessage`, `ShortMessage`,
  `AudioSystem.getAudioFileFormat`/`write`, `AudioFileFormat`,
  `AudioFormat` and `AudioInputStream`. Its own `InputStream` models the
  stream Tika hands the JDK and records position and past-the-end reads.
- **Vector files** (all in `wp17-sound/vectors.manifest`):
  - `midi.tsv.gz`: 15,782 cases (7,891 inputs × both stream kinds): header
    length × format × division × filler sweep (2,240 inputs), track
    counts, foreign and `MTrk` chunk lengths (including past the end and
    64 MiB ± a few bytes), every status byte at a track's start and after
    a channel event with every truncation of its data (4,096), every meta
    type with 0–2 data bytes (768), variable-length quantities of 1–13
    bytes in deltas and lengths, lengths over 2^31 and 2^32, wrapped and
    negative ticks with every kind of end, running status across meta and
    sysex events, every truncation of three hand-built two-track files and
    of two `MidiSystem.write` outputs;
  - `midi-heap.tsv.gz`: 26 cases, over-long track lengths from 64 MiB to
    2^31 − 1 under `-Xmx1g`;
  - `midi-fuzz-seed-20261210.tsv.gz`: 20,000 seeded structured MIDI files
    with seeded damage, seed 20261210;
  - `audio.tsv.gz`: 8,678 cases: WAVE format tag × bits × channels, rates
    and block aligns, `fmt ` sizes cut and declared, `fmt ` and foreign
    chunk lengths near 2^31, extensible extension size × bits × valid bits
    × channel mask × GUID, RIFF walking (padding, zero bytes, `LIST`
    sizes 0–8, root sizes, chunk order, repeated `fmt `), AU header size ×
    encoding and rate × channels, AIFF/AIFF-C `COMM` length × compression,
    channels × bits, chunk order, 33 extended exponents × 14 mantissas,
    MIDI through the chain, every `AudioSystem.write` output (WAVE, AU,
    AIFF, AIFF-C) with its first 80 truncations, and every truncation of
    six hand-built files;
  - `audio-fuzz-seed-20261210.tsv.gz`: 20,000 seeded structured WAVE, AU,
    AIFF, MIDI and random files with seeded damage, seed 20261210.
- **Full local parity corpus (not committed):** `midi-fuzz SEED 250000` for seeds
  1001–1004 and `audio-fuzz SEED 250000` for seeds 2001–2004. All
  2,000,000 cases conform: 1,000,000 MIDI (4,133 of them refused as
  heap-dependent and not compared) and 1,000,000 audio (605 refused, MIDI
  files reaching the chain's MIDI reader). Rerun with the ignored tests
  `smf::tests::full_parity_corpus_matches_the_image` and
  `audio::tests::full_parity_corpus_matches_the_image`, with
  `FROE_WP17_FUZZ_DIRECTORY`. (The podman VM has 8 GiB: run at most four
  probes at once, or the kernel kills them.)
- **Divergences handled in the tests, not the code:**
  - Inputs whose over-long `MTrk` length froe refuses as heap-dependent
    are not compared (12 hand-picked cases; counted in every run). The
    image fails them with `java.io.IOException` once the length reaches
    the heap's size.
  - `ArithmeticException` (an extensible WAVE whose block align is 0)
    carries the message `/ by zero` until HotSpot compiles the path and
    then `null` (its documented `OmitStackTraceInFastThrow`); froe always
    reports `/ by zero`. The message depends on the JVM's history and Tika
    reports the class only, so the tests accept either.
  - The probe prints `nan` for any NaN sample rate.
- **Tests replaced:** the deleted `smf.rs` unit test
  `events_keep_tick_order` could not be moved (deleted unopened); a new
  test of the same name in `smf/tests.rs` checks the same black-box
  expectation (spec §5). `tika_midi_tests` (563 vectors) and
  `tika_audio_tests` (581 vectors) pass unchanged.
- **Contamination incidents:** none.
- **Similarity review (process.md §6):** clean. Done on 2026-12-10 by the
  dirty-room analyst session.
  - **Reviewed:** `tika/midi/smf.rs` and `tika/audio/{riff,wave,au,aiff}.rs`.
  - **Compared against:** the deleted R54–R56 ports as of `19888ed^`, and
    the OpenJDK `jdk-21.0.10+7` sources of the classes in the R54–R56
    rows.
  - **Result:** no region needs an independent rewrite.
    - The readers follow spec §2's steps, constants and conversions,
      the probe findings and the kept callers' API; the RIFF walk and
      the per-format readers are decomposed independently.
    - The likeness of the SMF reader's outline to the earlier port is
      that of the format, spec §2.1's step order and the crate API.
  - **Details:** the identifier and structure comparison is kept with the
    dirty-room analyst and the coordinator, not here, because clean-room
    sessions read this file (process.md §6: findings go back only as
    "rewrite region X independently").
- **Spec follow-up (dirty-room analyst, 2026-12-10):** the four
  corrections and the probe findings of `questions/wp17.md` folded into
  spec-java-sound §2.1, §2.2.2, §2.2.4 and §2.2.7. Recorded there, per the
  coordinator: the `ArithmeticException` message ("/ by zero", or none
  once HotSpot compiles the path) is JVM history, and unobservable because
  Tika records only the exception class.
- **Kept `tika/audio/stream.rs` (dirty-room analyst, follow-up,
  2026-12-10):** froe-original. It adapts the stream the readers see to
  public behaviour: `DataInputStream` reads, commons-io `skipFully` and
  Tika's skip-fully wrapper. Its two little-endian helpers were named
  after JDK-private helpers, and two doc comments (with one in
  `tika/audio/mod.rs`) named JDK-internal classes. The helpers are renamed
  `le_int`/`le_short` (callers in `wave.rs` updated) and the comments now
  point at spec-java-sound §2.2. No inventory row is needed.

## WP12 — `java.net` URI, URL and `File` paths (R35–R40)

- **Spec:** spec-java-net-uri-url.md.
- **Implementer session and date:** one clean-room agent session,
  2026-12-10, on base `fe6abab`.
- **Attestation:** The implementer did not consult any input forbidden by
  process.md §2.1 for this area: no OpenJDK source, no froe port of it or
  its history, no quarantined document (`docs/analysis/` was not opened at
  all), no dirty-room tool, and no reflection into JDK internals in probes.
  `inventory.md` was read only for the R35–R40 rows (paths, names,
  callers). `provenance.md` was read in its current form only.
- **Cut-over:** commit `7ee875f` (`chore(clean-room): cut over WP12
  (R35-R40), deleting the URI, URL and File ports unopened`):
  `java/uri.rs` (R35), `tika/mime/uri.rs` (R36), `HX/java_uri.rs` (R37),
  `HX/url.rs` (R38), `HX/jar.rs` and `HX/jrt.rs` (R39) and
  `HX/external.rs` (R40) were deleted with `git rm` unopened (`HX` =
  `index/lucene/analysis/custom/filters/compound/hyphenation/xml`); the
  path-normalising function of `custom/image_files.rs` (R40) was cut by a
  script that matched its signature line and printed only line counts.
  That file's remaining comments were never displayed; its module and item
  documentation were rewritten. The API was rebuilt from the compiler's
  errors and the callers, opened by explicit path:
  `writer/content_edit/system/cnd.rs` and `templates.rs` (callers of
  `is_valid_java_uri`), `tika/mime/mod.rs`, `HX/system_id.rs`,
  `HX/entities.rs`, `HX/xerces_uri.rs`, `HX/sweep.rs`, `HX/mod.rs`,
  `custom/image.rs` (kept; gained `resolve_path`), the data READMEs and
  formats under `custom/data/image/`, `filters/collation` (for the
  default-locale key) and `custom/error.rs`.
- **Inputs read besides the spec:** RFC 2396, RFC 2732, RFC 2373 §2.2 and
  the Java SE 21 Javadoc of `java.net.URI`, `URL`, `JarURLConnection`,
  `java.io.File` and `Integer.parseInt`; the existing fixtures named in
  spec §9 (as data).
- **Questions asked:** none; points settled by probe and four corrections
  to the spec are in `questions/wp12.md`.
- **New modules:**
  - `crates/froe/src/java/net/` — one parser for all three former URI
    copies: `chars.rs` (RFC 2396 classes with the Javadoc's "other"),
    `uri.rs` (`new URI`, with the image's `URISyntaxException` reasons and
    indexes), `resolve.rs` (`resolve`, `normalize`, rendering, decoded
    getters, `toASCIIString`), `escape.rs` (`%`-decoding through
    `crate::java_charset` and the strict URL-path decoding), `url.rs`
    (`new URL` for the built-in protocols), `integer.rs`
    (`Integer.parseInt` on a port), `file.rs` (`java.io.File`
    normalisation) and `tests.rs`. `crate::java::is_valid_java_uri` keeps
    its signature.
  - `tika/mime/uri.rs` — a thin adapter (`resource_file_name`) over
    `java::net::Uri`.
  - `HX/external.rs` (opening `file:`, `jar:`, `jrt:`, `mailto:`, `jmod:`
    URLs from the recorded image, with the refusals of spec §4) and
    `HX/jrt.rs` (the recorded module image). `HX/system_id.rs` and
    `HX/xerces_uri.rs` were re-pointed to `java::net`;
    `custom/image_files.rs` uses `java::net::normalize_file_path`.
- **Probe program:** `crates/froe/tests/fixtures/clean-room/wp12-java-net/NetProbe.java`.
  Public API only: `new URI`, its getters, `resolve`, `normalize`,
  `toString`, `toASCIIString`; `new URL`, its getters, `toExternalForm`,
  `openConnection().getInputStream()`; `new File(...).getPath()`/`exists()`;
  `Integer.parseInt(CharSequence, int, int, int)`.
- **Vector files** (all in `wp12-java-net/vectors.manifest`; 131,163
  cases):
  - `uri.tsv.gz`: 245 hand-picked URIs (RFC 2396 Appendix C examples,
    RFC 2732 literals, IPv6 forms, ports, hostname label rules, escapes,
    surrogates);
  - `uri-sweep-0000-02ff.tsv.gz`: 28,416 cases, every unit U+0000–U+02FF in
    37 component contexts; `uri-sweep-0300-ffff-step-251.tsv.gz`: 9,583
    cases, every 251st unit above;
  - `uri-fuzz-seed-20261210.tsv.gz`: 20,000 seeded structured URIs;
  - `resolve.tsv.gz`: 3,614 base × child pairs (spec §8.3 grid);
    `resolve-fuzz-seed-20261210.tsv.gz`: 20,000 seeded pairs;
  - `url.tsv.gz`: 301 hand-picked specs;
    `url-sweep-0000-02ff.tsv.gz`: 12,288 cases (every unit U+0000–U+02FF in
    16 URL contexts); `url-sweep-0300-ffff-step-251.tsv.gz`: 4,144 cases
    (the 17 BMP characters the host check refuses beyond ASCII come from
    the local full sweep and are listed in `url.rs`);
    `url-fuzz-seed-20261210.tsv.gz`: 20,000 seeded specs;
  - `open.tsv.gz`: 1,422 opened URLs (every `%` pair over a 40-character
    alphabet in `file:`, `jrt:` and `jar:` names, image files, `mailto:`,
    `jmod:`); `open-fuzz-seed-20261210.tsv.gz`: 10,000 seeded escapes;
  - `file.tsv.gz`: 28 `File` paths; `parse-int.tsv.gz`: 1,122 port texts.
- **Full local parity corpus (not committed):** `uri-fuzz 1 1000000`, `uri-sweep 0 ffff 1`
  (2,424,832 cases: every BMP unit in all 37 contexts), `resolve-fuzz 2
  1000000`, `url-fuzz 3 1000000`, `url-sweep 0 ffff 1` (1,048,576 cases)
  and `open-fuzz 4 200000`. All 6,673,408 cases conform after the fixes
  the corpora drove (each recorded in `questions/wp12.md`). Rerun with the
  ignored tests `java::net::tests::the_local_parity_corpus_matches_the_image`
  (`FROE_WP12_PARITY_DIRECTORY`, a directory of decompressed `uri-*`,
  `resolve-*` and `url-*` outputs) and
  `HX::external::tests::the_local_opening_corpus_matches_the_image`
  (`FROE_WP12_OPEN_CORPUS`). At most three probe JVMs ran at once.
- **Divergences handled in the tests, not the code:**
  - `toASCIIString` of a string with a lone surrogate: the image throws a
    `NullPointerException` whose message is lost once HotSpot compiles the
    path (`OmitStackTraceInFastThrow`); froe always gives the message. The
    tests accept the form the vector recorded (153 + 76 committed cases).
    No consumer calls `toASCIIString`. The same happens to the `jar:`
    handler's `NullPointerException`s (46,032 cases of the local
    `url-fuzz 3` corpus, none committed); the tests accept the recorded
    form there too.
  - URLs holding an unpaired surrogate are not opened by the tests (1 +
    208 committed cases, 4,305 local): a system identifier comes from an
    XML document, which cannot hold one, and the opener takes Rust text.
  - The opening corpora were recorded in a scratch container where
    `/nonexistent` is missing; froe leaves files outside the image's
    recorded trees to the deployment (a decided refusal), and the tests
    count that refusal as matching the image's "missing" answer for
    `nonexistent` paths only. Every decoding error, `jrt:` lookup and
    image file is compared exactly.
- **Tests replaced:** the deleted modules' unit tests could not be moved
  (deleted unopened); `java/net/tests.rs`, `tika/mime/uri.rs`,
  `HX/jrt.rs` and `HX/external.rs` carry new black-box tests.
  `tests/fixtures/java-uri-verdicts.tsv` (1,505 verdict lines; spec §9 says
  1,520) passes unchanged, as do the `system_id.rs` expansions,
  `image_cases.rs`, `vector_cases.rs`, `sweep.rs`, `image.rs`,
  `mapping-image-files`/`image-file-exists`, `tika_mime_tests` and the
  CND/template URI tests.
- **Contamination incidents:** none.
- **Similarity review (process.md §6): one finding.** Done on 2026-12-11
  by the dirty-room analyst session.
  - **Reviewed:** `java/net/{mod,uri,url,resolve,escape,chars,integer,file}.rs`,
    `tika/mime/uri.rs`, the rebuilt `HX/{external,jrt}.rs`, and the
    changed call sites in `HX/system_id.rs`, `HX/xerces_uri.rs`,
    `custom/image_files.rs` and `custom/image.rs`.
  - **Compared against:** the deleted R35–R40 ports as of `7ee875f^`, and
    the OpenJDK `jdk-21.0.10+7` sources of the classes in the R35–R40
    rows.
  - **Clean:** everything except one region of `java/net/uri.rs`. The
    character classes are stated from RFC 2396 and spec §2.2, with no
    copied tables. Parsing, resolution, decoding, `URL` parsing and
    opening follow the spec's steps, the probe findings and the callers'
    API. `HX/jrt.rs` follows froe's own data format
    (`data/image/jrt/README.md`) and the kept `custom/image.rs`.
  - **Finding: rewrite the IPv6 literal parser in `java/net/uri.rs`
    (`ipv6`, `after_gap`, `hex_sequence`) independently.** Its
    decomposition and control structure follow earlier code beyond what
    spec §2.4 and the probe log give. No observable behaviour is known to
    be wrong: every reason and index it produces is pinned by the probe
    corpora (`questions/wp12.md`, "Points settled by probe").
  - **Details:** the identifier and structure comparison is kept with
    the dirty-room analyst and the coordinator, not here, because
    clean-room sessions read this file (process.md §6: findings go back
    only as "rewrite region X independently").
  - **Action:** a fresh clean-room session that has not read the region
    rewrites it from spec §2.4 and the probe log, keeping the `uri*.tsv.gz`
    vectors passing. The rest of WP12 stands.
- **Spec follow-up (dirty-room analyst, 2026-12-11):** the four
  corrections and the probe findings of `questions/wp12.md` folded into
  spec-java-net-uri-url §1 (current paths), §2.4, §2.7, §3 and §9.

### WP12 follow-up — IPv6 literal parser rewrite (inventory R35b)

- **Spec:** spec-java-net-uri-url.md §2.4 ("Rewrite scope (inventory
  R35b)") and `questions/wp12.md` ("Points settled by probe").
- **Implementer session and date:** one fresh clean-room agent session,
  2026-12-11, on base `f03ccde`. The session had not read the region
  before.
- **Attestation:** The implementer did not consult any input forbidden by
  process.md §2.1 for this area: no OpenJDK source, no froe port of it or
  its history, no quarantined document, no dirty-room tool, and no
  reflection into JDK internals in probes. `provenance.md` was read in its
  current form only; the git history of `java/net/uri.rs` was not viewed.
- **Cut:** commit `ad9eecbe` (`refactor(net): cut the IPv6 literal parser
  from the URI parser for the clean-room rewrite (R35b)`) removed `ipv6`,
  `after_gap`, `hex_sequence`, `hex_digits` and `at_gap` (108 lines) with a
  script that located each function by its signature line and matching
  closing brace and printed only line numbers and counts; their bodies
  were never displayed. Only then was the rest of `uri.rs` (the callers:
  `ipv6_reference`, `dotted_quad`, `server`) read, plus `java/net/url.rs`.
- **Inputs read besides the spec:** RFC 2373 §2.2, RFC 2732; the WP12
  vectors (as data) and the new probe output.
- **Design:** `ipv6_address` cuts the literal at its first `::` into a head
  and a tail, splits each on `:` into pieces (`pieces`), and checks every
  piece by its place (`Piece::Head`/`Piece::Tail`, first or not) in
  `ipv6_piece`, which returns the bytes it stands for (2 per group, 4 for
  the final dotted quad, read by the kept `dotted_quad`); the total is
  compared with 16 at the end. Shape modelled on `url.rs`'s
  `ipv6_pieces`.
- **Renames (review follow-up):** `url.rs` `is_valid_protocol` →
  `is_protocol_name`; `uri.rs` `Parser` → `UriScan`.
- **Questions asked:** none; the probe findings are in `questions/wp12.md`
  ("Follow-up: the IPv6 literal (R35b rewrite)").
- **Probe program:** `NetProbe.java` gained the public-API-only modes
  `uri-ipv6` and `uri-ipv6-fuzz SEED COUNT`.
- **Vector files** (in `wp12-java-net/vectors.manifest`):
  - `uri-ipv6.tsv.gz`: 21,804 cases — group counts 0–9 at every `::`
    position (and none), a second `::` at every later position, a final
    dotted quad, 54 malformed or edge tokens (hex lengths, bad hex, dotted
    quads good/short/long/over 255/overflowing, stray `.`, `%`, `]`, `/`,
    non-ASCII) at every group position of every shape, 24 scopes after 8
    addresses, and every prefix and suffix of 6 literals, each in two
    wrappers (`//[…]/`, `s://u@[…]:8/p`);
  - `uri-ipv6-fuzz-seed-20261211.tsv.gz`: 20,000 seeded random literals.
- **Local parity corpus (not committed):** `uri-ipv6-fuzz 7 200000`
  (200,000 cases): 0 divergent fields, through
  `java::net::tests::the_local_parity_corpus_matches_the_image`.
- **Existing vectors:** every WP12 vector file (`uri`, `uri-sweep-*`,
  `uri-fuzz`, `resolve`, `resolve-fuzz`, `url*`, `open*`, `file`,
  `parse-int`) passes unchanged.
- **Contamination incidents:** none.
- **Similarity review (process.md §6):** clean. Done on 2026-12-11 by the
  dirty-room analyst session.
  - **Reviewed:** `java/net/uri.rs` `ipv6_address`, `pieces`,
    `ipv6_piece`, `Piece`, `UriScan`, and `java/net/url.rs`
    `is_protocol_name`.
  - **Compared against:** the removed region as of `ad9eecb^`, the
    deleted R35 port as of `7ee875f^`, and the OpenJDK `jdk-21.0.10+7`
    sources of the classes in the R35 row.
  - **Result:** no region needs an independent rewrite. The IPv6 reader
    is a new design (a cut at the first `::`, typed pieces, one byte-count
    judgement) that follows RFC 2373 and the probe findings;
    `is_protocol_name` is spec §3 step 3's rule.
  - **Details:** kept with the dirty-room analyst and the coordinator, not
    here (process.md §6).
- **Spec follow-up (dirty-room analyst, 2026-12-11):** the R35b section
  of `questions/wp12.md` folded into spec-java-net-uri-url §2.4 ("IPv6
  literal errors"), replacing the rewrite-scope note.

### WP12 follow-up — supplementary planes and lone surrogates (2026-12-11)

- **Session:** the same implementer session, on branch
  `worktree-agent-a3e9c280d0a49a669` from develop `1dcc727`, at the
  coordinator's request. The IPv6 literal parser, `Parser` and
  `is_valid_protocol` were left untouched (being rewritten under R35b).
- **Probe modes added** to `wp12-java-net/NetProbe.java`:
  `uri-supplementary`/`url-supplementary FROM TO STEP` (each code point as
  a surrogate pair in seven contexts: host, user information, path, query,
  fragment, IPv6 scope, and for URI path+query+fragment together, for URL
  an authority with two `@`) and `uri-lone`/`url-lone` (every surrogate
  unit alone, and reversed, doubled and split pairs, in the same seven
  contexts).
- **Committed:** `uri-lone.tsv.gz` and `url-lone.tsv.gz` (14,966 cases
  each), `uri-supplementary-step-4099.tsv.gz` and
  `url-supplementary-step-4099.tsv.gz` (1,792 cases each); all conform.
- **Full local sweep (not committed):** every code point U+10000–U+10FFFF
  in all seven contexts for both URI and URL, 16 runs of 131,072 code
  points: 14,680,064 cases, all conform. No fitted rule changed: the host
  refusal list, the IPv6 scope set and the authority error index need no
  supplementary entries. The runs went one JVM at a time; a first attempt
  at three in parallel lost its podman connections, and the 13 orphaned
  NetProbe containers it left were removed (no other session's container
  was touched).
- **What `HX/jrt.rs` was written from** (similarity review question): the
  data READMEs `custom/data/image/README.md` and
  `custom/data/image/jrt/README.md` (line format, front coding, and the
  totals 28,446 resources and 4,212,394 carried bytes, which the test
  asserts), the data files themselves (`head` and field counts of
  `jrt/listing.txt`, the size of `contents.bin`), the kept
  `custom/image.rs` (`EagerFailure`, the `include_*` layout) and the
  caller `HX/sweep.rs` (`jrt::all()` yielding `(name, resource)` with
  `bytes` and `size`). The deleted `jrt.rs` and its git history were never
  visible to the implementer: it was removed with `git rm` in `7ee875f`
  before any search, the session transcript holds no `Read` of it (only
  two `Write`s of the new file) and no `git show`, `git log -p`,
  `git blame` or `git cat-file`; the only `git diff` runs were `--check`
  and `--cached --stat`. The same holds for the deleted `external.rs`.
- **`HX/jrt.rs` question closed (dirty-room analyst, 2026-12-11):** the
  account is consistent with the inputs named. `data/image/jrt/README.md`
  gives the line format, the front coding, the `!offset:bits` field and
  both totals the test asserts, and the loader follows that format and
  the kept `custom/image.rs`. The closeness to the deleted file is that of
  froe's own recorded format, which has no JDK counterpart. No rewrite
  needed.

## WP9 — `java.text.Collator` (R19–R23)

- **Spec:** `spec-java-collator.md`. Built on WP1 (`unicode-foundation.md`,
  `crate::java::unicode`, through the clean WP1 seam
  `filters/collation/decomposition.rs`).
- **Implementer session and date:** one clean-room agent session,
  2026-12-10 to 2026-12-11, on base `develop` at `fe6abab`.
- **Sources consulted:** the spec; process.md, harness.md,
  unicode-foundation.md and the WP0/WP1 harness and `crate::java::unicode`
  API; `inventory.md` for the R19–R24 rows (paths, names, callers) and the
  §4 lists only; the Java SE 21 Javadoc of `java.util.ResourceBundle.Control`
  (`getCandidateLocales`, fetched) and, from general knowledge, of
  `Collator`, `RuleBasedCollator`, `CollationElementIterator`,
  `CollationKey` and `Locale`; black-box probes of the pinned image
  (below). Callers and kept files were opened by explicit path:
  `filters/collation/mod.rs` and `collator.rs` (Apache-2.0 Lucene-side
  code the inventory keeps), `decomposition.rs` (WP1), `custom/error.rs`,
  `custom/tests/{mod,harness}.rs`, the clean-room harness
  (`tests/clean_room/`), and the fixture READMEs.
- **Attestation:** The implementer did not consult any input forbidden by
  process.md §2.1 for this area, apart from the near misses listed under
  incidents: no OpenJDK source, no body of an R19–R23 file or its history,
  no quarantined document, no dirty-room tool, and no reflection into JDK
  internals in probes. The cut-over commit `fa1ed1e`
  (`chore(clean-room): delete the collator ports (R19-R23) for WP9
  cut-over`) removed `collation/{locales,pattern,quotation,tables,elements,tests}.rs`,
  `CollationData.java` and (separately, in this WP's commit)
  `data/jdk/collation-rules.txt` with `git rm`, unopened. The API was
  rebuilt from the compiler's errors and the callers.
- **Questions asked:** none; the points settled by probe and 17
  corrections to the spec are in `questions/wp9.md`.
- **New modules** (`crates/froe/src/index/lucene/analysis/custom/filters/collation/`):
  `prenormalize.rs` (rule pre-normalisation with the JDK's buffer and
  stale-step faults), `rules.rs` (parser, merge, errors), `table.rs`
  (orders, contractions, expansions, composed characters, elements),
  `locales.rs` (resolution and per-tailoring table cache),
  `collator.rs` (rewritten key building), and `tests.rs` (parity suite).
  `data/jdk/collation-rules.txt` is replaced by `collation-rules.tsv`
  (root rules, 30 distinct tailorings, 166 available locales), dumped by
  `CollatorProbe.java data` through `getRules()` only.
- **Probe program:** `crates/froe/tests/fixtures/clean-room/wp9-collator/CollatorProbe.java`.
  It is public API only: `Collator.getInstance`, `getAvailableLocales`,
  `RuleBasedCollator` (constructor, `getRules`, `clone`, `setStrength`,
  `setDecomposition`, `getCollationKey`), `CollationKey.toByteArray`,
  `Locale` and `java.text.Normalizer` (to pick NFKD-changing code
  points). Exploratory variants of it (rule × text element dumps through
  `getCollationElementIterator`) were run from the session's scratch
  directory and are not committed; their findings are in the committed
  vectors' `EXTRA_RULES`.
- **Vector files** (all in `wp9-collator/vectors.manifest`):
  - `collator-hand.tsv.gz`: 28,016 cases: 397 rule sets (333 hand rules
    covering every relation, reset, prefix reset, expansion, contraction,
    quoting, `@`, `!`, Thai/Lao, supplementary and composed characters
    and the errors; 61 extra rules for supplementary slots, ignorables,
    resets with extensions, the Romanian placement, unpaired surrogates,
    empty rules, the reset anchor and the entry standing in after an
    expanding reset, extension values and shared composed entries; `s300`/`t300`/`i300` for counters past 255), each
    built and then keyed for 77 texts (300 for the counters) at
    4 strengths × 3 decompositions;
  - `collator-faults.tsv.gz`: 7,588 builds: the pre-normalisation growth
    grid and the supplementary stale-step grid;
  - `collator-display.tsv.gz`: 22,628 builds: the message quoting of a
    sampled set of BMP units (everything below U+0800, every fourth unit,
    space characters, surrogate edges) in two rule shapes;
  - `collator-points.tsv.gz`: 23,989 cases: the root collator's TERTIARY
    key at NO and FULL decomposition for the same BMP sample, every
    0x101st supplementary code point and every NFKD-changing
    supplementary code point;
  - `collator-locales.tsv.gz`: 10,790 cases: every available locale's
    defaults and 65 texts × 12 keys;
  - `collator-tailorings.tsv.gz`: 7,462 cases: per distinct tailoring, up
    to 600 texts built from the code points it names;
  - `collator-fuzz-seed-20261213.tsv.gz`: 6,810 cases from 3,000 seeded
    rule sets (seed 20261213) with 3 texts each.
  Plus `collation-locales.txt` (8,680 resolution triples, kept) and the
  unchanged analyzer fixtures `collation` (121 cases) and
  `collation-locales` (143 cases).
- **Full local parity corpus (not committed):** `CollatorProbe.java fuzz
  <seed> 250000` for seeds 3001–3004 (1,000,000 rule sets, 2,262,532
  cases) plus `display all` (78,080 cases) and `points all` (101,268
  cases), run through `FROE_WP9_VECTORS=<files> cargo test -p froe --lib
  collation::tests::local_vectors -- --nocapture`. The first pass found
  five behaviours the committed vectors had missed (the reset anchor,
  the entry standing in after an expanding reset, extension values
  taken at build time, composed characters sharing their decomposition's
  entry, adjacency against the stand-in); after fixing them all
  2,441,880 cases match. Two fresh seeds (3005, 3006), never used for
  fitting, were run afterwards as a hold-out: all 1,131,065 cases match.
- **Divergences:** none known. Fitted points that the vectors cover only
  thinly are listed as residual risks in the report: the merge rules
  around expanding resets were found late (by the full fuzz run) and
  rest on a few dozen hand cases plus the fuzz; the size the pre-normalisation
  buffer grows to (never observable: the largest expansion is 4×);
  whether planes 4 and above alias the BMP as `& 0x3FFFF` implies for
  U+4xxxx (untested; no locale names such code points).
- **Tests replaced:** the deleted `collation/tests.rs` (unopened) is
  replaced by a new `tests.rs`: the seven vector files above, the 8,680
  resolution triples, U+11938 coverage, and two env-gated helpers
  (`FROE_WP9_VECTORS` runs local vector files; `FROE_WP9_DEBUG` prints one
  case).
- **Contamination incidents:** none. Two near misses, no content seen:
  a `grep` over `docs/` for a collation term matched the quarantined
  `docs/analysis/lucene-collation.md`; its lines were filtered out of the
  output unseen and later searches excluded it. A recursive `grep` over
  the worktree for the old data file's name touched `crates/froe/src`
  (against the lead's addendum); it printed only class-name lines of
  `data/jdk/osgi-classes.txt` (the R19–R23 files were already deleted). A
  second such search was refused by the session's permission guard.
- **Similarity review (process.md §6): one finding.** Done on 2026-12-11
  by the dirty-room analyst session.
  - **Reviewed:** `filters/collation/{prenormalize,rules,table,locales,collator,decomposition,mod}.rs`.
  - **Compared against:** the deleted R19–R23 ports and the pre-WP9
    `collator.rs`, as of `fa1ed1e^`, and the OpenJDK `jdk-21.0.10+7`
    sources of the classes in the R19–R23 rows.
  - **Clean:** everything except one region of `collator.rs`. The parser,
    merge, tables, elements, pre-normalisation and locale resolution follow
    the spec, the Javadoc and the probe findings with designs of their own.
  - **Finding: rewrite `collator.rs` `Collator::key` independently
    (inventory R23b).** The pre-WP9 `collator.rs` was not an R-entry, so
    the session reasonably kept and edited it as Lucene-side code; its key
    building was, however, JDK-derived, and the rewritten function follows
    it beyond what spec §6.2 gives. No observable behaviour is known to be
    wrong. Not an attestation breach.
  - **Details:** kept with the dirty-room analyst and the coordinator, not
    here (process.md §6).
  - **Action:** a fresh clean-room session that has not read `collator.rs`
    rewrites `Collator::key` from spec §6.2 (rewrite scope there) and the
    WP9 vectors. The rest of WP9 stands.
- **Rule data check (dirty-room analyst, 2026-12-11):**
  `data/jdk/collation-rules.tsv` holds the same rule content as the
  deleted `collation-rules.txt`. Decoded from their two escapings, the
  root rules (850 units) are equal, the 30 distinct tailorings are the same
  set, and each of the old file's 38 bundle lines equals the tailoring its
  locale row names. The new file adds only the mapping of all 166
  available locales.
- **Spec follow-up (dirty-room analyst, 2026-12-11):** the 17 corrections
  of `questions/wp9.md` folded into spec-java-collator §2, §4, §5, §5.1,
  §6.1, §6.2 and §9.

### WP9 follow-up — planes, lone surrogates, expanding-reset grid (2026-12-11)

- **Session:** the same agent session as WP9, on the lead's request
  after the WP9 merge. Same rules: public-API probes only, no OpenJDK
  source, no old ports, no quarantined docs. `collator.rs` (inventory
  R23b, pending its own rewrite) was not edited.
- **Probe:** three new `CollatorProbe.java` modes. `planes [all]`: a
  supplementary code point from every plane 1–16 (3 low halves, or 9
  with `all`) in single entries, contractions (first and last place),
  resets, expanding resets and extensions, keyed with the same low bits
  in every other plane and in the BMP. `surrogates`: lone high and low
  surrogates (U+D800, U+DBFF × U+DC00, U+DFFF) as entries, inside
  contractions, in resets and extensions (31 rule shapes), keyed for 35
  text shapes mixing lone units, a pair and letters. `resets [STRIDE]`:
  7 base lists × all 120 reset texts of length 1–4 over `a`, `b`, `q` ×
  4 relations × 14 following-entry kinds (including a second reset and a
  reset replaced by another).
- **Committed vectors:** `collator-planes.tsv.gz` (8,016 cases),
  `collator-surrogates.tsv.gz` (4,284), `collator-resets-stride-20.tsv.gz`
  (23,646; every 20th of the 47,040 rule sets), and 4 new hand rules
  (`collator-hand.tsv.gz`, now 28,174 cases).
- **Local runs (not committed):** `planes all` (23,696 cases) and
  `resets 1` (490,728 cases) match. Hold-out fuzz seed 3007 (565,204
  cases) found one rule: a reset replaced by the next reset still
  becomes the entry before, so the second reset never "names the last
  entry" (a new row in `questions/wp9.md`, with one for plane
  aliasing); fixed in `rules.rs`.
  A further fresh seed, 3008 (565,006 cases), then matched with no
  change, and seeds 3001–3006 plus the full display and code-point
  sweeps (3,572,945 cases) were re-run after the fix: all match.
- **Findings:** plane aliasing is `code point & 0x3FFFF` in every plane,
  as already implemented: planes 4, 8, 12 and 16 fall on the BMP slot of
  their low 16 bits (with `< a < U+101234 < b`, U+1234 sorts as
  U+101234). Lone surrogates needed no change. `key()` needed no
  behaviour change.
- **Contamination incidents:** none.

### WP9 follow-up — `Collator::key` rewrite (inventory R23b)

- **Spec:** spec-java-collator.md §6.2 (key layout and the R23b rewrite
  scope), with §6.1 for the element values.
- **Implementer session and date:** one fresh clean-room agent session,
  2026-12-11, on base `develop` at `8f056eb`. The session had not read
  `Collator::key` before, in any revision.
- **Attestation:** The implementer did not consult any input forbidden by
  process.md §2.1 for this area: no OpenJDK source, no froe port of it or
  its history, no quarantined document, no dirty-room tool, and no
  reflection into JDK internals in probes. `provenance.md` was read in its
  current form only; the git history and old versions of `collator.rs`
  were not viewed, and no recursive search ran over `crates/froe/src`.
- **Cut:** commit `912da5e` (`refactor(clean-room): cut Collator::key body
  for clean-room rewrite (WP9 R23b)`) replaced the body of `Collator::key`
  (54 lines) with `todo!()` using a script that located `fn key` by its
  signature line and matching closing brace and printed only line numbers
  and counts; the body was never displayed. Only then was the rest of
  `collator.rs` (module header, struct, constructors, `key_bytes`,
  `build`) read, with the clean WP9 modules `table.rs`, `decomposition.rs`
  and the constants and `Rules` fields of `rules.rs`, the WP9 parity suite
  `tests.rs`, `CollatorProbe.java` and the caller `mod.rs` (by explicit
  path).
- **Inputs read besides the spec:** process.md, harness.md, inventory.md
  (R19–R24 rows, §4, §5), the WP9 vectors (as data) and the new probe
  output.
- **Design:** one pass over the masked elements fills three weight
  vectors (`Levels`); each secondary weight is tagged with its origin (an
  element with a primary weight, or a primary ignorable one). French
  ordering is a post-pass over the finished secondary vector: reverse it,
  then restore the order inside each run of ignorable-origin weights
  (`chunk_by_mut`). The levels are then concatenated with the `0`
  separators and, at IDENTICAL, the normalised text.
- **Points settled by probe** (refining §6.2):
  - French `@`: the secondary level reads backwards, but each run of
    consecutive primary-ignorable secondaries keeps its source order and
    moves as one block (`b ´ A i ´` → `i ´`, `A`, `´`, `b`); a text of
    ignorables only is not reordered.
  - Weights are 16-bit units: `primary + 1` for primary `0xffff` (an
    unmapped U+FFFF, or the end marker masked at PRIMARY/SECONDARY) is
    `0x0000` in the primary level.
  - Fully ignorable elements (all fields zero after masking) add nothing;
    an ignorable with only a tertiary weight adds only to the tertiary
    level.
- **Questions asked:** none.
- **Probe program:** `crates/froe/tests/fixtures/clean-room/wp9-collator-keys/CollatorKeyProbe.java`
  (public API only: `RuleBasedCollator(String)`, `clone`, `setStrength`,
  `setDecomposition`, `getCollationKey(..).toByteArray`); modes `grid` and
  `fuzz SEED COUNT`; same twelve-key row format as `CollatorProbe`.
- **Vector files** (in `wp9-collator-keys/vectors.manifest`), run by
  `filters/collation/key_tests.rs`:
  - `collator-key-grid.tsv.gz`: 12,096 cases: 6 ignorable prefixes (none,
    secondary, tertiary, mixed with an accent, fully ignorable, several
    of each) × 4 bodies (plain; contraction `ch` with a lone `h` giving
    the end marker and an expansion; an accent with a primary weight; an
    expansion first) × French off/on = 48 rule sets, each keyed for 252
    texts (every text of up to two characters over 14 pieces — mapped,
    ignorable, contracting, expanding, precomposed `é`, unmapped `q`,
    U+FFFF — plus 40 seeded longer ones) at 4 strengths × 3
    decompositions;
  - `collator-key-fuzz-seed-20261211.tsv.gz`: 5,788 cases from 1,500
    seeded key-shaped rule sets (random ignorable prefix, body with
    contractions and expansions, `@` half the time, Thai `!` sometimes;
    1,072 build) with 4 texts each.
- **Local parity corpus (not committed):** `CollatorKeyProbe.java fuzz 20261212 26000`
  (100,100 cases, 74,100 key rows), run after the fit was final, then two
  more seeds: `CollatorKeyProbe.java fuzz 20261214 30000`
  (115,824 cases, 85,824 key rows) and `CollatorProbe.java fuzz 3007 50000`
  (113,120 cases, 63,120 key rows), through
  `FROE_WP9_KEY_VECTORS=<file> cargo test -p froe --lib
  collator::key_tests::local_key_vectors` and `FROE_WP9_VECTORS=<file> …
  collation::tests::local_vectors`. Every key row matches (223,044 key
  rows, 0 divergent fields). One build row of seed 3007 diverges, outside
  `Collator::key` (no keys are computed for it): `f27551/build`, rules
  `=de;\u0E41<\u00C5&\u0316& \u212B< \u212B;\u00E6`, where the image
  reports `The entries &A\u030A and <A\u030A are adjacent …` and froe's
  rule merge (`rules.rs`, untouched here) names the first entry
  `<A\u030A`. Left for the WP9 owner.
- **Existing vectors:** every WP9 vector file (`collator-hand`,
  `-faults`, `-display`, `-points`, `-locales`, `-tailorings`,
  `-fuzz-seed-20261213`) and the analyzer fixtures `collation` and
  `collation-locales` pass unchanged.
- **Divergences:** none known in key building; the `rules.rs` message
  divergence above is pre-existing and out of scope.
- **Contamination incidents:** none.
- **Similarity review (process.md §6):** clean. Done on 2026-12-11 by the
  dirty-room analyst session.
  - **Reviewed:** `collator.rs` `Collator::key` and the new `Levels` and
    `Origin` types.
  - **Compared against:** the removed body as of `912da5e^`, and the
    OpenJDK `jdk-21.0.10+7` sources of the class in the R23 row.
  - **Result:** no region needs an independent rewrite. The design (tagged
    level vectors, French ordering as a post-pass) is the session's own
    and follows spec §6.2 and the probe findings.
  - **Details:** kept with the dirty-room analyst and the coordinator, not
    here (process.md §6).
- **Spec follow-up (dirty-room analyst, 2026-12-11):** the three points
  settled by probe above and the two new rows of `questions/wp9.md` folded
  into spec-java-collator §5, §6.1 and §6.2 (replacing the R23b
  rewrite-scope note).

## WP6 — `java.util.zip` drivers (R12–R15)

- **Spec:** spec-java-zip.md (§2 Inflater, §3 ZipInputStream with its
  InflaterInputStream and PushbackInputStream behaviour, §4
  BufferedInputStream, §5 Deflater). The zlib 1.3.1 engine under
  `zlib/{inflate,deflate,trees}` and `checksum.rs` is upstream-licensed and
  was kept; it was read as the spec allows.
- **Implementer session and date:** one clean-room agent session,
  2026-12-11, on base `e4733db8`.
- **Attestation:** The implementer did not consult any input forbidden by
  process.md §2.1 for this area: no OpenJDK source, no froe port of it or
  its history, no quarantined document, no dirty-room tool, and no
  reflection into JDK internals in probes.
  - `inventory.md` was read only for the R12–R15 rows (paths, names,
    callers) and the §6 note on entry names.
  - The cut-over commit `31ac6efa` deleted `zlib/java_inflater.rs`,
    `zlib/java_deflater.rs`, `tika/zip/stream.rs`, `tika/zip/mod.rs` and
    `tika/zip/buffered.rs` (with their in-file tests) with `git rm`,
    unopened. Only their line counts (`wc -l`) were looked at before the
    deletion. No `git show`, `git log -p`, `git blame` or diff of them was
    run.
  - The quarantined parts of `docs/analysis/zlib-deflate.md` and
    `docs/analysis/tika-zipdocs.md` were not opened (neither file was
    opened at all).
  - The API was learned from compiler errors and from the callers, opened
    by explicit path:
    - the kept zlib files `zlib/mod.rs`, `inflate/mod.rs`,
      `deflate/mod.rs`, `lucene.rs`, `vector_tests.rs` and
      `vector_inputs.rs`;
    - `tika/zip/tests.rs`, `tika/odf/support.rs`, `tika/anpa/section.rs`,
      `tika/pdf/filter/flate.rs`, `index/lucene/term_lookup/compressed.rs`
      and `tests/lucene_language/inflate.rs`.
  - After the cut-over, one recursive `grep` ran over the kept zlib engine
    directories (`zlib/{deflate,trees,inflate}`) for module paths. It did
    not cover the rest of `crates/froe/src`.
  - Public references were used from the implementer's knowledge, and no
    web page was fetched. They were the Java SE 21 Javadoc contracts of the
    classes, RFC 1950/1951, the zlib manual and PKWARE APPNOTE §4.3.7,
    §4.3.9 and §4.5.3.
- **Incidental exposure:** none.
- **What replaced what:**
  - `zlib/inflater.rs` (`Inflater`, `InflateError`, `InflateOutcome`, the
    whole-input `inflate`) and `zlib/deflater.rs` (`Deflater`,
    `CompressionLevel`, `FlushMode`) are thin drivers over the kept
    engine. `Wrapper` moved into `zlib/mod.rs`.
  - `tika/zip/` is split into:
    - `source.rs`: the source and `PushbackInputStream`, 512 bytes;
    - `stream.rs`: `ZipInputStream` with its `InflaterInputStream`
      behaviour;
    - `name.rs`: entry names, decoded through `crate::java_charset`'s
      UTF-8 reporting decoder;
    - `buffered.rs`: the `BufferedInputStream` model and `BufferedEntry`.
  - `odf/support.rs` now reads a whole entry with
    `ZipInputStream::read_to_end`.
  - The malformed-name bug in inventory §6 is fixed: the class and message
    now match Java.
- **Questions asked:** none. The points settled by probe and three
  corrections to the spec are in `questions/wp6.md`.
- **Probe program:** `crates/froe/tests/fixtures/clean-room/wp6-zip/ZipProbe.java`.
  It uses only the public API:
  - `ZipInputStream` over a recording `InputStream`;
  - `Inflater`, `Deflater`, `BufferedInputStream`, `CRC32`.

  Traces longer than 300 tokens keep the first 300 and fold the rest into
  a count and CRC-32 (the same in the Rust replay).
- **Vector files** (all in `wp6-zip/vectors.manifest`; all conform):
  - `zip.tsv.gz`: 5,623 hand-built archives. Each archive is read with
    read sizes 1, 7, 512, 8192, mixed, skip-all and skip-odd. The
    archives cover:
    - local headers, STORED and DEFLATED entries, data descriptors with
      and without a signature, and ZIP64 extras and descriptors;
    - bad CRCs, sizes and signatures, unknown methods, and the encrypted
      flag;
    - truncation at every byte of several archives.
  - `names.tsv.gz`: 152,584 entry names:
    - every 1- and 2-byte name;
    - 3- and 4-byte names over 22 leads × 14 tails;
    - mixed prefixes and suffixes, with flag bit 11 set and clear;
    - 20,000 seeded random names.
  - `inflater.tsv.gz`: 3,367 call-by-call traces (raw and zlib), covering
    chunked `setInput` and output buffers of 0, 1, 7, 512, 1024 and
    65,536 bytes, corrupt bytes at many offsets, every 2-byte zlib header, a preset-dictionary header (`needsDictionary`, adler) and `reset`.
  - `deflater.tsv.gz`: 163 scripts. They cover:
    - levels, strategies and flush modes;
    - `setLevel`/`setStrategy` before, during and after `finish`;
    - small output buffers, `reset` reuse and bad arguments.
  - `buffered.tsv.gz`: 2,160 mark/read/reset/skip/available scripts over
    sources with fill bounds and a throwing end.
  - The seeded fuzz subsets, seed 20261211:
    - `zip-fuzz-seed-20261211.tsv.gz`, 2,500 cases;
    - `inflater-fuzz-seed-20261211.tsv.gz`, 4,000 cases;
    - `deflater-fuzz-seed-20261211.tsv.gz`, 3,000 cases;
    - `buffered-fuzz-seed-20261211.tsv.gz`, 5,000 cases.

  In all, 178,397 committed cases.
- **Full local parity corpus (not committed):** `zip-fuzz` seeds 1001–1003, `inflater-fuzz` seeds
  2001–2003, `deflater-fuzz` seeds 3001–3002 and `buffered-fuzz` seeds
  4001–4003, 100,000 cases each. All 1,100,000 of 1,100,000 cases conform.
  At most two probe JVMs ran at once, and every run exited 0. Rerun with
  the ignored test
  `tika::zip::probe_tests::the_local_parity_corpus_matches_the_image` and
  `FROE_WP6_PARITY_DIRECTORY`.
- **Divergences:** none remain.
  - The fuzz found one rule the hand-picked cases missed: a later ZIP64
    tag-1 record overrides an earlier one.
  - The committed vectors were then regenerated with shorter fuzz inputs
    and fewer cases, to keep the directory to about 8.6 MB.
- **Existing fixtures:** these pass unchanged:
  - `zlib/vector_tests.rs` (the deflate and boundary vectors are byte
    identical; inflate traces), `tika/zip/tests.rs` with `zip.zip`, and
    the PDF Flate vectors;
  - the Lucene compressing-codec writer and reader tests;
  - the ODF, IDML, XLZ and ANPA corpora.
- **Not probed, by scope:** `setDictionary` on either class. No froe
  consumer calls it (spec §1), and the new drivers do not offer it. The
  inflater reports `needsDictionary` and the dictionary id, and that is
  probed.
- **Residual risk:** the three points this section left to indirect
  coverage (`BufferedEntry` under the real `TikaInputStream` stack,
  `ZipInputStream::position`/`watch_end` as the ODF reader uses them, and
  ZIP64 data descriptors on entries past 4 GiB) are now probed directly;
  see "WP6 follow-up" below.
- **Contamination incidents:** none.
- **Similarity review (process.md §6):** clean. Done on 2026-12-11 by the
  dirty-room analyst session.
  - **Reviewed:** `zlib/inflater.rs`, `zlib/deflater.rs`, the `zlib/mod.rs`
    changes, `tika/zip/{source,stream,name,buffered}.rs`, and the call-site
    edits in `tika/odf/support.rs`, `zlib/lucene.rs` and
    `zlib/inflate/mod.rs`.
  - **Compared against:** the deleted drivers as of `31ac6efa^`, and the
    OpenJDK `jdk-21.0.10+7` sources of the classes in the R12–R15 rows.
  - **Result:** no region needs an independent rewrite. Where the code
    follows the reference closely, spec §2–§5 and the probes fix each
    decision.
  - **Details:** kept with the dirty-room analyst and the coordinator, not
    here (process.md §6).
- **Spec follow-up (dirty-room analyst, 2026-12-11):** the three
  corrections in `questions/wp6.md` folded into spec-java-zip §2.3, §3.3
  and §5.

## WP6 follow-up — the zip stream under the image's callers and past 4 GiB

- **Why:** the lead asked for direct black-box probes of the three points
  the WP6 residual-risk note left to indirect coverage, and of the
  8,192-byte `read_to_end` read size.
- **Implementer session and date:** the WP6 agent session, 2026-12-11,
  branched from develop `711a951e`.
- **Attestation:** the WP6 attestation holds for this session.
  - No OpenJDK source, quarantined document or git history of the
    replaced files was opened.
  - Caller files were opened by explicit path:
    - `tika/odf/support.rs` and `tika/odf/picture.rs`;
    - `tika/anpa/mod.rs` and `tika/anpa/section.rs`;
    - `tika/registry/entry.rs`.
    No recursive search ran over `crates/froe/src`: one attempt under
    `src/tika` was refused by the permission check before it ran.
- **Inputs consulted:**
  - The Apache-2.0 jars in the pinned image:
    - `tika-core-1.28.5.jar` and `tika-parsers-1.28.5.jar`;
    - `commons-io-2.21.0.jar`.
    They were used as black boxes. `javap` (signatures and bytecode
    listing) of the Tika classes on the ODF path showed which calls the
    reader makes: `OpenDocumentParser`, `TikaInputStream`,
    `EmbeddedDocumentUtil`, `XMLReaderUtils`, `MimeTypes` and
    `CloseShieldInputStream`. Tika is a permitted upstream source
    (process.md §2.2(3)).
  - The public Javadoc contracts of `TikaInputStream`, `IOUtils` and
    `InputStream.readAllBytes`, from the implementer's knowledge. No web
    page was fetched.
- **Probe program:** `wp6-zip/TikaZipProbe.java`. It loads the jars with a
  `URLClassLoader` and calls only public methods (the WP0 lint passes). A
  recording source under `ZipInputStream` logs every request the callers
  make, with its result, its position and the first read past the end.
  Each case runs several callers in turn over fresh streams:
  - `IOUtils.toString` (the mimetype entry);
  - `XMLReaderUtils.parseSAX` over `CloseShieldInputStream` (content and
    styles);
  - `TikaInputStream.get` with `MimeTypes.detect` and a drain (pictures);
  - a 65,536-byte drain;
  - `TikaInputStream` scripts of reads, skips, marks, resets and
    `available` (the `BufferedEntry` model).

  The Rust replay (`tika/zip/caller_tests.rs`) checks this in two passes:
  - it replays Java's requests against froe's `ZipInputStream`, checking
    each result, `position` and the `watch_end` past-end point;
  - it runs froe's own consumers (`Entry::read_all`,
    `Entry::read_as_tika_stream`, the drains and `BufferedEntry`) and
    compares what they return.
- **Vector files** (in `wp6-zip/vectors.manifest`; all conform):
  - `callers.tsv.gz`: 575 hand-picked archives:
    - STORED and DEFLATED entries;
    - descriptors;
    - bad CRCs and sizes;
    - truncation;
    - entries of 0 to 600,000 bytes;
    - every caller and script kind.
  - `callers-fuzz-seed-20261211.tsv.gz`: 900 seeded random cases.
  - `large.tsv.gz`: 16 streamed archives with one entry of 4 GiB + 1000
    zero bytes, generated without materialising them:
    - STORED from a sparse source;
    - DEFLATED at level 1;
    - the 24-byte descriptor with and without its signature;
    - ZIP64 extras;
    - damaged size, compressed size and CRC, and a 16-byte descriptor in
      the 24-byte place.

    The probe run takes about 20 minutes. The Rust replay is the ignored
    test `tika::zip::caller_tests::entries_past_four_gibibytes_read_as_in_the_image`
    (run it in a release build).
- **Full local corpus (not committed):** `callers-fuzz` seeds 5001–5004, 25,000 cases each, plus 300 cases of seed 1 from an earlier run. All 100,300 cases conform. At most two probe JVMs ran at once, and every run exited 0. Rerun with the ignored test `tika::zip::caller_tests::the_local_caller_corpus_matches_the_image` and `FROE_WP6_CALLERS_DIRECTORY`.
- **Divergences found and fixed:**
  - `BufferedEntry::detect` did not reset after a read threw. Tika's
    `MimeTypes.detect` resets in a `finally`, so it now resets either way.
  - A STORED entry whose CRC fails throws once, then reads -1 (spec §3.4).
    The bytes the throwing read copied are lost, and how many depends on
    that read's request size. froe's Tika-stream model assumed every
    failure repeats. Now:
    - `ZipInputStream` reports `failure_repeats` and `lost`;
    - `BufferedEntry` takes a `DataEnd` (`Ends`, `Throws`, `ThrowsOnce`);
    - the ANPA and picture paths pass it through.
  - No change was needed for the 8,192-byte `read_to_end`. The callers'
    request sizes are recorded in `questions/wp6.md`, and froe's reads
    give the same bytes, end and position.
  - No change was needed past 4 GiB.
- **Contamination incidents:** none.
- **Similarity review (process.md §6):** clean. Done on 2026-12-11 by the
  dirty-room analyst session.
  - **Reviewed:** the changes of `c5af0fce` to
    `tika/zip/{buffered,source,stream,mod}.rs`, the new
    `tika/zip/caller_tests.rs`, the pass-through edits in
    `tika/anpa/{mod,section}.rs`, `tika/odf/{support,picture}.rs` and
    `tika/registry/entry.rs`, and the probe `TikaZipProbe.java` (public
    API only).
  - **Compared against:** the deleted drivers as of `31ac6efa^`, and the
    OpenJDK `jdk-21.0.10+7` sources of the classes in the R12–R15 rows.
  - **Result:** no region needs an independent rewrite. The new end-of-data
    model and the reset-after-throw follow the probes.
  - **Details:** kept with the dirty-room analyst and the coordinator, not
    here (process.md §6).
- **Spec follow-up (dirty-room analyst, 2026-12-11):** the 4 points settled
  by probe in `questions/wp6.md` folded into spec-java-zip §3.4, §3.5 and
  §4.

## Kept-file audit (dirty-room analyst, 2026-12-11)

- **Why:** the WP9 review found JDK-derived code in a file kept as
  Lucene-side (inventory R23b).
- **Scope:** every kept file next to or called by an R-entry area: the
  Lucene analysis tree, the Tika tree outside the R-rows, `java/`,
  `java_number/`, the hashes and the writer's Java helpers.
- **Compared against:** the OpenJDK `jdk-21.0.10+7` sources of the
  modules those areas model, and the permissive upstream sources where
  a file claims to port one.
- **Result:** three small regions are to be rewritten clean-room:
  inventory R29b, R57 and R58 (about 100 lines). 22 comments that named
  JDK-internal classes or methods were neutralised. Everything else is
  clean (inventory §6, item 9).
- **Details:** kept with the dirty-room analyst and the coordinator, not
  here (process.md §6).

## Kept-file audit rewrites — R57, R58, R29b

- **Spec and references:**
  - R57: the Java SE 21 Javadoc of `Properties.load(Reader)`;
  - R58: spec-java-random.md and the Javadoc of `Random.nextInt(int)`;
  - R29b: spec-java-number-text.md, through the WP2 module
    `crate::java_number`.
- **Implementer session and date:** one clean-room agent session,
  2026-12-11, on base `86d2c82`.
- **Attestation:** The implementer did not consult any input forbidden by
  process.md §2.1 for these regions: no OpenJDK source, no prior body of
  the regions or their history, no quarantined document, no dirty-room
  tool, and no reflection into JDK internals in probes. `inventory.md` was
  read only for the R57, R58 and R29b rows.
- **Cut:** commit `021958f8` cut the bodies unseen. A script found each
  `fn` signature and its matching closing brace, printed only line numbers
  and replaced the body with `todo!()`:
  - `split_java_property` in `java/properties.rs`, 35 lines;
  - `JavaRandom::next_int` in `java/random.rs`, 18 lines;
  - `parse_hexadecimal` in `LA/custom/char_filters/mapping_rules.rs`,
    21 lines.

  The same script deleted the private `JavaRandom` struct and impl in
  `tika/pdf/text/bidi/tests.rs` unseen. That test now uses
  `crate::java::JavaRandom`; nothing else in the file changed.
- **Rewrites:**
  - **R57:** `split_java_property` was rewritten from the Javadoc's key,
    separator and whitespace rules.
  - **R58:** `next_int` was rewritten from the Javadoc's power-of-two and
    rejection procedure. A non-positive bound panics with `bound must be
    positive`.
  - **R29b:** `parse_hexadecimal` now calls `java_number::parse_int(text, 16)`
    and passes its `NumberFormatException` through unchanged. The local
    `hexadecimal_digit` helper served only that function and was removed.
- **Kept code adjusted (not an R-entry):** the vectors showed two
  divergences in the kept `java_property_logical_lines`. They are fixed,
  and `questions/kept-audit-r57-r58-r29b.md` records them:
  - a blank or comment line now ends a still-empty logical line even
    after a continuation;
  - when the line is still empty, a `\n` after a continuation `\r` reads
    as a blank line.

  Before the fix, 107 of the 20,000 committed fuzz cases diverged, plus some sweep cases. The
  manifest and layout tests pass unchanged.
- **Harness:** `tests/clean_room/mod.rs` gained `compare_directory`, used
  by the ignored full-corpus tests.
- **Probe programs:** `crates/froe/tests/fixtures/clean-room/`
  `r57-properties/PropertiesProbe.java`, `r58-random/RandomProbe.java` and
  `r29b-mapping-hex/HexProbe.java`. They use public API only. The R57
  probe watches `load` through an overriding public `put`.
- **Vector files** (each directory's `vectors.manifest`):
  - **r57-properties:**
    - `hand.tsv`: 92 cases;
    - `sweep-4.tsv.gz`: 30,941 cases, every text of up to 4 units over a
      13-unit alphabet;
    - `fuzz-seed-20261211.tsv.gz`: 20,000 cases, seed 20261211.
  - **r58-random:**
    - `scripts-seed-20261211.tsv.gz`: 5,009 cases. These are the 9 named
      seeds of spec §4 plus 5,000 seeds from meta-seed 20261211. Each
      runs `nextInt` over 10 bounds, then `nextLong`;
    - `bounds.tsv.gz`: 1,228 bounds with five draws each. They include
      the non-positive bounds, 1–1100, powers of two and their
      neighbours, and values near `Integer.MAX_VALUE`.
  - **r29b-mapping-hex:**
    - `hand.tsv`: 31 cases;
    - `sweep-selected.tsv.gz`: 2,932 cases;
    - `fuzz-seed-20261211.tsv.gz`: 20,000 cases, seed 20261211.
- **Full local parity corpus (not committed):** all cases conform.
  - **R57:** `sweep 5` (402,234 cases) and `fuzz 1001 300000`;
    702,234 cases in all.
  - **R58:** `scripts 1001 200000`; 200,009 cases.
  - **R29b:** `sweep full` (all 65,536 units in both positions, 131,072
    cases) and `fuzz 1001 200000`; 331,072 cases in all.

  Rerun with the ignored `full_parity_corpus_matches_the_image` tests and
  `FROE_R57_FUZZ_DIRECTORY`, `FROE_R58_FUZZ_DIRECTORY` or
  `FROE_R29B_FUZZ_DIRECTORY`.
- **Divergences:** none remain. The Rust R57 API reports a malformed
  `\uXXXX` as froe's own `InvalidFormat` error. The test maps it to
  Java's `IllegalArgumentException: Malformed \uxxxx encoding.`
- **Contamination incidents:** none.
- **Similarity review (process.md §6):** clean. Done on 2026-12-11 by the
  dirty-room analyst session.
  - **Reviewed:** `java/properties.rs` `split_java_property`, plus the
    changes to the kept `java_property_logical_lines`, which was itself
    checked for JDK-derived code; `java/random.rs` `JavaRandom::next_int`;
    the bidi test's switch to `JavaRandom`; and `mapping_rules.rs`
    `parse_hexadecimal`.
  - **Compared against:** the bodies as of `021958f8^`, and the OpenJDK
    `jdk-21.0.10+7` sources of the classes in the R57, R58 and R29b rows.
  - **Result:** no region needs an independent rewrite. Each body follows
    the published Javadoc procedure or delegates to a clean-room module.
    The kept line splitter is froe's own design.
  - **Details:** kept with the dirty-room analyst and the coordinator, not
    here (process.md §6).
- **Spec follow-up (dirty-room analyst, 2026-12-11):** the two
  probe-settled points in `questions/kept-audit-r57-r58-r29b.md` folded
  into spec-java-io-text §2.1 item 3.

## WP11 — Legacy `java.util` date/time (R31–R34)

- **Spec:** spec-java-legacy-datetime.md.
- **Implementer session and date:** one clean-room agent session (resumed
  once after a context summary), 2026-12-11, on base `df00195d`.
- **Attestation:** The implementer did not consult any input forbidden by
  process.md §2.1 for this area: no OpenJDK source, no froe port of it or
  its history, no quarantined document, no dirty-room tool, and no
  reflection into JDK internals in probes (the zone data comes from
  `TimeZone`/`GregorianCalendar`/`ZoneRules` public methods, not
  `tzdb.dat`). `inventory.md` was read only for the R31–R34 rows and their
  file lists (paths, names, callers). `provenance.md` was read in its
  current form only; no recursive search ran over `crates/froe/src` or
  history.
- **Cut-over:** commit `5b9c1a79` (`refactor(tika): cut the legacy
  date/time port for the clean-room rewrite (R31-R34)`) deleted unopened,
  with `git rm`: `tika/jlang/date.rs` (R31), `tika/javatime/calendar.rs`
  (R32), `tika/javatime/simple_date.rs` (R33), `tika/javatime/zone.rs`,
  `zones.txt` and `zone_names.txt` (R34 and its data), and the generators
  `tests/fixtures/tika/generator/{TzDump.java, ZoneNames.java,
  compact_zones.py}`. The API was rebuilt from the compiler's errors and
  the callers, opened by explicit path: `tika/javatime/mod.rs` (kept:
  day-number helpers, `format_iso`), `tika/jlang/mod.rs`,
  `tika/flv/amf.rs` (`Date.toString`), `tika/pdf/extract/dates.rs`
  (PDFBox `DateConverter`) and `tika/pdf/extract/xmp/date.rs` (jempbox
  `DateConverter`).
- **Inputs read besides the spec:** the Java SE 21 public API contracts of
  `GregorianCalendar`, `Calendar`, `TimeZone`, `SimpleDateFormat`,
  `DecimalFormat`, `DateFormatSymbols`, `Date#toString` and
  `java.time.zone.ZoneOffsetTransitionRule` (Javadoc level); the existing
  fixtures of spec §9 (as data). The IANA tz source was not read: all zone
  data was regenerated through public-API probes.
- **Questions asked:** none; points settled by probe and 10 corrections in
  `questions/wp11.md`.
- **New modules** (all under `crates/froe/src/tika/javatime/`):
  - `time_zone.rs` — `TimeZone::get` (listed IDs, custom `GMT±h[h][[:]mm]`
    IDs, unknown → `GMT`), offsets at an instant (recorded changes, then
    the yearly rules), offsets for a wall time (§4.4 as probed);
  - `zones.tsv` (632 rows, 289 aliases; 507 KB) and `zone-names.tsv`
    (602 rows of `getZoneStrings()`), both written by the probe;
  - `gregorian.rs` — the hybrid calendar: field set with recency, lenient
    and non-lenient `computeTime`, read-back validation and the image's
    exception messages, instant → fields;
  - `date_format.rs` — `SimpleDateFormat.parse(text, ParsePosition)` for
    the PDFBox/jempbox pattern letters (`y M d E H h m s a z` and
    literals), the `DecimalFormat` integer reader, the two-digit-year
    rule and the default century start (now − 80 years; "now" stays
    `SystemTime::now`, as before);
  - `mod.rs` gained `date_to_string` (`Date.toString` in `Etc/UTC`, used
    by `tika/flv/amf.rs` through `jlang`) and `format_in_zone` (PDFBox
    signature dates);
  - `probe_tests.rs` — the vector comparisons.
  `tika/pdf/extract/dates.rs` and `tika/pdf/extract/xmp/date.rs` were
  re-pointed to these modules; their behaviour is unchanged.
- **Probe program:**
  `crates/froe/tests/fixtures/clean-room/wp11-legacy-datetime/LegacyDateTimeProbe.java`.
  Public API only: `TimeZone.getAvailableIDs/getTimeZone/getID/
  getRawOffset/getDSTSavings/useDaylightTime/toZoneId`,
  `ZoneRules.getTransitionRules`, `ZoneOffsetTransitionRule.of/
  createTransition`, `GregorianCalendar` (set/clear/setLenient/
  getTimeInMillis/setTimeInMillis/get), `SimpleDateFormat.parse` (both
  forms), `getNumberFormat().parse`, `DateFormatSymbols.getZoneStrings`,
  `Date.toString`. Zone transitions are found by sweeping
  `GregorianCalendar` offsets daily from 1800 to 2100 and bisecting to the
  millisecond; the trailing changes from 2038 on that the yearly rules
  predict exactly are dropped. Where the legacy zone's yearly changes in
  2101–2400 do not match `getTransitionRules()` (Gaza, Hebron) the probe
  fits the rule's day of month (±7 days) to the legacy offsets.
  Scratch probes run during development (`Explore*`, `Gaza`, `Grid`,
  `Ws`, `Expo`, `Far`; public API only, not committed) only narrowed down
  behaviour that the committed vectors now pin (`zone-digest-*`,
  `wall-*`, `compute-grid`, `parse*`, `number`).
- **Vector files** (all in `wp11-legacy-datetime/vectors.manifest`;
  92,288 cases, plus the 632 + 602 rows of the two data files):
  - `zone-points.tsv.gz`: 632 zones, each with `getRawOffset`,
    `getDSTSavings`, `useDaylightTime` and the offsets at 25 fixed instants
    (`Long` extremes, year 1, the cutover, 1900, 2038, 2100–10000, 10^15,
    two in the last year of the `long` range)
    and around the `java.time` transitions of 2036–2040 (45 instants for
    `America/New_York`);
  - `zone-digest-1890-2045-hourly.tsv.gz`,
    `zone-digest-2030-2045-quarter-hourly.tsv.gz`,
    `zone-digest-2045-2500.tsv.gz` (every 26,000 s),
    `zone-digest-long-range.tsv.gz` (2^54 ms steps over ±9.2×10^18): 632
    digests each (FNV-1a over every sampled offset);
  - `wall-selected.tsv.gz`: 898 transitions of 7 zones (New York, Lord
    Howe, Dublin, Kolkata, Apia, Casablanca, São Paulo), each a grid of
    wall times around the change, lenient instant and non-lenient result;
    `wall-all.tsv.gz`: the same as 632 digests over every zone;
  - `get-time-zone.tsv.gz`: 9,908 IDs (every listed ID, case variants,
    custom `GMT` forms, malformed and unknown IDs);
  - `dates.tsv`: 193 `Date.toString` instants; `date-digest.tsv`: 40
    digests over every day from −341427 to 58573;
    `date-fuzz-seed-20261211.tsv.gz`: 20,000;
  - `compute.tsv.gz`: 3,676 hand-picked field sets (range edges, era,
    extremes, gaps and overlaps, set offsets, hour recency);
    `compute-grid.tsv`: 836 digests (spec §8 year × month × day × hour
    grid, lenient and not); `compute-fuzz-seed-20261211.tsv.gz`: 20,000;
  - `parse.tsv.gz`: 9,728 cases (every pattern × crafted inputs × lenient
    and not × `UTC`/default zone, start offsets, century starts);
    `parse-fuzz-seed-20261211.tsv.gz`: 20,000;
  - `format.tsv.gz`: 3,150 signature-date formats; `number.tsv`: 67
    number-reader cases.
- **Full local parity corpus (not committed):** `date-fuzz 1 400000`,
  `compute-fuzz 1 300000`, `parse-fuzz 1 400000` (1,100,000 cases):
  all conform (0 divergent fields) after the fixes they drove (the
  32-bit year carry and the last-year rule, both in `questions/wp11.md`).
  Rerun with the ignored test
  `tika::javatime::probe_tests::the_full_local_corpora_match`
  (`FROE_WP11_CORPUS`, a directory holding the three outputs as
  `date-fuzz.tsv.gz`, `compute-fuzz.tsv.gz`, `parse-fuzz.tsv.gz`). The
  dense zone digests are compared for every 37th zone by default and for
  every zone by the ignored test
  `zone_offsets_match_on_the_dense_grids_in_every_zone`: every zone
  conforms (release build, 137 s). At most two probe JVMs ran at once.
- **Divergences handled in the tests, not the code:** none since the
  follow-up below (the `DAY_OF_WEEK`-without-`DAY_OF_MONTH` skip is gone).
- **Accepted JVM history (not modelled, lead decision):** a `TimeZone`
  instance's state after it answered for the last year of the `long`
  range (`questions/wp11.md`); froe answers as a fresh instance does,
  which is what `getTimeZone` hands out and what froe always uses.
- **Existing fixtures:** the PDFBox and jempbox date fixtures
  (`dates_follow_the_images_pdfbox`, `dates_follow_the_images_jempbox`)
  and the FLV AMF date tests pass unchanged; the deleted modules' own unit
  tests could not be moved (deleted unopened) and are replaced by the
  vector comparisons.
- **Contamination incidents:** none.
- **Similarity review (process.md §6):** clean. Done on 2026-12-11 by the
  dirty-room analyst session.
  - **Reviewed:** `tika/javatime/{gregorian,date_format,time_zone,mod}.rs`,
    the data files `zones.tsv` and `zone-names.tsv`, the probe
    `LegacyDateTimeProbe.java` (public API only), and the call-site edits
    in `tika/jlang/mod.rs`, `tika/pdf/extract/dates.rs` and
    `tika/pdf/extract/xmp/date.rs`.
  - **Compared against:** the deleted port and its generators as of
    `5b9c1a79^`, and the OpenJDK `jdk-21.0.10+7` sources of the classes in
    the R31–R34 rows.
  - **Result:** no region needs an independent rewrite. The calendar,
    parser and zone model are the session's own design. Behaviour shared
    with the reference follows the spec, the probes or the Javadoc. The
    zone tables are public-API dumps in a new layout.
  - **Details:** kept with the dirty-room analyst and the coordinator, not
    here (process.md §6).
- **Spec follow-up (dirty-room analyst, 2026-12-11):** the probe-settled
  points and the 10 corrections in `questions/wp11.md` folded into
  spec-java-legacy-datetime §2, §3.1–§3.3, §4.2–§4.4 and §5.2–§5.6, and
  the paths to the deleted files updated.

### WP11 follow-up — week-based `DAY_OF_WEEK` resolution (2026-12-11)

- **Sources:** the same WP0 harness and pinned image; the probe
  `LegacyDateTimeProbe.java` (public API only) gained a `week-grid` mode;
  no other source was opened. The deleted R31–R34 files and their history
  stayed unopened.
- **Rule fitted by black-box grids:** a `DAY_OF_WEEK` set without
  `DAY_OF_MONTH` names its first occurrence in the month (on or before the
  7th) in the probe's default `en_US` calendar; details and the October
  1582 strict case in `questions/wp11.md`. Fitted from the committed
  `compute` fuzz, then a scratch per-case grid over October 1582 (not
  committed; its digest is in `week-grid.tsv`).
- **Vectors:** `week-grid.tsv` (988 digests: lenient/strict × 13 years
  from −5 to 292278994 × months −13…24, each over 25 weekdays including
  the `int` extremes × 7 hours × both set orders).
- **Parity:** the 4,146 committed and 62,574 local `compute-fuzz` cases
  formerly skipped now conform; nothing is skipped. The full local corpus
  (`date-fuzz` 400,000, `compute-fuzz` 300,000, `parse-fuzz` 400,000)
  conforms.
- **Also:** pure renames requested in review (`Calendar` set-order
  counters; `CenturyPending`, `point_position` in `date_format.rs`).
- **Contamination incidents:** none.
- **Similarity review (process.md §6):** clean. Done on 2026-12-11 by the
  dirty-room analyst session.
  - **Reviewed:** the changes of `724816a8` to `tika/javatime/gregorian.rs`
    (`week_based` and its use in `compute`) and the renames in
    `gregorian.rs` and `date_format.rs`.
  - **Compared against:** the deleted port as of `5b9c1a79^`, and the
    OpenJDK `jdk-21.0.10+7` sources of the classes in the R31–R34 rows.
  - **Result:** no region needs an independent rewrite. The weekday
    resolution is the session's own day-number arithmetic for the probed
    rule.
  - **Details:** kept with the dirty-room analyst and the coordinator, not
    here (process.md §6).

## WP10 — `java.text.Bidi` as `PDFBox` uses it (R30)

- **Spec:** spec-java-bidi.md; WP1's `unicode-foundation.md` (the WP10
  note: `Character.getDirectionality` is not `Bidi`'s class).
- **Implementer session and dates:** one clean-room agent session,
  2026-12-11, on base `8243456f` (develop).
- **Attestation:** The implementer did not consult any input forbidden by
  process.md §2.1 for this area: no OpenJDK or ICU source (web or local),
  no froe port of it or its history, no quarantined document, no
  dirty-room tool (`PdfBidiVectors.java`, `pdf_bidi_vectors.py` were not
  opened), and no reflection into JDK internals in probes. No recalled
  knowledge of the ICU or JDK engine was used; every deviation from
  UAX #9 below was found by probe. `provenance.md` was read in its current
  form only; no history of the R30 files was viewed.
- **Cut (R30):** commit `1f0d59fa` (`chore(bidi): cut over R30, deleting
  the bidi engine and its class tables unread`) removed
  `tika/pdf/text/bidi/{mod,explicit,implicit,brackets,tables,tests}.rs`
  and `tika/pdf/font_data/unicode/directionality.rs` (the ICU class table
  WP1 left) with `git rm`, unopened, 2,407 lines. The API was then learned
  from the compiler errors and the callers they named, opened by explicit
  path (in `tika/pdf/text/` and `tika/pdf/font_data/unicode/mod.rs`).
- **Inputs read besides the spec:** UAX #9 revision 46; the Unicode 15.0
  UCD files `extracted/DerivedBidiClass.txt`, `BidiBrackets.txt`,
  `BidiMirroring.txt`, `BidiTest.txt`, `BidiCharacterTest.txt`
  (unicode.org, sha256-pinned in `make-bidi-tables.sh` where used as
  data); the Java SE 21 Javadoc of `java.text.Bidi` and
  `Character.getDirectionality`/`isMirrored`; `PDFBox` 2.0.35
  `PDFTextStripper.handleDirection`, `TextPosition.getVisuallyOrderedUnicode`
  and its `BidiMirroring.txt` resource (Apache-2.0,
  `pdfbox-2.0.35-sources.jar` from Maven Central); the WP0 harness docs;
  the full `LINE` samples of `tika/pdf-text/bidi-vectors.txt` (image
  output, as data).
- **`unicode-bidi` evaluation:** not adopted. Its licence (MIT or
  Apache-2.0) would do, and a data source could pin the classes, but the
  image departs from UAX #9 in ways a conformant engine does not offer as
  options (the overall-direction shortcut that skips resolution, the
  previous paragraph leaking into the next, brackets under overrides, the
  NSM-after-bracket rule, the U+2329/U+3008 stay-open rule, X9-removed
  levels; `questions/wp10.md`); matching them would mean forking it. The
  crate's source was not read. froe has its own UAX #9 implementation
  instead: `crates/froe/src/java/bidi/` (`paragraph.rs` P2–X8, `line.rs`
  X9–X10 and L1, `sequence.rs` W1–I2, `mod.rs` the API and
  `reorderVisually`), with `PDFBox`'s adapter in
  `crates/froe/src/tika/pdf/text/bidi.rs`.
- **Data:** `java/bidi/classes.txt` and `brackets.txt` from the UCD and
  `tika/pdf/text/bidi-mirroring.txt` from `PDFBox`'s resource, all written
  by `wp10-bidi/make-bidi-tables.sh`; the `classes` and `brackets` sweeps
  hold them to the image.
- **Questions asked:** none; points settled by probe, 8 corrections and one open point (closed by the `fsigrid` follow-up) in
  `questions/wp10.md`.
- **Probe program:** `crates/froe/tests/fixtures/clean-room/wp10-bidi/BidiProbe.java`
  (public API only; modes `hand`, `pairs`, `triples`, `fuzz`, `pdfbox`,
  `deep`, `reorder`, `classes`, `brackets`, `ucd FILE`, `texts TEXT...`).
- **Vector files** (`wp10-bidi/vectors.manifest`; text cases carry one of
  the four paragraph flags):
  - `bidi-hand.tsv`: 815 cases — hand texts under all four flags
    (paragraph stitching, X9-removed levels, overflow past depth 125,
    300-deep brackets, the angle-bracket and override cases);
  - `bidi-pairs.tsv.gz`: 3,600 — every pair of a 30-class alphabet, four
    flags;
  - `bidi-triples.tsv.gz`: 54,000 — every triple, two flags;
  - `bidi-classes.tsv.gz`: 1,199 — every code point's level signature, as
    runs;
  - `bidi-defaults.tsv.gz`: 10,061 — each code point of the blocks the
    UCD `@missing` defaults give a class other than L (0590–08FF,
    2060–206F, FB1D–FDFF, FDD0–FDEF, FE70–FEFF, FFF0–FFF8, 10800–10FFF,
    1E800–1EFFF, E0000–E0FFF, one past each end) and every plane's
    xxFFFD–xxFFFF, with its own signature; froe matches on every one, so
    `classes.txt` needed no change (the noncharacters, U+10FFFE–U+10FFFF
    included, are BN in both);
  - `bidi-brackets.tsv`: 72 — bracket pairs;
  - `bidi-fuzz-seed-20261213.tsv.gz`: 10,000 seeded class-mix texts;
  - `bidi-pdfbox-seed-20261213.tsv.gz`: 10,000 seeded PDF-word-shaped
    mixed texts;
  - `bidi-deep-seed-20261213.tsv.gz`: 2,000 seeded deep embeddings,
    brackets and paragraphs;
  - `bidi-reorder-seed-20261213.tsv.gz`: 5,000 seeded `reorderVisually`
    calls;
  - `bidi-fsigrid-step19.tsv.gz`: 18,040 — every 19th text of the
    pending-isolate grid (`fsigrid 19`), all four flags.
  The `reorder` and `deep` files were regenerated after the probe's last
  edit and are byte-identical.
- **Local parity corpora (not committed):**
  - BidiCharacterTest.txt 15.0 through the image (`ucd` mode, file mounted
    read-only in a manual `podman run` with the harness's flags: pinned
    digest, `--pull=never`, `--network none`, `--rm`): 91,707 cases, 0
    divergent after the bracket findings (25 before them);
  - `fuzz 20261214 1000000`: 80 divergent at first; after the rules it
    showed (separator parity, number rules and leading marks across
    paragraphs, pending-FSI parities) 3 were left, all a pending FSI
    with nothing strong after it; the `fsigrid` follow-up closed them:
    **0 divergent of 1,000,000**;
  - `fsigrid` (the full grid, follow-up of the same session): 342,720
    cases, 2,432 divergent before its two rules, 0 after
    (`questions/wp10.md`, "Follow-up");
  - hold-out `fuzz 20261215 1000000`, generated after the last rule was
    fixed: **0 divergent of 1,000,000**.
  - The ad-hoc `texts` runs used while bisecting (about 30 files) all match.
- **Existing vectors:** the 541 full `LINE` samples of `bidi-vectors.txt`
  (base level, `isMixed`, levels, runs, `handleDirection`,
  `getVisuallyOrderedUnicode`) all match, checked by
  `tika::pdf::text::bidi::tests`. Its per-1000-line digests are not
  checked: redrawing their strings needs the dirty-room generator. The
  PDF text-extraction fixtures and the font-data tests pass unchanged.
- **Contamination incidents:** none.
- **Similarity review (process.md §6):** clean. Done on 2026-12-11 by the
  dirty-room analyst session.
  - **Reviewed:** `java/bidi/{mod,paragraph,line,sequence,data}.rs`, the
    data files `classes.txt`, `brackets.txt` and `bidi-mirroring.txt`,
    `tika/pdf/text/bidi.rs`, the `font_data/unicode/mod.rs` adapter, the
    probe `BidiProbe.java` (public API only) and `make-bidi-tables.sh`.
  - **Compared against:** the deleted engine and tables as of `1f0d59fa^`,
    and the OpenJDK `jdk-21.0.10+7` sources of the classes in the R30 row.
  - **Result:** no region needs an independent rewrite. The engine follows
    UAX #9's rules in its own structure. The overall-direction and
    cross-paragraph behaviour follows the probes. The data is generated
    from the UCD and the PDFBox resource.
  - **Details:** kept with the dirty-room analyst and the coordinator, not
    here (process.md §6).
- **Spec follow-up (dirty-room analyst, 2026-12-11):** the probe-settled
  points, the grid follow-up and the 8 corrections in `questions/wp10.md`
  folded into spec-java-bidi §2.1–§2.4, §3, §6 and §7.

## WP15 — JPEG via `javax.imageio` (R45–R51)

- **Spec:** spec-java-imageio-jpeg.md.
- **Implementer session and date:** one clean-room agent session,
  2026-12-10 to 2026-12-11, on base `fe6abab`.
- **Attestation:** The implementer did not consult any input forbidden by
  process.md §2.1 for this area: no OpenJDK source, no froe port of it or
  its history, no quarantined document, no dirty-room tool, and no
  reflection into JDK internals in probes. `inventory.md` was read only
  for the R45–R51 rows (paths, names, callers) and its section headings.
  The cut-over commit `b41f312` (`refactor: delete the JPEG reader,
  metadata, stream, ICC and LCMS glue ports (WP15 cut-over)`) removed
  `tika/pdf/filter/dct/mod.rs` (R45), `native.rs` (R46), `metadata.rs`
  (R47), `stream.rs` (R48), `icc.rs` (R49), `scan.rs` (R50),
  `lcms/mod.rs` and `lcms/transform.rs` (R51) with `git rm`, unopened. The
  API was rebuilt from the compiler's errors and from the kept modules
  that use it, opened by explicit path: the libjpeg core (`markers.rs`,
  `entropy.rs`, `output.rs`), the lcms2 engine modules under `lcms/`,
  `dct/tests.rs` and the PDF filter dispatch.
- **Inputs read besides the spec:** PDFBox 2.0.35 `DCTFilter.java`
  (Apache-2.0); the kept IJG jpeg-6b and lcms2 2.17 ports in the tree and
  their upstream sources (IJG licence; MIT); the Java SE `javax.imageio`
  and `java.awt.color` Javadoc and the "JPEG Metadata Format
  Specification and Usage Notes" page. Each read in its current form
  only, never its history.
- **Questions asked:** none; the points settled by probe, four
  corrections to the spec and the known divergences are in
  `questions/wp15.md`.
- **New modules** (all under `crates/froe/src/tika/pdf/filter/dct/`):
  `mod.rs` (`DCTFilter.decode`, the Java throwables, the `LittleCMS`
  history check), `reader.rs` (`JPEGImageReader` state: locating image 0,
  the tables-only check, metadata caching, `read`/`readRaster`),
  `native.rs` (the decompression object and the JDK glue around a header:
  data source, colour-space adjustments, ICC assembly), `scan.rs` (scan
  driving), `stream.rs` (`ImageInputStream`), `icc.rs` (`ICC_Profile`
  acceptance), `metadata.rs` with `metadata/window.rs` and
  `metadata/segments.rs` (the Java metadata parser), `lcms/mod.rs` and
  `lcms/transform.rs` (the `LittleCMS` boundary; `cmsxform.c` ported from
  upstream), and `probe_tests.rs`.
- **Probe program:**
  `crates/froe/tests/fixtures/clean-room/wp15-imageio-jpeg/ImageioJpegProbe.java`.
  It is public API only: `ImageIO`, `ImageReader`, `ImageReadParam`,
  `MemoryCacheImageInputStream`, `IIOMetadata`/`IIOMetadataNode`,
  `BufferedImage`, `Raster`, `ICC_Profile`, `ColorConvertOp`, and the
  `DCTFilter` call sequence rewritten over them. It builds its inputs
  from 18 base JPEGs it encodes itself (baseline, progressive, restart
  intervals, CMYK, two- and three-channel rasters, embedded sRGB, linear,
  grey and CMYK profiles, a tables-only and an abbreviated stream) and an
  edit language (truncate, XOR, insert, delete, append, prefix).
- **Vector files** (all in `wp15-imageio-jpeg/vectors.manifest`):
  - `cases.tsv.gz`: 22,505 hand-built cases through `DCTFilter.decode`:
    the 18 bases; every truncation of seven bases and every fifth of six
    more (6,576); XOR of every header byte with 0xFF, 0x80, 0x01 and 0x10
    and of every entropy-coded byte with 0x80 in five bases (9,798); 16
    absolute lengths and five relative ones for every segment of seven
    bases (1,155); 64 crafted segments (APPn, COM, DQT/DHT/SOF/SOS/DRI
    variants, JFIF/JFXX with thumbnails, Adobe, ICC chunk sets with bad
    numbers, counts and sizes) inserted at three places, doubled, and in
    pairs, in six bases (3,648); 68 crafted ICC profiles (header fields,
    tag tables, classes, colour spaces, PCS, intents) after the first
    segment and first of all in six bases (816); prefixes, suffixes and
    concatenations (468); and 26 tiny streams;
  - `steps.tsv.gz`: 6,984 reader call sequences (46 sequences of
    metadata, channels, Adobe transform, `read`, `readRaster`, seek and
    the brute-force line-feed check, each with the stream position after
    every call) over 152 inputs;
  - `fuzz-seed-20261210.tsv.gz`: 10,018 cases (the 18 bases and 10,000
    seeded draws of one to three edits on a base), seed 20261210. One
    decode never finished in the image (`fuzz/3526`; the probe records
    `NoResult` after 30 s); froe refuses it as a hang, which the test
    asserts;
  - `grid.tsv.gz`: 3,106 cases, a dense black-box grid around the
    metadata parser's 4096-byte window, each input both through
    `DCTFilter.decode` (`grid/*`) and as `getImageMetadata` then `read`
    (`steps/mr/grid/*`): DHT and DQT tables overrunning their declared
    length ahead of a COM ending at every seventh or thirteenth offset
    around 4096; COM, Adobe and APP1 segments of every length from 4,060
    to 4,120; JFXX JPEG thumbnails whose Adobe segment declares 2 to
    65,535 bytes; the sRGB profile in one, two and three ICC chunks with
    the first chunk's header or end at every second offset around 4096;
    DRI segments declaring 0 to 4 payload bytes ahead of a COM ending
    around 4096; out-of-place JFIF, JFXX, Adobe, ICC, DRI, COM, SOI, `FF 00` and RST
    before the SOS of four bases; fill `FF`s before the first and second
    markers and at every offset where the marker after them straddles
    the window's end; tables-only streams with a JFIF after fill bytes;
    JFIF segments declared 2 to 40 bytes followed by five kinds of
    segment; and, after the scan where libjpeg does not look, DHT
    segments counting 0 to 4,080 values they do not hold and DQT
    segments whose second table is cut short, with and without 5,000
    bytes after them. None is refused; one call sequence
    (`steps/mr/grid/dri/srgb/3/4070`) is excused because only the stream
    position after a failed metadata call differs, by three bytes, which
    no froe caller can observe (its decode conforms).
- **Full local parity corpus (not committed):** `fuzz SEED 60000` for
  seeds 1001–1017: 1,020,306 cases (each file also holds the 18 bases).
  **All 1,020,306 conform, 0 divergences**; 10 are refused: the ten
  decodes the image never finished (`NoResult`), each refused by froe as
  `Undecidable::Hang` (asserted). The three divergences of the first run
  (`fuzz-1005` `fuzz/3461`, `fuzz-1014` `fuzz/22280`, `fuzz-1017`
  `fuzz/19982`) were closed by fitting the window grid above: the JFIF
  rest is not skipped, overrun tables are accounted at their declared
  length, the walk's fill-`FF` and compaction order, the compaction's
  Java bounds errors, and JFXX thumbnails parsed from the stream itself
  (`questions/wp15.md`). Rerun with the ignored test
  `probe_tests::full_parity_corpus_matches_the_image` and
  `FROE_WP15_FUZZ_DIRECTORY`; it checks every file. The probe's fuzz
  mode abandons a decode after 30 s; the podman VM has 8 GiB, so at most
  three probes ran at once.
- **Hold-out set (not committed), generated after the model was fitted:**
  three successive sets of `fuzz SEED 60000`, 360,108 cases each (each file also holds the 18 bases). Seeds 2001–2006: one divergence (`fuzz-2005` `fuzz/42799`, a DHT in a JFXX thumbnail counting values past the data), which led to the DHT/DQT tail rules and the `grid/tail/*` family; that set then conforms. Seeds 3001–3006, drawn after that fit: one divergence (`fuzz-3002` `fuzz/43187`, a DRI declared shorter than its interval), which led to the DRI rules and `grid/dri/*`; that set then conforms. **Seeds 4001–4006, drawn after the last fit: all 360,108 conform at the first run, 0 divergences**; 7 are image hangs (`NoResult`), each refused by froe as `Undecidable::Hang` (asserted). The two earlier hold-out sets and the full corpus are rechecked after every change and conform (all refusals are such hangs).
- **Hangs.** The eleven `NoResult` inputs (one committed, ten in the
  corpus) were rerun in the probe's `hang` mode for 1800 s each, in two
  JVMs: none finished. Every thread stayed runnable, gained 650–790 s of
  CPU time, and in thirty samples a minute apart stood within the same
  ≤ 10-byte band of the stream with its top probe frame in `DCTFilter`'s
  brute-force Adobe search each time. The cause is that search: an
  `Adobe` APP14 whose length is below 12 sends it back to the same
  `Adobe` for ever. froe refuses exactly that case as
  `Undecidable::Hang` (`dct/mod.rs`, `brute_force_transform`). The
  eleven further `NoResult` cases of the three hold-out sets (30 s
  limit only) are each refused by froe through that same check, which
  the tests assert; they were not rerun for 1800 s.
- **Divergences handled in the tests, not the code:**
  - The `LittleCMS` evaluation of a few profiles depends on the image's
    libm or on JVM history; froe refuses those as undecidable (as before
    the rewrite) and the tests count them.
  - `ArrayIndexOutOfBoundsException` loses its message once HotSpot has
    compiled the throwing path (`OmitStackTraceInFastThrow`); froe always
    reports the message, and the tests accept either.
  - 535 reader call sequences that `DCTFilter` never makes are known
    divergences, accepted as outside froe's surface
    (`questions/wp15.md`, "Known divergences"): 527 seeks right after a
    failed call, and 8 sequences asking for metadata twice after a
    failed native header on two edited inputs. The test counts them
    exactly and asserts that none is a sequence `DCTFilter` makes
    (`l?cr?R?a?`); `DCTFilter`'s own `lcrR` and `cr` on the same inputs
    conform, and no `DCTFilter.decode` case is excused.
  - These sequences cannot be driven through froe: `Reader`
    (`dct/reader.rs`) and all its methods are `pub(super)` inside the
    private `filter::dct` module (`mod dct;` in `filter/mod.rs`), which
    exposes only `decode` and the `lcms` engine to its parent; the
    reader's only non-test caller
    is `dct::filter`, which makes exactly `DCTFilter`'s sequence (the
    line-feed check, channels, `read`/`readRaster` as needed, the Adobe
    transform, then the brute-force search with no reader call after
    it).
- **Tests:** `dct/tests.rs` `image_vectors` (4,340 existing Tika/PDFBox
  DCT vectors) and every other existing image and PDF fixture pass
  unchanged.
- **Contamination incidents:** none.
- **Similarity review (process.md §6):** clean. Done on 2026-12-11 by the
  dirty-room analyst session.
  - **Reviewed:** every module under `crates/froe/src/tika/pdf/filter/dct/`
    that WP15 wrote (`mod.rs` with `brute_force_transform`, `reader.rs`,
    `native.rs`, `scan.rs`, `stream.rs`, `icc.rs`, `metadata.rs`,
    `metadata/window.rs`, `metadata/segments.rs`, `lcms/mod.rs`,
    `lcms/transform.rs`, `probe_tests.rs`), the vector files and the probe
    `ImageioJpegProbe.java` (public API only).
  - **Compared against:** the deleted modules as of `b41f3123^`, and the
    OpenJDK `jdk-21.0.10+7` sources of the classes in the R45–R51 rows.
  - **Result:** no region needs an independent rewrite. Where the code
    follows the reference closely, the spec, the probes or the allowed
    upstream sources (IJG, lcms2, PDFBox) fix it.
  - **Excused cases, checked:**
    - the position-only divergence `steps/mr/grid/dri/srgb/3/4070` cannot
      be seen through `DCTFilter`;
    - the reachability statement for the 535 excused call sequences is
      accurate;
    - the `Undecidable::Hang` refusal matches a genuine endless loop in
      `DCTFilter`'s own Adobe search.
  - **Details:** kept with the dirty-room analyst and the coordinator, not
    here (process.md §6).
- **Spec follow-up (dirty-room analyst, 2026-12-11):** the points settled
  by probe, the known divergences and the 4 corrections in
  `questions/wp15.md` folded into spec-java-imageio-jpeg §2.1, §2.3, §2.6
  and a new §2.11.

## Plan 0013 TimSort follow-up — `java.util.TimSort`'s comparator calls

- **Module:** `crates/froe/src/java/tim_sort.rs` (new), used by
  `query/engine/results/sort.rs` for `FilterIterators.SortIterator`'s
  `Collections.sort`.
- **Spec and references:** Tim Peters' public description of the algorithm
  (`Objects/listsort.txt` in CPython: runs, `minrun`, binary insertion,
  galloping, `min_gallop`), the four-run merge invariant of de Gouw et al.,
  "OpenJDK's java.utils.Collection.sort() is broken" (CAV 2015), and the
  Javadoc of `List.sort`, `Collections.sort` and `Comparator`. The module
  header states the algorithm.
- **Probe corpus:** `tests/fixtures/clean-room/q13-tim-sort/`
  (`TimSortProbe.java`, seed 20261212): every comparator call, in order
  and with its argument order, of 2,191 `Collections.sort` runs on
  `ArrayList`s of 0 to 2000 elements, 22 of which report the broken
  contract. The constants and the choices `listsort.txt` leaves open
  (`MIN_MERGE` 32, `MIN_GALLOP` 7, the four-run check, `min_gallop`'s +2 on
  leaving galloping, argument order) are each confirmed by the corpus: a
  mutation of any of them diverges (2, 496 and 867 cases for the four-run
  check, +1 instead of +2, and `>` instead of `>=` on entering galloping).
  `q13-tree-bin-equals/` (`TreeBinEqualsProbe.java`) records which
  `equals`/`compareTo` calls a `HashMap` tree bin makes; it supports the
  unreachability argument in `java_hash/tree_bin_equals_tests.rs` and adds
  no implementation.
- **Implementer session and date:** one clean-room agent session,
  2026-12-12.
- **Attestation:** written clean-room; in this session the implementer
  consulted no OpenJDK source, no `src.zip`, no prior port and no
  quarantined document, and the probes use only public API.
- **Contamination incidents:** none.

## Plan 0013 UTF-16 follow-up — printing and parsing lone surrogates

- **Modules:** `crates/froe/src/java_text.rs` (new: `JavaText`, a Java
  string that may hold unpaired surrogates, and `printed`, how a Java
  caller prints one), and `java_number/parse.rs`'s `parse_double_utf16`.
- **Spec and references:** the Javadoc of `String.getBytes(Charset)`,
  `Charset.encode`, `PrintStream`, `OutputStreamWriter`,
  `Double.parseDouble`, `Long.parseLong` and `BigDecimal(String)`.
- **Probe corpus:** `tests/fixtures/clean-room/q13-utf8-lone-surrogates/`:
  `Utf8EncodeProbe.java` (`utf8-encode.tsv`, 150 cases) records the bytes
  each UTF-8 channel writes for 25 strings with and without unpaired
  surrogates, and the image's default and standard-stream charsets;
  `NumberParseProbe.java` (`number-parse.tsv`, 36 cases) records the
  `NumberFormatException` messages for number text holding one.
- **Implementer session and date:** one clean-room agent session,
  2026-12-12.
- **Attestation:** written clean-room; in this session the implementer
  consulted no OpenJDK source, no `src.zip`, no prior port and no
  quarantined document, and the probes use only public API.
- **Contamination incidents:** none.
