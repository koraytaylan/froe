# Lucene 4.7.2 Snowball stemming (`snowballporter`)

What froe reproduces of the `snowballporter` token filter an Oak 1.90
index definition may name under `analyzers/…/filters`, and the
`SnowballFilter` the language analyzers build. Code:
`crates/froe/src/index/lucene/analysis/language/snowball/`. Vectors:
`crates/froe/tests/fixtures/lucene-language/snowball/`. Part of
`lucene-language-analysis.md`'s port.

## 1. Versions and sources

| What | Version | Where |
|---|---|---|
| `SnowballPorterFilterFactory`, `SnowballFilter`, `SetKeywordMarkerFilter` | lucene-analyzers-common 4.7.2 | `org/apache/lucene/analysis/snowball/`, `…/miscellaneous/` of `lucene-analyzers-common-4.7.2-sources.jar` |
| `SnowballProgram`, `Among` | same artifact | `org/tartarus/snowball/` |
| the 23 stemmers | same artifact | `org/tartarus/snowball/ext/*Stemmer.java` |
| the classes actually run | embedded in `oak-lucene-1.90.0.jar` of `apache/sling:14` (`sha256:8722cd66…`) | image, JDK 21.0.10 |
| official vocabularies | Lucene 4.7.2 source release (`lucene-4.7.2-src.tgz`, SHA-1 `47ee3825d8c0e0c67f7e17d84c9e8f8a896ccf7b`) | `analysis/common/src/test/org/apache/lucene/analysis/snowball/TestSnowballVocabData.zip` |

The stemmers are Armenian, Basque, Catalan, Danish, Dutch, English,
Finnish, French, German, German2, Hungarian, Irish, Italian, Kp
(Kraaij-Pohlmann), Lovins, Norwegian, Porter, Portuguese, Romanian,
Russian, Spanish, Swedish and Turkish.

## 2. The factory

`SnowballPorterFilterFactory(args)`:

* `language` — default `English`; any other argument besides
  `protected` (and the base class's `luceneMatchVersion` and `class`) is
  refused with `Unknown parameters: …`.
* `inform(loader)` loads the class `org.tartarus.snowball.ext.<language>Stemmer`
  — **case-sensitive**, so `english` and the empty string are refused
  (`Cannot load class: …`) — and then, with `protected`, reads the
  comma-separated word files with `getWordSet(loader, files, false)`:
  `getLines` (BOM, `#` comments, blank lines, `String.trim`), a
  case-sensitive set, and `assureMatchVersion` — so `protected` without a
  `luceneMatchVersion` is refused, while plain stemming needs none.
  Resources resolve through the definition node and then the class path
  (`resources::classpath`), as Oak's `NodeStateResourceLoader` does.
* `create(input)` puts `SetKeywordMarkerFilter(protected)` — which sets,
  never clears, the keyword attribute of a term in the set — in front of
  `SnowballFilter(stemmer)`.

## 3. The filter

`SnowballFilter.incrementToken`: a term whose keyword attribute is unset
becomes the stemmer's current buffer (`setCurrent(char[], int)`),
`stem()` runs, and the term becomes the buffer up to `limit`. The return
value of `stem()` is ignored. Offsets, increments, types and the end
state are untouched.

**One stemmer instance serves every term** the filter sees: Lucene
creates the program in `create()` and the analyzer reuses its components
across values. Fields a routine sets (`I_p1`, `B_Y_found`, `S_ch`, …)
therefore survive into the next term. froe keeps one machine per built
filter, behind a mutex, so the same carry-over happens; the vectors run
each file's cases through one filter in order, as the judge does.

## 4. Design: the generated Java is the program

The workspace's limits (100-line functions, 20 decision points, 7 levels
of nesting) rule out transliterating 25,000 lines of generated Java.
Instead `programs/` embeds the 23 generated classes **verbatim** (byte
for byte the sources jar's; `.gitattributes` exempts them from
whitespace checks), and:

