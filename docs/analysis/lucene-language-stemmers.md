# Lucene 4.7.2 light, minimal and algorithmic stemmers

Part of the language-analysis port
(`crates/froe/src/index/lucene/analysis/language/`). This group lives in
`language/stemmers/` and answers `language::build` for twenty-seven SPI
names. It also carries the deprecated `FrenchStemFilter` and
`DutchStemFilter`, which no factory registers but which the French and
Dutch analyzers use before `LUCENE_31`.

## Versions and sources

* The image's `oak-lucene-1.90.0.jar` embeds `lucene-analyzers-common`
  4.7.2; its `META-INF/services/…TokenFilterFactory` registers every
  factory below. Ported from `lucene-analyzers-common-4.7.2-sources.jar`
  (paths below are relative to `org/apache/lucene/analysis/`), with the
  RSLP rules files `pt/portuguese.rslp` and `gl/galician.rslp` bundled
  through `language::resources::bundled`.
* Character behaviour is the image JVM's (Temurin 21.0.10). The tables in
  `stemmers/data/` were dumped inside the image by
  `tests/fixtures/lucene-language/stemmers/StemmersJudge.java` (whose
  `tables` and `breaks` modes were removed after the WP8 review):
  `jvm-characters.tsv` holds `Character.isLetter(char)`,
  `Character.isUpperCase(char)` and `ConditionalSpecialCasing.isCased(int)`;
  `jvm-word-breaks.tsv` holds the word `BreakIterator`'s state tables and
  code point categories. `Character.toLowerCase(int)` is the existing
  `analysis/unicode/lower_case.rs` table.
  *(Superseded in WP8, 2026-12-10: the word iterator and final-sigma lower-casing are the clean-room `crates/froe/src/java/break_iterator/` (rules in `word-break.txt`, the Thai word list in `thai-words.txt`) and `java/casing.rs`; the stemmers call them through `language/stemmers/jdk_text.rs`. The files named below were deleted.)*

## What is ported

| SPI name | Java | Arguments |
|---|---|---|
| `arabicstem` | `ar/ArabicStemmer` | |
| `bulgarianstem` | `bg/BulgarianStemmer` | |
| `brazilianstem` | `br/BrazilianStemmer` (string stemmer) | |
| `czechstem` | `cz/CzechStemmer` | |
| `germanlightstem` | `de/GermanLightStemmer` | |
| `germanminimalstem` | `de/GermanMinimalStemmer` | |
| `germanstem` | `de/GermanStemmer` (string stemmer) | |
| `greekstem` | `el/GreekStemmer` | |
| `spanishlightstem` | `es/SpanishLightStemmer` | |
| `finnishlightstem` | `fi/FinnishLightStemmer` | |
| `frenchlightstem` | `fr/FrenchLightStemmer` | |
| `frenchminimalstem` | `fr/FrenchMinimalStemmer` | |
| `galicianminimalstem` | `gl/GalicianMinimalStemmer` (RSLP `Plural`) | |
| `galicianstem` | `gl/GalicianStemmer` (RSLP) | |
| `hindistem` | `hi/HindiStemmer` | |
| `hungarianlightstem` | `hu/HungarianLightStemmer` | |
| `indonesianstem` | `id/IndonesianStemmer` | `stemDerivational` (`Boolean.parseBoolean`, default `true`) |
| `italianlightstem` | `it/ItalianLightStemmer` | |
| `latvianstem` | `lv/LatvianStemmer` | |
| `norwegianlightstem` | `no/NorwegianLightStemmer` | `variant`: absent or `nb` Bokmål, `nn` Nynorsk, `no` both; else `invalid variant: X` (checked before unknown arguments) |
| `norwegianminimalstem` | `no/NorwegianMinimalStemmer` | `variant`, as above |
| `portugueselightstem` | `pt/PortugueseLightStemmer` | |
| `portugueseminimalstem` | `pt/PortugueseMinimalStemmer` (RSLP `Plural`) | |
| `portuguesestem` | `pt/PortugueseStemmer` (RSLP) | |
| `russianlightstem` | `ru/RussianLightStemmer` | |
| `soranistem` | `ckb/SoraniStemmer` | |
| `swedishlightstem` | `sv/SwedishLightStemmer` | |

Every factory refuses leftover arguments with `Unknown parameters: {…}`
and needs no `luceneMatchVersion`. Also ported: `pt/RSLPStemmerBase`,
`util/StemmerUtil` (as `stemmers/buffer.rs`), `fr/FrenchStemmer` with
`FrenchStemFilter`, and `nl/DutchStemmer` with `DutchStemFilter` and
`DutchAnalyzer.DEFAULT_STEM_DICT`.

### For the language analyzers

