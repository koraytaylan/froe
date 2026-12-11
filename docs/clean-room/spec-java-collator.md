# Clean-room spec: `java.text.RuleBasedCollator` as Lucene's `CollationKeyFilter` sees it

Target: the JVM in the pinned image (Temurin 21.0.10, `apache/sling@sha256:8722cd66…`).
This document describes observable behaviour only. Statements marked *(verify by
probe)* were learned from the dirty room and must be re-established in the image
before being relied on.

## 1. Scope

Single consumer: the Lucene 4.7.2 token filter factory `collationKey`
(`CollationKeyFilterFactory` + `CollationKeyFilter`, Apache-2.0, ported elsewhere in froe).
It needs exactly:

| Need | Public API it corresponds to |
| --- | --- |
| A collator for a locale `(language, country, variant)` | `Collator.getInstance(new Locale(l, c, v))` |
| A collator from a rule string read from a resource | `new RuleBasedCollator(String)` |
| Strength setting: PRIMARY / SECONDARY / TERTIARY / IDENTICAL | `Collator.setStrength` |
| Decomposition setting: NO / CANONICAL / FULL | `Collator.setDecomposition` |
| Key bytes for a term | `getCollationKey(String).toByteArray()` |

Not needed: `compare`, `equals`, `getRules` (except for generating data),
`CollationElementIterator.previous/setOffset`, `Collator` for anything other than keys,
any other locale-provider (CLDR collation is **not** used: JDK's collator provider is the
legacy "JRE/COMPAT" rule tables, even with CLDR as the default provider; *(verify by probe:
`Collator.getInstance(Locale.ROOT).getClass()` is `java.text.RuleBasedCollator`)*).

## 2. Data that may be used as-is ("data, kept")

- `crates/froe/src/index/lucene/analysis/custom/data/jdk/collation-rules.txt` — the default
  rule string and the 39 locale tailorings. *(Amended after WP9: replaced by
  `collation-rules.tsv`, dumped as described next by `wp9-collator/CollatorProbe.java data`;
  the 166 available locales share 30 distinct tailorings; the root rules are 850 units.
  The dirty-room analyst confirmed, 2026-12-11, that the root rules and the 30 distinct
  tailorings decode to exactly the content of the deleted file's root line and 38 bundle
  lines, every bundle mapping to the same text through its locale row.)* Re-derivable black-box: for every locale `L` in
  `Collator.getAvailableLocales()` (plus `sr_Latn`), `((RuleBasedCollator)Collator.getInstance(L)).getRules()`
  minus the root rules prefix. The root line is `getRules()` of `Locale.ROOT`.
- *(Amended after WP1.)* Canonical combining classes and NFD/NFKD decompositions: use
  `java::unicode::normalizer` (WP1), through `filters/collation/decomposition.rs`. The
  former `collation-normalization.bin` is deleted. See `spec-java-normalizer.md`.
- `tests/fixtures/lucene-custom-analysis/collation-locales.txt` — 8680 locale triples with the
  `getRules()` length/hash the image returns for each (test-only).

The implementer may also generate, black-box, a per-locale dump of collation elements
(`getCollationElementIterator(s).next()` for every code point and for every contracting
sequence that appears in the rules) as a cross-check table.

## 3. Factory behaviour that depends on the JDK

Lucene's factory (argument names, "Unknown parameters", "Either custom or language is
required.", "Cannot specify both language and custom. …", "To specify variant, country is
required", `Invalid strength: x`, `Invalid decomposition: x`) is Lucene's and is specified in
the Lucene docs. The JDK parts:

- Strength and decomposition names are compared with `String.equalsIgnoreCase`
  (per-UTF-16-unit: equal, or equal after `Character.toUpperCase`, or equal after
  `Character.toLowerCase` of both). Consequently `ſecondary` (U+017F long s → `S`) and
  `tertİary` (U+0130 → lower `i`) are accepted. Strength is validated before decomposition.
