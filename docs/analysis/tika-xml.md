# Tika XML parsing: Xerces port and the XML-family parsers

What the pinned image's Tika 1.28.5 (`apache/sling:14`, Temurin 21.0.10)
hands Oak 1.90.0 for XML documents, and how froe reproduces it. The chain
around the leaf parser (XHTML head newlines, `SafeContentHandler`, write
limit, four `X-Parsed-By` values under `OSGi`) is in `tika-parsers.md`.

Code: `crates/froe/src/tika/xml/` (the Xerces port and `sax` API),
`crates/froe/src/tika/{dcxml,fictionbook,dif,wordml,spreadsheetml,xliff}/`.
Vectors: `crates/froe/tests/fixtures/tika/{xml,svg,fictionbook,dif,wordml,spreadsheetml,xliff}.zip`
(generators and READMEs in the directories of the same names).

Sources read, at the image's versions: tika-core 1.28.5
(`utils/XMLReaderUtils.java`, `sax/{TextContentHandler,EmbeddedContentHandler,
OfflineContentHandler,TaggedContentHandler,TeeContentHandler,XHTMLContentHandler}.java`,
`metadata/{Metadata,Property,TikaCoreProperties,DublinCore,Office,MSOffice,
OfficeOpenXMLCore,OfficeOpenXMLExtended}.java`), tika-parsers 1.28.5
(`xml/{XMLParser,DcXMLParser,FictionBookParser,ElementMetadataHandler,
AbstractMetadataHandler}.java`, `dif/*`, `microsoft/xml/*`, `xliff/*`),
JDK 21.0.10 `java.xml` (`com.sun.org.apache.xerces.internal.impl.*`,
`impl.io.*`, `impl.dtd.XMLDTDValidator`/`XMLNSDTDValidator`/`XMLDTDProcessor`/
`DTDGrammar`, `parsers.AbstractSAXParser`, `util.{XMLChar,EncodingMap,
SymbolTable,XMLStringBuffer}`, `xml.internal.utils.XMLLimitAnalyzer`), and
commons-codec 1.21.0 `Base64` (probed in the image).

| Parser | API | froe |
|---|---|---|
| `xml.DcXMLParser` (`application/xml`, `image/svg+xml`) | `dcxml::parse_xml` | **exact**; refuses the cases in §6 |
| `xml.FictionBookParser` | `fictionbook::parse_fictionbook` | **exact**; embedded binaries as §5 |
| `dif.DIFParser` | `dif::parse_dif` | **exact** |
| `microsoft.xml.WordMLParser` | `wordml::parse_wordml` | **exact** |
| `microsoft.xml.SpreadsheetMLParser` | `spreadsheetml::parse_spreadsheetml` | **exact** |
| `xliff.XLIFF12Parser` | `xliff::parse_xliff` | **exact** |

## 1. `XMLReaderUtils.parseSAX`

A pooled `SAXParser` (`getSAXParserFactory()`: namespace-aware,
non-validating, `FEATURE_SECURE_PROCESSING`, external general and parameter
entities off, `load-external-dtd` and `load-dtd-grammar` off) with a
security manager whose entity expansion limit is **20**. The pool resets a
parser after use; the reset keeps that limit (checked in the image).
`AbstractXML2003Parser` builds a fresh parser with `getSAXParser()`: same
configuration. The handler is always wrapped in `OfflineContentHandler`,
whose `resolveEntity` returns an empty stream; with external entities off it
is never asked.

What follows from the configuration:

- The JDK's `XMLSecurityManager` limits under FSP: entity expansions 20
  (every declared internal entity start — in content, in attribute values,
  nested; not the document entity, built-ins, char refs, skipped entities),
  1000-character names (and namespace URIs when the scanner binds), 10000
  attributes per element, 50 000 000 total entity characters, 1 000 000 per
  parameter entity, 3 000 000 general entity replacement. Element depth and
  general entity size are unlimited.
- Fatal errors throw at once (`SAXParseException`); there are no
  recoverable errors in non-validating mode that reach Tika.
