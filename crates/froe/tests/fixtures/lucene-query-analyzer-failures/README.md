# Lucene query-analysis failure vectors

`vectors.tsv` records how Lucene 4.7.2's query-side callers in Oak 1.90.0
handle two kinds of analyzer:

* an analyzer whose stream throws at one stage: `tokenStream`/`initReader`,
  `reset`, `incrementToken`, `end` or `close`. The exception is either the
  checked `IOException` or an unchecked one.
* an analyzer whose first token has position increment 0.

The callers are the classic `QueryParser`, the flexible `StandardQueryParser`,
the spellcheck re-check (`createPhraseQuery`) and the suggest re-check.

No factory reachable from an Oak definition reaches these cases. Oak's
factories throw only unchecked exceptions at stream time, and every Lucene
class that drops a token carries its position increment. The `fail:` and
`incs:` analyzers are therefore scripted test tokenizers.
`crate::index::lucene::analysis::custom::tests::scripted` is their twin in
froe. The real `syn-ngram` chain (Standard, then Synonym "a, bb", then
NGram 2–2) is the nearest a real chain comes to a leading 0. Its `tokens`
lines show that `bb` keeps increment 1.

The vectors were produced inside the digest-pinned Sling image
(`docker.io/apache/sling@sha256:8722cd66…`, Temurin 21.0.10), offline, by the
image's own `oak-lucene-1.90.0.jar`, which embeds Lucene. These tests replay
the lines:

* `crate::index::lucene::search::text::analysis_failures` replays the
  `classic`, `standard` and `tokens` lines.
* The spellcheck and suggest test modules replay the `phrase` and
  `suggest` lines.

`docs/analysis/query-indexes.md` §4.5.7 and §4.7 are the specification.

## Files

* `gen_inputs.py` holds the cases and writes `inputs.tsv`. Each line has
  three fields: analyzer, caller and text.
* `Oracle.java` runs each case. The analyzers, the callers and the output
  format are documented at its top.

## Regenerating

This needs podman and the image:

```sh
./run.sh > vectors.tsv
```
