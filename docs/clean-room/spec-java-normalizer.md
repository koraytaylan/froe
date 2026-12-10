# Clean-room spec: `java.text.Normalizer` (and the collator's internal normalization)

Target: Temurin 21.0.10 in the pinned image. JDK 21 normalization uses its internal ICU copy
with **Unicode 15.0** data. Behavioural only.

## 1. Scope

| Consumer | Form(s) | Input domain |
| --- | --- | --- |
| Collation (`custom/filters/collation/decomposition.rs` over `java::unicode::normalizer` since WP1, `quotation.rs`; spec-java-collator.md) | NFD (CANONICAL_DECOMPOSITION), NFKD (FULL_DECOMPOSITION) of whole terms and of the identical-strength key suffix; canonical combining class of every code point; canonical decomposition of the rule string with quoting | any UTF-16 term (unpaired surrogates possible) |
| PDF text (`tika/pdf/text/unicode.rs`, which calls `java::unicode` since WP1) | NFKC of **single UTF-16 units**: presentation forms U+FB00–U+FDFF and U+FE70–U+FEFF, and units whose `Character.getType` is NON_SPACING_MARK, MODIFIER_SYMBOL or MODIFIER_LETTER | single BMP units |
| `regex/normalization.rs` (NFC for `Pattern.CANON_EQ`) | NFC | owned by the regex spec; mention only |

## 2. Required behaviour

- Normalization Forms D, KD, KC (and C for regex) exactly as UAX #15 defines them, over
  Unicode **15.0** character data (UnicodeData.txt decomposition mappings, canonical combining
  classes, CompositionExclusions.txt, Hangul algorithmic (de)composition).
- Canonical ordering: within each run of non-starters, stable sort by combining class.
- Unpaired surrogates pass through unchanged and act as starters (ccc 0) *(verify by probe)*.
- Code points unassigned in 15.0 but assigned later must be treated as having no decomposition
  and ccc 0 (crates with newer data diverge only there; Unicode's normalization stability
  policy guarantees no change for already-assigned characters).
- PDF single-unit NFKC: the result for a lone combining mark or modifier is the unit itself
  unless it has a compatibility decomposition (e.g. U+02D8 BREVE → U+0020 U+0306); PDFBox then
  trims/reverses the result (PDFBox logic, outside this spec). Arabic presentation forms map to
  their base letters; ligatures (U+FB01 → `fi`) expand.
- Collator-specific: Hangul syllables are **not** decomposed in the rule-string
  pre-normalization step but **are** decomposed (algorithmically) when iterating text in NFD/NFKD
  modes. Rule pre-normalization quoting and its faults are specified in
  `spec-java-collator.md` §5.1.

## 3. Data (kept)

*(Amended after WP1.)* WP1 implemented this spec. Its data is
`crates/froe/src/java/unicode/normalization.txt`, generated from `UnicodeData.txt` and
`CompositionExclusions.txt` 15.0 by
`crates/froe/tests/fixtures/clean-room/wp1-unicode/make-normalization-table.sh` and checked
against the public-API probe corpora in that directory. The earlier kept data is deleted and
no generator writes it any more:
- `custom/data/jdk/collation-normalization.bin` (ccc, NFD and NFKD; written by the dirty-room
  `CollationData.java`);
- `tika/pdf/font_data/unicode/presentation_forms.rs` and `diacritics.rs` (NFKC of the PDF unit
  domain; written by `PdfFontDataTables.java`).
- The combining classes can be dumped black-box (Normalizer on `base + mark1 + mark2` order
  probes) or taken from `UnicodeData.txt` 15.0 directly; prefer the Unicode file and use the dump
  as a cross-check.

## 4. Permissive crates

- `unicode-normalization` (MIT/Apache-2.0): version **0.1.22** carries Unicode 15.0 tables
  (later versions 15.1/16.0 — verify the exact version→Unicode mapping before pinning). Works on
  `char` iterators: unpaired surrogates must be handled by the caller (split the UTF-16 at lone
  surrogates and normalize the pieces; lone surrogates are starters so this is exact).
- `icu_normalizer` (Unicode-3.0) 1.x: Unicode 15.0/15.1 data, UTF-16 API that handles lone
  surrogates. Either is acceptable if the corpus below passes; pin to 15.0 or filter newer code
  points to "no mapping".

## 5. Public references

UAX #15 (rev 53, Unicode 15.0); UnicodeData.txt, CompositionExclusions.txt,
DerivedNormalizationProps.txt 15.0; NormalizationTest.txt 15.0; Javadoc JDK 21
`java.text.Normalizer`, `java.text.Normalizer.Form`; JDK 21 release notes (Unicode 15.0 support).

## 6. Black-box probe plan

- **N1** `Normalizer.normalize(String.valueOf(cp), form)` for every code point and NFC/NFD/NFKC/
  NFKD; diff with the crate.
- **N2** NormalizationTest.txt 15.0 through `java.text.Normalizer` (expect zero failures).
- **N3** random strings with combining sequences, Hangul jamo/syllables, lone surrogates.

## 7. Existing tests/fixtures

- Collation families (`lucene-custom-analysis/collation*.{inputs,expected}.txt`) — decomposition
  modes and IDENTICAL keys.
- `crates/froe/src/tika/pdf/font_data/unicode/tests.rs` and the PDF text fixtures.
- regex CANON_EQ fixtures (regex analyst).

## 8. Acceptance criteria

All above fixtures pass; N1/N2/N3 show zero diffs; implementation is a permissive crate or an
independent UAX #15 implementation over Unicode 15.0 data.
