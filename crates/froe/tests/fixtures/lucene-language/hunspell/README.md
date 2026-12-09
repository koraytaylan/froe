# Hunspell vectors (`hunspellstem`)

What the image's `HunspellStemFilterFactory` (lucene-analyzers-common
4.7.2, embedded in oak-lucene 1.90.0) makes of generated streams, for
`tests/lucene_language/hunspell.rs`. Format and judge: `../README.md`.

## Files

* `lucene-*.tsv` — Lucene's own test dictionaries (`test.aff`,
  `test.dic`, `testCompressed.*`, `testOverride.dic`,
  `testWrongAffixRule.aff` from
  `analysis/common/src/test/org/apache/lucene/analysis/hunspell/` of the
  `lucene-4.7.2-src.tgz` release, SHA-1
  `47ee3825d8c0e0c67f7e17d84c9e8f8a896ccf7b`), copied unchanged to
  `../resources/hunspell-<name>`.
* `h-<name>-<f|t>.tsv` — one hand-made affix/dictionary pair per directive
  or refusal (`../resources/hunspell-<name>.aff|.dic`), each with
  `ignoreCase` false and true, over the same hand-picked streams: the
  `SET` line (BOM, comments, blank lines, CR and CRLF line ends, a line
  at end of file, unknown and empty charsets, ISO-8859-1, an unmappable
  windows-1252 byte, malformed UTF-8), `FLAG` (unknown, too short, `long`
  with odd and even flags, `num` with junk, spaces, overflow past 65535
  and empty flags), `AF` aliases (over-declared, out of range, never
  given, negative count, `AFFIX` read as `AF`), strict refusal of short
  rules and of a header with too few fields or a bad count, a rule list
  cut short, a leading-space rule line, a condition that is not a valid
  regular expression, the dictionary's count line (missing, empty file,
  leading space, BOM), `0` as an append, the empty prefix, a suffix that
  strips what it appends (the term-buffer capacity case), duplicate
  words, recursion, Greek final sigma and dotted capital I under
  `ignoreCase`, astral characters and lone surrogates, morphological
  fields after a tab, and words containing `/`.
* `lenient*`, `cap*`, `multi*`, `nodic`, `spacedic`, `missing*`,
  `noaffix`, `nodictionary`, `unknownparam`, `noversion`, `v30` — the
  factory's parameters and resource loading: lenient parsing,
  `recursionCap` 0, 1, 4, −1 and non-numeric, several dictionaries
  (later entries replace earlier ones; a trailing comma; a space kept in
  a name), missing resources and arguments, an unknown `dedup`
  parameter, no match version, and `LUCENE_30` case folding.
* `s00.tsv` … `s39.tsv` — forty synthetic pairs from `../gen_hunspell.py`
  (seed `0x48554E5350454C4C`): a charset among UTF-8, ISO8859-1/2/7,
  KOI8-R and windows-1250; default, `long`, `num` or `UTF-8` flags,
  sometimes through `AF` aliases; random prefix and suffix classes with
  strips, appends, continuation flags and conditions; random words, some
  with morphological fields. The streams apply one or two of the rules
  to dictionary words (so stems are found, recursively), upper-case a
  fifth of them, and add random strings, a keyword and a multi-token
  stream; `ignoreCase`, `recursionCap` and sometimes `LUCENE_30` are
  drawn from the same seed.

* `cs-<name>.tsv` — one affix/dictionary pair in each of 15 charsets
  (`../resources/hunspell-cs-*`): the `SET` line in ASCII, the rest in
  UTF-16 (BE, LE, with and without a byte-order mark, `x-UTF-16LE-BOM`),
  UTF-32 (BE, LE with a mark), Big5, GBK, GB18030 (with a four-byte
  supplementary character), Shift_JIS, EUC-JP, ISO-2022-JP, EUC-KR and
  ISO-2022-KR, stemmed over words of the dictionary.

## How they were made

    python3 -I gen_hunspell.py <work> <this fixture dir's parent> <lucene-test-hunspell-dir>
    run the judge on <work>/jobs-hunspell.tsv   (see ../README.md)
    cp <work>/out/hunspell/*.tsv hunspell/

All 173 jobs are committed; none is sampled.

## Charsets

Three programs, each run in the image like this:

    podman run --rm --network none --user 0 --entrypoint /bin/sh -v <dir>:/work:z \
      docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9 \
      -c 'cd /work && javac -d . <Program>.java && java <options> -cp . <Program> <arguments>'

* `CharsetTables.java` writes
  `src/index/lucene/analysis/language/hunspell/data/charsets.tsv`: every
  charset of `Charset.availableCharsets()` (173), with its aliases.
* `CharsetTries.java` (options `--add-opens java.base/sun.nio.cs=ALL-UNNAMED
  --add-opens jdk.charsets/sun.nio.cs.ext=ALL-UNNAMED`) dumps how each
  decoder turns bytes into chars, one byte trie per decoder state; its
  header describes the method. Its arguments were every charset but
  UTF-8, the nine UTF-16/UTF-32 ones (ported as code) and
  `x-JISAutoDetect`, with `x-EUC-TW!`, `x-MS932_0213!` and `x-SJIS_0213!`
  marked single-state. `pack_charsets.py` packs the output (merging states
  that behave alike) into `data/charset-tries.bin` (1,769,657 bytes,
  SHA-256 `6b9fc9027fde11d34dbf419f6b466f6a7d2e3dba6f47770f2debab2464e5987e`).
* `CharsetVectors.java` decodes seeded random byte streams — mostly text
  the charset itself encoded, then mutated — the way the dictionary reads
  its files. `charset-vectors.tsv` is `CharsetVectors 2 80` over the 172
  decodable charsets plus `CharsetVectors 5 80 ISO-2022-CN=x-ISO-2022-CN-CNS`
  (ISO-2022-CN cannot encode), replayed by `charset.rs`'s unit test.
  Larger local runs — `CharsetVectors 1 3000` over the 156 stateless
  charsets (468,000 streams), `3 3000` over the 16 stateful ones (48,000)
  and `4 3000` for ISO-2022-CN from both of its encoders (6,000) — agreed
  completely too (`FROE_CHARSET_VECTORS=<file>` points the test at one).

## Stress check (not committed)

`python3 -I gen_hunspell.py <work> <fixture parent> <lucene-test-dir> 400 x`
writes 400 further synthetic pairs (`hunspell-x00`… resources,
`jobs-hunspell-x.tsv`) from a seed derived from the prefix. All 400
(31,367 output tokens) were replayed with froe and agreed.
