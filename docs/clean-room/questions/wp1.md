# Question log: WP1 — Unicode foundation

This is the question log for WP1 ([`process.md`](../process.md) §2.3). The
package covers the `Character` predicates, the data accessor, and the
Unicode 15.0 normaliser (R24).

- **Implementer:** asks about behaviour only, never about how the JDK
  implements it.
- **Dirty-room analyst:** answers with observable behaviour, ideally as a
  probe the implementer can run through `run-probe.sh`. Answers never
  contain code, JDK-internal names, or internal structure.
- **Probe contradicts the spec:** the probe wins. Record the contradiction
  here as a correction, and the analyst amends the spec.

The log is kept as evidence. Never rewrite or delete an entry; add a
follow-up instead.

No questions were asked. The specs, the Javadoc, the UCD and the probes
settled every point.

## Corrections (probe contradicts spec)

| Spec statement | Probe and case id | Observed behaviour | Spec amended |
|---|---|---|---|

No spec statement was contradicted. The probes confirmed the following
"verify by probe" items:

- **Unpaired surrogates in the normaliser** (spec-java-normalizer §2). They
  pass through unchanged, act as starters, and block composition.
  Evidence: `normalizer-checks.tsv` `check/19`–`check/25` and the fuzz
  corpora.
- **Single-unit NFKC** (spec-java-normalizer §2). U+02D8 BREVE gives
  U+0020 U+0306. Evidence: `normalizer-points.tsv.gz` `NFKC/02D8`.
- **Plane preservation** (spec-java-string-character §2). No simple case
  mapping changes the plane. Evidence: the `case_mappings_keep_the_plane`
  parity test over `character-table.tsv.gz`.

## Spec amendments requested (data superseded)

Neither of these is a contradiction. Both specs name kept data that WP1
has now replaced.

- **spec-java-normalizer §3** names `collation-normalization.bin`
  (written by a dirty-room tool) as kept data. It is deleted. The
  normaliser's data is now generated from UnicodeData.txt and
  CompositionExclusions.txt 15.0
  (`wp1-unicode/make-normalization-table.sh`) and checked against the
  probes.
- **spec-java-string-character §2** names `jdk21-character.bin`
  (`CharacterTable.java`) as kept data. Both are deleted. Their
  replacement is `CharacterProbe.java`, a public-API dump of every
  `Character` predicate, mapping, script and block, together with
  `src/java/unicode/character.txt`.
- **spec-java-string-character §2 and §8 S1** also name the PDF tables
  (`PdfFontDataTables.java`). Their `Character` and NFKC parts
  (`hex_digits.rs`, `presentation_forms.rs`, `diacritics.rs`, and the
  `CHARACTER` table of `directionality.rs`) are deleted. The PDF code
  calls `java::unicode` instead. That generator still writes those files
  if it is rerun.
  - **Follow-up for its owner:** drop those outputs. The implementer did
    not open the generator.
- **The regex generator.** `scripts/GenerateRegexTables.java` (a
  dirty-room tool) also writes `regex/unicode/decomposition.rs` and
  `composition.rs`. Those files are deleted, and `(?c)` now uses
  `java::unicode::normalizer`. If the tool is rerun before WP7 replaces
  it, do not commit those two outputs.

## Follow-up (dirty-room analyst, after merge)

The amendments requested above are made:

- **Specs amended:**
  - spec-java-normalizer §1 and §3;
  - spec-java-string-character §2 and §8 S1;
  - spec-java-regex (the `regex/unicode/` data list);
  - spec-java-collator §2;
  - spec-java-bidi (the `directionality.rs` note);
  - inventory §3.
- **Generators no longer write the deleted data:**
  - `CollationData.java` no longer writes `collation-normalization.bin`.
  - `PdfFontDataTables.java` no longer writes `hex_digits.rs`, `presentation_forms.rs`, `diacritics.rs` or the `CHARACTER` table. Rerun in the image, every file it still writes is byte-identical to the committed one.
  - `scripts/GenerateRegexTables.java` no longer writes `decomposition.rs` or `composition.rs`, and no longer needs `--add-exports …jdk.internal.icu.lang`. Rerun in the image, its data is identical to the committed tables; the headers differ only in the JVM version string (the committed tables name 21.0.2).
