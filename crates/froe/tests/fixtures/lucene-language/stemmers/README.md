# Stemmer vectors

What the image's light, minimal and algorithmic stemmers
(lucene-analyzers-common 4.7.2, embedded in `oak-lucene-1.90.0.jar`) and
the JDK 21.0.10 they run on make of each input. `tests/lucene_language/stemmers.rs`
replays the factory jobs; the unit tests in
`crates/froe/src/index/lucene/analysis/language/stemmers/vectors.rs`
replay the rest. Format and judge: `../README.md`.

## Judge

`StemmersJudge.java` is compiled together with `../LanguageJudge.java`,
whose preset tokenizer, output format and `filter` jobs it reuses, and
adds four kinds of job:

* `old` — the deprecated `FrenchStemFilter` and `DutchStemFilter` (with
  and without `DutchAnalyzer`'s default stem dictionary), built directly,
  since no factory registers them;
* `lower` — `String.toLowerCase(Locale)` for `de-DE`, `fr-FR`, `nl-NL` and
  `pt-BR`, the locales of the deprecated string stemmers;
* `rslp` — the steps `RSLPStemmerBase.parse` builds from the bundled
  `portuguese.rslp` and `galician.rslp`, dumped by reflection;
* `tables` and `breaks` — the JVM's `Character.isLetter(char)`,
  `isUpperCase(char)` and `ConditionalSpecialCasing.isCased(int)`, and its
  word `BreakIterator`'s tables. These two are not kept: froe answers
  both from `crate::java` (the WP1 Unicode foundation and the WP8 word
  iterator and casing; see `docs/clean-room/provenance.md`), which the
  unit tests and the `lower` vectors check.

It needs `--add-opens java.base/java.lang=ALL-UNNAMED --add-opens
java.base/sun.text=ALL-UNNAMED`.

## Files

* `<spi name>.tsv`, one per factory, each built once with no arguments and
  replayed over, one stream per case:
  * a deterministic sample of Lucene's own test data for the stemmer —
    every *n*-th word, at most 800, of
    `lucene-4.7.2/analysis/common/src/test/org/apache/lucene/analysis/`
    `{de/delighttestdata.zip, de/deminimaltestdata.zip, de/data.txt,
    es/eslighttestdata.zip, fi/filighttestdata.zip, fr/frlighttestdata.zip,
    fr/frminimaltestdata.zip, gl/gltestdata.zip, hu/hulighttestdata.zip,
    it/itlighttestdata.zip, no/{nb,nn}_{light,minimal}.txt,
    pt/{ptlight,ptminimal,ptrslp}testdata.zip, ru/rulighttestdata.zip,
    ckb/ckbtestdata.zip, sv/svlighttestdata.zip}` (Brazilian reuses the
    Portuguese light data; Arabic, Bulgarian, Czech, Greek, Hindi,
    Indonesian and Latvian have none);
  * the language's bundled stop words;
  * 400 generated words (800 without test data): random stems over the
    language's letters with the stemmer's own string and character
    literals as prefixes and suffixes;
  * up to 300 of those literals on their own;
  * 200 fuzzed streams of one to four tokens: upper and title case,
    digits, combining marks, astral characters, lone surrogates, empty and
    one-unit tokens, tokens of 200–400 units, arbitrary Latin, Greek and
    Cyrillic, `Σ` and `İ` around words, hyphens, keyword-flagged and
    `<ALPHANUM>`-typed tokens.
* `indonesianstem-nonderivational.tsv` (`stemDerivational=false`) and
  `norwegian{light,minimal}stem-{nb,nn,no}.tsv` (`variant=…`): the same
  input under the factory's other arguments.
* `config-*.tsv`: arguments over a fixed three-stream input — every
  factory with an unknown argument, the Norwegian `variant` (invalid,
  upper-case, empty, invalid together with an unknown argument), the
  Indonesian `stemDerivational` (`FALSE`, `yes`, `true`), no and a
  malformed `luceneMatchVersion`.
* `old-french.tsv`, `old-dutch.tsv`, `old-dutch-dict.tsv`: the deprecated
  filters over the French light data and the Snowball French and Dutch
  vocabularies (`snowball/TestSnowballVocabData.zip`), sampled, generated
  and fuzzed as above. Java throws `StringIndexOutOfBoundsException` on an
  empty token in the Dutch stemmer; those cases are `error` lines.
* `lower-<locale>.tsv`: final-sigma and dotted-capital-I contexts, 300
  random strings over letters, marks, punctuation, spaces, line
  separators, CJK, Devanagari and astral characters, and 200 upper-cased
  Snowball vocabulary words.
* `rslp-pt.tsv`, `rslp-gl.tsv`: the parsed rules.

## Regenerating

From a work directory holding `run-stemmers.sh`'s layout (the judge
sources and `../resources/` copied beside the jobs):

    python3 -I gen_stemmers.py <lucene-4.7.2-src root> \
        <lucene-analyzers-common-4.7.2-sources>/org/apache/lucene/analysis <work>

then run `StemmersJudge jobs-stemmers.tsv` in the image as `../README.md`
shows (with the two `--add-opens`), and copy `out/stemmers/*.tsv` here,
except `tables.tsv` and `breaks.tsv` (compare them with the source's
`data/` files instead). Seeds are fixed, so the files come out the same.

`jobs-stemmers-full.tsv` holds every word of every test data file and
vocabulary above, and 20 000 random strings per locale for `lower`
(738 708 cases in all); it was replayed locally and all agreed, and is
not committed.
