# Filters that throw mid-stream

Replayed by `tests/lucene_language/failures.rs`; the contract is
`docs/analysis/lucene-language-analysis.md` §3.1.

## Vectors

`jobs.tsv` (paths relative to the judge's work directory, with `in/` as
`in/failures/` there) run by `../LanguageJudge.java` over the hand-written
streams in `in/`:

* `elision-null-set*.tsv`: `elision` with `articles=","` and `",,"` (no
  file, so the factory's set is null): the image's
  `NullPointerException` at the first term holding `'` or `’` — keyword or
  not — after the tokens before it; streams without an apostrophe pass,
  and the reused filter keeps working after a failure.
* `elision-then-cjk-*.tsv`: the same filter before `cjkbigram`, with and
  without unigrams: what the bigram filter had buffered when its pull
  threw is lost.
* `elision-then-thai.tsv`, `thai-then-elision.tsv`: `thaiword` after and
  before it.

The deprecated `DutchStemFilter`'s exception on an empty term is in
`../stemmers/old-dutch*.tsv`.

## Snowball

`SnowballFaults.java` looks for any input on which a Snowball program
throws in the image: for each of the 23 stemmers it stems, through one
reused instance as `SnowballFilter` does, the words of the judge's
Snowball inputs (`<words-dir>/<Language>*.txt`, the files `gen_snowball.py`
writes) and then seeded splices, cuts, case changes, doubled letters and
apostrophes of them:

    java SnowballFaults 7 300000 <words-dir>

That run stemmed 7,678,827 words and printed no `fault` line: every
`summary` line ends in 0.
