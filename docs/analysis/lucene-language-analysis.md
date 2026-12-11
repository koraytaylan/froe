# Lucene 4.7.2 language analysis

What an index definition's `analyzers` node can ask of Lucene's language
support, and how froe reproduces it. This is the overview and the
contract; each group of filters has its own specification:

| Group | Specification | SPI names |
|---|---|---|
| Snowball | [`lucene-language-snowball.md`](lucene-language-snowball.md) | `snowballporter` (23 stemmers) |
| English | [`lucene-language-english.md`](lucene-language-english.md) | `porterstem`, `kstem`, `englishminimalstem`, `englishpossessive` |
| Hunspell | [`lucene-language-hunspell.md`](lucene-language-hunspell.md) | `hunspellstem` |
| Stemmers | [`lucene-language-stemmers.md`](lucene-language-stemmers.md) | 27 light, minimal, RSLP and algorithmic stemmers |
| Normalizers | [`lucene-language-normalizers.md`](lucene-language-normalizers.md) | 15 normalizers, lower-casers, `elision`, `cjkwidth`, `cjkbigram`, `chinese` |
| Thai | [`lucene-language-thai.md`](lucene-language-thai.md) | `thaiword` |

The code is `crates/froe/src/index/lucene/analysis/language/`; the
vectors and their judge are `crates/froe/tests/fixtures/lucene-language/`.

## 1. Provenance

* The image: `docker.io/apache/sling@sha256:8722cd66…8cc9` (`apache/sling:14`).
  Its `oak-lucene-1.90.0.jar` (sha256 `af1a5dbf…08da`) embeds
  `lucene-core` and `lucene-analyzers-common` 4.7.2. It embeds **no**
  other analysis module — no `kuromoji`, `smartcn`, `stempel`, `icu`,
  `phonetic` or `morfologik` — so the language set is exactly what
  `analyzers-common`'s `META-INF/services` registers.
* The sources read: `lucene-analyzers-common-4.7.2-sources.jar` (sha256
  `a2a1e672…fc2d`, the artifact `lucene-oak-analysis.md` §0.2 pins) and
  the release's `lucene-4.7.2-src.tgz` (sha1
  `47ee3825d8c0e0c67f7e17d84c9e8f8a896ccf7b`) for its test data.
* The class-path resources (stop files, RSLP rules) are the image jar's
  entries as `custom/data/classpath/` carries them (the crate's one copy;
  `resources::classpath` reads it), identical to the sources jar's.
* Oak: `NodeStateAnalyzerFactory` (oak-lucene 1.90.0), which builds a
  composed chain through `TokenFilterFactory.forName(name, args)` and
  `inform(NodeStateResourceLoader)`, or an analyzer by class through its
  `(Version)` or `(Version, CharArraySet)` constructor.

## 2. The factory contract (`language::build`)

`build(name, FactoryArguments, &dyn ResourceLoader)` is
`forName(name, args)` followed by `inform(loader)`:

* **Name**: compared as `AnalysisSPILoader` does — the class's simple
  name minus `TokenFilterFactory`/`FilterFactory`, lower-cased; the
  lookup lower-cases the given name (`build` lower-cases per code point
  through the JVM table, so the Kelvin sign folds as Java folds it).
  A name this module does not carry answers `BuildError::UnknownFactory`
  so the caller can try its other registries; `factory_names()` lists
  the 49 it carries.
* **Arguments**: `FactoryArguments` is `AbstractAnalysisFactory`'s map:
  `luceneMatchVersion` parsed by `Version.parseLeniently` and `class`
  consumed up front, every getter removing what it reads, and the
  constructor's final `Unknown parameters` refusal. Oak always supplies
  `luceneMatchVersion` (the node's, else `LUCENE_47`) and drops
  binary, array and hidden properties, `name`, `class` and
  `jcr:primaryType` before the map reaches the factory.
* **Resources**: `ResourceLoader::open(name)` — Oak's loader reads a
  child node's binary first and falls back to the class path;
  `resources::classpath` is that class path, by full name.
  Word files are read as `getWordSet` / `getSnowballWordSet` read them
  (`words.rs`): strict UTF-8, `BufferedReader.readLine` terminators,
  `String.trim`, the leading BOM, `#` and `|` comments.
* **Refusals**: wherever Lucene throws at build time froe answers
  `BuildError::Configuration` (or `MissingResource`). The *fact* of a
  refusal is exact; the message text follows Lucene's where the group
  says so, and is froe's own elsewhere (`Unknown parameters` prints the
  leftover map sorted, Java prints it in `HashMap` order).