- Rule file decoding: strict UTF-8; malformed input → `IOException` (Oak wraps any
  `IOException` as `IllegalArgumentException("Error occurred while initializing type class …")`,
  outside this spec).
- `ParseException` from the rule parser is wrapped:
  `java.io.IOException: ParseException thrown while parsing rules` with the
  `ParseException` as cause. Runtime exceptions (`ArrayIndexOutOfBoundsException`,
  `StringIndexOutOfBoundsException`) propagate **unwrapped** with their exact JDK messages
  (§6.3).
- Defaults: locale collators start at TERTIARY strength with **NO_DECOMPOSITION**;
  rule-string collators start at TERTIARY with **CANONICAL_DECOMPOSITION**
  (probe: `Collator.getInstance(ROOT).getDecomposition()==0`,
  `new RuleBasedCollator("< a").getDecomposition()==1`).

## 4. Locale resolution

- `new Locale(language, country, variant)`: language lower-cased (ASCII only), country
  upper-cased (ASCII only), variant unchanged; legacy codes `iw`→`he`, `ji`→`yi`, `in`→`id`
  (JDK ≥17 behaviour; Javadoc of `Locale` "Legacy language codes").
- Candidate search follows `ResourceBundle.Control.getCandidateLocales` (public Javadoc,
  including the Chinese script and Norwegian special cases): the first of `lang_COUNTRY_variant`,
  `lang_COUNTRY`, `lang`, root that has a tailoring wins. Observable consequences
  *(verify by probe against `collation-locales.txt`)*:
  - `no`, `nb`, `nn`, and `no_NO_NY` all resolve to the `no` tailoring;
  - `zh_MO` etc. resolve to `zh` (no `zh_Hant` tailoring exists); `zh_TW` and `zh_HK` have their own
    (check the dump for which `zh_*` bundles exist);
  - `sr_Latn` exists as data but is unreachable through the three-argument constructor;
  - unknown languages resolve to the root rules.
- The collator's rules are always `DEFAULTRULES` followed by the tailoring.
- Acceptance: for all 8680 triples in `collation-locales.txt`, the chosen rule string's
  length and hash match.
- *(Probed, WP9.)* Resolution matches all 8,680 triples when the candidates are looked up
  by the `toString()` keys of the available locales, with `ja_JP_JP` →
  `ja_JP_JP_#u-ca-japanese` and `th_TH_TH` → `th_TH_TH_#u-nu-thai`.

## 5. Rule syntax (accepted language)

Public reference: Javadoc of `java.text.RuleBasedCollator` (JDK 21) — it documents the
relations `<` (primary), `;` (secondary), `,` (tertiary), `=` (identical), the reset `&`,
expansion `text-argument / extension`, the `@` modifier (French secondary ordering, i.e.
accents sorted backwards), quoting with `'`, and that white space is ignored. Additional
observable facts *(verify by probe)*:

- Whitespace ignored outside quotes: U+0009, U+000A, U+000C, U+000D, U+0020.
- `'` quotes exactly the following single UTF-16 unit when it opens; inside a quote everything
  up to the next `'` is literal. A lone `'` at the very end of the rules raises
  `java.lang.StringIndexOutOfBoundsException: Index n out of bounds for length n`
  (n = rule length), unwrapped.
- Unquoted characters in ASCII ranges U+0020, U+0022–U+002F, U+003A–U+003F, U+005B–U+0060,
  U+007B–U+007E (except the relation chars, `'`, `/`, `@`, U+0010 and whitespace) are errors:
  `ParseException: Unquoted punctuation character : <lowercase hex without padding>`
  (e.g. `: 3a`). *(Probed, WP9: `@` and U+0010 are not errors; only ASCII is checked, so
  U+00A0, U+2000 etc. are ordinary characters.)*
- The empty rule string fails with `ParseException: Build rules empty.`; a blank one
  (whitespace only) builds. *(Probed, WP9.)*
