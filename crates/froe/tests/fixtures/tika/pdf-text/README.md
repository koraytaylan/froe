# PDF text hook logs

What the image's `PDFTextStripper` (PDFBox 2.0.35, configured as Tika
1.28.5's `PDFParserConfig.configure(PDF2XHTML)` leaves it) hands the hooks
`PDF2XHTML` overrides, for every PDF of `../pdf/` (agent E's corpus) and of
`cases/`. `crates/froe/src/tika/pdf/text/tests.rs` runs froe's text engine
over the same files with a recording `TextOutput` and requires the same
log.

## Files

- `digests.txt` — one line per PDF of `../pdf/`: `<name> LOAD` when
  `PDDocument.load` failed, else `<name> <sha256> <lines>` of its log.
- `samples.txt` — the full logs of a few of them, for the failure message.
- `cases/*.pdf` — small hand-made PDFs for paths the corpus does not reach:
  thread beads (with a crop box, and a second page with fewer beads),
  `/ActualText` marked content, `/Rotate` and rotated text matrices, Form
  XObjects (matrix, nesting, transparency group), accent glyphs merged as
  diacritics, `ToUnicode` ligatures, paragraph and list-item detection,
  `TJ`/`Tc`/`Tw`/`Tz`/`Ts`/`TL`/`T*`/`'`/`"`, operator errors, inline
  images, a content array split mid-token, overlapping text, font changes,
  a Type 3 font, inherited page attributes and empty pages.
- `cases-digests.txt`, `cases-samples.txt` — the same for `cases/` (every
  log in full).
- `bidi-vectors.txt` — the image's `java.text.Bidi` (base level, `isMixed`,
  `getLevelAt`, the runs), `PDFTextStripper.handleDirection` and
  `TextPosition.getVisuallyOrderedUnicode` over 120,643 strings: 50,000
  drawn by `java.util.Random(20261209)` from the `POOL` lines (L, R, AL,
  numbers, separators, NSM, BN, brackets, embeddings, isolates, lone
  surrogates) and every string of one to three code points over a 41-code
  point alphabet. It keeps the pools, a SHA-256 per 1000 lines and a few
  hundred full lines; `crates/froe/src/tika/pdf/text/bidi/tests.rs`
  redraws the strings and requires every line.

## Log format

One block per PDF, `#FILE <name>` (the generator also writes the PDF's
MD5 there; the fixtures drop it), then one line per hook call:

| line | hook |
|---|---|
| `SP` / `EP <total> <unmapped>` | `startPage` / `endPage`, with `AbstractPDF2XHTML.showGlyph`'s counters |
| `PS` / `PE` | `writeParagraphStart` / `writeParagraphEnd` (after `super`) |
| `S <text>` | `writeString`; UTF-16 units outside `0x20`–`0x7e`, and `\`, as `\uxxxx` |
| `W` / `L` | `writeWordSeparator` / `writeLineSeparator` |
| `GS` / `GE` | `writePageStart` / `writePageEnd` |
| `AS <ltr>` / `AE` | `startArticle` / `endArticle` |
| `IOE <message>` | an `IOException` caught by `PDF2XHTML.processPage` (then `endPage`) |
| `RTE <class>: <message>` | a throwable that ends the document |
| `LOAD <class>: <message>` | `PDDocument.load` failed |
| `END` | the document finished |

## Regenerating

From `crates/froe/tests/fixtures/tika/generator/`, with the image's
PDFBox class path (the scratch `run.sh` mounts it):

    python3 pdf_text_cases.py <work>/cases
    java -cp <pdfbox> PdfTextHooks.java ../pdf <work>/hooks.txt
    java -cp <pdfbox> PdfTextHooks.java <work>/cases <work>/cases-hooks.txt
    python3 pdf_text_digests.py <work>/hooks.txt ../pdf-text/digests.txt \
        ../pdf-text/samples.txt 0000.pdf,0119.pdf,0390.pdf,0413.pdf,0653.pdf,0679.pdf
    python3 pdf_text_digests.py <work>/cases-hooks.txt ../pdf-text/cases-digests.txt \
        ../pdf-text/cases-samples.txt all
    cp <work>/cases/*.pdf ../pdf-text/cases/

The bidi data (`crates/froe/src/tika/pdf/text/bidi/tables.rs`) and vectors:

    java --add-exports java.base/jdk.internal.icu.impl=ALL-UNNAMED -cp <pdfbox> \
        PdfBidiVectors.java tables ../../../../src/tika/pdf/text/bidi/tables.rs
    java -cp <pdfbox> PdfBidiVectors.java vectors <work>/bidi-vectors-full.txt
    python3 pdf_bidi_vectors.py <work>/bidi-vectors-full.txt ../pdf-text/bidi-vectors.txt

## Packed

Every file named here but this README is checked in packed, as
`../pdf-text.pack.zip` (see "Packed directories" in `../README.md`): a
deflated zip holding the stored zip `pdf-text.zip` of the files, byte for
byte, which the tests read with froe's `ZipInputStream` port. After
regenerating the files here as above, run `python3
../generator/pack_fixtures.py pack pdf-text` from `tests/fixtures/tika`
(then `verify pdf-text`) and delete them, keeping this README; `expand
pdf-text` writes them back.
