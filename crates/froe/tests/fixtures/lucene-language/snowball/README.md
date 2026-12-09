# Snowball vectors

What the image's `SnowballPorterFilterFactory` (lucene-analyzers-common
4.7.2, embedded in `oak-lucene-1.90.0.jar`) makes of each stream, for
`tests/lucene_language/snowball.rs` to replay. Format and judge:
`../README.md`.

## Files

* `<Language>.tsv`, one per stemmer class of `org.tartarus.snowball.ext`
  (`language=<Language>`), each holding, one stream per case:
  * where an official vocabulary exists, a deterministic sample of it —
    every *n*-th word of `<language>/voc.txt` in
    `lucene-4.7.2/analysis/common/src/test/org/apache/lucene/analysis/snowball/TestSnowballVocabData.zip`
    (`kraaij_pohlmann` for `Kp`), at most 1000 words; Armenian, Basque,
    Catalan and Irish have none;
  * 500 generated words: random stems over the language's letters (those
    of its vocabulary, or a fixed alphabet) ending in one or two of the
    suffixes the program's own `Among` tables name;
  * every `Among` string of the program on its own;
  * 300 fuzzed streams of one to four tokens: upper and title case,
    digits, combining marks, astral characters, lone surrogates, empty
    tokens, tokens of 200–400 units, arbitrary Latin-range characters,
    keyword-flagged tokens and `<ALPHANUM>`-typed tokens.

  The filter is built once per file and every case runs through it in
  order, so a field one stem leaves behind reaches the next, as in Oak.
* `config-*.tsv`: the factory's arguments and resources over a fixed
  four-stream input — the default language, unknown, miscased and empty
  languages, an unknown parameter, `protected` word files (one, two,
  missing, resolved on the class path), and `luceneMatchVersion` absent
  or malformed. The protected files are `../resources/snowball-protected.txt`
  (with a byte-order mark, a comment and padded and blank lines) and
  `../resources/snowball-protected-2.txt` (CRLF).

## Regenerating

    python3 -I ../gen_snowball.py <lucene-4.7.2-src> \
        crates/froe/src/index/lucene/analysis/language/snowball/programs <work>
    # then run the judge (../README.md) over <work>/jobs-snowball.tsv and
    # copy <work>/out/snowball/*.tsv except full-*.tsv here.

`<work>/jobs-snowball-full.tsv` runs every word of every official
vocabulary; those outputs are verified locally and not committed
(`docs/analysis/lucene-language-snowball.md` §5 records the result).
