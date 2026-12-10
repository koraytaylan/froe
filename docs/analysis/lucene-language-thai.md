# Lucene 4.7.2 `ThaiWordFilter` and the JDK's Thai word breaks

What an Oak index definition gets from the token filter factory `thaiword`
(and from `ThaiAnalyzer`, which builds the same filter): Thai tokens split
into words by the **running JVM's** `BreakIterator`. froe's filter is
`crates/froe/src/index/lucene/analysis/language/thai/`; the break iterator
it runs is the crate's one port of the JDK's,
`crates/froe/src/index/lucene/analysis/custom/filters/thai/`
(`ThaiWordBreaker`, shared with the pull-model `ThaiWordFilter` of
[`lucene-thai-word-filter.md`](lucene-thai-word-filter.md)); the vectors are
`crates/froe/tests/fixtures/lucene-language/thai/`.

## 1. Versions and sources

| Piece | Version | Source read |
|---|---|---|
| `ThaiWordFilter`, `ThaiWordFilterFactory`, `CharArrayIterator` | Lucene 4.7.2, embedded in the image's `oak-lucene-1.90.0.jar` | `lucene-analyzers-common-4.7.2-sources.jar`: `org/apache/lucene/analysis/th/ThaiWordFilter.java`, `…/th/ThaiWordFilterFactory.java`, `…/util/CharArrayIterator.java` |
| JVM | Temurin 21.0.10+7 (`/opt/java/openjdk` in `docker.io/apache/sling@sha256:8722cd66…`) | `java -version` in the image |
| Break iterator | OpenJDK `jdk-21.0.10+7` (openjdk/jdk21u tag) | `src/java.base/share/classes/sun/text/RuleBasedBreakIterator.java`, `DictionaryBasedBreakIterator.java`, `BreakDictionary.java`, `CompactByteArray.java`, `SupplementaryCharacterData.java`; `sun/util/locale/provider/BreakIteratorProviderImpl.java`; `src/jdk.localedata/share/classes/sun/text/resources/ext/BreakIteratorInfo_th.java` |

What the image's JVM itself reports (`ThaiJudge`, recorded in the header of
`boundaries.tsv`): `BreakIterator.getWordInstance(new Locale("th"))` is a
`sun.text.DictionaryBasedBreakIterator`; `jdk.localedata` is present;
`ThaiWordFilter.DBBI_AVAILABLE` is true; `CharArrayIterator.HAS_BUGGY_BREAKITERATORS`
is false, so the word iterator's `jreBugWorkaround` is the identity.

`BreakIteratorProviderImpl.getBreakInstance` always reads its resources
from the JRE adapter: for `th`, `BreakIteratorInfo_th` names the classes
(`DictionaryBasedBreakIterator` for words), the rule file
`WordBreakIteratorData_th` and the dictionary `thai_dict`.

## 2. Embedded data

*(Superseded in WP8, 2026-12-10: the word iterator and final-sigma lower-casing are the clean-room `crates/froe/src/java/break_iterator/` (rules in `word-break.txt`, the Thai word list in `thai-words.txt`) and `java/casing.rs`; the stemmers call them through `language/stemmers/jdk_text.rs`. The files named below were deleted.)* The word list was re-derived from `thai_dict` in the dirty room and is identical to the committed one (`docs/clean-room/provenance.md`, WP8).

`custom/data/jdk/thai/` holds the two files byte for byte as `jimage extract` takes
them from the image's `/opt/java/openjdk/lib/modules` (module
`jdk.localedata`, path `sun/text/resources/ext/`):

| File | Bytes | SHA-256 |
|---|---|---|
| `WordBreakIteratorData_th` | 19,652 | `c295e2797a3cb07074c9f84a5b59fccf7328ca595659f8cfa5be46226b97b710` |
| `thai_dict` | 308,377 | `c5129c3875aecbdf860005efb4a720d94eddbd19e5ea63bbc1f0d378a9482e7a` |

They are decoded once (`OnceLock`) exactly as `setupTables` /
`prepareCategoryFlags` and `setupDictionary` decode them — big-endian, with
the JDK's magic, version and length checks.

## 3. The break iterator (`custom/filters/thai/breaker.rs`, `tables.rs`, deleted in WP8)

This half once carried its own port (`language/thai/breaker.rs`); the
two ports were merged into `custom`'s, which also runs the base word rules
for `isBoundary` (final sigma, `lucene-custom-analysis.md` §4). It passes
this half's 9,140 boundary vectors (`thai/tests.rs`) and its factory and
analyzer streams unchanged.

