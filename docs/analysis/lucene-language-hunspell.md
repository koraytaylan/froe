# Lucene 4.7.2's Hunspell stem filter

What `hunspellstem` does, as froe reproduces it in
`crates/froe/src/index/lucene/analysis/language/hunspell/`. This is the
pre-4.8 implementation (`HunspellDictionary` over `CharArrayMap`s and a
recursive `HunspellStemmer`), not the FST rewrite of Lucene 4.8.

## 0. Provenance

* The image: `docker.io/apache/sling@sha256:8722cd66…a8cc9`, JVM Temurin
  21.0.10, whose `oak-lucene-1.90.0.jar` embeds the 4.7.2 classes.
* The source read: `org.apache.lucene:lucene-analyzers-common:4.7.2:sources`
  (pinned in `docs/analysis/lucene-oak-analysis.md` §0.2):
  `analysis/hunspell/HunspellStemFilterFactory.java`,
  `HunspellStemFilter.java`, `HunspellDictionary.java`,
  `HunspellStemmer.java`, `HunspellAffix.java`, `HunspellWord.java`;
  `analysis/util/CharArrayMap.java`, `CharArraySet.java`;
  `lucene-core`'s `CharTermAttributeImpl` and `ArrayUtil.oversize`; the
  JDK's `String.toLowerCase` / `ConditionalSpecialCasing` and
  `Charset.forName`.

## 1. The factory (`mod.rs`)

In order: `luceneMatchVersion` is required (`assureMatchVersion`);
`dictionary` is required; `affix` is read with `get` (absent is refused
only when `inform` opens it); `ignoreCase` (default false) and
`strictAffixParsing` (default true) are booleans (`"true"` in any case is
true, anything else false); `recursionCap` is `getInt` (default 2; a
non-integer is refused; negative values are accepted and allow no
recursion); any other argument is refused. There is no `dedup` argument
in 4.7.2. `inform` splits `dictionary` with `String.split(",")` — no
trimming, trailing empty names dropped, a name `""` in the middle opened
as such — opens the dictionaries in order, then the affix file; a
missing one is `MissingResource`. Parse failures become
`BuildError::Configuration`.

## 2. The affix file (`dictionary.rs`)

The first line that is not empty, not a `#` comment and not blank —
read from the raw bytes as Latin-1, `\r` dropped wherever it is — must
start `SET `; the rest trimmed (`String.trim`) is the charset name for
everything after that line, looked up as `Charset.forName` would
(case-insensitive, aliases). A line shorter than four characters is
refused (`substring(0,4)`), so is a first line of anything else, an
affix file with no such line, an unknown charset, and bytes the charset
cannot decode (`CodingErrorAction.REPORT`). Then, line by line, a line
*starting* with:

* `AF` — the first gives the alias count, each later one the next alias
  (`split("\\s+")[1]`); too many aliases, a negative count or a missing
  argument is refused.
* `PFX` / `SFX` — the header's third field `Y` makes the class
  cross-product; the fourth is the rule count; that many lines follow
  (running out is refused). A rule line with fewer than five fields is
  refused under `strictAffixParsing`, skipped otherwise. Field 2 is the
  flag (parsed as below; the first flag), field 3 the strip (`0` is
  empty), field 4 `append[/flags]` (split at the *last* `/`; with aliases
  the flags are an alias number; `0` as append stays the literal `0`),
  field 5 the condition, compiled as `java.util.regex` pattern
  `condition.*` (prefix) or `.*condition` (suffix) by froe's port of
  `java.util.regex`. Affixes are stored by append (folded under
  `ignoreCase`), in file order.
* `FLAG` — `substring(5)`: `num`, `UTF-8` or `long`; anything else is
  refused.

Flag formats: single (each UTF-16 unit a flag; the default and
`UTF-8`), `long` (unit pairs, the two codes *added* as Java's `char`
arithmetic does; an odd length is refused), `num` (trimmed, split at
commas, non-ASCII-digit characters removed, `Integer.parseInt`, the low
16 bits). Flags are sorted.

## 3. The dictionaries

The first line must parse as an integer (a BOM or a leading space makes
it fail). Each later line is `word` or `word/flags` (the last `/`;
flags end at the first tab after it, so morphological fields are
ignored; aliases apply). Under `ignoreCase` the word is lower-cased with
`String.toLowerCase(Locale.ROOT)` — `İ` becomes `i̇`, a final capital
sigma `ς` (§6) — and then stored in an ignore-case `CharArrayMap`. A
later duplicate replaces the earlier entry.

