# Thai vectors

What the pinned image (Temurin 21.0.10+7, `oak-lucene` 1.90.0 embedding
Lucene 4.7.2) makes of Thai text: the JDK's word-break iterator on its own,
and Lucene's `ThaiWordFilter` (SPI `thaiword`) over it. Replayed by
`crates/froe/src/index/lucene/analysis/language/thai/tests.rs` (boundaries)
and `crates/froe/tests/lucene_language/thai.rs` (everything else).
Specification: `docs/analysis/lucene-language-thai.md`.

## Files

| File | Judge | What |
|---|---|---|
| `boundaries.tsv` | `ThaiJudge` `breaks` | 9,140 texts: `<text as UTF-16 hex>\t<b1,b2,…>`, every `next()` of a clone of `BreakIterator.getWordInstance(new Locale("th"))` after `setText(CharArrayIterator.newWordInstance())` — exactly the iterator `ThaiWordFilter` drives — until `DONE` (`-` when there is none). The `#` header records the iterator class, `java.version`, `HAS_BUGGY_BREAKITERATORS` and `DBBI_AVAILABLE` as the image reported them. |
| `thaiword-LUCENE_47.tsv`, `-LUCENE_31.tsv`, `-LUCENE_30.tsv` | `LanguageJudge` `filter` | 400 preset streams each through the factory at that match version (3.0 lower-cases per `char` and copies increments; 3.1 is the first version that does not). |
| `thaiword-LUCENE_CURRENT.tsv`, `thaiword-mixed-case.tsv` | `LanguageJudge` `filter` | The first 30 streams at `LUCENE_CURRENT`, and under the name `ThaiWord`. |
| `thaiword-no-version.tsv`, `thaiword-unknown-parameter.tsv` | `LanguageJudge` `filter` | The factory's two refusals. |
| `explicit-LUCENE_47.tsv`, `explicit-LUCENE_30.tsv` | `ThaiJudge` `explicit` | 400 streams whose tokens carry explicit offsets (half of them not spanning the text — the filter's "synonym" case), increments of 0, 1, 2 and 5, types and keyword flags, through `new ThaiWordFilter(version, …)`. |

`ThaiJudge.java` (this directory) is compiled together with
`../LanguageJudge.java`, whose escapes, hex and output format it reuses; its
header documents both job kinds.

## How they were generated

    python3 -I crates/froe/tests/fixtures/lucene-language/gen_thai.py <work>

writes the inputs under `<work>/in/thai/` and two jobs files,
`<work>/jobs-thai.tsv` (for `LanguageJudge`) and `<work>/jobs-thai-judge.tsv`
(for `ThaiJudge`). Each runs in the image, offline, as `../README.md` shows
— for `ThaiJudge`:

    podman run --rm --network none --user 0 --entrypoint /bin/sh -v <work>:/work:z \
      docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9 \
      -c 'CP=$(find /opt/sling/artifacts -name "*.jar" | tr "\n" ":"); cd /work && \
          mkdir -p classes && javac -nowarn -cp "$CP" -d classes LanguageJudge.java ThaiJudge.java && \
          java -Xss64m -cp "classes:$CP" ThaiJudge jobs-thai-judge.tsv'

and the outputs under `<work>/out/thai/` are copied here.

The inputs are seeded (`random.Random(0x7A1…0x7A4)`). Words come from the
JDK's own `thai_dict`, which the generator reads from froe's word list
`src/java/break_iterator/thai-words.txt` (31,992 words over a 70-character alphabet): dictionary words joined
with random Thai syllables, random characters of the dictionary alphabet,
and noise — spaces, punctuation, ASCII and Thai digits, `ๆ`, `ฯ`, lone tone
marks and vowels, U+200B, U+00A0, U+3000, U+FFFF (the iterator's `DONE`
character), U+FFFE, unassigned U+0E00/U+0E3B/U+0E5C/U+0E7F, lone high and
low surrogates, astral characters, a combining acute, CJK and Arabic — plus
texts repeated up to 40 times, every 39th dictionary word on its own, and
the words of `th/stopwords.txt`.

`jobs-thai-judge.tsv` also produces two larger boundary sets that are
**not** committed: `boundaries-full.tsv` (150,000 texts, seed `0x7A2`) and
`boundaries-dictionary.tsv` (all 31,992 dictionary words). froe matched
every one of their 181,992 vectors as well (run by placing them in
`boundaries.tsv` temporarily), and the factory jobs matched at 1,500 streams
and the explicit jobs at 800 before being cut to the committed sizes.
