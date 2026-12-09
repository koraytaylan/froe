# x-JISAutoDetect as Oak's resource streams read it

For `crates/froe/src/index/lucene/analysis/language/hunspell/jis.rs`;
the argument is `docs/analysis/lucene-language-hunspell.md` §6.

* `gen_jis.py` writes the cases (`python3 -I gen_jis.py 400 20261209 >
  cases.tsv`; the local run used `4000 77`).
* `JisJudge.java` runs in the pinned image as `../LanguageJudge.java`
  does (`java JisJudge cases.tsv > vectors.tsv`). Each case is read as
  `HunspellDictionary` reads a file — `BufferedReader` over
  `InputStreamReader(stream, Charset.forName("x-JISAutoDetect")
  .newDecoder())`, line by line, after `skip` bytes read singly — through
  four streams: `ByteArrayInputStream`, `FileInputStream`,
  `BufferedInputStream` over a file, and one reading in full with
  `available()` 0, as `SegmentStream` does over block values. A
  `mismatch` line would mark streams that disagree; there is none.
* `vectors.tsv` is replayed by `jis.rs`'s unit test (`FROE_JIS_VECTORS`
  names another file, such as the local run's).
* `gen_jis_hunspell.py <resources dir> <inputs dir>` writes the five
  `jis-*` affix/dictionary pairs in `../resources/` and the token stream
  for `jobs-hunspell.tsv`, whose outputs are `../hunspell/jis-*.tsv`.