## 3. The stream contract

A filter is `LanguageFilter::filter(TermStream) -> TermStream`, Lucene's
pull model evaluated eagerly:

* `Term.term` is UTF-16, so a stemmer that splits a surrogate pair leaves
  the lone half for the next filter, as Lucene's `char[]` does.
* Every attribute the language filters read or write is carried:
  increment, position length, offsets, type, keyword, flags, payload.
* `Term.stop` is the end state the stream would report if its consumer
  stopped pulling just after that term. The token-count cap stops early
  (`lucene-oak-analysis.md` §7), and a filter that looks ahead (CJK
  bigrams, Thai splitting) or removes tokens decides what that state is.
* `TermStream.end` is `end()` after the last term, including what a
  filtering filter adds for trailing removed positions.
* `TermStream.failure` is set when the stream throws: the pull after the
  last of `terms` throws that `JavaException` (class and `getMessage()`,
  as the image's JVM words it) instead of returning `false`, and `end` is
  meaningless. A filter that throws on term *i* keeps the terms before it
  (`TermStream::fail_at`). Downstream filters pass the failure on at the
  point they pull past their input: a filter that buffers loses what it
  holds then (`CJKBigramFilter` drops its pending unigram or bigram), one
  that has already ended its stream (`ThaiWordFilter`'s early end) never
  sees it, and a consumer that stops early (a term's `stop`) never pulls
  it.

One filter instance serves every stream it is applied to, as Oak reuses
an analyzer's components: where Java carries state from one term to the
next (Snowball fields, Hunspell's buffer, the Chinese filter's leftover
character) the group's specification says how far froe follows it.

### 3.1 Which filters throw, and what Oak 1.90 does then

The filters of this half that throw on some term:

| Filter | Term | Exception |
|---|---|---|
| `elision` whose `articles` names no file (`","`) — the factory's set is null | the first term holding `'` or `’`, keyword or not | `java.lang.NullPointerException`: `Cannot invoke "org.apache.lucene.analysis.util.CharArraySet.contains(char[], int, int)" because "this.articles" is null` |
| the deprecated `DutchStemFilter` (`DutchAnalyzer` before `LUCENE_31`) | an empty term that is not a keyword | `java.lang.StringIndexOutOfBoundsException`: `Index 0 out of bounds for length 0` |
| Snowball | none found | `IllegalArgumentException` `faulty slice operation: bra=…,ket=…,limit=…` is mapped; see the Snowball specification |

No tokenizer emits an empty term, so the Dutch case needs a filter before
it that empties one. Every other filter of the half was checked against
the image for its whole vector set without an exception.

In Oak 1.90 the exception leaves `TokenStream.incrementToken` inside
`IndexWriter.updateDocument` (Lucene 4.7.2, `oak-lucene`'s embedded
copy):

* `DocInverterPerField` closes the stream and rethrows; the failure is
  not an aborting one (only `consumer.add` sets `aborting`), so
  `DocumentsWriterPerThread.updateDocument` marks the half-indexed
  document deleted and rethrows **before** `finishDocument(delTerm)`:
  the delete of the path's previous document is never applied. The
  postings already written for the earlier tokens stay in the segment
  under the deleted document. `IndexWriter.updateDocument` rethrows.
* `FulltextIndexEditor.addOrUpdate` catches `IOException` (into
  `CommitFailedException` `OakFulltext0003`, also reported to the
  corrupt-index handler) and `IllegalArgumentException` (a `WARN`
  `Failed to index the node [path]`, and the node keeps its old document
  or, if new, none — the commit goes on). Neither
  `NullPointerException` nor `StringIndexOutOfBoundsException` is
  caught: it leaves the editor.
* On the **async** lane (a definition with `async = "async"`)
  `AsyncIndexUpdate` catches it as a failed run (`indexStats.failed`, `WARN` `[async] The index update failed`, then
  `still failing` at intervals): nothing of that cycle is merged, the
  checkpoint does not advance, and the next cycle retries — and fails
  again — at the same change, so the lane stays stuck until the content
  or the definition changes.
* On a **synchronous** index (no `async`) the editor runs in the commit
  hook, and the commit itself fails with the exception.
* On the **hybrid** lanes (`nrt`, `sync`) the editor only collects
  documents; `DocumentQueue.processDocs` analyses them after the commit,
  logs `WARN` `Error occurred while indexing index [path]`, and skips the
  rest of that index's batch; the commit stands. The async lane still
  meets the document as above.

An integrator therefore treats a `failure` as the document's failure, in
the lane-specific way above, and does not index the tokens before it.

## 4. The language analyzers (`language::analyzers`)

`analyzer(class_name, match_version, stopwords)` builds what
`createAnalyzerViaReflection` builds for the 32 language classes with a
`(Version)` constructor: Arabic, Armenian, Basque, Brazilian, Bulgarian,
Catalan, CJK, Czech, Danish, Dutch, English, Finnish, French, Galician,
German, Greek, Hindi, Hungarian, Indonesian, Irish, Italian, Latvian,
Norwegian, Persian, Portuguese, Romanian, Russian, Sorani, Spanish,
Swedish, Thai, Turkish.

* `ChineseAnalyzer` and `SnowballAnalyzer` have no `(Version)`
  constructor, so Oak's reflection throws `NoSuchMethodException`:
  `AnalyzerError::NoVersionConstructor`.
* `stopwords` is the definition's `stopwords` blob. Oak passes it only to
  a `StopwordAnalyzerBase` subclass (`takes_stopwords`; `DutchAnalyzer`
  is not one), reading it with `new InputStreamReader(blob, UTF_8)` —
  malformed input **replaced**, unlike the factories' strict readers —
  and `WordlistLoader.getWordSet(reader, matchVersion)`: lines trimmed,
  no comment syntax, a blank line contributing the empty word, a BOM kept
  as part of the first word.
* Each chain is the class's `createComponents`, branch for branch over
  the version (`analyzers/chains.rs`), with the default stop set read
  the way that class reads it (`analyzers/stop_sets.rs`): `#`-commented
  `stopwords.txt` for most, the same without comments for Sorani,
  Galician and Latvian, `getSnowballWordSet` for the Snowball
  `*_stop.txt` files, and the literal pre-3.1 lists of German, French and
  Russian and `StopAnalyzer.ENGLISH_STOP_WORDS_SET`.
* The stem-exclusion sets the three-argument constructors take are
  always empty under Oak, so `SetKeywordMarkerFilter` never appears.
* Language steps are built through `build` with the arguments that make
  the factory create the filter the analyzer constructs; the article sets
  of Catalan, Irish and Italian are served to `elision` as a resource with
  `ignoreCase=true`. `StopFilter` (both position-increment modes — Irish
  turns them off before `LUCENE_44`), `LowerCaseFilter`, `StandardFilter`
  (the classic clean-up before `LUCENE_31`) and Dutch's
  `StemmerOverrideFilter` are in `analyzers/core_filters.rs`.

`LanguageAnalyzer::tokens(text)` runs a whole chain when its tokenizer is
`StandardTokenizer` at `LUCENE_47` or later — the grammar this crate
carries. For older versions `StandardTokenizer` switches grammar
(`StandardTokenizerImpl40`, `…34`, `…31`, classic), and a few chains use
`ArabicLetterTokenizer`, `RussianLetterTokenizer`, `IndicTokenizer` or
`CJKTokenizer`; `tokens` answers `TokenizerUnavailable` there and the
integrator runs that tokenizer (generic half) and hands its stream to
`LanguageAnalyzer::filter`. `applies_persian_char_filter` says whether
the text goes through `PersianCharFilter` first.

## 5. Verification

`LanguageJudge.java` (in the fixture directory, with its README) runs
the image's own classes, offline, in the image's Temurin 21 JVM: a
filter job builds the factory exactly as Oak does and replays preset
token streams (with keyword flags and types), an analyzer job builds the
class as Oak's reflection does. The groups add their own judges where
they need raw access (Thai boundaries, JVM tables, char filters). The
vectors are committed whole but bundled per directory into a zlib
`data.z` (27 MB of vectors in 5 MB; `compact.py` packs and unpacks them,
the fixture README has the layout).

| Group | Committed streams | Also verified locally |
|---|---|---|
| Snowball | 40,799 | all 690,604 official vocabulary words |
| English | ~19,000 | full Porter, KStem and minimal word lists |
| Hunspell | 158 jobs | 400 more synthetic dictionaries |
| Stemmers | 56,220 | 738,708 cases (every Lucene test-data list) |
| Normalizers | 7,626 | 180,856 streams incl. every BMP unit |
| Thai | 9,140 boundary cases + factory streams | 150,000 texts, every dictionary word |
| Analyzers | 292 jobs: 32 classes × (`LUCENE_47`, `LUCENE_CURRENT`, a definition stop blob, 6 older versions), malformed blob, refusals | — |
| Mid-stream exceptions | 6 jobs (`failures/`): `elision` over a null set alone and chained with `cjkbigram` and `thaiword`; the Dutch cases are in the stemmers' vectors | 7,678,827 Snowball stems without an exception |

The analyzer vectors at older versions are replayed by
`analyzers/version_tests.rs` through the 4.7 grammar over plain words
— text every grammar splits alike — so every version branch of the
chains is checked; before `LUCENE_31` the type column is not compared
(the classic grammar types Thai and CJK words `<ALPHANUM>`) and inputs
with combining marks are skipped (the classic grammar splits at them).

## 6. Integration with the custom analyzers

`custom` (`lucene-custom-analysis.md`) is what Oak's `analyzers` node
reaches. Its SPI registry builds every factory of this half's 39 names
that the bundle registers through `custom/filters/language_filters.rs`:
the constructor's argument checks and refusals in Lucene's order and with
`custom`'s exact messages, `inform`'s class and resource loading through
Oak's loader, then `build` over the bytes read, and the filter run one
input token at a time inside the pull chain (every filter of the 39 maps a
token to one or more tokens without looking ahead). A `TermStream::failure`
becomes `custom`'s `AnalysisError::Java` with the class and message, so the
integrator sees mid-stream exceptions (§3.1) as `AnalysisFailure`s.
The `class` form uses `custom`'s recipes, which build these filters
through the same registry, rather than `analyzers::analyzer` — they also
carry the older versions' tokenizers. This half's own duplicates of
filters `custom` ports (`elision`, `cjkbigram`, `cjkwidth`, `chinese`, the
lower-casers, `englishpossessive`, `scandinavianfolding`, `thaiword`) and
`analyzers` stay for this half's vectors; `custom`'s are the ones Oak's
definitions reach.

## 7. Limits

* **Not in this half**: tokenizers and char filters other than
  `PersianCharFilter`, and the generic filters.
  `CollationKeyFilterFactory` is ported with the generic half
  ([`spec-java-collator.md`](../clean-room/spec-java-collator.md)).
* **State past a failure**: filters run eagerly, so a stateful filter
  *upstream* of one that throws (Snowball's fields, Hunspell's buffer
  capacity, the Chinese filter's leftover) has also processed the terms
  after the failing one, which Java never pulled. Only later streams
  through the same instance could notice.
* **Hunspell**: see its specification for the charsets and the
  term-buffer-dependent duplicate rule.
* Integer arguments are parsed over ASCII digits; `Integer.parseInt`
  also takes other Unicode decimal digits.
