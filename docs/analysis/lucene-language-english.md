# Lucene 4.7.2's English filters

What `porterstem`, `kstem`, `englishminimalstem` and `englishpossessive`
do to a token stream, as froe reproduces them in
`crates/froe/src/index/lucene/analysis/language/english/`. These are the
English token filter factories `lucene-analyzers-common` 4.7.2 registers
through SPI, which an Oak 1.90 index definition's `analyzers` node can
name (Oak's `NodeStateAnalyzerFactory`).

## 0. Provenance

* The image: `docker.io/apache/sling@sha256:8722cd66…a8cc9`, whose
  `oak-lucene-1.90.0.jar` embeds the 4.7.2 analyzer classes.
* The source read: `org.apache.lucene:lucene-analyzers-common:4.7.2:sources`
  (the jar `docs/analysis/lucene-oak-analysis.md` §0.2 pins), files
  `org/apache/lucene/analysis/en/` `PorterStemFilter(Factory)`,
  `PorterStemmer`, `KStemFilter(Factory)`, `KStemmer`, `KStemData1…8`,
  `EnglishMinimalStem(Filter|Filter Factory|mer)`,
  `EnglishPossessiveFilter(Factory)`, and `analysis/util/OpenStringBuilder`.

## 1. Common behaviour

All four rewrite terms one for one: no token is added or removed, and no
offset, increment, length, type, flag or payload changes, so the token's
end state (`stop`) is untouched. The three stemmers skip a token whose
keyword attribute is set; the possessive filter does not look at it.
Characters are UTF-16 units, compared literally: none of these filters
lower-cases, so upper case, digits and other scripts are "consonants" to
Porter, make KStem leave the word alone, and are inert to the minimal
stemmer.

Factory arguments: none for the three stemmers (any argument is
refused, `Unknown parameters`); `englishpossessive` requires
`luceneMatchVersion` (`assureMatchVersion`) and takes no other.

## 2. `porterstem` — `PorterStemmer`

Lucene's own copy of Martin Porter's algorithm (steps 1–6), not the
Snowball `PorterStemmer`. Words of up to two units are untouched. The
Java keeps its buffer across words, but every read is within the current
word, so the port starts each word afresh. `english/porter.rs`.

## 3. `kstem` — `KStemmer`

Krovetz's stemmer. Words of length ≤ 2 or ≥ 50 are untouched; a word
found in the dictionary as it stands maps to its root if it has one
(direct conflations, nationalities, exceptions) and is otherwise
untouched; a word with any unit outside `a`–`z` is untouched. Otherwise
the suffix steps run in Java's order — plural, past tense, aspect, -ity,
-ness, -ion, -er/-or, -ly, -al, (a `wordInDict` for its caching), -ive,
-ize, -ment, -ble, -ism, -ic, -ncy, -nce — stopping at the first that
leaves a dictionary match cached, and the result is the matched entry's
root or the word as left.

The dictionary is `dict_ht`: `english/data/kstem_head_words.txt` holds
the 27,495 string literals of `KStemData1.data` … `KStemData8.data` in
file order, extracted by

    python3 -I -c 'import re
    for i in range(1, 9):
        s = open("KStemData%d.java" % i).read()
        body = s[s.index("static String[] data = {"):]
        print("\n".join(re.findall(r"\"([^\"]*)\"", body[:body.index("};")])))'

and `english/data/kstem_tables.txt` the stemmer's own tables (41
exception words, 40 direct conflations, 149 nationalities — the
commented-out `netherlands` entry excluded —, 16 supplement words and 253
proper nouns), extracted the same way from `KStemmer.java` with `//`
comments removed. Java refuses duplicates while loading; a unit test
proves there are none (27,994 entries in all: 27,495 + 499).

Two Java details are kept on purpose (`english/kstem/mod.rs`): the
working word is an `OpenStringBuilder` whose `setLength` can extend the
word over characters a previous step left in its buffer (the `-er`
step relies on it), and `wordInDict` answers the cached `matchedEntry`
whenever one is set. The builder's buffer is fresh per word (Java's
persists across words, but no step reads beyond what the same word
wrote — confirmed by the vectors, which reuse one filter across all
cases).

## 4. `englishminimalstem` — `EnglishMinimalStemmer`

Only for words of three or more units ending in `s`: `-us` and `-ss`
are kept; `-ies` becomes `-y` unless after `a` or `e`; `-aes`, `-ees`,
`-oes` and other `-ies` are kept; otherwise the `s` goes. The `y` is
written in place, so it is part of the result.

## 5. `englishpossessive` — `EnglishPossessiveFilter`

A term of two or more units ending in `'s` or `'S` loses those two
units; from `LUCENE_36` on, U+2019 and U+FF07 count as the apostrophe
too. U+02BC does not.

## 6. API

`english::NAMES` / `english::build` answer the four SPI names for
`language::build`. For analyzers: `porter_stem_filter()`,
`kstem_filter()`, `english_minimal_stem_filter()` and
`english_possessive_filter(MatchVersion)`, each a
`Box<dyn LanguageFilter>`.

## 7. Verification

`crates/froe/tests/fixtures/lucene-language/english/` (generator
`gen_english.py`, README there): the image's classes over Lucene's own
test vocabularies, edge cases and 900 seeded fuzz streams. Committed
(sampled): Porter 5,925 cases, KStem 5,925, minimal 3,425, possessive
3 × 1,225 (`LUCENE_47`, `LUCENE_35`, `3.6`), and the refusals. Checked
locally in full, all identical to Lucene: Porter 54,884 cases (the whole
Porter test vocabulary and the Snowball Porter vocabulary), KStem 42,472
(all of `kstem_examples.txt` and the Snowball English vocabulary),
minimal 30,342.

## 8. Limits

None known. The possessive filter's version branch is covered for
`LUCENE_35`, `LUCENE_36` and `LUCENE_47`.