- `@` (French secondary) and `!` (Thai/Lao) modifiers *(probed, WP9)*: a trailing `@` (else
  `!`) on a non-reset entry of two or more characters is the modifier and is removed from
  the entry's characters after merging; the merge (adjacency, lookup) still compares the
  characters with it. A one-character `@` or `!` entry is a plain character.
- Text before the first relation: `ParseException: missing char (=,;<&) : <next ≤10 units>`.
  Example: `a < b` → `missing char (=,;<&) : a < b`.
- A relation with no characters: `ParseException: missing chars (=,;<&): <next ≤10 units>`
  (note the different spacing). Example: `<` → `missing chars (=,;<&): ` (empty context).
- Reset to text that matches no earlier entry: `ParseException: couldn't find: &x`
  (entry printed as relation char + text, quoted when its first char is special).
- *Message display (probed, WP9, `collator-display` `q0000`–`qffff`).* An entry's text is
  quoted when its first character is in the quoted set: the parser's whitespace, U+0010,
  the space characters (U+0020, U+00A0, U+1680, U+2000–U+200A, U+2028, U+2029, U+202F,
  U+205F, U+3000) and U+0022–U+002F, U+003A–U+0040, U+005B–U+0060, U+007B–U+007E. The
  extension is shown after `/`, quoted by the same test.
- Same text twice in adjacent entries with a non-identical, non-reset second relation:
  `ParseException: The entries <a and <a are adjacent in the rules, but have conflicting strengths: A character can't be unequal to itself.`
  An identical (`=`) repeat is silently accepted. *(Probed, WP9.)* The comparison is of
  characters **and** extension, against the reset itself when one comes between: `& a < a`
  fails with `The entries &a and <a …` even though `a` is not defined (no `couldn't find`).
  A reset that names the last entry (same characters and extension) is no entry of its own:
  `< a < b & b < b` reports `<b and <b`. A reset replaced by the next reset still becomes
  the entry before, so that second reset never names the last entry: `< a < b & c & b < b`
  fails with `The entries &b and <b …`, not `<b and <b` *(probed, WP9 follow-up, hold-out
  fuzz seed 3007)*.
- A character that appears again later is moved to its new position (the last occurrence wins).
- *Reset lookup (probed, WP9).* A reset's own extension is ignored for placement
  (`& a / b < x` puts `x` after `a` with no expansion). The earlier entry with the new
  entry's characters is removed **before** the reset is looked up, so `< a & a/b < a` and
  `< a < b/x & b < b/x` fail with `couldn't find: &a/b` / `couldn't find: &b`.
- A reset whose text is longer than every earlier matching entry: an earlier entry whose
  characters begin the reset text is the anchor, and the remaining characters are prepended
  to the expansion of the next entry: `&ab < x` behaves as `&a < x/b` for the expansion
  *(probed, WP9)*. Placement details:
  - The anchor is not the longest prefix: it is the **last entry in the list** whose
    characters begin the reset's, even when another entry matches the reset exactly
    (`< ab < a & ab < q` puts `q` after `a` with extension `b`).
  - When an entry that took such a remainder does not land at the end of the list, the
    list's **former last entry** (as it stood before that entry was merged, found again by
    its characters) stands for the entry before the next one, unless a reset comes between:
    the next entry goes after it, is checked for adjacency against it (`< e < c & e a , d = c`
    leaves `c` alone; `; x ; y & xq = a < y` fails on `;y and <y`), and `couldn't find last
    entry` names it (`; x ; y & xq = a < y/q` → `;y`). In `; x ; y = a & xq = a < z` the
    former last entry is the old `a`, so `z` follows the new `a`; in
    `; x ; y < w & y < v & xq = a < b` it is `w`, not `v`.
  - When the entry does land at the end, the entry before is as usual
    (`< a & ab ; c = c/q` fails with `couldn't find last entry: ;c/b`).
  - This is how the root rules put `u` after `Þ`, and Romanian `ţ` right after `Þ`.
- `ParseException: couldn't find last entry: …` is reachable *(probed, WP9)*:
  `< a & a < a/b` → `couldn't find last entry: <a`. It fires when an entry with the same
  characters as the entry before it (not a reset) replaces it.

