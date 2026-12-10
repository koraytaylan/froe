# Clean-room spec: `java.text.BreakIterator.getWordInstance` (Thai and base rules)

Target: Temurin 21.0.10 in the pinned image. Behavioural only; *(verify by probe)* marks
dirty-room knowledge to be re-established black-box.

## 1. Scope

Two distinct uses in froe:

| Consumer | Needs |
| --- | --- |
| Lucene 4.7.2 `ThaiWordFilter` (factory `thaiword`, and `ThaiAnalyzer`) — `custom/filters/thai/`, `language/thai/` | `getWordInstance(new Locale("th"))`, `setText(CharacterIterator)` over Lucene's `CharArrayIterator`, then repeated `next()` / `current()` from the start. Forward iteration only. Also `isBoundary(4)` on `"ภาษาไทย"` once (Lucene's `DBBI_AVAILABLE` probe; it is `true` in the image). |
| `String.toLowerCase(Locale)` final-sigma rule (see `spec-java-string-character.md` §3) for `ROOT`, `de_DE`, `fr_FR`, `nl_NL`, `pt_BR` — `crate::java::to_lower_case` (`java/casing.rs`), used by the stemmers (`language/stemmers/jdk_text.rs`), the legacy analyzers and Hunspell's root lower-casing | `getWordInstance(locale)` (all these locales use the same base word rules), `setText(String)`, `isBoundary(offset)` at arbitrary offsets **including offsets inside a surrogate pair**, called repeatedly on the same instance in the order the casing algorithm asks. |

Not needed: line/sentence/character instances, `previous`, `preceding`, `last`, any other locale.

**Important**: this is the JDK's *legacy* rule-based iterator, **not** UAX #29 and not ICU's
RBBI with CLDR rules. Unicode-segmentation crates (`unicode-segmentation`, `icu_segmenter`) do
not match it (examples in §3.4). No permissive crate is known to reproduce it.

## 2. Data

**Outcome (WP8, 2026-12-10).** The owner took path (1)+(2) below. The base and `th` rules
were re-learned black-box (`crates/froe/src/java/break_iterator/word-break.txt`); the dumped
`jvm-word-breaks.tsv` and the three JDK resources listed next were deleted. The word list is
`crates/froe/src/java/break_iterator/thai-words.txt` (licence `LICENSES/thai-dictionary.txt`);
the dirty-room analyst re-derived it from the image's `thai_dict` resource with an independent
decoder and found it identical (provenance.md, WP8). The rest of this section is the
pre-WP8 state, kept for the record.

Kept as data (dumped from the image) before WP8:

- `crates/froe/src/index/lucene/analysis/language/stemmers/data/jvm-word-breaks.tsv` — the base
  word iterator's per-code-point categories and transition tables, dumped by
  `tests/fixtures/lucene-language/stemmers/StemmersJudge.java`. Header lines record that
  `de-DE`, `fr-FR`, `nl-NL`, `pt-BR` all return `sun.text.RuleBasedBreakIterator` with one and
  the same checksum.
- `custom/data/jdk/WordBreakIteratorData`, `custom/data/jdk/thai/WordBreakIteratorData_th`,
  `custom/data/jdk/thai/thai_dict` — verbatim JDK runtime resources (see the inventory
  report: the first two are compiled from GPL+CE rule sources; `thai_dict` is a compiled form of
  the MIT-style-licensed Thai word list in `legal/jdk.localedata/thaidict.md`).

**Owner decision required.** Interpreting the binary resources requires knowledge of the
JDK's private file format and iteration engine, which this spec deliberately does not provide.
The clean-room implementer should instead build from:

