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
| Break iterator | JDK 21.0.10 | see [`spec-java-breakiterator.md`](../clean-room/spec-java-breakiterator.md) |

What the image's JVM itself reports (`ThaiJudge`, recorded in the header of
`boundaries.tsv`): `BreakIterator.getWordInstance(new Locale("th"))` is a
`sun.text.DictionaryBasedBreakIterator`; `jdk.localedata` is present;
`ThaiWordFilter.DBBI_AVAILABLE` is true; `CharArrayIterator.HAS_BUGGY_BREAKITERATORS`
is false, so the word iterator's `jreBugWorkaround` is the identity.

## 2. Embedded data

Withdrawn in the clean-room close-out: see [`spec-java-breakiterator.md`](../clean-room/spec-java-breakiterator.md).

## 3. The break iterator

Withdrawn in the clean-room close-out: see [`spec-java-breakiterator.md`](../clean-room/spec-java-breakiterator.md).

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

Withdrawn in the clean-room close-out: see [`spec-java-breakiterator.md`](../clean-room/spec-java-breakiterator.md).