`CharArrayMap` folding: `Character.toLowerCase` per code point from
`LUCENE_31` on, per UTF-16 unit before; the same fold applies to every
lookup.

## 4. The stemmer (`stemmer.rs`)

`uniqueStems(word)`: if the dictionary holds the word, it is the first
stem; then `stem(word, flags = none, depth 0)`: for each split from the
shortest stem (suffix = the whole word) to the longest (suffix of one
unit), each suffix rule with that append in file order whose flag is
allowed; then each prefix from the longest to the **empty** one. A rule
yields `stripped = rest + strip` (suffix) or `strip + rest` (prefix);
under `ignoreCase` that is lower-cased per code point; the rule's
condition must match it entirely; it is a stem if the dictionary holds
it with the rule's flag; and a cross-product rule recurses on it while
`depth < recursionCap`, allowing only the rule's continuation flags
(every flag when it has none). Results keep this order; duplicates are
dropped (§5).

## 5. The filter, and the one piece of state

A keyword token is untouched. A token with no stems is untouched.
Otherwise the token's term becomes the first stem, and every further
stem follows as a token with position increment 0 and the same offsets,
type, flags, payload and keyword flag cleared.

De-duplication reproduces a Java quirk exactly: `uniqueStems` adds the
term attribute's *whole buffer* (not just the term) to the
`CharArraySet`, and under `ignoreCase` that add lower-cases the term in
place — so a word found as it stands comes back lower-cased, and a
derived stem equal to the word is dropped only when the term fills its
buffer exactly. froe tracks the buffer's capacity per filter instance:
16 at first, grown with `ArrayUtil.oversize(n, 2)` whenever a term or
stem is longer — which is what the reused Java filter does across the
values it analyses.

## 6. Charsets and lower-casing