### 5.1 Rule pre-normalization (observable quirks)

Before parsing, the rule string is canonically decomposed (NFD, Hangul syllables **not**
decomposed). When a decomposition begins with a character that is rule syntax or whitespace,
it is inserted quoted, e.g. `≠` (U+2260) → `'='` + U+0338, U+037E → `';'`.

This step has reachable faults in JDK 21 that must be reproduced as the exceptions the JVM
raises (all verified by the existing vectors):

| Input | Result |
| --- | --- |
| `< a < 𝐀b` (supplementary char followed by ASCII) | `java.lang.ArrayIndexOutOfBoundsException: Index 10 out of bounds for length 9` |
| `< a < 𝐀bc` | parses (one ASCII char after a supplementary char escapes the check) |
| long rule strings with many decomposing characters | `java.lang.StringIndexOutOfBoundsException: Range [0, 0 + 148) out of bounds for length 147` or `java.lang.ArrayIndexOutOfBoundsException: arraycopy: last source index 160 out of bounds for char[159]` |

The rule determining *when* these fire depends on a fixed working-buffer size and on index
arithmetic that miscounts after a supplementary code point. The implementer must re-derive the
triggering condition black-box: generate rule strings over a grid of (prefix length, position of
a supplementary character, number of following ASCII units, number and kind of decomposable
characters) and record exception class + message; fit and then verify a model (§8, family P4).
If no exact model is found, the owner must decide whether to accept a documented divergence for
these inputs. (Dirty-room note for the owner: these faults depend on buffer-length growth
behaviour; the existing vectors pin 15 invalid and 40 valid rule sets including these.)

*Fitted model (probed, WP9: `collator-faults.tsv.gz`, 7,588 builds, and fuzz; all
conform):*

- A unit below U+00C0 is copied. The scan advances by the width of the **last decomposed**
  code point, so after a supplementary one the next unit is copied unexamined, and a step
  past the end raises `ArrayIndexOutOfBoundsException: Index n+1 out of bounds for length n`.
- The output buffer holds 3 units per input unit and grows only on a decomposition, when
  `position + 3·length ≥ capacity`. That growth raises `ArrayIndexOutOfBoundsException:
  arraycopy: last source index …` when plain copies have already overrun the buffer.
  Output past a buffer that never grew raises `StringIndexOutOfBoundsException: Range [0,
  0 + len) out of bounds for length cap`.
- Decompositions are quoted only when their first unit is ASCII rule syntax (U+2000 →
  U+2002 is not quoted).
- A supplementary code point whose decomposition has fewer than 3 code points is copied as
  a block.

## 6. Collation elements and keys

### 6.1 Element values (observable via `CollationElementIterator`)

`RuleBasedCollator.getCollationElementIterator(text)` is public; `next()` returns 32-bit
elements with `primaryOrder(e) = e >>> 16`, `secondaryOrder(e) = (e >> 8) & 0xff`,
`tertiaryOrder(e) = e & 0xff` (Javadoc of `CollationElementIterator`). The implementer must
produce, for each collator, the same element sequence as the JVM for every text (this is the
oracle that makes the key exact). Observable facts *(verify by probe)*:

- Entries are numbered in rule order. A `<` advances primary and resets secondary/tertiary,
  `;` advances secondary and resets tertiary, `,` advances tertiary, `=` repeats the
  previous element. Example probe result: rules `< a < b, B ; c` give `a`→`0x00010000`,
  `B`→`0x00020001`.
- A character not mentioned in the rules yields **two** elements: `0x7fff0000` then
  `(unit << 16)` (supplementary characters: one pair per surrogate, i.e. both surrogates
  emitted as separate units). Example: `z` → `7fff0000 7a0000`. An unmapped U+0000 in a
  rule-string collator yields only `0x7fff0000`.
- Characters ordered before the first primary relation (ignorables) have primary 0.
- Contractions (multi-char entries) match longest-first, left to right. *(Probed, WP9.)*
  After a contraction that starts with a supplementary character matches, the code point
  following the match is skipped.
