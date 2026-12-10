# pdf-gaps

75 one-page PDFs for the extraction paths of Tika 1.28.5's PDF parser
(PDFBox 2.0.35, jempbox 1.8.17) that froe once refused, plus two tables of
date vectors. The `.expected`, `.meta` and `.values` files are what the
pinned image (`apache/sling@sha256:8722cd66…`) wrote through
`generator/extract_values.jsp`. That script is `extract.jsp` plus one
`.values` line per metadata value: the name, a tab, and the value as
hexadecimal UTF-16 units. Exception values are not compared, because they
hold stack traces.

`generator/gen_pdf_gaps.py <dir>` writes the PDFs. They cover:

- **Embedded files and attachments.** Name trees with kids, cycles, bad
  keys and duplicates. Text, octet-stream and PDF payloads. Sixteen names
  with one `String` hash, so the `HashMap` bin becomes a red-black tree.
  File-attachment annotations.
- **AcroForm.**
  - `AcroFormDefaultsProcessor` adding `/DA`, `/DR`, `/Helv` and `/ZaDb`
    to shared objects.
  - Field values held in streams.
  - Button values with non-ASCII digits.
  - Signature dates.
- **XFA.** `XFAExtractor` through the JDK's `StAX` reader:
  - templates, datasets, tooltips, rich text, CDATA;
  - split packets and empty or non-stream ones;
  - entity expansions at 21, 2600 and 64001;
  - external DTDs and entities, which `accessExternalDTD` refuses;
  - undeclared entities, unbound prefixes, trailing content;
  - UTF-16, ISO-8859-1, and element-content whitespace;
  - XML 1.1 element and attribute names that a fresh reader fails to
    scan (`:` or an unpaired high surrogate), which fail without the
    recycled `QName` mattering.
- **Metadata.**
  - Octal-escaped info strings.
  - Info dates in `DateConverter`'s alternative formats, zones and
    offsets.
  - XMP packets in UTF-16 (with and without a byte order mark),
    ISO-8859-1, windows-1252, CP037 and UCS-4.
  - XMP with entity references, CDATA, comments and processing
    instructions.
  - XMP dates and integers with non-ASCII digits.
  - XMP dates that reach jempbox's `SimpleDateFormat` fallback.

`pdfbox-dates.txt` and `jempbox-dates.txt` come from
`generator/PdfDates.java`, run in the image. Each line is an input string
as hexadecimal UTF-16 units, a tab, and the result:

- **`pdfbox-dates.txt`:** what `DateConverter.toCalendar` gives, written
  first as `DateUtils.formatDate` and then as Tika's signature format, or
  `NULL`.
- **`jempbox-dates.txt`:** what jempbox's `toCalendar` gives through
  `formatDate`, or `IO` for an `IOException`.

Two-digit years resolve against the clock, as `SimpleDateFormat`'s
default century does. The vectors use years that resolve the same way
through 2078 (the largest is `99`).

The corpus is packed into `pdf-gaps.pack.zip` (`generator/pack_fixtures.py`).