- An undeclared entity is skipped (no text) only when the document has an
  external DTD and is not `standalone="yes"`; otherwise `EntityNotDeclared`.
  An external general entity is skipped in content and fatal in attribute
  values. External DTDs and external parameter entities are never read.
- Java encoding names are allowed (`allow-java-encodings`): a declared
  encoding `EncodingMap` does not know goes to `InputStreamReader` as
  written (`Cp1252`, `SJIS`, `utf8`), and one the JDK lacks throws
  `UnsupportedEncodingException`.

## 2. The port (`tika/xml/`)

Method by method, so that the buffer arithmetic that decides where
character data is split is the same. One `Parser` struct holds the state
of the components (entity manager and scanner, document and DTD scanners,
validator, SAX adapter).

- **Input** (`input.rs`): `RewindableInputStream` (4 detection bytes, the
  first direct read capped at 28 bytes, single bytes until the XML
  declaration is scanned, `available()` 0 meanwhile), `UTF8Reader`,
  `UTF16Reader`, `UCSReader`, `ASCIIReader`, `StringReader` for internal
  entities. Every other encoding goes through `InputStreamReader`
  (`decoder.rs`): `StreamDecoder` (8192-byte buffer, `read0`'s two-char
  read for single characters, blocking at most once, `decoder.reset()` at
  the end of input) over a `CharsetDecoder` with `REPLACE` semantics
  (U+FFFD per malformed or unmappable sequence; an incomplete sequence at
  the end is malformed). EBCDIC detection (`4C 6F A7 94`) reads through a
  `BufferedReader` (8192 chars, `read1`/`fill`) over a CP037
  `InputStreamReader`; an encoding from the declaration gets a plain
  `InputStreamReader`. The decoder is `crate::java_charset`'s
  `CharsetDecoder` for the name (`decoder::jdk_decoder`, `Charset.forName`
  over every charset of the image's JDK), single-byte and multi-byte
  alike.
  Encoding detection: BOMs, UCS-4 (BE/LE; the unusual octet orders are
  fatal), UTF-16 without BOM, else UTF-8.
- **`UCSReader`**: its byte buffer is per reader and persists across
  reads; an odd UCS-2 byte count makes the last character read a stale
  byte, which froe reproduces when this reader wrote it and refuses
  otherwise (the buffer then comes from an earlier parse).
- **Buffers**: the document entity's 8192 characters and each internal
  entity's 1024 come from a `ThreadLocal` pool in the image, so a read
  past what this parse wrote would see an earlier parse's characters. froe
  tracks a high-water mark per buffer and refuses such a read.
- **Scanning** (`scanner.rs`, `markup.rs`, `document.rs`, `element.rs`):
  `XMLEntityScanner` (newline normalization at buffer boundaries,
  `scanContent`, `scanLiteral`, `scanData`, `skipString`, name limits),
  the XML declaration and version detection, the prolog, content and
  trailing-misc drivers, start and end tags with both namespace modes
  (the scanner binds when no `DOCTYPE` was seen; otherwise
  `XMLNSDTDValidator` does, after defaulting), entity and character
  references, CDATA, comments, PIs.
- **Chunking**: a `characters` event is one `scanContent` run plus, when
  the run did not stop at markup, one more run buffered behind it; `]`
  and `\r` end runs; each built-in reference is a one-character chunk;
  each character reference a chunk; CDATA comes as the `scanData` pieces;
  zero-length `characters` are dropped, zero-length ignorable whitespace
  is not.
- **DTD** (`dtd.rs`): the internal subset (element, attribute-list,
  entity and notation declarations, PIs, comments, parameter-entity
  references between declarations; conditional sections are fatal there),
  with what `DTDGrammar` keeps: content type (EMPTY, ANY, MIXED,
  CHILDREN), attribute defaults (first declaration wins, non-CDATA
  defaults normalized — an all-space one throws
  `StringIndexOutOfBoundsException`), entities (first wins).
- **Validator** (`pipeline.rs`): in element-only content, whitespace
  outside CDATA is `ignorableWhitespace`; declared defaults are added and
  specified non-CDATA values normalized; then `AbstractSAXParser` drops
  `xmlns` attributes and reports prefix mappings.
- **XML 1.1** (`chars11.rs`, `scanner11.rs`, `document11.rs`): a
  `version="1.1"` the version detector sees switches to
  `XML11EntityScanner` (NEL and LSEP as line ends in the document entity,
  `\r` folding a following NEL, `XML11Char` classes with supplementary
  names as surrogate pairs, `scanData` stepping back one character on a
  partial delimiter, `scanLiteral` never resetting the whitespace
  positions), `XML11DocumentScannerImpl` (attribute values with every
  space normalized, `isInvalidLiteral` rejecting C0/C1 controls in
  literals while character references may name them, NEL/LSEP in public
  IDs), `XML11NSDocumentScannerImpl` (attributes added before their value
  is scanned, `xmlns:p=""` undeclaring a prefix, no
  `EmptyPrefixedAttName`) and `XML11NSDTDValidator`. Its attribute values
  look entity references up in `XMLEntityManager`'s own map, which the DTD
  never fills: a reference to any entity but the five built-ins is
  `EntityNotDeclared` unless the document has an external DTD and is not
  standalone. Static `XMLChar` calls the 1.1 scanners inherit (prolog
  spaces, the `<` + name start of a stray root, pubid characters, high
  surrogates) stay XML 1.0.

Verification: `SaxDump.java` (in the `xml` fixtures) prints every SAX event
with exact chunk boundaries; over all 3124 generated `xml` inputs and the
1628 inputs of the other corpora, froe's events, chunks, attribute values,
prefix mappings and throw points matched the image's for every input it did
not refuse. The `InputStreamReader` path is also checked in the unit
tests (`decoder_tests.rs`) over `java_charset`: every `n*` vector, at the
four write limits.

## 3. API (`tika::xml::sax`)

`sax::parse(bytes, &mut dyn ContentHandler, &dyn JavaCharsets) ->
Result<(), SaxError>` and `sax::parse_stream(&mut dyn ByteStream, …)`.
`ContentHandler` has `start_element(uri, local_name, qname, &[Attribute])`,
`end_element`, `characters(&[u16])` and defaulted `ignorable_whitespace`,
`start_prefix_mapping`, `end_prefix_mapping`, `processing_instruction`,
`end_document`, `comment`, `start_cdata`, `end_cdata`, `entity_reference`,
`bytes_read(total)`. `Attribute { uri, local_name, qname,
value: Vec<u16> }`. `SaxError::{Handler(Halt), Parse, Other, Undecidable}`:
the port refuses only where Xerces reads what its thread's pooled buffers
or recycled `QName` kept from an earlier parse (`Undecidable::JvmHistory`).
Two more entry points drive the same scanner:

- **`sax::parse_dom`** is `XMLReaderUtils.buildDOM`, which the PDF parser's
  XMP uses. It sets `create-entity-ref-nodes`, so a general entity reference
  reaches `entity_reference` alone. Comments and CDATA reach the lexical
  hooks.
- **`sax::parse_stax`** is the JDK's SJSXP `XMLStreamReader`, which
  `XFAExtractor` uses. It has fresh buffers (reads past what was written
  are zeros) and the JDK's limit of 64000 entity expansions. An external
  DTD or entity fails as the image's `accessExternalDTD` makes it fail.
  An XML 1.1 element or attribute name that `scanQName` rejects (`:` or
  an unpaired high surrogate) leaves its character unread. The tag then
  fails with `ElementUnterminated` or `EqRequiredInAttribute`, as the image
  does. The recycled `QName` only names things in the message, so this
  mode does not refuse here.
`xml::leaf` holds the shared pieces: the outcome mapping, Java `finally`
semantics, raw writes, `ElementMetadataHandler`, commons-codec Base64.

## 4. The leaf parsers

- **`XMLParser`** (`DcXMLParser`, `FictionBookParser`; `DIFParser` copies
  it): `startDocument`, `<p>`, then `parseSAX` with the text handler
  writing to the parser's *own* handler — `SecureContentHandler` and the
  write-out handler, not `XHTMLContentHandler` — and `</p>` and
  `endDocument` in a `finally` block. A failure therefore keeps its text
  (Oak indexes the failure regardless), and an exception the `finally`
  block throws — the write limit, reached by the closing newline — replaces
  the parse error.
- **`DcXMLParser`**: `TextContentHandler(addSpace)`: a space per start tag,
  character data and ignorable whitespace as delivered. Twelve
  `ElementMetadataHandler`s for Dublin Core elements fill metadata; the
  head is written when `<p>` opens, so they never reach the text.
- **`FictionBookParser`**: text without spaces; a `binary` element's text
  is Base64-decoded (lenient: other bytes skipped, `=` ends) and parsed as
  an embedded document with `outputHtml`, into the raw handler: the `id` as
  text, then the body. Every start tag re-decides `binaryMode`.
- **`DIFParser`**: writes only fixed labels and the chunks of
  `Entry_Title` and the four bounding coordinates, each chunk separately;
  every chunk is pushed on a stack each end tag pops, so a container with
  too few chunks throws `EmptyStackException`.
- **`WordMLParser` / `SpreadsheetMLParser`**: through `XHTMLContentHandler`
  (filtered, with lazy head: `o:DocumentProperties` may set the title and
  metadata the head shows); local names compared lowercased, so
  `w:binData` and `o:DocumentProperties` never start `WordMLHandler`'s
  exclusion though their end tags end it. Pictures are embedded documents
  with no type (`EmptyParser`). `xhtml.endDocument()` in `finally`.
- **`XLIFF12Parser`**: through `XHTMLContentHandler`, never ended: a
  document without `file`, `trans-unit`, `source` or `target` writes
  nothing. `trans-unit` divs carry the element's attributes, so a `class`
  of `package-entry` counts for `SecureContentHandler`.

## 5. Embedded documents

`FictionBookParser`'s binaries: empty data is `ZeroByteFileException`
(swallowed) whatever the type; `application/xml` and `image/svg+xml` are
parsed by `dcxml` into `BodyContentHandler` (the text and the newline after
`</p>`; a parse failure is a `TikaException`, swallowed, keeping its text);
every other type goes through `tika::embedded`, which serves only parses
known to be empty (it refuses `image/png`, `text/plain` via
`TextAndCSVParser`, RTF, unknown types…). `WordMLParser`'s pictures have no
type and always reach `EmptyParser`.

## 6. Not reproduced, and why

- **C1 controls and other characters `SafeContentHandler` would replace,
  in text written to the raw handler** (`DcXMLParser`, `FictionBookParser`,
  `DIFParser`): Oak gets them unfiltered, but `Document` has no unfiltered
  write. Refused until it gains one (`Document::characters_raw`).
- **Stale pooled buffers**: a read past this parse's data in a
  `ThreadLocal` buffer (an odd UCS-2 byte count whose stale byte an earlier
  parse wrote, some entity edge cases).
- A write limit splitting a surrogate pair (`Document::finish`).
- Embedded documents `tika::embedded` does not serve (§5). Unknown or
  unparsable types (`x-unknown/type`, a malformed content type) need
  `CompositeParser`'s supertype walk (to `application/octet-stream` and
  `EmptyParser`) in `tika::embedded` and the MIME registry; RTF, CSV/text
  and HTML binaries need those parsers.

## 7. Vectors

Generated by `gen_xml.py` / `gen_docs.py` in the fixture directories;
expected results from `sling.sh extract` in the running image.

| Corpus | Inputs | Agreed (× 4 write limits) | Refused |
|---|---|---|---|
| `xml` | 2943 | 11756 | 6 |
| `svg` | 124 | 496 | 0 |
| `fictionbook` | 306 | 928 | 75 |
| `dif` | 304 | 1212 | 1 |
| `wordml` | 301 | 1204 | 0 |
| `spreadsheetml` | 296 | 1180 | 2 |
| `xliff` | 297 | 1181 | 4 |

No vector differs. The `xml` refusals: 4 write limits splitting a
surrogate pair (the `String` API only) and 2 odd UCS-2 inputs reading a
recycled buffer (`Undecidable::JvmHistory`). The 85
documents in multi-byte JDK charsets refused before `java_charset` served
`InputStreamReader` now agree (two of them up to a write limit that
splits a surrogate pair).