`stemmers::stem_filter(Stemmer)` builds the filter for one
`stemmers::Stemmer` — one variant per stemmer above, plus `French` and
`Dutch { dictionary }` for the deprecated filters;
`stemmers::dutch_default_dictionary()` is `DEFAULT_STEM_DICT`, and
`stemmers::NorwegianVariant` carries the Norwegian flags
(`NorwegianVariant::BOKMAAL` is the analyzers' default). All are
`pub(crate)`.

## Semantics worth knowing

* **Keywords.** Every filter leaves a token whose `KeywordAttribute` is
  set alone, and touches only the term of the others: positions, offsets,
  types, flags, payloads and stops pass through.
* **Buffer stemmers.** Lucene's `stem(char[] s, int len)` rewrites the
  buffer in place and answers a length; the units past the length stay
  in the buffer, and stemmers read them. The Greek rules "add back" a
  suffix by growing the length over units they cut; the Latvian
  `-u` genitive test reads the unit just removed and the `kš → kst` rule
  writes it. The ports keep the `(s: &mut [u16], len) -> usize` shape and
  the filter truncates afterwards.
* **RSLP.** The Portuguese and Galician filters stem into a buffer one
  unit longer than the term (`resizeBuffer(len + 1)`), since a
  replacement can outgrow its suffix. The rules are parsed once, as
  `RSLPStemmerBase.parse` parses them; a step with minimum 0 takes the
  smallest `rule.min + suffix.length`. Type-0 steps' exceptions are
  suffixes, type-1 steps' are whole words. The Galician stemmer repeats
  `Augmentative` until it no longer changes the word and always runs
  `Vowel`; the Portuguese one runs `Verb` only when `Noun` changed
  nothing, and `Vowel` only when neither did.
* **Greek quirks kept.** In rule 0 only `-σκαγιου` requires a length over
  six; in rule 8 `len > 7 && a || b || c` binds the length test to the
  first suffix only (likewise for the 6- and 5-unit groups); rule 21, the
  long list, runs only when no earlier rule changed the length.
* **Brazilian quirks kept.** CT is lower-cased (`pt_BR`), unaccented and
  trimmed of one leading and one trailing punctuation mark; a CT outside
  3–29 units leaves the term as it was, and one with a non-letter comes
  back as CT. R1, R2 and RV are computed once. The `-logias` rule
  discards its replacement but reports a change; step 2's `-ira` rule
  removes `-ava`; `-areis` and `-iu` are listed twice.
* **German string stemmer.** Lower-cases (`de_DE`) first; a term with a
  non-letter comes back lower-cased. `substCount =+ 2` assigns two.
* **French string stemmer.** Stems only an all-letter term whose only
  upper-case letter, if any, is its first; it leaves the `U`, `I`, `Y`
  vowel marks in the result, as Java does.
* **Dutch string stemmer.** Lower-cases (`nl_NL`), then checks letters,
  then the stem dictionary (exact match on the lower-cased term), then
  stems; the region-1 `heden` rewrite is a `replaceAll` within R1.
* **Lower-casing.** `String.toLowerCase(Locale)` for `de_DE`, `fr_FR`,
  `nl_NL` and `pt_BR` is `Character.toLowerCase(int)` per code point,
  except `İ` → `i` + U+0307 and `Σ` → `ς` when final-cased. Final-cased
  means a cased code point between the sigma and the previous word
  boundary and none before the next, the boundaries being what the JVM's
  `sun.text.RuleBasedBreakIterator` answers. That iterator is stateful
  (`following` resynchronises backwards and caches its last break) and
  can be asked about offsets inside surrogate pairs, so
  `stemmers/word_breaks.rs` ported the iterator itself over the dumped
  tables rather than a segmentation (since WP8:
  `crate::java::break_iterator`, see above).
* **Letters.** `Character.isLetter(char)` is per UTF-16 unit, so a
  surrogate is never a letter: a term with an astral character is not
  stemmable by the string stemmers.

## Exceptions

* `DutchStemmer` throws `StringIndexOutOfBoundsException` (`Index 0 out
  of bounds for length 0`) on an empty term that is not a keyword
  (`storeYandI` reads its first unit), which ends the stream in Java.
  The filter does the same: the terms before it stand and the stream
  carries the exception (`TermStream.failure`,
  `lucene-language-analysis.md` §3.1). The vectors record the tokens
  before the exception and the exception; the replay compares both. No
  other stemmer of the group throws on any vector or full list.

## Verification

`tests/fixtures/lucene-language/stemmers/` (see its README): 56 220 cases
committed — each factory over a sample of Lucene's own test data, stop
words, words generated from the stemmer's literals and fuzzed streams;
the Indonesian and Norwegian argument variants; configuration cases; the
deprecated filters; locale lower-casing; and the RSLP parse. The full
test data lists, Snowball vocabularies and 80 000 random lower-casing
strings (738 708 cases) were replayed locally and all agreed.
