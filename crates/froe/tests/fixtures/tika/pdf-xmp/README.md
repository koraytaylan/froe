# pdf-xmp

82 one-page PDFs, each with a crafted XMP packet as the catalog's
`/Metadata` stream. Every packet goes through Tika 1.28.5's
`PDMetadataExtractor` over jempbox 1.8.17. The `.expected`, `.meta` and
`.values` files are what the image (`apache/sling:14`) wrote for them.
A `.values` line is a metadata name, a tab, and one of its values as
hexadecimal UTF-16 units, in `getValues` order.

`cases.txt` names the cases. They cover:

- **Well-formed packets:**
  - a full packet;
  - empty packets, and packets with no `rdf:Description`;
  - namespaces declared on `rdf:RDF` only;
  - properties as attributes;
  - schemas split across several descriptions;
  - two prefixes for one namespace, in both attribute orders;
  - a Dublin Core schema under another prefix;
  - language alternatives (several languages, a missing `xml:lang`,
    empty items, duplicate languages);
  - nested `rdf:li` elements;
  - text split by a processing instruction or a child element;
  - character and entity references;
  - blank values;
  - bags, sequences and plain values for `dc:creator` and
    `dc:contributor`;
  - a description nested inside a value;
  - a default namespace.
- **Dates:** jempbox `DateConverter` input in 13 forms. These include a
  lenient overflow, offsets, and too short a date. One PDF date form
  sends jempbox to its `SimpleDateFormat` fallback, which froe refuses.
- **Integers that fail to parse:** `xmp:Rating` and `pdfaid:part`.
  Their `NumberFormatException` escapes, so the parse fails with
  `TikaException`.
- **`PDF/A` identification:** a conformance with no part, and a part
  with no conformance.
- **Media management:** history events with missing or bad fields,
  `DerivedFrom` with only some of its fields, and `RenditionOf`.
- **Malformed XML:** recorded as `X-TIKA:EXCEPTION:warn`. The cases are
  an unclosed element, a truncated packet, a mismatched end tag, an
  unbound prefix, an invalid character, a NUL character, content after
  the root, non-XML text, an undeclared entity, malformed UTF-8 and an
  empty stream.
- **Encodings:** UTF-16 with a byte order mark, and declared ISO-8859-1.
- **Streams:** a Flate-encoded packet; a broken Flate stream; a
  `/Metadata` dictionary that is not a stream (`pdf:hasXMP` false).
- **Nodes that split text:** comments, CDATA sections (empty, adjacent,
  holding markup) and entity references. Tika's `DocumentBuilderFactory`
  keeps all three as nodes of their own, and jempbox reads the last text
  node of an element.
- **Document types:** plain, `SYSTEM`, and with an internal subset holding
  entities, a redeclared entity, attribute defaults, a `#FIXED` namespace
  declaration and an element declaration (whose whitespace becomes
  ignorable).
- **Entities froe refuses:** an entity whose text holds markup, and an
  undeclared entity next to an external subset that is never loaded.
- **Line ends and encodings:** CR LF and lone CR; windows-1252, UTF-16LE
  with a byte order mark, UTF-16BE declared as UTF-16, UTF-8 with a byte
  order mark, us-ascii and ISO-8859-15.
- **Date fallbacks:** dates in jempbox's `SimpleDateFormat` fallback, and
  dates whose offset `DateUtils.formatDate` ignores.

`dates.txt` holds jempbox's `DateConverter.toCalendar` over 77 crafted
strings, as `DateUtils.formatDate` writes the result. Each line is the
input as hexadecimal UTF-16 units (`-` for the empty string), a tab, then
the date, `NULL`, `IO` or `RT <class>`. It comes from
`generator/XmpDates.java`, run in the image with the jempbox jar on the
class path. The image's default locale is `en_US` and its time zone is
`GMT`.

## How they were generated

1. Write the inputs with the same class path as `GenPdf` (see
   `../README.md`):
   `javac -cp $CP GenPdfXmp.java && java -cp .:$CP GenPdfXmp <out>/pdf-xmp`
   (`generator/GenPdfXmp.java`).
2. Extract them with `extract.jsp` in the running image, exactly as for
   `pdf/`, with `metadata=1`. No `.expected` file needs `compact.py`.
   For the `.values` files, use a copy of `extract.jsp` that skips
   `.values` inputs in `isInput` and, after writing `.meta`, writes
   `<stem>.values`: for each name in `TreeSet` order, for each of its
   `getValues`, the name, a tab, the value's UTF-16 units as `%04x`, and
   a newline.

Note for step 2: in a fresh container, create `/apps/froe/tika` (a
`sling:Folder`) before uploading `html.jsp`.

## Packed

Every file named here but this README is checked in packed, as
`../pdf-xmp.pack.zip` (see "Packed directories" in `../README.md`): a
deflated zip holding the stored zip `pdf-xmp.zip` of the files, byte for
byte, which the tests read with froe's `ZipInputStream` port. After
regenerating the files here as above, run `python3
../generator/pack_fixtures.py pack pdf-xmp` from `tests/fixtures/tika`
(then `verify pdf-xmp`) and delete them, keeping this README; `expand
pdf-xmp` writes them back.
