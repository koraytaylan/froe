# Tika zip-based document parsers: ODF, flat ODF, IDML, XLZ

What the pinned image's Tika 1.28.5 (`apache/sling:14`, Temurin 21.0.10)
hands Oak 1.90.0 for packaged and flat OpenDocument files, InDesign
packages and XLIFF archives, and how froe reproduces it. The chain around
the leaf parser (XHTML head newlines, `SafeContentHandler`,
`SecureContentHandler`, write limit, four `X-Parsed-By` values under
`OSGi`) is in `tika-parsers.md`; the XML parsing is the XML port's
(`crate::tika::xml::sax`, `XMLReaderUtils.parseSAX` over JDK 21's
Xerces). Code: `crates/froe/src/tika/{zip,mime,odf,flatodf,idml,xlz}/`.
Vectors: `crates/froe/tests/fixtures/tika/{zip,mime,odf,flatodf,idml,xlz}.zip`
(generators and READMEs in the directories of the same names).

Sources read, at the image's versions: JDK 21.0.10
`java/util/zip/{ZipInputStream,InflaterInputStream,Inflater,ZipCoder,
ZipUtils,ZipEntry}.java`, `native/libzip/zlib/{inflate,inftrees,inffast}.c`
(zlib 1.3.1); `tika-parsers-1.28.5` `odf/*`, `indesign/*`, `xliff/*`,
`xml/{XMLParser,ElementMetadataHandler,MetadataHandler,
AttributeMetadataHandler,AttributeDependantMetadataHandler,
AbstractMetadataHandler}`; `tika-core-1.28.5` `sax/{XHTMLContentHandler,
ElementMappingContentHandler,TeeContentHandler,
EndDocumentShieldingContentHandler}`, `sax/xpath/*`, `metadata/*`,
`extractor/*`, `mime/tika-mimetypes.xml`.

| Parser | API | froe |
|---|---|---|
| `odf.OpenDocumentParser` (18 types) | `odf::parse_odf` | exact |
| default detector (`MimeTypes`) | `mime::detect` | exact |
| `odf.FlatOpenDocumentParser` (4 types) | `flatodf::parse_flat_odf` | exact |
| `indesign.IDMLParser` | `idml::parse_idml` | exact |
| `xliff.XLZParser` | `xlz::parse_xlz` | exact |

## 1. The zip layer (`zip`)

Oak hands Tika a stream (`TikaInputStream.get(stream)`: no file, no open
container), so every parser here takes its `ZipInputStream` branch;
`ZipFile` is never reached.

