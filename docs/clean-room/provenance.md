# Clean-room provenance log

The coordinator keeps this log ([`process.md`](process.md) §3). Each work
package gets one row in the summary table and one detail section below it.
Record contamination incidents (§2.3) here as soon as they happen; do not
wait for the package to land.

## Summary

| WP | Implementer session(s) | Dates | §2.1 attestation | Questions | Probes and vectors | Similarity review (§6) |
|---|---|---|---|---|---|---|
| WP0 | Agent session, harness build | 2026-12-10 | Yes (see WP0 below) | None | `harness-example/` | Not applicable: no JDK-derived area |
| WP1 | Agent session, Unicode foundation | 2026-12-10 | Yes, with two incidental exposures (see WP1 below) | None (`questions/wp1.md`) | `wp1-unicode/` | Clean (dirty-room analyst, 2026-12-10) |
| WP4a | Agent session, charsets part A | 2026-12-10 | Yes, with incidental exposures (see WP4a below) | None; one correction (`questions/wp4a.md`) | `wp4a-charsets/` | Pending (analyst) |
| WP7 | Agent session, regex (stopped) | 2026-12-10 | **No: contaminated, stopped at once** (see WP7 below) | None | None | Not applicable: no code written |
| WP2 | Agent session, number text | 2026-12-10 | Yes (see WP2 below) | None asked; 6 probe corrections in `questions/wp2.md` | `wp2-number-text/` | Clean (dirty-room analyst, 2026-12-10) |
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
  - **Reviewed:**
    - `src/java/unicode/{mod,character,normalizer}.rs`;
    - `filters/collation/decomposition.rs`;
    - the new `regex/normalization.rs`, `custom/jdk_character.rs` and
      `tika/pdf/font_data/unicode/mod.rs`.
  - **Compared against the deleted or replaced ports (as of `7c92647`):**
    - `filters/collation/normalizer.rs` (R24);
    - the old `regex/normalization.rs`, `regex/unicode/mod.rs` and
      `custom/jdk_character.rs`;
    - the PDF table lookups.
  - **Compared against the OpenJDK `jdk-21.0.10+7` sources:**
    - `NormalizerImpl`, `NormalizerBase`, `Normalizer2` and
      `Norm2AllModes`;
    - `java.text.Normalizer`;
    - `sun.text.ComposedCharIter`;
    - `CharacterData`, `CharacterDataLatin1`, `CharacterData00` and
      `CharacterData01` (templates);
    - `GenerateCharacter`.
  - **Identifiers.** Every name shared with the JDK is one of:
    - a public API name: the `Character` type constants, method names
      such as `isJavaIdentifierPart` and `toTitleCase`, and
      `Normalizer`;
    - a UCD property name (`Emoji_Modifier_Base`, …);
    - a UAX #15 term (`starter`, `compose`, `decompose`);
    - a Unicode §3.12 Hangul constant.

    The names shared with the old ports fall into two groups:
    - the callers' API, which process.md §2.2.6 requires keeping:
      `combining_class`, `canonical_decomposition`,
      `composed_characters`, `normalized_code_points`, `compose_pair`;
    - names from the keep-classified regex module the session was
      allowed to read: `order_canonically`, and the Hangul names
      `LEADING_FIRST`, `VOWEL_FIRST` and `TRAILING_COUNT`.

    `TRAILING_BASE` also appears in the deleted R24 port. It is the
    Unicode Standard's `TBase` in English, so it is not evidence of
    copying. No JDK-internal identifier appears: no `norm16`, trie,
    `compositionsList`, `CharacterData` or `A[]`/`B[]` property words.
  - **Constants and tables.** All data comes from one of three sources:
    - `normalization.txt`, generated from the UCD files;
    - `character.txt`, from the public-API probe;
    - the Javadoc's literal ranges (the `isWhitespace` and
      `isIdentifierIgnorable` ranges, the ASCII case fast paths).

    No table of the old ports or the JDK is carried over.
  - **Control structure.**
    - **Normaliser:** a textbook UAX #15 pipeline. It expands
      decompositions recursively into hash maps, stably sorts each run of
      non-starters (§9), and composes by D117, using a "highest class
      since the starter" test. The JDK's ICU instead decomposes and
      composes in place through a trie, with norm16 values and
      compositions lists. The R24 port and the new code both stably sort
      the runs of non-starters; that is the algorithm UAX #15 defines, not
      a mirrored structure. The new composition test is formulated
      differently from both the old regex code and ICU.
    - **Character:** a lookup in a run table over the probe dump, with
      Javadoc-defined derived predicates. This is unrelated to the JDK's
      `CharacterData*` property words.
  - **Behavioural note (not a similarity finding).** The R24 port limited
    `composed_characters` to the JDK's internal scan ranges. The new list
    includes every canonically decomposable code point. The only one
    outside those ranges is U+11938, whose decomposition is supplementary.
    Probed in the image, a custom `RuleBasedCollator` mapping U+11935 and
    U+11930 does not give U+11938 their order under `NO_DECOMPOSITION`.
    froe agrees: its rule builder never adds an expansion for a
    supplementary decomposition. There is no observable difference, so no
    action is needed. WP9 should keep that behaviour covered.
  - **Result:** no region needs an independent rewrite.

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
- **Coordinator decision:** pending.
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
  - **Reviewed:**
    - `java_number/{mod,digits,integer,error,to_string,parse,big_decimal}.rs`;
    - the façades in `tika/jlang/mod.rs`, `java/numbers.rs`,
      `tika/javanum/mod.rs`, `tika/pdf/cos.rs` and
      `index/lucene/analysis/custom/java.rs`.
  - **Compared against the removed bodies (as of `7df531d`):**
    - the R28/R29 `parse_int` of `custom/java.rs`, `jlang/mod.rs` and
      `java/numbers.rs`;
    - the old `jlang` `toString`.
  - **Compared against the OpenJDK `jdk-21.0.10+7` sources:**
    `DoubleToDecimal`, `FloatToDecimal`, `MathUtils`, `FloatingDecimal`,
    `Integer`, `Long`, `NumberFormatException` and `BigDecimal`.
  - **Identifiers.** Every name shared with the JDK is either a public API
    name (`parseInt`, `compareTo`, `longValue`, `signum`, `scale`, …) or a
    generic term of the trade (`significand`, `sticky`, `exponent`). None
    of the JDK's internals appear: no `C_TINY`, `g1`/`g0`, `flog10pow2`,
    `multmin`, `intCompact`, `MAX_COMPACT_DIGITS`, `HexFloatPattern` or
    `forInputString`.
  - **Integer parsing.** The removed R-entry bodies used the JDK's own
    idiom: they accumulated negatively, against a `limit` with a
    `limit / 10` pre-check, and flipped the sign at the end. The new
    `parse_bounded` accumulates positively in `i128` against a bound that
    depends on the sign. The structures differ.
  - **`toString`.** The JDK runs Schubfach over precomputed power tables
    (`DoubleToDecimal.toDecimal`). The new code starts from Rust's shortest
    and two-digit formatting, as spec §2.2 allows. It adds an
    exact-expansion test for even ties, which the probe corrections in
    `questions/wp2.md` motivated. The layout follows spec §2.3. Nothing is
    mirrored.
  - **Parsing doubles.**
    - Decimal literals use Rust's correctly rounded parser.
    - Hexadecimal literals use a hand-written rounder. The JDK's uses a
      regex (`HexFloatPattern`) and its own significand assembly.
    - The hex digit reader (30 kept digits, a sticky flag, the
      `in_fraction` bookkeeping) closely follows `parse_hex` in
      `tika/javanum`. That module is keep-classified and independent, and
      the implementer read it as a caller (§2.2.6). This is permitted
      input, not JDK-derived.
  - **`BigDecimal`.** The messages and the 18-unit threshold between the
    two stray-character messages match the JDK. Both are observable: the
    vectors cover input lengths 1–8 and 18 for one message and 19–21 for
    the other. The threshold equals the JDK's internal
    `MAX_COMPACT_DIGITS`, but the probe established it, so it is
    black-box. The JDK parser's control structure (its compact and
    inflated paths) is not reproduced.
  - **Data.** The 37 BMP `Nd` zeros in `digits.rs` are Unicode 15.0 data,
    taken from the probe's digit table. They are the same values as the
    kept `java/numbers.rs` table.
  - **Result:** no region needs an independent rewrite.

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
