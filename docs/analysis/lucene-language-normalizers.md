# Lucene 4.7.2 language normalizers, lower-casers, elision and CJK filters

Part of the language-analysis port
(`crates/froe/src/index/lucene/analysis/language/`). This group lives in
`language/normalizers/` and answers `language::build` for fifteen SPI
names, plus the Persian char filter the Persian analyzer needs.

## Versions and sources

* The image's `oak-lucene-1.90.0.jar` embeds `lucene-analyzers-common`
  4.7.2; its `META-INF/services/…TokenFilterFactory` registers every
  factory below. Ported from `lucene-analyzers-common-4.7.2-sources.jar`
  (the same release; paths below are relative to
  `org/apache/lucene/analysis/`).
* Character behaviour is the image JVM's (Temurin 21.0.10):
  `Character.toLowerCase(int)` from the existing
  `analysis/unicode/lower_case.rs` table, and `Character.getType` for the
  five categories read here (`Lu`, `Ll`, `Lo`, `Mn`, `Cf`) from
  `normalizers/categories.rs`, generated from
  `tests/fixtures/lucene-language/normalizers/jvm-categories.txt`, which
  `JvmCategories.java` printed inside the image (its sha256 is in the
  generated file's header).

## What is ported

| SPI name | Java | Notes |
|---|---|---|
| `arabicnormalization` | `ar/ArabicNormalizer` | alef forms → alef, ى → ي, ة → ه; tatweel and harakat deleted |
| `persiannormalization` | `fa/PersianNormalizer` | ی ے → ي, ک → ك, ۀ ہ → ه; hamza above deleted |
| `soraninormalization` | `ckb/SoraniNormalizer` | incl. heh+ZWNJ → ە, final heh → ە, initial reh → ڕ, every `FORMAT` **unit** deleted (`getType(char)`) |
| `hindinormalization` | `hi/HindiNormalizer` | the only filter here that skips keywords |
| `indicnormalization` | `in/IndicNormalizer` | composes within one of nine 128-unit script blocks (`UnicodeBlock.of` is only ever compared among these) |
| `germannormalization` | `de/GermanNormalizationFilter` | the three-state machine; `ß` → `ss` |
| `scandinavianfolding` | `miscellaneous/ScandinavianFoldingFilter` | |
| `scandinaviannormalization` | `miscellaneous/ScandinavianNormalizationFilter` | |
| `greeklowercase` | `el/GreekLowerCaseFilter` | requires `luceneMatchVersion`; per code point from `LUCENE_31`, per `char` before |
| `irishlowercase` | `ga/IrishLowerCaseFilter` | `n`/`t` + upper vowel gains a hyphen; lower-cases per `char` |
| `turkishlowercase` | `tr/TurkishLowerCaseFilter` | dotted/dotless I through `NON_SPACING_MARK` runs |
| `elision` | `util/ElisionFilter(Factory)` | `articles` (word files, `getWordSet` rules, `assureMatchVersion`), `ignoreCase`; default `FrenchAnalyzer.DEFAULT_ARTICLES` (case-insensitive) |
| `cjkwidth` | `cjk/CJKWidthFilter` | full-width ASCII, half-width katakana, voiced-mark folding |
| `cjkbigram` | `cjk/CJKBigramFilter(Factory)` | `han`, `hiragana`, `katakana`, `hangul`, `outputUnigrams` |
| `chinese` | `cn/ChineseFilter` | stop words and first-unit letter categories |

Char filter: `fa/PersianCharFilter` (`normalizers::arabic::persian_char_filter`),
ZWNJ → space with identity offset correction. Of the image's four
`CharFilterFactory` entries it is the only language-specific one;
`htmlstrip`, `mapping` and `patternreplace` are generic and not here. Its
factory (`persian`, no parameters) belongs to the char-filter registry.

## Semantics worth knowing

* **Per-term filters** ([`TermRewriter`]) change the term text alone —
  positions, offsets, types, keywords and the per-term `stop` pass
  through.
* **CJK bigrams** are evaluated in Lucene's pull order, state for state:
  the buffer of code points and offsets, `loneState` put-back,
  `ngramState` alternation with unigrams, the "offsets do not span the
  text" fallback, the >64 compaction. Emitted n-grams carry
  `clearAttributes()` defaults (increment 1, length 1, not a keyword, no
  flags or payload) except bigrams with `outputUnigrams` (increment 0,
  length 2); their `stop` is the source's state after the lookahead
  Lucene had done when emitting them. Types are matched by value; Lucene
  matches by identity, which coincides because every type a tokenizer in
  the image sets is an interned literal.
* **Chinese filter** drops tokens without moving any increment to the
  next one, and reads `buffer[0]` even of an empty term: the filter keeps
  the first unit of the last non-empty term it was given, across streams
  (`0` initially), as Lucene's reused attribute does.
* **Elision with an empty file list** (`articles=","`): Lucene builds the
  filter with a null set and throws `NullPointerException` on the first
  term containing an apostrophe, keyword or not; froe builds it too and
  fails the stream there (`TermStream.failure`, with the JVM's message;
  `lucene-language-analysis.md` §3.1). The vectors under
  `tests/fixtures/lucene-language/failures/` check it alone and with
  `cjkbigram` and `thaiword` after and before it.

## For the language analyzers

`pub(crate)` constructors in `normalizers/mod.rs`: `arabic_normalization`,
`persian_normalization`, `sorani_normalization`, `hindi_normalization`,
`indic_normalization`, `german_normalization`, `scandinavian_folding`,
`scandinavian_normalization`, `greek_lower_case(MatchVersion)`,
`irish_lower_case`, `turkish_lower_case`, `elision(Option<TermSet>)` with
`french_default_articles()`, `cjk_width`, `cjk_bigram(Scripts, Unigrams)`
(`Scripts::ALL` is the analyzers' default) and `chinese`.

## Verification

Vectors from the image's own classes (`NormalizersJudge.java`; inputs
from `gen_normalizers.py`, see the fixture README):

* committed, `tests/fixtures/lucene-language/normalizers/`: 65 jobs,
  7,626 streams, 48,246 tokens (3.1 MB) — every factory, all sixteen CJK
  flag sets with and without unigrams, eleven refusals, factory-name case
  folding (including the Kelvin sign), the Persian char filter;
  `tests/lucene_language/normalizers.rs` and the module's unit tests
  replay them — all agree;
* local only: every BMP unit and a stride of astral code points through
  every per-term filter, plus larger random sets — 180,856 streams,
  1,996,425 tokens; all agree.

## Limits

* Refusal **messages** are froe's (`BuildError`), not byte-equal to
  Lucene's wrapped SPI exceptions; refusal itself is matched.
* `Integer`/version parsing follow `language::args`/`version`.
