# Unicode foundation (WP1): `java::unicode`

WP1 gives froe one Unicode layer that behaves like Java. It covers
`java.lang.Character` and `java.text.Normalizer` as the pinned image's
Java SE 21 (Temurin 21.0.10, Unicode 15.0) answers them. Later packages
build on it instead of carrying their own tables:

- WP7 (regex);
- WP8 (break iteration and casing);
- WP9 (collator);
- WP10 (bidi).

The module is `crates/froe/src/java/unicode/` and is visible across the
crate (`pub(crate)`). It was written clean-room from
[`spec-java-string-character.md`](spec-java-string-character.md) §2,
[`spec-java-normalizer.md`](spec-java-normalizer.md), the Javadoc, the
Unicode 15.0 UCD and UAX #15, and black-box probes. The provenance record
is in [`provenance.md`](provenance.md) under WP1.

## 1. Conventions

- **Code points are `u32`.** A value in U+D800–U+DFFF stands for an
  unpaired surrogate unit and behaves as Java treats one:
  - its type is `SURROGATE`;
  - it has no case mapping;
  - its combining class is 0;
  - it has no decomposition.
- **Values above U+10FFFF** answer as Java answers an out-of-range `int`:
  - `getType` is 0;
  - directionality is −1;
  - every predicate is false;
  - every mapping is the identity;
  - there is no digit.

  `script` and `block` return `None` there; Java throws
  `IllegalArgumentException: Not a valid Unicode code point: 0x…`.
- **Text is UTF-16 units (`&[u16]`)** wherever Java's is. The module
  provides three converters:
  - `code_points(&[u16]) -> Vec<u32>` behaves like `String.codePoints()`:
    a well-formed pair becomes one code point, and an unpaired surrogate
    becomes its own value;
  - `push_utf16(&mut Vec<u16>, u32)` behaves like `Character.toChars`;
  - `to_utf16(&[u32]) -> Vec<u16>` encodes a whole sequence.
- **The `char` overloads** of `Character` give the same answers as the
  `int` overloads on every BMP unit. The probe checks this (`checks`,
  `char-overloads-agree`), so pass `u32::from(unit)`.

## 2. `character`: `java.lang.Character`