- Expansions (`/`) yield the anchor's elements followed by the extension's elements.
  *(Probed, WP9.)* An extension character's value is the one it had when the entry was built,
  if it already had an entry then; only characters without one are looked up when the text
  is collated.
- Characters with a canonical decomposition that are not in the rules *(probed, WP9)*: when
  the NFD is itself an entry, the character shares that entry (its expansion included) and
  adds none; when every unit of the NFD has an entry, the character gets the value each unit
  had (an expansion shows as `0x7e000000 | index`); otherwise the character is unmapped.
  U+11938 is excluded although decomposable.
- Unpaired surrogates in rules *(probed, WP9)*: in an entry of two or more units, a high
  surrogate is read together with the next unit, whatever it is; one at the very end raises
  `StringIndexOutOfBoundsException: Index n out of bounds for length n` (n = the entry's
  length). An entry that reads as one such code point is a single mapping, not a
  contraction. An extension stops at an unpaired high surrogate (it and the rest are
  dropped).
- Thai/Lao: with `!`, a prevowel (U+0E40–U+0E44 / U+0EC0–U+0EC4) that is mapped is swapped
  with a following consonant of its own script only (U+0E01–U+0E2E / U+0E81–U+0EAE); an
  unmapped consonant then yields the end marker -1. *(Probed, WP9.)*
- Normalization during iteration: with decomposition NONE the text is used as-is; CANONICAL →
  NFD; FULL → NFKD (Unicode 15.0, Hangul syllables decomposed algorithmically).
- Primary values can exceed 32767 for large rule sets; overflow wraps as 32-bit `int`
  arithmetic (unreached by vectors).
- Supplementary code points share mappings modulo `0x40000` *(probed, WP9: with
  `< a < 𭐀 < b`, U+6D400 collates as U+2D400; U+6D400 is not U+1D400)*. The aliasing
  holds in every plane, and planes 4, 8, 12 and 16 land on the BMP slot of their low 16
  bits: with `< a < U+101234 < b`, U+1234 sorts as U+101234 *(probed, WP9 follow-up,
  `collator-planes.tsv.gz`)*. Only matters for custom rules mentioning supplementary
  characters.

### 6.2 Key bytes

`getCollationKey(s).toByteArray()` is a sequence of 16-bit big-endian values. Observable
structure *(verify by probe; example: rules `< a < b, B ; c`, text `aB` →
`0002 0003 0000 0001 0001 0000 0001 0002`)*:

1. primary level: for each element with non-zero primary, `primary + 1`;
2. `0x0000`;
3. secondary level (only if strength ≥ SECONDARY): `secondary + 1` for each element that
   contributes one (ignorable elements' secondaries are offset relative to the maximum
   secondary of the ignorables — derive by probe); with the `@` French modifier, the secondary
   run is reversed between primary ignorables;
4. `0x0000`;
5. tertiary level (only if strength ≥ TERTIARY): `tertiary + 1`;
6. IDENTICAL strength only: `0x0000` then the source text's UTF-16 units, normalized per the
   decomposition mode (NONE: unchanged, CANONICAL: NFD, FULL: NFKD).

Exact rules for which zero weights are omitted per level must be fitted black-box (family P2)
and verified against the existing vectors. *(Fitted, WP9, `collator-hand.tsv.gz`, 23,940 key
rows.)* Ignorable secondaries are `s + (number of secondary entries before the first primary)
+ 1`, tertiaries likewise. At TERTIARY and IDENTICAL the end marker -1 ends the key; below
TERTIARY it is masked into an ordinary element. Counters above 255 carry into the next field.

*Probed in the R23b rewrite (`wp9-collator-keys`: `collator-key-grid.tsv.gz`, 12,096
cases; `collator-key-fuzz-seed-20261211.tsv.gz`):*