* `lexer.rs` lexes them, with JLS §3.3 unicode-escape translation first;
* `parser.rs`, `statements.rs`, `expressions.rs` parse the exact subset
  the Snowball-to-Java compiler emits — `Among` tables, `char` groupings,
  `int`/`boolean`/`StringBuilder` fields, `boolean` routines; labelled
  `do { … } while (false)` and `while (true)` blocks, `if`, `switch` with
  fall-through, `break`/`continue`/`return`, assignments and increments,
  `S_x = slice_to(S_x)`, calls — and refuse anything else. Sizes the
  source states (`eq_s(n, s)`, `find_among(a, n)`) are checked against
  the literal and the table, groupings against their `min`/`max`, and
  assignments to `limit` are refused;
* `interpreter.rs` runs the tree with Java's semantics; `machine.rs` is
  `SnowballProgram` — `in/out_grouping[_b]`, `eq_s[_b]`, `eq_v_b`,
  `find_among[_b]` (the binary search and substring walk line for line),
  `replace_s`, `slice_check`, `slice_from`, `slice_del`, `insert`,
  `slice_to`, `assign_to`.

Each program is parsed once, on first use. A unit test parses all 23,
so an embedded program cannot fail at run time.

### 4.1 The `Among` condition quirk

Finnish (4 entries) and Lovins (294 of its 347) name a condition
routine in their `Among` entries. 4.7.2's `Among` looks the private
method up with `getDeclaredMethod` and `find_among` calls
`Method.invoke` **without `setAccessible`**: the JVM refuses with
`IllegalAccessException`, which `find_among` catches as a failed
condition — leaving the cursor where it put it and falling back to the
entry's substring. (Had the call succeeded it would have run on the
static `methodObject`, not the stemming instance.) Confirmed in the
image: invoking `LovinsStemmer.r_A` reflectively throws
`IllegalAccessException`, and Lucene's own `TestSnowballVocab` has
Finnish and Lovins commented out. froe reproduces the failure: a named
condition always fails. As a result the image's Lovins stems 22,276 of
29,417 official vocabulary words differently from Snowball's published
output, and Finnish 600 of 50,000 — and froe matches the image on every
one of them.

## 5. Verification

The judge (`tests/fixtures/lucene-language/README.md`) runs the image's
own factory. `gen_snowball.py` writes, per language, the inputs of
`snowball/README.md`.

* **Committed** (`tests/lucene_language/snowball.rs`, 35 tests): 23
  language files and 12 configuration files — 40,799 streams, 51,153
  tokens: a 1,000-word sample of each official vocabulary, 500 words
  built from each program's own suffixes, every `Among` string, and 300
  fuzzed streams per language (case, digits, combining marks, astral
  characters, lone surrogates, empty and 200–400-unit tokens, keyword
  and typed tokens); plus default, unknown, miscased and empty
  languages, unknown parameters, protected files (BOM, comments, CRLF,
  two files, missing, on the class path) and absent or malformed match
  versions. All pass.
* **Full vocabularies** (local, not committed): every word of the 19
  official vocabularies — 690,604 words — run through the image and
  through froe: all identical.

## 6. Limits

* **Exceptions.** A primitive that throws in Java fails the stream at
  that term (`TermStream.failure`, `lucene-language-analysis.md` §3.1):
  `slice_check` as `java.lang.IllegalArgumentException` with Java's
  message, `faulty slice operation: bra=…,ket=…,limit=…`. An index outside
  the term becomes `java.lang.ArrayIndexOutOfBoundsException` with a
  froe message: Java would index the attribute's `char[]`, whose capacity
  — and so the JVM's message — froe does not track. Neither is known to
  be reachable: `failures/SnowballFaults.java` stemmed 7,678,827 words in
  the image (each language's vocabulary and test inputs, then 300,000
  seeded splices, cuts, case changes, doubled letters and apostrophes per
  language, through one reused instance as the filter uses it) without a
  single exception.
* The refusal messages follow Lucene's text; where Oak wraps the
  exception (`NodeStateResourceLoader.newInstance`: `Failed to create
  instance of …`), the integrator reports Oak's wrapper.
* One machine per built filter: an integrator that wants Lucene's
  per-thread component reuse exactly must build one filter per reused
  analyzer instance, not share one across threads.
