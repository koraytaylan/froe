# Clean-room spec: `java.lang.String` / `Character` / number parsing / exception texts

Target: Temurin 21.0.10 in the pinned image (`java.lang.Character` = **Unicode 15.0**).
Behavioural only; *(verify by probe)* marks dirty-room knowledge.

## 1. Scope (what froe actually calls)

| API | froe consumers |
| --- | --- |
| `Character.getType(int)`, `isLetter`, `isDigit`, `isLetterOrDigit`, `isWhitespace`, `isLowerCase`, `isUpperCase`, `isSpaceChar`, `toLowerCase(int)`, `toUpperCase(int)`, `digit(int,10)`, surrogate predicates | `custom/jdk_character.rs` and its many users (char tokenizers, word delimiter, synonym, folding, hyphenation XML/URL, collation, `java.rs`) |
| `Character.isLetter(char)`, `isUpperCase(char)` (per UTF-16 unit) | legacy stemmers (`language/stemmers/jdk_text.rs`, `custom/analyzers/legacy/{dutch,french}.rs`) |
| `Character.digit(char,16)`, `getDirectionality`, `isMirrored`, `getType(char)` | PDF text (`tika/pdf/font_data/unicode/`, `tika/pdf/text/unicode.rs`) |
| `String.toLowerCase(Locale)` for `Locale.ROOT`, `de_DE`, `fr_FR`, `nl_NL`, `pt_BR` | `java/casing.rs` (`crate::java::to_lower_case`), for the stemmers (`stemmers/jdk_text.rs`), legacy analyzers and Hunspell (`hunspell/text.rs`), SPI name lookup (`custom/registry.rs`, `toLowerCase(Locale.ROOT)`) |
| `String.equalsIgnoreCase` | `java/casing.rs` (`crate::java::equals_ignore_case`, `equals_ignore_case_utf16`), for factory argument names (`custom/arguments.rs`, collation strength names), CND keywords (`writer/content_edit/system/cnd.rs`), XPath-to-SQL-2 rendering and excerpt column names (`query/language/`) |
| `String.trim`, `String.split("\\s+")`, `split(",")`, `BufferedReader.readLine` | factories (`custom/java.rs`), Hunspell (`hunspell/text.rs`) |
| `Integer.parseInt(String)`, `Float.parseFloat(String)`, `Boolean.parseBoolean(String)` | factory argument parsing (`custom/java.rs`) |
| Exception class names and messages, `Throwable.toString()` chains | `custom/error.rs` and every thrower |