Only `setText`, `next()` and `current()` are reached from the filter, so
only the forward machinery is ported; the backward state table is read past
but not kept.

* **Rule pass** (`RuleBasedBreakIterator.handleNext`): from the start state,
  each code point's category (BMP: `CompactByteArray`, 512 blocks of 128;
  above: the run table, `0xFF` meaning `IGNORE`) drives the state table,
  skipping `IGNORE`; lookahead states remember a tentative break and an end
  lookahead state commits it; the scan stops at the stop state or at
  `DONE`. The cursor is Lucene's `CharArrayIterator`: `DONE` is the `char`
  U+FFFF, so a real U+FFFF ends a scan as the end of text does; `getNext()`
  at the last character answers `DONE` without moving; surrogate pairs are
  combined only when well formed.
* **Dictionary pass** (`DictionaryBasedBreakIterator.handleNext`): the
  category lookup counts characters of dictionary categories (the rule
  file's additional data). If the rule pass crossed more than one and moved
  more than one unit, `divideUpDictionaryRange` splits the range by walking
  the dictionary trie with backtracking over possible word ends, blessing
  the farthest partial parse on failure and resuming one unit after it; the
  breaks are cached and returned one per `next()`. Two JDK details are kept:
  the trie state is not reset when the walk backs up, and blessing makes the
  current-breaks stack the *same object* as the best-breaks stack (an arena
  of stacks with two indices reproduces the aliasing).
* **Dictionary** (`BreakDictionary`): a character maps to a column, a state
  is a row; a cell is populated by the row's flag bits (or, for a negative
  flag index, by that single column); an unpopulated cell is state 0, -1
  ends a word, and column 0 is the end-of-word column.

## 4. The filter (`thai/mod.rs`)

`ThaiWordFilterFactory` requires `luceneMatchVersion` (`assureMatchVersion`)
and refuses any other argument. `ThaiWordFilter`, per token:

* A token whose term is empty or whose **first `char`** is outside the Thai
  block (U+0E00–U+0E7F, `Character.UnicodeBlock.THAI`) passes unchanged —
  keyword or not; the filter has no keyword check.
* Otherwise the term is broken and **every** segment is emitted (spaces,
  punctuation and non-Thai runs inside the term included). The first keeps
  the token's attributes, including its increment; each later one is a copy
  of the token (type, keyword, flags, payload, length) with the segment's
  text and increment 1 — or, before `LUCENE_31`, the token's own increment.
* Offsets: if `endOffset - startOffset` equals the term's length, a segment
  `[s, e)` gets `start + s .. start + e`; otherwise ("a synonym") every
  segment keeps the token's offsets.
* Before `LUCENE_31` the constructor wraps the input in a `LowerCaseFilter`,
  which at that version lower-cases per `char` (`Character.toLowerCase`),
  surrogates untouched — applied to every token.
* If the iterator answered `DONE` for a Thai token's first segment, the
  filter would end the whole stream (its `incrementToken` returns false);
  this cannot happen for a non-empty term but is kept.
* Every segment's `stop` is its token's: the filter pulls nothing from its
  input while it emits segments. `end()` passes through.

For `ThaiAnalyzer`: `ThaiWordFilter::new(match_version)` (`pub(crate)`) is
the filter it builds; its chain (StandardTokenizer, StandardFilter,
LowerCaseFilter from 3.1, this filter, StopFilter) belongs to the analyzers.

## 5. Verification

Committed vectors (all pass): 9,140 boundary vectors (66,012 breaks); the
factory over 400 preset streams at `LUCENE_47`, `LUCENE_31` and
`LUCENE_30` (5,196 tokens each), 30 streams at `LUCENE_CURRENT` and under
the name `ThaiWord`, and its two refusals; 400 explicit-offset streams at
`LUCENE_47` and `LUCENE_30` (5,367 tokens each). Locally, and not
committed for size: 150,000 further random texts and all 31,992 dictionary
words through the iterator, 1,500 streams per factory job and 800
explicit-offset streams — every vector matched. Generation and sampling:
the fixture directory's `README.md`.

## 6. Limits

* Only the forward iteration the filter uses is ported (`previous`,
  `following`, `preceding`, `isBoundary`, `last` are not reached).
* `DBBI_AVAILABLE` is a property of the JVM, true in the pinned image; froe
  treats it as true. A consumer on a JVM without `jdk.localedata` (where
  the factory throws `UnsupportedOperationException`) is not modelled.
* The JDK would throw on break positions that ran backwards (and loop on a
  rule pass that did not advance); no input of the vectors produced either
  (the judge caps iterations and none hit the cap). froe keeps the same
  shape: a backwards slice panics where Java throws.