1. a **Thai word list** (data): the dictionary's word set, produced in the dirty room as a plain
   UTF-8 list (froe's tests already enumerate "all 31,992 dictionary words"); its licence is
   the Thai dictionary licence (MIT-style, retain the notice);
2. the **behavioural rules below**, fitted and verified against black-box boundary dumps.

If the owner instead keeps the TSV tables, the implementer will need an interpretation of them
that cannot be given here without describing JDK internals — so the recommended path is (1)+(2).

## 3. Base word rules (all non-Thai locales used)

Observed on the image (`getWordInstance(Locale.ROOT)`, segments between consecutive `next()`
results):

```
"Hello, world! It's 3.14 and 1,000.5 e.g. U.S.A."
 [Hello][,][ ][world][!][ ][It's][ ][3.14][ ][and][ ][1,000.5][ ][e.g][.][ ][U.S.A][.]
"can't don't a'b a.b a:b a_b a-b"
 [can't][ ][don't][ ][a'b][ ][a.b][ ][a][:][b][ ][a_b][ ][a-b]
"日本語のテキスト カタカナ ひらがな漢字"
 [日本語][の][テキスト][ ][カタカナ][ ][ひらがな][漢字]
"x́y ­z a‍b"     [x́y][ ][­][z][ ][a‍b]
"abc123 123abc 1.2.3 $12.50 50% #tag @x"
 [abc123][ ][123abc][ ][1.2.3][ ][$12.50][ ][50%][ ][#][tag][ ][@][x]
"a\r\nb\n\nc d"            [a][\r\n][b][\n][\n][c][ ][d]   (CR LF apparently one segment; verify)
"😀😀 a😀b"                     [😀][😀][ ][a][😀][b]
"ภาษาไทยง่ายนิดเดียว hello"     [ภาษาไทยง่ายนิดเดียว][ ][hello]   (no dictionary in base rules)
```

### 3.1 Behavioural model to fit *(verify by probe)*

- Runs of letters/digits form one word, including letters joined with digits (`abc123`).
  Middle punctuation `'`, `.`, `_`, `-` between letters stays inside the word (but `:` does
  not); `.` and `,` between digits stay inside a number; a leading currency sign and a trailing
  `%` attach to a number. Hyphen `-` between letters is not a break in this data — verify the
  full set of "mid-word" and "mid-number" characters by an exhaustive two-sided probe
  (`"a" + c + "b"`, `"1" + c + "2"` for every BMP `c`).
- Each run of ideographs is one word; hiragana runs and katakana runs are separate words;
  kanji followed by hiragana break.
- Combining marks, ZWJ/ZWNJ and other format characters attach to the preceding character
  (no break before them), but a format character at a word start (e.g. U+00AD after a space)
  is its own segment.
- Whitespace runs: each space/line separator is a separate segment in the observed outputs
  (`[ ]`); verify whether runs of spaces merge.
- Every other punctuation/symbol character, including emoji (supplementary), is a segment by
  itself.
- Thai text has no internal breaks under the base rules.

The exact character classes must come from a black-box per-code-point classification:
for each code point `c`, record the boundaries of a fixed set of context strings
(`"a" c "a"`, `"1" c "1"`, `c c`, `" " c " "`, `"日" c "日"`, `"カ" c "カ"`, …); code points
with identical signatures form a class. Store the resulting class map as data (produced in the
dirty room — this is a black-box dump, "data, kept") and drive a segmenter written from the
behavioural rules.

### 3.2 `isBoundary(offset)` semantics needed by final sigma

The casing algorithm creates a fresh word instance over the whole string and calls
`isBoundary(i)` at decreasing offsets, then possibly at increasing offsets. Public Javadoc:
`isBoundary(offset)` returns true if the offset is a boundary; offsets outside `[0,len]`
throw `IllegalArgumentException`; `0` and `len` are boundaries. Observable JDK quirks that the
existing vectors pin *(verify by probe)*:

- `isBoundary(o)` is answered as "the first boundary after `o-1` equals `o`", so an offset
  **inside a surrogate pair** is answered by searching from the high surrogate, and is never a
  boundary unless the search lands exactly on it.
- Probed (WP8, `root-fuzz-seed-20261212.tsv.gz`, e.g. `isBoundary/root/392`): the first
  boundary after the *second* unit of a surrogate pair is the end of that pair, unless the pair
  starts the text or follows U+FFFF (then it is the next boundary of the walk from the start).
  So `isBoundary` is true at the end of every such pair even where `next()` does not stop
  (`"。\U000110BD\U00013430"`: `next()` gives 1, 5; `isBoundary` is true at 0, 1, 3, 5).
- No order dependence (probed, WP8): for the base iterator, `isBoundary` asked ascending,
  descending, or on fresh instances answers alike at every offset of the 10,000
  `root-fuzz` texts, so differential tests need not replay the casing algorithm's order.
- `U+FFFF` in the text reads as end-of-text for the iterator.

Lower-casing examples (root locale) pinned by
`tests/fixtures/lucene-custom-analysis/lower-case-sigma.vectors.txt` (input, `fr_FR` result,
`nl_NL` result, boundary offsets):

```
ΑΑ𝟎Σ  -> αα𝟎σ    boundaries 0,4,5   (a supplementary digit before Σ: not final)
ΑΣ𝟎ΑΒ -> ας𝟎αβ   boundaries 0,4,6
ΑΣ.Β  -> ασ.β    (mid-letter '.')       ΑΣ:Β -> ας:β   (':' breaks)
ΑΣ'Β  -> ασ'β    Α'Σ -> α'ς             ΑΣ́ -> ας́
```

### 3.3 Thai instance (`th`)

Rules as §3 with a `th` class map, plus a dictionary pass: a run of Thai characters that the
rules keep as one segment is subdivided into dictionary words *(verify by probe)*.

Probed (WP8, `th-fuzz-seed-20261212.tsv.gz`, `WordBreakProbe.java classes th`): the `th`
rules classify some non-Thai code points differently from the base rules: `_` and U+30FB act
like `!`; U+309D, U+309E and U+30FC–U+30FE act as letters; some supplementary marks act as
extenders. Also probed (`word-break-hand.tsv`, `next/th/40`): `next()` can answer the same
offset twice running (`"\u200d\u0e2f\u0e25\u0e30"` gives 2, 2, 4); `ฯลฯ` is one rule-level
token; `ฯ` and `ล` take part in the lookahead that decides where a dictionary run ends. The
`th` iterator's `isBoundary` differs from the walk from the start at a few offsets inside
`ฯลฯ` sequences (4 offsets in 20,000 texts); froe needs `th`'s `isBoundary` only at 4 in
`"ภาษาไทย"` and models the walk from the start.

```
"ภาษาไทยง่ายนิดเดียว hello" -> [ภาษา][ไทย][ง่าย][นิดเดียว][ ][hello]
```

Behaviour to establish and reproduce:

- Which characters count as "dictionary characters" (Thai letters, vowels, tone marks; probably
  not Thai digits or `ฯ`/`ๆ` — probe each of U+0E00–U+0E7F individually and within words).
- Segmentation chooses, left to right, a sequence of dictionary words covering the run; when
  several parses are possible the JDK prefers the parse that covers the most text with
  dictionary words, backtracking over shorter word ends; when no full parse exists it keeps
  the longest successful partial parse and restarts one character after it. Tie-breaking and the
  "restart" point must be fitted against the 9,140 boundary vectors and the extra 150,000
  random texts (§5). A dirty-room observation: the JDK's backtracking has an aliasing quirk after
  a failed parse that changes results in rare inputs; the vectors include such inputs —
  treat any residual differences as items for the owner.
- A dictionary run that the rule pass crossed only by lookahead still triggers the dictionary
  pass.
- Surrogate pairs are treated as one code point; `U+FFFF` acts as end of text.
- Lucene feeds the iterator through `CharArrayIterator`; with `HAS_BUGGY_BREAKITERATORS ==
  false` (image) it passes units unchanged.

### 3.4 Differences from UAX #29 (do not use a UAX #29 segmenter)

- UAX #29 does not keep `$12.50` or `50%` together; it breaks `a-b` (the JDK does not).
  (`e.g`, `U.S.A`, `a_b`, `3.14`, `1,000.5` happen to agree.)
- UAX #29 keeps emoji ZWJ sequences / regional indicators together; JDK does not.
- UAX #29 with ICU dictionary for Thai uses a different dictionary and algorithm.
- `:` is MidLetter in UAX #29 (Swedish), JDK breaks on it.

## 4. Public references

- Javadoc JDK 21: `java.text.BreakIterator` (`getWordInstance`, `isBoundary`, `following`,
  `next`, `DONE`), `java.text.CharacterIterator` (`DONE` = U+FFFF).
- `legal/jdk.localedata/thaidict.md` (Thai dictionary licence).
- UAX #29 only as a contrast.

## 5. Black-box probe plan

- **B1** class signatures for every code point (see §3.1) for `ROOT` and `th`.
- **B2** segmentations (`first()`/`next()`) of: the shared multilingual corpus; 100k random
  strings over a class-weighted alphabet; every pair/triple of class representatives.
- **B3** `isBoundary` query traces: replay `String.toLowerCase(ROOT)` on strings containing Σ
  and record outputs (this is the end-to-end oracle; 80k random strings already replayed in the
  dirty room).
- **B4** Thai: segmentations of real sentences, dictionary-word concatenations, syllable fuzz,
  long paragraphs (generator `families_thai.py`, `ThaiJudge.java`).
- **B5** word list extraction (dirty room only): the set of dictionary words, as data.

## 6. Existing froe tests/fixtures that must keep passing

- `crates/froe/tests/fixtures/lucene-language/thai/data.z` (9,140 boundary vectors, factory and
  analyzer streams) — run by `crates/froe/src/index/lucene/analysis/language/thai/tests.rs`.
- `crates/froe/tests/fixtures/lucene-custom-analysis/thai.{inputs,expected}.txt` (26 cases,
  8476 inputs).
- `crates/froe/tests/fixtures/lucene-custom-analysis/lower-case-sigma.vectors.txt` (lower-casing
  and word boundaries). Its unit test went with the deleted R27 file
  `custom/analyzers/legacy/lower_case.rs`; no test reads it since WP8 (a clean-room harness is
  outstanding). WP8's own vectors: `java/break_iterator/tests.rs`, `java/casing/tests.rs`.
- `crates/froe/tests/fixtures/lucene-language/stemmers/data.z` (locale lower-casing cases via
  `language/stemmers/vectors.rs`).
- `analyzers-legacy.{inputs,expected}.txt` (French/Dutch legacy analyzers).

## 7. Acceptance criteria

1. All fixtures in §6 pass.
2. Fresh B2/B3/B4 differential runs (≥ 150k Thai texts, ≥ 80k sigma strings, all dictionary
   words) show zero diffs, or each residual diff is listed and accepted by the owner.
3. One segmenter implementation serves both the Thai filter and the final-sigma check (froe
   currently has two independent ports of the base iterator).