Out of scope: `toLowerCase`/`toUpperCase` for `tr`, `az`, `lt` (froe never passes them to the
JDK; Lucene's Turkish/Greek/Irish filters are Lucene code), `String.toUpperCase(Locale)`.

## 2. `Character` predicates and mappings

All follow the Javadoc definitions over Unicode 15.0 data:

- `getType`: General_Category from UnicodeData.txt 15.0; unassigned → UNASSIGNED (0);
  surrogates → SURROGATE; private use → PRIVATE_USE.
- `isLetter`: type ∈ {Lu, Ll, Lt, Lm, Lo}. `isDigit`: Nd. `isLetterOrDigit`: either.
- `isLowerCase(int)`: Ll **or** Other_Lowercase; `isUpperCase(int)`: Lu **or** Other_Uppercase
  (Javadoc since JDK 7). The `(char)` overloads are the same applied to the unit (surrogates →
  false).
- `isWhitespace`: Zs/Zl/Zp **except** U+00A0, U+2007, U+202F; plus U+0009–U+000D and
  U+001C–U+001F. `isSpaceChar`: Zs/Zl/Zp.
- `toLowerCase(int)`/`toUpperCase(int)`: the **simple** 1:1 case mappings of UnicodeData.txt
  15.0 (e.g. U+0130 → U+0069, U+1E9E → U+00DF), identity otherwise; no mapping changes plane
  (checked by WP1's `case_mappings_keep_the_plane` parity test over `character-table.tsv.gz`).
- `digit(cp, radix)`: Nd digit value if < radix; ASCII `A–Z`/`a–z` and fullwidth
  U+FF21–U+FF3A/U+FF41–U+FF5A as 10–35 if < radix; else −1.
- `getDirectionality(int)`: Bidi_Class from UnicodeData.txt; **unassigned → −1
  (DIRECTIONALITY_UNDEFINED)** — unlike ICU's derived defaults used by `java.text.Bidi`.
- `isMirrored`: Bidi_Mirrored.

Kept data (black-box dumps, Unicode facts), *(Amended after WP1.)*: `crates/froe/src/java/unicode/character.txt`
(WP1; written by `wp1-unicode/make-character-table.sh` from `CharacterProbe.java`, a public-API
dump of every predicate, mapping, script and block),
the bidi `ICU` table in `tika/pdf/font_data/unicode/directionality.rs`, and the existing
`index/lucene/analysis/unicode/lower_case.rs` table. WP1 deleted
`custom/data/jdk/jdk21-character.bin` with its generator `CharacterTable.java`, and the PDF
tables `hex_digits.rs`, `presentation_forms.rs`, `diacritics.rs` and the `CHARACTER` table of
`directionality.rs`; `PdfFontDataTables.java` no longer writes them. Crates `icu_properties` /
`unicode-*` pinned to Unicode 15.0 would also do, but the Java-specific derived predicates
(`isWhitespace`, `isLowerCase` with Other_Lowercase, `digit`) must be composed per the rules above.

## 3. `String.toLowerCase(Locale)` for non-Turkic, non-Lithuanian locales

For `ROOT`, `de_DE`, `fr_FR`, `nl_NL`, `pt_BR`, observable behaviour *(verify by probe)*:

1. Iterate by code point (a well-formed surrogate pair is one code point; lone surrogates map to
   themselves).
2. U+0130 → `i` + U+0307 (two units). (Under `tr`: → `i` — not used.)
3. U+03A3 Σ → U+03C2 ς if **final-cased**, else U+03C3 σ.
4. Every other code point → `Character.toLowerCase(int)`.

**Final-cased (JDK definition, differs from Unicode's Final_Sigma)**: with a word
`BreakIterator` for the locale over the whole string (spec-java-breakiterator.md §3.2):
scanning backwards from the Σ's offset, code point by code point, while the current offset is
**not** a word boundary, a "cased" code point is found; and then scanning forwards from just after
the Σ, while the offset is not a word boundary, no cased code point is found. The backward scan
stops immediately if the Σ itself starts at a boundary. Unicode's Case_Ignorable is **not**
consulted.

"Cased" is a JDK-specific set, narrower than `isLowerCase || isUpperCase || isTitleCase`:
General_Category Lu/Ll/Lt plus exactly U+02B0–02B8, U+02C0–02C1, U+02E0–02E4, U+0345,
U+037A, U+1D2C–1D61, U+2160–217F, U+24B6–24E9 (probed, WP8 `casing-context.tsv.gz`, every
code point beside a sigma: `"ªΣ"` → `"ªσ"`, `"ΑΣª"` → `"αςª"`, `"ΑΣⁱ"` → `"αςⁱ"`,
`"ʰΣ"` → `"ʰς"`; U+1D78 is not cased). Code points that never share a word with a sigma are
unobservable; this is the simplest set consistent with every probed run. (The earlier
`jvm-characters.tsv` dump was deleted with the R-entry in WP8.)

Probe results (ROOT): `ΑΣ`→`ας`, `ΑΣ.`→`ας.`, `ΑΣΑ`→`ασα`, `Σ`→`σ`, `ΑΣ'Β`→`ασ'β`, `Α'Σ`→`α'ς`,
`ΑΣ́`→`ας́`, `ΑΣ1`→`ας1`, `1Σ`→`1σ`, `ΑΣ-Β`→`ασ-β`, `ΑΣ_Β`→`ασ_β`, `ΑΣ.Β`→`ασ.β`,
`ΑΣ:Β`→`ας:β`, `ΑΣ𝐀`→`ασ𝐀`, `IΣ`→`iς`, `İ`→`i̇`.

`String.equalsIgnoreCase` (probed; corrected after plan 0013 task 1327, which found
`"𐐀".equalsIgnoreCase("𐐨")` true): equal length in UTF-16 units, then the two strings are
walked **code point by code point** in step (a surrogate pair is one code point; an unpaired
surrogate is its own value), and each pair must be identical, or equal under
`Character.toUpperCase(int)`, or equal under `Character.toLowerCase(int)` of those upper-case
forms. It is not per UTF-16 unit: Deseret, Osage, Old Hungarian, Adlam and the other
supplementary cased letters fold. No case class (closure of `c ~ toUpperCase(c) ~ toLowerCase(c)
~ toTitleCase(c)`) spans the BMP and the supplementary planes, so a folded pair always has the
same width and the walks stay aligned; where the widths differ the answer is false. Unpaired
surrogates compare only to themselves (`"a\uDC00"` vs `"a\uDC28"` false), and a lone surrogate
never matches half of a pair (`"\uD801\uDC00\uDC00"` vs `"\uD801\uDC28\uDC28"` false, with
`…\uDC00` vs `…\uDC00` true). Full (multi-character) mappings play no part: `ß` does not match
`ss`, `İ` does not match `i̇`. So `ſ` matches `s`/`S`, `İ` and `ı` match `i`/`I`, `K` (U+212A)
matches `k`, `ς` matches `σ`/`Σ`, `ͅ` (U+0345) matches `ι`, `ǅ` matches `Ǆ`/`ǆ`, Georgian
Mtavruli matches Mkhedruli (U+1C90/U+10D0) and Cherokee upper matches lower (U+13A0/U+AB70).
Probe corpus: `tests/fixtures/clean-room/q13-equals-ignore-case/` (`EqualsIgnoreCaseProbe.java`:
hand-picked pairs, every ordered pair within each of the 1,424 case classes over all of
0..10FFFF, and 20,000 seeded random pairs).

## 4. Text utilities

- `String.trim()`: removes all leading and trailing units ≤ U+0020 (Javadoc). U+00A0 is not
  removed.
- `String.split(regex)` with limit 0 (Javadoc): a leading empty string is kept when the input
  starts with a non-zero-width match; all trailing empty strings removed; no match → the whole
  input. `\s` = `[ \t\n\x0B\f\r]` (no Unicode flags).
- `BufferedReader.readLine()`: terminators `\n`, `\r`, `\r\n`; no final empty line after a
  trailing terminator.

## 5. Number parsing

- `Integer.parseInt(s)` (radix 10): optional leading `+`/`-`, then ≥ 1 characters each accepted
  by `Character.digit(char, 10)` — any **BMP Nd** digit (`١٢٣` → 123); no whitespace, no `_`;
  range `[-2^31, 2^31-1]`. Failure: `java.lang.NumberFormatException: For input string: "<s>"`
  (also for `""`, `"-"`, `"+"`, `" 1"`, `"2147483648"`). (`null` input: `Cannot parse null
  string: null` — only if a caller can pass null.)
- `Float.parseFloat(s)`: `s` is `trim()`med; empty → `NumberFormatException: empty String`;
  otherwise the grammar of `Double.valueOf(String)` Javadoc (optional sign, `NaN`,
  `Infinity`, decimal with optional exponent, hex `0x…p…` with mandatory binary exponent,
  optional `f/F/d/D` suffix). Result is the decimal value **correctly rounded to the nearest
  float** (round half even; not via double — verify with the double-rounding probe
  `1.0000000596046448` → `1.0000001`, and a corpus of halfway cases). Failure message:
  `For input string: "<trimmed s>"` (e.g. `"1e"`, `"1_0"`, `" 1"`).
- `Boolean.parseBoolean(s)`: true iff `s` equalsIgnoreCase `"true"` (ASCII-only in effect);
  never throws.

## 6. Exception classes and messages froe reproduces

`Throwable.toString()` = class name, then `": " + message` if the message is non-null; the
chain is the cause's `toString()`s. Messages JDK 21 produces that froe relies on
*(each verified by an existing vector; re-probe)*:

| Situation | Class | Message |
| --- | --- | --- |
| `String.charAt(i)` out of range (e.g. Dutch stemmer on empty term) | `java.lang.StringIndexOutOfBoundsException` | `Index 0 out of bounds for length 0` (`Index i out of bounds for length n`) |
| Array index out of range | `java.lang.ArrayIndexOutOfBoundsException` | `Index i out of bounds for length n` |
| `new String(char[], off, count)` range | `java.lang.StringIndexOutOfBoundsException` | `Range [o, o + c) out of bounds for length n` |
| `System.arraycopy` source overrun (char[]) | `java.lang.ArrayIndexOutOfBoundsException` | `arraycopy: last source index k out of bounds for char[n]` |
| Number parsing | `java.lang.NumberFormatException` | §5 |
| NullPointerException | `java.lang.NullPointerException` | JDK "helpful" text is **not** reproduced; froe emits the marker `<helpful NullPointerException message>` |
| Collator parse | `java.text.ParseException` | spec-java-collator.md §5 |

Message strings that quote an unpaired surrogate are kept as exact UTF-16 (froe's
`JavaException::exact_message`).

## 7. Public references

Javadoc JDK 21: `java.lang.Character` (each method above, "Unicode Character Representations",
Unicode 15.0 conformance), `java.lang.String` (`toLowerCase(Locale)` table of special cases,
`equalsIgnoreCase`, `trim`, `split`), `java.util.regex.Pattern` (`\s`),
`java.io.BufferedReader.readLine`, `Integer.parseInt`, `Double.valueOf` (grammar),
`Float.parseFloat`, `Boolean.parseBoolean`, `java.util.Objects.checkIndex` /
`Preconditions` message forms (observe by probe); Unicode 15.0 UnicodeData.txt,
PropList.txt (Other_Lowercase/Other_Uppercase), SpecialCasing.txt (contrast for Final_Sigma),
UAX #44.

## 8. Black-box probe plan

- **S1** for every code point: getType, isLetter, isDigit, isWhitespace, isSpaceChar,
  isLowerCase, isUpperCase, toLowerCase, toUpperCase, digit(10), digit(16), getDirectionality,
  isMirrored (done by WP1's `CharacterProbe.java`; also `StemmersJudge.java`). *(Amended after WP1.)*
- **S2** `toLowerCase(ROOT/de_DE/fr_FR/nl_NL/pt_BR)` of 80k random strings rich in Σ, Greek,
  cased/uncased neighbours, punctuation, digits, supplementary characters, combining marks; plus
  `gen_sigma_inputs.py` inputs.
- **S3** `Float.parseFloat`: decimal halfway cases, subnormals, overflow to Infinity, hex
  forms, suffixes, whitespace/controls around; `Integer.parseInt` over all Nd digits and limits.
- **S4** `equalsIgnoreCase`: every pair within each case class over all code points, surrogate
  alignment cases, and seeded random pairs (done by `EqualsIgnoreCaseProbe.java`). *(Amended in
  plan 0013.)*
- **S5** exception message forms by forcing each situation in §6.

## 9. Existing froe tests/fixtures

- `crates/froe/tests/fixtures/lucene-custom-analysis/lower-case-sigma.vectors.txt`
- `crates/froe/tests/fixtures/lucene-language/stemmers/data.z` (locale lower-casing, Dutch
  exception) via `language/stemmers/vectors.rs`
- `crates/froe/tests/fixtures/lucene-custom-analysis/analyzers-legacy.*`, `case-folding.*`,
  `construction.*` (argument parsing errors), and the families using `jdk_character.rs`
- unit tests in `language/hunspell/text.rs` and `java/casing/tests.rs` (WP8; the R27 files
  `language/stemmers/jvm.rs` and `custom/analyzers/legacy/lower_case.rs` and their tests were
  deleted, and no test reads `lower-case-sigma.vectors.txt` since — a clean-room harness is
  outstanding)

## 10. Acceptance criteria

All fixtures pass; S2–S5 differential runs show zero diffs; `Character` tables come from the
kept dumps or Unicode 15.0 files; no code transliterated from `ConditionalSpecialCasing`,
`StringUTF16`, `Integer`, `FloatingDecimal`.