**Decoding** (`charset.rs`, `utf.rs`, `tries.rs`). Java reads the affix
file's rest and every dictionary through `new InputStreamReader(stream,
decoder)` with one `Charset.forName(name).newDecoder()` — reporting
malformed and unmappable input — that `StreamDecoder` resets at each
stream's end and never flushes. So each stream decodes whole from a reset
decoder, or the read throws.

* UTF-8 decodes with Rust's validation (the same rejections).
* `UTF-16`, `UTF-16BE`, `UTF-16LE`, `x-UTF-16LE-BOM`, `UTF-32`,
  `UTF-32BE`, `UTF-32LE`, `X-UTF-32BE-BOM` and `X-UTF-32LE-BOM` are ported
  from `sun.nio.cs.UnicodeDecoder` and `UTF_32Coder.Decoder` as the
  image's bytecode reads: a byte-order mark is honoured only at a stream's
  start and only where the decoder looks for one (`UTF-16` and
  `x-UTF-16LE-BOM` either mark; every UTF-32 decoder — even `UTF-32BE` —
  drops a mark of its own order or, for `UTF-32`, either; the `-BOM`
  UTF-32 charsets decode exactly as their plain counterparts); unpaired
  surrogates are malformed in UTF-16 and decoded as units in UTF-32;
  `U+FFFE` mid-stream is a character.
* The other 162 decodable charsets — single-byte, stateless multi-byte
  (Big5, GBK, GB18030, EUC-JP/KR/TW, Shift_JIS and the Microsoft and IBM
  double-byte code pages, CESU-8) and stateful (the ISO-2022 family, the
  EBCDIC shift-out/shift-in code pages `x-IBM930/933/935/937/939/1364`,
  `x-ISCII91`) — decode through byte tries dumped from the decoders
  themselves, one per decoder state, with GB18030's four-byte region as
  runs over its linear index (`fixtures/lucene-language/hunspell/README.md`
  has the method and the data's checksum).
* `x-JISAutoDetect` (`jis.rs`) copies plain ASCII (below `0x80`, not
  `ESC`) and, at the first other byte, chooses `ISO-2022-JP`, `EUC-JP` or
  `Shift_JIS` from the bytes its `decodeLoop` call holds from there on,
  as `sun.nio.cs.ext.JISAutoDetect.Decoder` does (`ISO-2022-JP` unless it
  errs; the other if one errs; the one that consumed more; wait for more
  bytes if both consumed none; else `EUC-JP` if its output has more than
  one hiragana or more than one half-width katakana). Those bytes run to
  the end of the `read` that brought the first one into
  `StreamDecoder`'s 8,192-byte buffer. Every stream Oak opens for a
  definition's resource reads in full — `SegmentStream` (inline and
  block values alike, `min(len, left)`, from the 1.90 sources), a data
  store record (`ByteArrayInputStream`, or `BufferedInputStream` over the
  file — read from Oak trunk's `DataStoreBlobStore`; a local file reads
  in full either way) — and
  before the choice the buffer is emptied before each refill, so the reads
  fall at multiples of 8,192 bytes from the reader's start: the byte
  after the affix file's `SET` line (read singly by
  `getDictionaryEncoding`), or a dictionary's first byte. If the choice
  waits, the buffer is compacted and topped up to 8,192 bytes from that
  first byte. `available()` (which `SegmentStream` answers 0 for block
  values) changes when `StreamDecoder` stops reading, never these
  windows; the choice is reset only at a stream's end, so the affix file
  and each dictionary choose afresh.

**`String.toLowerCase(Locale.ROOT)`** (§3) is
`stemmers::jvm::lower_case_with_locale`, the stemmers group's port of the
JVM's lower-casing for locales without special casing rules: the root
locale has none, and its word `BreakIterator` (consulted for the final
sigma by `ConditionalSpecialCasing.isFinalCased`) runs on the same
`WordBreakIteratorData` as the stemmers' locales. Over the 40,434
strings (45,897 capital sigmas) of letters, digits, marks, punctuation,
ideographs, kana and supplementary characters measured from the image's
`String.toLowerCase(Locale.ROOT)`, it agrees on every one.

## 7. API

`hunspell::NAMES` and `hunspell::build` (`hunspellstem`). The filter is
built only through the factory, because a dictionary is only ever read
from resources.

## 8. Verification

`crates/froe/tests/fixtures/lucene-language/hunspell/` (README there),
generated by `gen_hunspell.py` and replayed by
`tests/lucene_language/hunspell.rs`, all committed and all agreeing:
173 jobs — Lucene's own test dictionaries (5 jobs), 47 hand-made
affix/dictionary pairs each with `ignoreCase` false and true (94 jobs:
every directive and every refusal above), 19 factory/resource jobs, 15
pairs written in multi-byte charsets and 40 seeded synthetic pairs over
seven charsets and every flag format. A further 400 synthetic pairs
(31,367 output tokens) were checked locally and agreed.

Charsets: `charset.rs`'s unit test replays 13,840 committed decode
vectors (80 per decodable charset); 522,000 more (3,000 per charset)
agreed locally.

`x-JISAutoDetect`: `tests/fixtures/lucene-language/jis/` (README there).
`JisJudge.java` reads 400 seeded streams (`gen_jis.py`) — the first
non-ASCII byte a few bytes either side of one, two or three reads from
the reader's start, after 0 to 37 bytes read singly, then EUC-JP,
Shift_JIS or ISO-2022-JP text, raw bytes, lone lead bytes or escapes,
and a second payload — through four streams (`ByteArrayInputStream`,
`FileInputStream`, `BufferedInputStream`, and full reads with
`available()` 0 as `SegmentStream` over blocks), which agree on every
one; `jis.rs`'s unit test replays them (265 decode, 135 throw). 3,194
more agreed locally. Five Hunspell jobs (`hunspell/jis-*.tsv`) put an
EUC-JP word 2, 3 or 1 byte before the end of the first read, at the end
of the second, and well inside the first: the image reads the first four
as Shift_JIS and the last as EUC-JP, and so does froe.

## 9. Limits

* **`x-JISAutoDetect` on the class path**: the windows above assume
  reads in full, which is what Oak's blob streams do. A resource the
  loader finds on the class path instead (no child node of that name)
  comes from the `oak-lucene` bundle's JAR through Felix's URL handler
  and an inflater, whose read sizes have not been measured; froe decodes
  it as if read in full too. The bundle holds no Hunspell files, so this
  touches only a dictionary that names another class-path file (a stop
  word list, say) under an `x-JISAutoDetect` affix file — and only if
  that file is longer than one read.
* **Conditions** are compiled by froe's `java.util.regex` port, which
  takes `&str`: a lone surrogate in a stripped word is replaced by U+FFFD
  before matching, and a match the port gives up on (its complexity
  bound) counts as no match.
* **Integers** are parsed as ASCII; Java's `parseInt` also accepts other
  Unicode decimal digits.
* **Messages** of refusals follow Java's exception text where one exists
  but are not byte-identical.
* **Buffer capacity** (§5) depends, in Oak, on everything the same
  reused `TokenStream` processed before — earlier values, earlier filters
  in the chain that wrote longer terms, and which thread's reused
  analyzer components ran it. froe reproduces it for the filter in
  isolation; a chain whose earlier stages lengthen terms, or a different
  reuse history, can differ in whether a derived stem equal to the word
  is emitted twice.
