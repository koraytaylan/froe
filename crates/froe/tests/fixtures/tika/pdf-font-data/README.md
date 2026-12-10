# PDF font data: derived tables and vectors

The data `crates/froe/src/tika/pdf/font_data/` ships, and the vectors its
tests compare against, all produced by the pinned image (`apache/sling:14`:
Temurin 21.0.10, PDFBox and FontBox 2.0.35) running offline.

## How they were generated

`$CP` is the class path of `cp.txt`: `pdfbox`, `fontbox`, `tika-core`,
`tika-parsers`, `commons-*`, `jcl-over-slf4j` and
`org.apache.sling.commons.log` from the image's launcher artifacts mounted at
`/a`. The generators are in `../generator/`.

```sh
podman run --rm --network none -v <artifacts>:/a:ro -v <generator>:/g:ro -v <out>:/w \
  --entrypoint sh <apache/sling:14 image> -c '
  java --add-exports java.base/jdk.internal.icu.impl=ALL-UNNAMED -cp $CP /g/PdfFontDataTables.java /w/out
  java --add-exports java.base/jdk.internal.icu.impl=ALL-UNNAMED -cp $CP /g/PdfFontDataVectors.java /w/vec'
```

`PdfFontDataTables.java` writes the shipped data (copy into `font_data/`):

| file | goes to | what |
|---|---|---|
| `predefined.bin` | `cmap/` | every entry of `fontbox-2.0.35.jar`, directories included, named by its full path (274: the 97 `CMap`s, `package.html`, the class files, `META-INF`), as `new CMapParser(false).parse` reads its bytes (a directory as an empty stream), so a name `CMapParser.getResourceAsStream` resolves outside `org/apache/fontbox/cmap/` reads as the image does; layout in `cmap/predefined.rs` (runs, deltas, and `V` maps stored relative to the map their `usecmap` names) |
| `standard14.txt` | `.` | `AFMParser.parse(true)` of the 14 AFM files: header values and one `C` line per `CharMetric` (`Float.toString` values), plus each font's `getAverageCharacterWidth()` as a check |
| `tables.rs` | `encoding/` | the private `*_ENCODING_TABLE`s of the seven encoding classes, in source order |
| `glyphlist.txt`, `additional.txt`, `zapfdingbats.txt` | `glyph_list/` | the glyph lists from `pdfbox-2.0.35.jar`, byte for byte but for the trailing space of two `# ` comment lines in `additional.txt` (dropped for `git diff --check`; comments are skipped) |
| `directionality.rs` (only its `ICU` table is kept; the generator's `hex_digits.rs`, `presentation_forms.rs`, `diacritics.rs` and `CHARACTER` table are superseded by `crates/froe/src/java/unicode/`, so do not commit them if it is rerun) | `unicode/` | `Character.digit(char, 16)`; `Character.getDirectionality` and ICU's `UBiDiProps` (what `java.text.Bidi` uses) for R, AL, AN and the explicit classes; NFKC of U+FB00–U+FDFF and U+FE70–U+FEFF; the `Mn`/`Sk`/`Lm` units and their NFKC. Before writing `directionality.rs` the generator checks, for every code point outside the ICU table, that `new Bidi(s, DIRECTION_DEFAULT_LEFT_TO_RIGHT)` is unmixed at level 0 for `s` = the code point, `a`+it+`1` and `1`+it (3,325,872 strings) |

`PdfFontDataVectors.java` writes the vectors here (`java.util.Random(20261209)`
for the sampled and fuzzed parts). Strings are `-` (Java `null`) or `=`
followed by the UTF-16 units: printable ASCII except `\` as itself, anything
else as `\uXXXX`. An exception is `error Io <message>` (identity hash codes
as `@?`) or `error Runtime <class>`.

- `predefined.txt` — `CMapManager.getPredefinedCMap` for each of the 100
  resources and three absent names: `props` (WMode, name, version, type,
  registry, ordering, supplement, space mapping, `hasCIDMappings`,
  `hasUnicodeMappings`, minimum and maximum code length), then samples:
  `code <code> <toCID> <toUnicode>` and `read <hex> <code>:<bytes consumed>…`
  (codes read off a `ByteArrayInputStream` as `PDFStreamEngine.showText`
  does, `!<class>` for a throw).
- `parse.txt` — `new CMapParser().parse` of 106 hand-written `CMap`s (every
  operator, codespace shapes, malformed tokens, `usecmap`, the PDFBox bug
  work-arounds), 500 fuzzed ones and 200 mutations of a typical
  `ToUnicode`: outcome, `props`, the whole state (`cs`, `u`, `c`, `r` lines,
  unless it has over 3000 entries: `partial`) and samples as above.
- `glyphs.txt` — map sizes; `all <name> <text list> <Zapf list>` for every
  name of `LegacyPDFStreamEngine.GLYPHLIST` (Adobe + `additional.txt`) and the
  Zapf Dingbats list; `name <name> <Adobe> <text> <Zapf>` for 356 tricky and
  random names (`uniXXXX`/`uXXXX` with signs, Unicode digits, surrogates,
  suffixes).
- `encodings.txt` — `getEncodingName`, `getCodeToNameMap` (`n`) and
  `getNameToCodeMap` (`i`) of the seven built-in encodings, `Type1Encoding`
  of five AFMs and 14 `DictionaryEncoding`s (label
  `dict|<constructor>|<BaseEncoding>|<Differences>`), with their
  `getDifferences()`.
- `unicode.txt` — for 12,000-odd code points: `Character.digit`, `getDirectionality`,
  the ICU bidi class (as a Java directionality), whether `getType` is
  `Mn`/`Sk`/`Lm`, and NFKC of the unit.

## Checks without vectors

`cmap::tests::raw_files_parse_as_the_derived_data` (ignored by default) parses
the jar's `CMap` files with the port's own `CMapParser` and compares the full
state with `predefined.bin`:
`FROE_FONTBOX_CMAP_DIR=<unpacked org/apache/fontbox/cmap> cargo test -p froe --lib -- --ignored raw_files_parse`.

## Packed

Every file named here but this README is checked in packed, as
`../pdf-font-data.pack.zip` (see "Packed directories" in `../README.md`): a
deflated zip holding the stored zip `pdf-font-data.zip` of the files, byte for
byte, which the tests read with froe's `ZipInputStream` port. After
regenerating the files here as above, run `python3
../generator/pack_fixtures.py pack pdf-font-data` from `tests/fixtures/tika`
(then `verify pdf-font-data`) and delete them, keeping this README; `expand
pdf-font-data` writes them back.
