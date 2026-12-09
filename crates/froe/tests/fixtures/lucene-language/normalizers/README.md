# Normalizers group vectors

What the pinned image's `lucene-analyzers-common` 4.7.2 (inside
`oak-lucene-1.90.0.jar`) makes of generated inputs, for
`tests/lucene_language/normalizers.rs` and the unit tests of
`src/index/lucene/analysis/language/normalizers/` to replay. The format is
`../README.md`'s.

## The judge

`NormalizersJudge.java` is `../LanguageJudge.java` with these changes:

* the preset tokenizer **interns** the types it sets. `CJKBigramFilter`
  compares types by identity against `StandardTokenizer`'s constants;
  every type a real tokenizer sets is an interned literal, but the
  plain judge's types are substrings and would never match;
* a preset token may carry explicit offsets and an increment,
  `[!]text##start,end,increment[@@type]` — the bigram filter only joins
  tokens whose offsets touch, which the one-space layout never does;
* a `charfilter` kind for `PersianCharFilter`: one `token` line per
  input holding the whole filtered text, `correctOffset(0)` and
  `correctOffset(length)`;
* no line ends in whitespace: an empty parameter list or input line is
  printed without its separator, and an `error` line carries the root
  cause's class and message after ` | `, trimmed.

Run inside the image, offline, from a work directory holding the judge,
the inputs and `resources/` (a copy of `../resources/`):

    podman run --rm --network none --user 0 --entrypoint /bin/sh \
      -v <work>:/work:z \
      docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9 \
      -c 'CP=$(find /opt/sling/artifacts -name "*.jar" | tr "\n" ":"); cd /work && \
          javac -nowarn -cp "$CP" -d judge NormalizersJudge.java && \
          java -cp "judge:$CP" NormalizersJudge jobs-normalizers.tsv'

## The inputs

`../gen_normalizers.py <work> <lucene-4.7.2 source tree>` writes them,
deterministically (every random choice from `random.Random` seeded with a
fixed string). The word lists it samples:

* the stop sets the bundle embeds (`ar`, `fa`, `ckb`, `hi`, `el`, `tr`,
  `ga`), from `src/index/lucene/analysis/custom/data/classpath/`;
* `lucene-4.7.2-src.tgz`'s test data: `ckb/ckbtestdata.zip` (Sorani),
  `de/delighttestdata.zip`, and the Snowball vocabularies of
  `snowball/TestSnowballVocabData.zip` (German, Danish, Norwegian,
  Swedish, Finnish, Turkish, French — the French words behind generated
  articles and apostrophes for elision).

Per term filter, the committed file holds a sweep of every code point of
the filter's script ranges as one-point tokens, sampled words (a fifth
upper- or title-cased), and 300 random streams over an alphabet of the
filter's special characters plus ASCII, ZWJ/ZWNJ and other format
characters, combining marks, astral characters and lone surrogates —
with empty, very long (300 code points) and keyword-flagged tokens. The
CJK bigram files cover all sixteen script-flag combinations with and
without `outputUnigrams`: random streams of `<IDEOGRAPHIC>`, `<HIRAGANA>`,
`<KATAKANA>`, `<HANGUL>` and other types, mostly adjacent, with gaps,
empty terms, astral ideographs, offsets that do not span their text,
odd increments and keywords, plus a 150-ideograph run. `chinese.tsv`
mixes stop words, letters of every case category, empty terms (which
read the stale first unit of the shared term buffer) and a sample of
the BMP. `refuse-*` files are factories Lucene refuses; froe must refuse
them too. `jvm-categories.txt` is `JvmCategories.java`'s output, the
source of `normalizers/categories.rs`.

## Verified locally, not committed

`jobs-normalizers-local.tsv` runs every per-term filter over a sweep of
**all 65,536 BMP units** plus every 97th astral code point and 6,000
random streams, every CJK flag combination over 1,500 random streams, the
Chinese filter over the whole BMP and 5,000 streams, and the Persian char
filter over 5,000 texts: 180,856 streams, 1,996,425 tokens (96 MB of
output). froe agreed on all of them.
