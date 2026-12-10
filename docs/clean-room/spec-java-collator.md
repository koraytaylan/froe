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
  the 166 available locales share 30 distinct tailorings.)* Re-derivable black-box: for every locale `L` in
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
  U+007B–U+007E (except the relation chars, `'`, `/`, and whitespace) are errors:
  `ParseException: Unquoted punctuation character : <lowercase hex without padding>`
  (e.g. `: 3a`).
- A trailing `!` (Thai/Lao reversal) and `@` (French) are modifiers recognised on the rules
  string (Javadoc mentions `@`; `!` behaviour — Thai/Lao prevowel swapping — is in the Javadoc of
  `RuleBasedCollator` as "modifier" too; verify both).
- Text before the first relation: `ParseException: missing char (=,;<&) : <next ≤10 units>`.
  Example: `a < b` → `missing char (=,;<&) : a < b`.
- A relation with no characters: `ParseException: missing chars (=,;<&): <next ≤10 units>`
  (note the different spacing). Example: `<` → `missing chars (=,;<&): ` (empty context).
- Reset to text that matches no earlier entry: `ParseException: couldn't find: &x`
  (entry printed as relation char + text, quoted when its first char is special).
- Same text twice in adjacent entries with a non-identical, non-reset second relation:
  `ParseException: The entries <a and <a are adjacent in the rules, but have conflicting strengths: A character can't be unequal to itself.`
  An identical (`=`) repeat is silently accepted.
- A character that appears again later is moved to its new position (the last occurrence wins).
- A reset whose text is longer than the longest earlier matching entry: the longest earlier
  entry that is a prefix of the reset text is the anchor, and the remaining characters are
  prepended to the expansion of the next entry (Javadoc: "& text-argument" with expansion
  semantics) *(verify by probe: `&ab < x` behaves as `&a < x/b`)*.
- There is also the internal message `couldn't find last entry: …`, believed unreachable through
  valid input; keep it only if a probe reaches it.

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
- Contractions (multi-char entries) match longest-first, left to right.
- Expansions (`/`) yield the anchor's elements followed by the extension's elements.
- Characters with a canonical decomposition that are not in the rules get the elements of their
  decomposition (the JDK adds "composed characters" when building tables).
- Thai/Lao: with `!`, a Thai/Lao prevowel (U+0E40–U+0E44, U+0EC0–U+0EC4) followed by a
  consonant is ordered as if swapped.
- Normalization during iteration: with decomposition NONE the text is used as-is; CANONICAL →
  NFD; FULL → NFKD (Unicode 15.0, Hangul syllables decomposed algorithmically).
- Primary values can exceed 32767 for large rule sets; overflow wraps as 32-bit `int`
  arithmetic (unreached by vectors).
- Code points above plane 3 alias planes 0–3 in the JDK's table *(verify by probe: a rule
  for U+10000 also matches U+50000?)*. Only matters for custom rules mentioning
  supplementary characters.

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
and verified against the existing vectors.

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
- Generators: `families_collation.py`, `CollationData.java` in the same fixture directory.

## 10. Acceptance criteria

1. Both vector families pass byte-for-byte (term bytes and exception class/message/cause chain).
2. Locale resolution reproduces all 8680 triples.
3. A fresh differential run (P2, P3, P5; ≥ 50k texts, ≥ 2k rule sets) shows zero diffs, or every
   diff is listed and accepted by the owner (P4 faults are the expected candidates).
4. No code transliterated from the JDK; data files limited to §2.
