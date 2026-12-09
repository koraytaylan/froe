# The image's substitute-font tables

PDFBox's `FontMapperImpl` substitutes a system font for any font a PDF
does not embed. Its choice, and the metrics it then reads, depend only on
the fonts installed in the pinned image. Those fonts are fixed: the 8
DejaVu fonts under `/usr/share/fonts`, plus the `LiberationSans-Regular.ttf`
that PDFBox bundles as its last resort.

## What is here

- `*.sfnt`: each font reduced to the tables PDFBox reads for text
  extraction (`cmap`, `head`, `hhea`, `hmtx`, `maxp`, `post`). The tables
  are copied byte for byte, and every other table, `name` included, is
  dropped.
- `catalog.txt`: the `FontInfo` list that `FileSystemFontProvider` builds
  in the image.

All of it was generated in the image by
`tests/fixtures/tika/generator/PdfFontSubstitutes.java`.

## Licenses

The extracts keep their upstream licenses:

- `LICENSE-DejaVu.txt`: the image's
  `/usr/share/doc/fonts-dejavu-core/copyright` (the Bitstream Vera license;
  DejaVu changes are in the public domain).
- `LICENSE-LiberationSans.txt`: the SIL Open Font License 1.1 section of
  PDFBox 2.0.35's `META-INF/LICENSE`.

Both licenses allow redistribution together with software. These files are
metric-table extracts used as data. They are not distributed as fonts, and
not under the reserved font names.
