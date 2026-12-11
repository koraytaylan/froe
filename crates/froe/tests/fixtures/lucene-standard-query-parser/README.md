# Lucene standard query parser vectors

`vectors.tsv` records what Lucene 4.7.2's flexible `StandardQueryParser`
builds from full-text query texts. The parser is configured exactly as Oak
1.90.0's `LucenePropertyIndex.tokenToQuery(text, field, analyzer)` configures
it: `setAllowLeadingWildcard(true)`, `setDefaultOperator(AND)` and the
definition's analyzer. Each text is taken as already passed through
`rewriteQueryText`.

The vectors were produced inside the digest-pinned Sling image
(`docker.io/apache/sling@sha256:8722cd66…`, Temurin 21.0.10, `en_US`),
offline, by the image's own `oak-lucene-1.90.0.jar`, which embeds Lucene.
`crate::index::lucene::search::text::standard_parser::tests` replays every
line. `docs/analysis/query-indexes.md` §4.5 is the specification.

## Files

* `gen_inputs.py` holds the cases and writes `inputs.tsv`. Each line has
  three fields: chain, field and text. A text that starts with `#hex:` is
  given as UTF-16 code units in hex.
* `Oracle.java` parses each case. The format of its output, `vectors.tsv`,
  is documented at its top. Each line has four fields:
  * the chain;
  * the field;
  * the escaped text: a backslash is doubled, and controls, DEL and
    surrogates are written as `\uXXXX`;
  * the result, which is one of:
    * `= <Query.toString()>`, then a tab and a structural dump;
    * `! <class>: <message>` for the exception Oak's `tokenToQuery` lets
      escape.

## Chains

The chain names an `OakAnalyzer` under `LimitTokenCountAnalyzer`:

| Chain | `indexOriginalTerm` | Token cap |
| --- | --- | --- |
| `default` | off | 10000 |
| `original` | on | 10000 |
| `limit3` | off | 3 |
| `original3` | on | 3 |

## Regenerating

This needs podman, the image and its `oak-lucene` jar:

```sh
export SLING_ARTIFACTS=/path/to/sling/artifacts   # or OAK_LUCENE_JAR=/path/to/oak-lucene-1.90.0.jar
./run.sh > vectors.tsv
```
