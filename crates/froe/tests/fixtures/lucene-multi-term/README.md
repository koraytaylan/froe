# Lucene multi-term rewrite vectors

`vectors.tsv` records what Lucene 4.7.2's `MultiTermQuery.rewrite(reader)`
returns for prefix, wildcard, regular-expression, term-range, numeric-range
and fuzzy queries. Each query is rewritten twice: once under the class's
own rewrite method (`CONSTANT_SCORE_AUTO_REWRITE_DEFAULT`, or
`TopTermsScoringBooleanQueryRewrite(maxExpansions)` for `FuzzyQuery`), and
once under `SCORING_BOOLEAN_QUERY_REWRITE`, which the fallback highlighter
sets. Construction failures, such as malformed regular expressions, are
recorded too.

The vectors were produced inside the digest-pinned Sling image
(`docker.io/apache/sling@sha256:8722cd66…`, Temurin 21.0.10, `en_US`),
offline, by the image's own `oak-lucene-1.90.0.jar`, which embeds Lucene.
The run also gave identical output on a host JDK.
`crate::index::lucene::search::scoring::multi_term::rewrite::tests`
replays every line. `docs/analysis/query-indexes.md` §5.6 is the
specification.

## Files

* `gen_inputs.py` holds the cases and writes `inputs.tsv`. It is
  deterministic, because its random regular expressions and wildcards use
  a fixed seed.
* `Oracle.java` builds each case's term dictionaries as a real index in a
  `RAMDirectory`, one unmerged segment per `segment` line. It then
  rewrites each query against that index. Its header documents the input
  and output formats.
* `run.sh` regenerates the inputs and runs the oracle in the image:
  `OAK_LUCENE_JAR=… run.sh > vectors.tsv`.

## What the cases cover

* Byte terms that are not UTF-8 and encoded surrogates. These separate
  `CompiledAutomaton`'s `PREFIX` and `ALL` enumerations, which accept any
  bytes, from `NORMAL`, which accepts only the UTF-8 the automaton
  encodes.
* The auto rewrite's two cut-offs:
  * the document count (0.1 % of `maxDoc`, summed across segments in
    leaf order);
  * the 350-term count, under 400,000 empty documents.
* The scoring rewrite at 1,024 and 1,025 terms (`TooManyClauses`).
* Numeric trie terms for longs, ints and doubles, with exclusive bounds at
  the extremes, `-0.0`, NaN and inverted ranges.
* Fuzzy queries over every word of up to five letters over `{a,b,c}`:
  * distances 1 and 2;
  * with and without transpositions;
  * prefixes 0 to 2;
  * top-terms sizes of 3, 50 and 1,000.

  They also cover code points outside the BMP, where a prefix length is
  compared with the text's UTF-16 length.
* 109 fixed regular expressions and 150 random ones, 120 random strings of
  regular-expression syntax (mostly malformed), and 80 random wildcard
  patterns.
