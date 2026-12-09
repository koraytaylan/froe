# English vectors (`porterstem`, `kstem`, `englishminimalstem`, `englishpossessive`)

What the image's English filter factories (lucene-analyzers-common
4.7.2, embedded in oak-lucene 1.90.0) make of generated streams, for
`tests/lucene_language/english.rs`. Format and judge: `../README.md`.

## Files

| File | Factory | Parameters | Input |
|---|---|---|---|
| `00-porterstem.tsv` | `porterstem` | — | Porter and Snowball-Porter vocabulary, edges, fuzz |
| `01-kstem.tsv` | `kstem` | — | KStem examples and Snowball-English vocabulary, edges, fuzz |
| `02-englishminimalstem.tsv` | `englishminimalstem` | — | Snowball-English vocabulary, edges, fuzz |
| `03-englishpossessive.tsv` | `englishpossessive` | `LUCENE_47` | edges, fuzz, 300 words |
| `04-englishpossessive.tsv` | `englishpossessive` | `LUCENE_35` | the same |
| `05-englishpossessive.tsv` | `englishpossessive` | `3.6` | the same |
| `06-englishpossessive.tsv` | `englishpossessive` | no `luceneMatchVersion` | refused |
| `07-porterstem.tsv` | `porterstem` | `bogus=1` | refused |
| `08-kstem.tsv` | `KStem` (name case) | — | one word |
| `09-englishminimalstem.tsv` | `englishminimalstem` | `luceneMatchVersion=4.7.2` | refused |

## Sources

The word lists are Lucene's own test data from the `lucene-4.7.2-src.tgz`
release (SHA-1 `47ee3825d8c0e0c67f7e17d84c9e8f8a896ccf7b`), under
`analysis/common/src/test/org/apache/lucene/analysis/`:
`en/porterTestData.zip` (`voc.txt`, 23,531 words),
`en/kstemTestData.zip` (`kstem_examples.txt`, 12,130 words, first
column), and `snowball/TestSnowballVocabData.zip` (`english/voc.txt`,
29,417 words; `porter/voc.txt`, 30,428 words).

## Sampling

`gen_english.py <work> <unzipped-lists>` takes 2,500 evenly spaced words
of each list (every n-th), plus hand-picked edges (KStem's length limits
at 48–51 units, keywords, types, empty tokens, possessive forms with
`'`, U+2019, U+FF07 and U+02BC) and 800 single-word and 100 multi-token
fuzz streams from seed `0x4B5354454D` (English-like stems with every
suffix the stemmers test, upper case, digits, accented, Greek,
Cyrillic, CJK and astral letters, lone surrogates, repetition to 100+
units). `gen_english.py <work> <lists> full` writes every word of every
list instead: that local run — Porter 54,884 cases, KStem 42,472,
minimal 30,342 — agreed in full and is not committed.