| Rust | Java | Source |
|---|---|---|
| `general_category(p) -> u8` | `getType` | table |
| `category::*` (`UNASSIGNED` … `FINAL_QUOTE_PUNCTUATION`) | the `getType` constants | Javadoc |
| `directionality(p) -> i8` | `getDirectionality` (−1 when unassigned) | table |
| `script(p) -> Option<&str>` | `UnicodeScript.of(p).name()` | table |
| `block(p) -> Option<&str>` | `UnicodeBlock.of(p).toString()` (`None` when there is no block) | table |
| `has(p, Stored::…)` | the predicates below that the table stores | table |
| `is_lower_case`, `is_upper_case` | `isLowerCase`, `isUpperCase` (include `Other_Lowercase` and `Other_Uppercase`) | table |
| `is_alphabetic`, `is_ideographic`, `is_mirrored` | same | table |
| `is_unicode_identifier_start`, `is_unicode_identifier_part` | same | table |
| `has(p, Stored::Emoji…)`, `Stored::ExtendedPictographic` | `isEmoji`, `isEmojiPresentation`, `isEmojiModifier`, `isEmojiModifierBase`, `isEmojiComponent`, `isExtendedPictographic` | table |
| `is_letter`, `is_digit`, `is_letter_or_digit`, `is_defined`, `is_title_case`, `is_space_char` | same | derived from `getType` (Javadoc) |
| `is_whitespace` | `isWhitespace` | Javadoc rule over `isSpaceChar` |
| `is_iso_control`, `is_identifier_ignorable` | same | Javadoc ranges, plus type `FORMAT` |
| `is_java_identifier_start`, `is_java_identifier_part` | same | Javadoc rules over `getType` |
| `to_lower_case`, `to_upper_case`, `to_title_case` | the `int` simple mappings | table |
| `digit(p, radix) -> Option<u8>` | `digit` (`None` is Java's −1, including a radix outside 2..=36) | table of `digit(p, 36)` |

**Data.** `character.txt` is generated from the probe's
`character-table.tsv.gz` by
`tests/fixtures/clean-room/wp1-unicode/make-character-table.sh`. It holds
only what the Javadoc does not define in terms of `getType`, as run
tables. Lookups work as follows:

- BMP code points are looked up through two direct 64 K arrays (type, and
  the stored-predicate bits);
- supplementary code points are found by binary search.

**Proof.** The parity tests in `java/unicode/parity_tests.rs` replay every
row of the probe output against every public function, derived ones
included. That covers all 1,114,112 code points for each property. They
also check that no case mapping moves a code point between the BMP and
the supplementary planes.

**Not covered.** The table does not cover these:

- `getNumericValue`, `toChars` edge cases and `Character.getName`;
- `UnicodeScript.forName` and `UnicodeBlock.forName` alias resolution,
  which is WP7's concern.

The table also omits these `String` facts:

- full case mappings (`String.toLowerCase` with U+0130 and the JDK
  final-sigma rule, which belong to WP8);
- `equalsIgnoreCase`.

The "cased" set for final sigma is WP8's: spec §3 says to use the dumped
`cased` ranges.

## 3. `normalizer`: `java.text.Normalizer`

| Rust | Meaning |
|---|---|
| `Form::{Nfc, Nfd, Nfkc, Nfkd}` | `Normalizer.Form` |
| `normalize_utf16(&[u16], Form) -> Vec<u16>` | `Normalizer.normalize(s, form)`; unpaired surrogates pass through |
| `normalize(&str, Form) -> String` | the same, for well-formed text |
| `normalize_code_points(&[u32], Form) -> Vec<u32>` | the same, over code points (surrogate-range values are unpaired units) |
| `combining_class(p) -> u8` | canonical combining class (Unicode 15.0) |
| `canonical_decomposition(p) -> Option<Vec<u32>>` | the full NFD of one code point (`None` when `p` is its own NFD); Hangul syllables decompose algorithmically |
| `compose_pair(a, b) -> Option<u32>` | the primary composite, Hangul included |
| `canonically_decomposable() -> &[u32]` | every code point except Hangul syllables that has a canonical decomposition, in ascending order (2,061 in 15.0) |

**Algorithm.** The implementation is UAX #15 itself: full decomposition,
then a stable canonical sort of each run of non-starters, then canonical
composition with blocking (D115–D117). Hangul is handled by §3.12
arithmetic. Unpaired surrogates are starters that compose with nothing.

**Data.** `normalization.txt` is generated from UnicodeData.txt and
CompositionExclusions.txt 15.0 by `make-normalization-table.sh`. The
script checks both files' sha256. The file holds combining-class runs,
one-step canonical and compatibility mappings, and the composition
exclusions. The full decompositions and the composition pairs are derived
from it when the data is first loaded. The pairs exclude singletons,
non-starter decompositions and the listed exclusions. Code points that
15.0 does not decompose stay unchanged, whatever later versions say.

**Proof.** The parity tests replay three probe outputs:

- N1: every code point in all four forms (`normalizer-points.tsv.gz`).
  Every code point the file does not list must stay unchanged.
- The combining-class order sweep (`normalizer-order.tsv.gz`). For every
  non-starter, it records which of 55 reference marks, one per class used
  in Unicode 15.0, reorders around it.
- 110 hand-picked strings and the seeded fuzz subset.

The full corpus and the UCD conformance file (N2) run locally; see
provenance.md.

## 4. How consumers use it today

| Consumer | Uses |
|---|---|
| `index/lucene/analysis/custom/jdk_character.rs` | Re-exports the `Character` functions under the names its callers use. `data/jdk/jdk21-character.bin` is gone. |
| `filters/collation/decomposition.rs` (replaces R24 `collation/normalizer.rs`) | `Decomposition::{None, Canonical, Full}` maps to no normalization, NFD and NFKD; `normalize`, `normalized_code_points`, `combining_class`, `canonical_decomposition` and `composed_characters`. `data/jdk/collation-normalization.bin` is gone. |
| `regex/normalization.rs` (`(?c)`) | `normalize_code_points(…, Nfc)`. `regex/unicode/{composition,decomposition}.rs` are gone. |
| `tika/pdf/font_data/unicode/` | `Character.digit(…, 16)`, `getDirectionality`, `getType` (diacritic test) and single-unit NFKC. `hex_digits.rs`, `presentation_forms.rs`, `diacritics.rs` and the `CHARACTER` table of `directionality.rs` are gone. The `java.text.Bidi` (ICU) class table stayed for WP10, which deleted it unread with the rest of `directionality.rs` and reads `crate::java::bidi::class` (from `DerivedBidiClass.txt`) instead. |

## 5. Notes for the packages that build on it

- **WP7 (regex).** `regex/unicode/{general_category,properties,case_mapping,script,block}.rs`
  duplicate `character` and were generated by a dirty-room tool. Re-point
  them as follows:
  - `general_category`, `has_property` and `to_upper_case` map one to one
    onto `character`;
  - for `script` and `block`, map the names to ordinals or forName keys
    in the regex layer.

  Canonical equivalence needs `canonical_decomposition`,
  `combining_class` and `compose_pair`.
- **WP8 (casing).** `to_lower_case` is `Character.toLowerCase(int)`, and a
  test keeps it equal to `index/lucene/analysis/unicode/lower_case.rs`.
  The final-sigma and U+0130 string rules sit on top of it.
- **WP9 (collator).** `decomposition.rs` is the seam. Rule
  pre-normalization (R21) reads `canonical_decomposition` (Some for Hangul
  syllables too) and `combining_class` per code point.
- **WP10 (bidi).** `directionality` is `Character.getDirectionality`. It is
  *not* `java.text.Bidi`'s class, which also classes unassigned code
  points.