- **zlib and `Inflater`.** `crate::zlib::Inflater`: zlib 1.3.1's
  `inflate.c`, `inftrees.c`, `inffast.c` (the JDK's bundled copy) state
  machine for state machine, behind `java.util.zip.Inflater` — `setInput`,
  `inflate(byte[])`, `needsInput`, `finished`, `getRemaining`,
  `getBytesRead/Written`, `reset` (pending output kept as the JDK keeps it).
  The input a call consumes and the output it produces match call for call;
  errors keep zlib's messages (`invalid stored block lengths`, `invalid
  distance too far back`, …), and the output a throwing call discarded
  counts in `getBytesWritten`. Specified in `zlib-deflate.md` §3; the zip
  reader no longer carries its own copy.
- **`ZipInputStream`.** 512-byte `PushbackInputStream` fills, `readLOC`
  (signature, flag bit 0 → `ZipException("encrypted ZIP entry not
  supported")`, names through `ZipCoder` UTF-8 — malformed bytes throw
  `IllegalArgumentException` — ZIP64 extra sizes), STORED (sizes from the
  header, CRC checked on the read that delivers the last byte; STORED with
  a data descriptor throws), DEFLATED (`InflaterInputStream.fill`,
  `readEnd`: descriptor with or without signature, ZIP64 descriptor sizes,
  `invalid entry size/compressed size/CRC`, EOF as `Unexpected end of
  ZLIB input stream`), unknown methods throwing `invalid compression
  method` on the first read, a truncated header ending the entries.
  `available()` is 1 until an entry's data ends. `position()` is the count
  of bytes read from the stream beneath — the `TikaInputStream` position
  `SecureContentHandler` weighs the output against.

The parsers read an entry as Java does: XML entries through the XML port's
`parse_stream` over the zip stream itself (so Xerces' read sizes, the
stream's exceptions mid-parse and what is left for the next reader are
the image's), other entries to their end; the next `getNextEntry` closes
the entry, and its exception fails the parse.

## 2. `OpenDocumentParser`

`xhtml.startDocument()`, then an `EndDocumentShieldingContentHandler`
over it; entries in archive order (`handleZipStream`):

- no entry at all: `IOException("No entries found in ZipInputStream")`;
- name containing `manifest.xml`: `checkForEncryption` — an
  `encryption-data` element throws `EncryptedDocumentException`, other
  `SAXException`s are swallowed, an `IOException` escapes; the entry is
  then dispatched as any other (an `xmanifest.xmlcontent.xml` is parsed
  twice, the second time from where Xerces stopped);
- `mimetype`: `Content-Type` = the UTF-8 text, trimmed;
- `meta.xml`: `OpenDocumentMetaParser` (an `XMLParser`: any `SAXException`
  becomes `TikaException("XML parse error")` and fails the parse at once),
  then a non-empty `cp:subject` becomes the description if there is none;
- name ending in `content.xml` or `styles.xml`: `OpenDocumentBodyHandler`
  behind `NSNormalizerContentHandler`. Its `SAXException`s (Xerces',
  `SecureContentHandler`'s) are collected and the first is thrown after
  the last entry; a write limit or `EncryptedDocumentException` is thrown
  at once, an `IOException` or `RuntimeException` escapes;
- name containing `Thumbnails/` or `Pictures/`: an embedded document (no
  `outputHtml`) into `EmbeddedContentHandler(handler)`, `handler` being
  the parser's `XHTMLContentHandler` behind the shield (`odf::picture`).
  A `Pictures/` entry's `Content-Type` is what the image's default
  detector gives it with the entry name as `resourceName` (§2a); a
  thumbnail gets none. Oak's `AutoDetectParser` (`TypeDetector`) then
  parses it into `EmbeddedContentHandler(BodyContentHandler(...))`: an
  empty entry throws `ZeroByteFileException` (swallowed); otherwise
  `CompositeParser` walks the normalized type's supertypes to a parser.
  `EmptyParser` (configured or the fallback), `GDALParser` and
  `GeoParser` write nothing; a parser that cannot link throws
  `NoClassDefFoundError` (the parse fails); `TextAndCSVParser` (every
  `text/` type) throws a swallowed `TikaException` before any output
  unless `HtmlEncodingDetector` or the type finds a charset, and then
  writes the text as a paragraph (`registry/text_and_csv.rs`);
  `DcXMLParser` (`application/xml`, its specializations, SVG) writes a `p`
  holding a space per start tag and the character data, closed in a
  `finally` (a Xerces error is a swallowed `TikaException`; the
  container's write limit or ratio check propagates), and its own newline
  after it. Every other parser runs as it does at the top level, its
  reads of the entry followed as `tika-parsers.md` §7 describes; a Java
  `Error` it throws (`NoClassDefFoundError`, `OutOfMemoryError`) is not
  swallowed and fails the parse, and the parse of a package holding this
  one. `ChmParser` catches a failing read's `IOException` in
  `ChmExtractor`, so a CHM picture fails the package with
  `NoClassDefFoundError` (TagSoup) unless the extractor refuses its bytes,
  whose exception is swallowed (`tika-docs.md` §2). The
  entry is read whole first, except where its parser reads nothing past
  the detector's 64 KiB prefix (`EmptyParser`, an absent or unlinked
  parser, `TextAndCSVParser` finding no charset): the rest is then
  inflated and checked without being held, however large. A read failure
  fails the parse at the next entry, unless the write limit or
  `SecureContentHandler` stops it first on the text the parser wrote
  before its read met the failure. Each event is weighed against the
  position beneath the zip stream after the reads Java's
  `TikaInputStream` made to serve it (`tika-parsers.md` §7);
- `Basic/` macros: not extracted (`extractMacros` is false in Oak's
  configuration).

`endDocument` reaches `XHTMLContentHandler` only if a body entry was
parsed to its end, so an archive without `content.xml`/`styles.xml`
yields no text at all, not even the head. The head goes out with the
first body content, with the metadata read by then: `meta.xml` before
`content.xml` shows (one newline per value), after it does not.

### `OpenDocumentBodyHandler`

- **Text nodes.** Characters pass only when the innermost element is in
  the `text` namespace (but `page-number`, `page-count`) or is
  `svg:title`/`svg:desc`, and nothing is inside `text:*-template`,
  `text:*-style` or `table:covered-table-cell`.
- **Mapped elements** (`ElementMappingContentHandler`): `line-break` →
  `br`, `list-item` → `li` (a tab before it), `a` → `a`, `draw:object`,
  `draw:text-box` → `div`, `table`/`table-row`/`table-cell` →
  `table`/`tr`/`td`, `svg:title`/`desc` → `span`.
- **Own handling.** `text:h` → `h1`…`h6` from `Integer.parseInt` of
  `text:outline-level` (non-number: `NumberFormatException`, which escapes
  at once), ended in the text namespace — so no newline after a heading.
  `text:list` → `ul`/`ol`. `text:p` → `p`, nested ones a space before and
  after. `text:s` → one space (whatever `text:c`). `text:tab`,
  `text:tab-stop` → a tab at their end. Any element named `annotation`,
  `note` or `notes` closes the style tags and opens an XHTML `span` with
  the qualified name `p` (no newline, its end is not XHTML).
  `draw:image` writes an `img` even where everything else is filtered.
  `office:binary-data` is an embedded document with no type: empty.
- **Styles.** `style:style` of family `text`/`paragraph` with
  `style:text-properties` (`fo:font-style` italic/oblique,
  `fo:font-weight` bold/bolder or a number over 500 — a leading digit then
  `Integer.valueOf`, which may throw; an empty weight throws
  `StringIndexOutOfBoundsException` — `style:text-underline-style` not
  `none`) give `b`, `i`, `u` around text of spans and paragraphs naming
  them. These are inline elements: they add no text.
- **Quirks kept.** `NSNormalizerContentHandler` maps element namespaces
  `http://openoffice.org/2000/X` but passes the original attributes, so
  OpenOffice 1.x attributes (`text:style-name`, `text:outline-level`) are
  not seen. Ignorable whitespace is written: Xerces reports it only under
  a DTD declaring element content, and `XHTMLContentHandler` passes it on
  filtered, without starting the body (pinned against the image).

### `OpenDocumentMetaParser`

A `TeeContentHandler` of, in order: `ElementMetadataHandler` for ten
Dublin Core elements (trimmed, deduplicated, `rdf:Bag`/`rdf:li` aware;
`dc:creator` and `dc:contributor` multi-valued), `meta:creation-date`,
`dc:date` (modified), `dc:subject` (`cp:subject`), then
`MatchingContentHandler`s for `meta:keyword`, `editing-duration`,
`editing-cycles`, `initial-creator`, `generator` (`MetadataHandler`:
untrimmed, joined to a previous value with `", "`), the user-defined
fields (`custom:` + `meta:name`, the name kept from one field to the next)
and 22 document statistics (`AttributeMetadataHandler`, on attributes in
the new namespace only). The `sax.xpath` matchers are ported with their
reference identities. Only the number of values and `dc:title` reach the
text.

## 2a. The default detector (`mime`)

`EmbeddedDocumentUtil.getDetector()` with no detector in the context is
`TikaConfig.getDefaultConfig().getDetector()`. A probe page in the running
image lists it: a `DefaultDetector` of [the tika-parsers bundle's
registered `DefaultDetector` (`OverrideDetector`, `MimeTypes`), `MimeTypes`].
The services file's `POIFSContainerDetector`, `ZipContainerDetector` and
`BPListDetector` do not load under `OSGi`. Without
`Content-Type-Override`, `OverrideDetector` answers octet-stream, so the
answer is `MimeTypes.detect` over the bundled `tika-mimetypes.xml`
(`crates/froe/src/tika/mime/tika-mimetypes.xml`, trailing blanks removed),
which `mime::reader` reads as `MimeTypesReader` does: aliases,
`sub-class-of` parents (raw, not normalized), globs in document order
against the registry as it stands, magic clause trees (`and`/`or`/
`minShouldMatch`), root-XML.

`detect`:
1. reads a 64 KiB prefix;
2. evaluates the 697 magics sorted by priority, size and type (all
   descending), stopping below the first match's priority. `MagicDetector`
   matches at offsets over a zero-padded buffer, with masks, ignore-case and
   regexes (`lookingAt` over ISO-8859-1 text, through `crate::regex`);
3. for an `application/xml` or `text/html` match, reads the root element
   with the XML port (`XmlRootExtractor`, halving the data on a
   `CharConversionException`). It picks the first root-XML type by name,
   or, for XML without a root, `text/html` if an HTML magic matches, else
   `text/plain`;
4. without any match, falls back to `TextDetector`'s statistics;
5. applies the name hint. The name is the last segment of `new
   URI(resourceName).getPath()` (JDK 21's RFC 2396 parser; the whole name
   when the URI is malformed; none for an opaque URI). It is looked up
   among exact names, then extensions (longest first), then the other
   globs, then in lower case. The hint replaces the magic result when it
   equals or specializes one of the candidates.

`mime/uri.rs` follows that parser, authorities included (server or
registry-based, IPv4 and IPv6 literals, scope ids); `decode` replaces
malformed UTF-8 escapes with U+FFFD, as the JDK does. Magic and glob
regexes run to completion on `crate::regex`.

## 3. `FlatOpenDocumentParser`

One `parseSAX` of the whole input into `FlatOpenDocumentParserHandler`,
which switches on local names in any namespace: from an element named
`meta` to its end, events go to the meta handlers; from one named `body`
to its end, to `OpenDocumentBodyHandler` — here *in front of*
`NSNormalizerContentHandler`, so it sees the original namespaces;
elsewhere nowhere. A `text:meta` in the body therefore sends the rest of
the body to the meta handlers, and its end drops everything up to the end
of the body. Ignorable whitespace and `endDocument` are dropped.
`xhtml.endDocument()` runs in a `finally`: a failed parse still writes the
head, and a write limit met there replaces the exception.

## 4. `IDMLParser`

Entries in order: `mimetype` sets the `Content-Type` (untrimmed);
`META-INF/metadata.xml` goes to `XMPMetadataExtractor`, which catches
`Throwable` — xmpbox is not in the image, so nothing is added (a valid XMP
packet with `dc:title` adds nothing, checked); names containing
`MasterSpreads` or `Spreads/Spread` are parsed with
`ContentAndMetadataHandler`, then `Integer.parseInt` of the first non-null
`PageCount` of a `Spread`/`MasterSpread` element (none:
`NumberFormatException`); names containing `Stories` are parsed alike.
Each `Content` element is a `p`; nested ones nest. Every exception
escapes at once. Then `SpreadPageCount`, `MasterSpreadPageCount` and
`TotalPageCount` are set and `xhtml.endDocument()` writes the head if no
content did. The counts are fields of the parser instance, which the
image keeps across parses; froe sets what a fresh instance would — only
their number reaches the text.

## 5. `XLZParser`

No `startDocument`; every entry whose name contains `.xlf` goes to
`XLIFF12Parser`, which sets `Content-Type` to `application/x-xliff+xml`
and parses with `XLIFF12ContentHandler` into a new `XHTMLContentHandler`
wrapped around the parser's own. The inner handler's head goes to the
outer one's body: its `html` element ends the outer head (only `head` and
`frameset` are `XHTMLContentHandler`'s `AUTO` elements), its `head`
vanishes, its `meta` and `title` elements and newlines pass, and its
`html` and `body` are never closed — once per `.xlf` entry, so 48 entries
nest `SecureContentHandler` 100 deep and fail the parse, and an XLZ
picture writes each inner head. Block ends get two newlines (the outer handler's and the
inner one's). `file` → `div` with the `original` attribute in an `h1` and
— a bug kept — the `source-language` value added as `original` metadata;
`trans-unit` → `div`; `source`/`target` → `p`; characters only inside
trans-units. `endDocument` (Xerces') sets `file-count` and `tu-count`;
neither handler's own `endDocument` is ever called, so an archive whose
XLIFF writes nothing yields no text.

## 6. Vectors

`zip/`: `GenInflate.java` and `GenZip.java`, run in the image's JVM, record
every `Inflater.inflate` call (inputs fed in varied chunk sizes, mutated
streams) and every `ZipInputStream` read of generated and mutated
archives; `zip/tests.rs` replays them (the `Inflater` ones against
`crate::zlib::Inflater`) (the kept set: 120 streams, 180
archives, and a zlib header naming an unknown method).

`odf/`, `flatodf/`, `idml/`, `xlz/`: `odf/gen_zipdocs.py` (fixed seeds)
writes documents in the shapes LibreOffice and InDesign write — all
document kinds, styles, headers and footers, lists, tables (covered and
repeated cells), notes, annotations, links, frames, images, binary data,
`text:s`/`tab`/`line-break`, tables of contents, old OpenOffice
namespaces, `meta.xml` before and after `content.xml`, manifests
(encrypted too), thumbnails and pictures — with its own zip writer for
archive variations (stored/deflated, data descriptors with and without
signature, wrong CRCs and sizes, corrupt deflate data, encrypted flag,
unknown methods, truncation, malformed names, ZIP64 extras) and malformed
XML. Expected results come from the running Sling (`extract.jsp`).

`mime/`: `mime/gen_mime.py` draws inputs from `tika-mimetypes.xml`
itself (see its README); `detect.jsp` in the running Sling records
`getDetector()`'s answer for each.

The vectors are kept compactly: each directory holds its README and
generator, and `<dir>.zip` beside it the kept `.bin`/`.type`/`.expected`
files (deflated; the tests read them with the `zip` port). The generated
corpora were checked whole, then thinned to a sample that keeps every
probe, two vectors per distinct result status and every vector that alone
reached a line, so that line coverage of `tika::{zip,mime,odf,flatodf,
idml,xlz}` is unchanged (`odf/README.md`, "Kept vectors").

| Corpus | Checked whole: vectors, agreed, refused, differing | Kept: vectors, agreed (4 write limits), refused, differing |
|---|---|---|
| `zip` | 3994 inflate + 3590 zip cases, all, 0, 0 | 798 + 722 cases, all, 0, 0 |
| `mime` | 1600, 1600, 0, 0 | 525, 525, 0, 0 |
| `odf` | 1609, 6301, 41, 0 | 522, 2088, 0, 0 |
| `flatodf` | 450, 1784, 10, 0 | 200, 800, 0, 0 |
| `idml` | 503, 2008, 2, 0 | 220, 880, 0, 0 |
| `xlz` | 502, 2004, 2, 0 | 300, 1200, 0, 0 |

The whole corpora were checked before the String API, PDF and flat ODF
pictures were closed; the kept set now has no refusal (the refusals then
were a write limit splitting a surrogate pair, and `Pictures/` entries
that are PDF or flat ODF documents). Three
archives whose text passes a million characters (`SecureContentHandler`'s
output ratio, `ZIPDOCS_BIG=1`) agreed and are not kept for size.
