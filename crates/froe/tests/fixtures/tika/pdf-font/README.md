# PDF fonts: vectors from PDFBox

Eleven PDFs and, for each, what PDFBox 2.0.35 in the pinned image
(`apache/sling:14`: Temurin 21, only the DejaVu TrueType fonts in
`/usr/share/fonts/truetype/dejavu`) answers for every font on its first page.
`crates/froe/src/tika/pdf/font/tests.rs` loads each PDF with the port's parser
and font factory and compares line by line: every value must match bit for
bit, and the port must refuse none.

| file | fonts |
|---|---|
| `01-standard14` | the 14 standard Type 1 fonts, not embedded, without and with `WinAnsiEncoding` |
| `02-standard14-variants` | other encodings, aliases (`Arial,Bold`, `TimesNewRoman`, …), `Differences` (restating and changing names), `Widths` and descriptors (`MissingWidth`, no box, all-zero box, symbolic flag), `ToUnicode` streams, names and junk |
| `03-type1-other` | a non-standard Type 1 with descriptor and `Widths`, `MMType1`, an unknown subtype, no or odd `BaseFont`, a wrong `Type` |
| `04-truetype` | embedded DejaVu (symbolic without `Encoding`, non-symbolic), a damaged program, not embedded |
| `05-type0-dejavu` | `PDType0Font.load` of DejaVu: subset, full, vertical, subset without `ToUnicode` |
| `06-type3` | `Widths`, `d0`/`d1` procedures (empty, bad operand), `FontMatrix` (bad size), `FontBBox` all zero, encodings |
| `07-cid-predefined` | predefined `CMap`s, CJK collections (UCS-2 `CMap`s), `W`, `W2`/`DW2`, CIDFontType0 and non-embedded CIDFontType2, a parsed `CMap` |
| `08-malformed` | missing, empty and bad `DescendantFonts`, unknown `CMap`, lone descendants, bad `DW2`/`W2`/`W`, non-embedded TrueType |
| `09-substitutes` | fonts that are not embedded and pick a DejaVu font or the last resort: Type 1 by DejaVu names (subset tag, `,Bold`, hyphens), glyph names the substitute lacks (`ALT_NAMES`, `uni`, `g`), fallback by descriptor style, `ZapfDingbats`; TrueType built-in encodings of substitutes; CIDFontType2 by `ToUnicode` and by a kept `CIDToGIDMap`, CIDFontType0 by `uni` names (`DW 0`, so the space width reads the program) |
| `10-type1` | embedded Type 1 programs built byte by byte by `GenPdfFontType1.java` (no `Widths`, so widths come from rendering charstrings): binary and hex `eexec`, PFB records (split, `cleartomark` trailer), built-in and standard encodings, `lenIV` -1/0, `FontDirectory` prefix, `systemdict` wrapper, `Metrics`, radix and real numbers, a sheared and translated `FontMatrix`; charstrings with `hsbw`/`sbw`, `div`, subroutines, flex and hint replacement `callothersubr`s, `seac` (of itself, nested, missing glyphs), unknown and unhandled commands; damaged programs (substitute) and runtime failures; huge and overlapping `W`/`W2` ranges |
| `11-cff` | CFF programs built byte by byte by `GenPdfFontCff.java` (no `Widths`, so widths come from Type 2 charstrings): `PDType1CFont` with custom charsets (formats 0–2, custom strings) and encodings (formats 0–1, supplements), the ISOAdobe/Expert/ExpertSubset charsets and Standard/Expert encodings; charstrings with widths, hints and masks, local and global subrs (both biases), `endchar` seac, flex forms, the 255 fixed number, `div`, failing operands; matrices and boxes, the PDF's encoding, an `OTTO` wrapper, damaged and runtime-failing programs; Type 0 over `CIDFontType0` (FDSelect 0/3, several Font DICTs and their matrices, CID charsets or none, `%` and truncated programs, a Type 1-keyed program) and over `CIDFontType2` with OpenType CFF programs |

`mapper.txt` holds `FontMappers.instance()`'s picks (`getTrueTypeFont`,
`getFontBoxFont`, `getCIDFont`) for names, descriptors (`FontName`, `Flags`)
and `CIDSystemInfo`s, tab-separated: kind, name, font name, flags, [registry,
ordering,] the picked program's `getName()`; `<null>` is absent, `<none>` no
descriptor or `CIDSystemInfo`. `tests.rs` checks every line.

## Format

One block per font of the page's `/Resources /Font`, in key order:

```
F <resource name>
class <getClass().getSimpleName()> | !io:<exception> | !rt:<exception>
name u:<UTF-16 units in hex> | null
vertical 0|1 / simple 0|1 / type3 0|1
space <getSpaceWidth()>          avg <getAverageFontWidth()>
bbox <llx> <lly> <urx> <ury>     (getBoundingBox())
desc <cap height> <ascent> <descent> | null   (getFontDescriptor())
matrix <a> <b> <c> <d> <e> <f>   (getFontMatrix())
upem <units per em of the TrueType program> | null
read h:<bytes> <code>:<length> … .   (Type 0 only: readCode over a sample)
c <code> <getWidth> <getDisplacement x y> <toUnicode> <toUnicode(code, GLYPHLIST)> [<position vector x y>]
```

Floats are `Float.floatToRawIntBits` in hex; an exception prints as
`!io:<simple class name>` (an `IOException`) or `!rt:<simple class name>`.
Simple fonts list codes 0–256 and -1; Type 0 fonts the codes read from the
samples and a fixed list. `perCode` prints two spaces before an exception
from `toUnicode`; the test splits on runs of spaces.

## How they were generated

`../generator/GenPdfFont.java` writes the PDFs (`write <out> <font dir>`)
and the dumps (`dump <dir>`); `../generator/PdfFontSubstitutes.java`
writes `mapper.txt` (`mapper <file>`) and the port's data of the image's
fonts (`tables <dir>`: `crates/froe/src/tika/pdf/font/system/`). Inside the
image, offline, with the class path of `pdfbox`, `fontbox`, `jcl-over-slf4j`
and `org.apache.sling.commons.log` from the image's launcher artifacts
mounted at `/a`:

```sh
javac -cp "$CP" -d /tmp/classes GenPdfFont.java PdfFontSubstitutes.java GenPdfFontType1.java GenPdfFontCff.java
java -cp "$CP:/tmp/classes" GenPdfFont write /w/out /usr/share/fonts/truetype/dejavu
java -cp "$CP:/tmp/classes" GenPdfFontType1 write /w/out
java -cp "$CP:/tmp/classes" GenPdfFontCff write /w/out
java -cp "$CP:/tmp/classes" GenPdfFont dump /w/out
java -cp "$CP:/tmp/classes" org.apache.pdfbox.pdmodel.font.PdfFontSubstitutes mapper /w/mapper.txt
java -cp "$CP:/tmp/classes" org.apache.pdfbox.pdmodel.font.PdfFontSubstitutes tables /w/system
```

`09-substitutes`, `mapper.txt` and `10-type1` were added later; the other files were
kept from their first generation.

## Packed

Every file named here but this README is checked in packed, as
`../pdf-font.pack.zip` (see "Packed directories" in `../README.md`): a
deflated zip holding the stored zip `pdf-font.zip` of the files, byte for
byte, which the tests read with froe's `ZipInputStream` port. After
regenerating the files here as above, run `python3
../generator/pack_fixtures.py pack pdf-font` from `tests/fixtures/tika`
(then `verify pdf-font`) and delete them, keeping this README; `expand
pdf-font` writes them back.