- **French `@`:** the secondary level reads backwards, but each run of consecutive
  primary-ignorable secondaries keeps its source order and moves as one block
  (`b ´ A i ´` → `i ´`, `A`, `´`, `b`); a text of ignorables only is not reordered.
- **16-bit weights:** weights are UTF-16 units, so `primary + 1` for primary `0xffff` (an
  unmapped U+FFFF, or the end marker masked at PRIMARY/SECONDARY) is `0x0000` in the
  primary level.
- **Ignorable elements:** a fully ignorable element (all fields zero after masking) adds
  nothing; an ignorable with only a tertiary weight adds only to the tertiary level.

(Inventory R23b, the clean-room rewrite of `Collator::key`, is done; see provenance.md,
"WP9 follow-up — `Collator::key` rewrite".)

### 6.3 Lucene encoding (not JDK; listed for completeness)

`IndexableBinaryStringTools.encode` (Lucene 4.7.2, Apache-2.0) packs the key bytes 15 bits per
char and appends a char counting the bytes in the last char. Keep using froe's existing
Lucene-side implementation.

## 7. Public references

- Javadoc JDK 21: `java.text.Collator`, `java.text.RuleBasedCollator` (rule syntax, `@`, `/`,
  `&`, quoting, errors), `java.text.CollationElementIterator` (element layout),
  `java.text.CollationKey`, `java.util.Locale` (legacy codes, case normalization),
  `java.util.ResourceBundle.Control.getCandidateLocales`.
- UAX #15 (normalization forms), Unicode 15.0 `UnicodeData.txt`.
- No permissive crate reproduces this collator (it is not UCA; `icu_collator` implements
  CLDR/UCA and will **not** match).

## 8. Black-box probe plan

Run each as a single-file Java program in the image.

- **P1 locale resolution**: for each triple in `collation-locales.txt`, print
  `getRules().length()` and a hash; diff.
- **P2 key structure**: for ~200 small rule sets (each relation kind, ignorables first, `@`,
  `!`, expansions, contractions, resets with prefixes) and texts over their alphabet plus
  unmapped characters, print `CollationElementIterator` elements and `toByteArray()` hex at
  every strength × decomposition. Fit the level rules in §6.2.
- **P3 parse errors**: the error cases in §5 plus fuzzed rule strings (random mixes of relation
  chars, quotes, punctuation, whitespace, `/`, `@`, `!`); print exception class and message.
- **P4 pre-normalization faults**: grid described in §5.1.
- **P5 locale keys**: for each of the 39 tailored locales + root, keys of the shared multilingual
  corpus, language samples and fuzz at every strength × decomposition.
- **P6 element dump** (optional data): per locale, elements for every BMP code point.

## 9. Existing froe tests/fixtures that must keep passing

- `crates/froe/tests/fixtures/lucene-custom-analysis/collation.{inputs,expected}.txt` (121 cases)
- `crates/froe/tests/fixtures/lucene-custom-analysis/collation-locales.{inputs,expected}.txt` (143 cases)
- `crates/froe/tests/fixtures/lucene-custom-analysis/collation-locales.txt` (resolution of 8680 triples)
- unit tests in `crates/froe/src/index/lucene/analysis/custom/filters/collation/tests.rs`
  (resolution and "every bundle builds" checks — re-express without JDK structure).
- Generators: `families_collation.py` in the same fixture directory (`CollationData.java`
  was deleted in WP9; `collation-rules.tsv` is regenerated by
  `tests/fixtures/clean-room/wp9-collator/CollatorProbe.java data`).
- The WP9 probe corpora in `crates/froe/tests/fixtures/clean-room/wp9-collator/`.

## 10. Acceptance criteria

1. Both vector families pass byte-for-byte (term bytes and exception class/message/cause chain).
2. Locale resolution reproduces all 8680 triples.
3. A fresh differential run (P2, P3, P5; ≥ 50k texts, ≥ 2k rule sets) shows zero diffs, or every
   diff is listed and accepted by the owner (P4 faults are the expected candidates).
4. No code transliterated from the JDK; data files limited to §2.
