# Tika text extraction as Oak runs it in the pinned image

What text Oak 1.90.0 indexes for a binary, specified closely enough that froe
writes the same string (or the same `TextExtractionError`) for every input the
module accepts. That means every parser the image's Tika dispatches to,
whether it produces text there, and what froe reproduces. Code:
`crates/froe/src/tika/`. Vectors: `crates/froe/tests/fixtures/tika/` (its
README says how they were generated).

## 0. Provenance

All Java was read from the jars inside `apache/sling:14` (image
`d7a80a066df3`: Ubuntu 24.04, Temurin 21.0.10, run as amd64), and nothing
else. Those jars are `tika-core` and `tika-parsers` 1.28.5, `pdfbox` and
`fontbox` 2.0.35, `jempbox` 1.8.17, and `oak-search` and `oak-lucene` 1.90.0,
read from their `-sources` jars at the same versions.

These libraries are absent from the image: POI, TagSoup, juniversalchardet,
ICU4J, commons-compress, Bouncy Castle, xmpbox, NetCDF (`ucar.*`) and
metadata-extractor (`com.drew.*`). DejaVu fonts are installed.

Every expected result was produced by that image's own Tika, running under
`OSGi` inside the running Sling (`extract.jsp`). §2 explains why a
class-path run is not good enough.

## 1. The chain

`FulltextBinaryTextExtractor.parseStringValue0` (oak-search) does the
following:

- It builds an `AutoDetectParser` over Oak's `tika-config.xml`.
  - The detector is `TypeDetector` only.
  - The parsers are `DefaultParser`, plus an `EmptyParser` for archive and
    image types.
  - So the parser is chosen from the `Content-Type` that Oak sets (the
    mapped `jcr:mimeType`). Nothing is sniffed.
- It sets `Content-Encoding` from `jcr:encoding`.
- It parses into a `WriteOutContentHandler(maxExtractLength)`.
- It indexes `handler.toString()`:
  - if the parse completes;
  - or if it stops on the write limit, in which case the prefix is indexed.
- Any other `Throwable`, `LinkageError` included, is indexed as
  `TextExtractionError`.
- An empty binary throws `ZeroByteFileException` before any parser runs.
- Oak reuses one `Metadata` for every value of a multi-valued property.

The text Oak indexes is not the document text alone.

- Each parser writes through `XHTMLContentHandler`. Its formatting
  characters reach the handler:
  - a newline after `<html>` and after `<head>`;
  - one newline per metadata value present when the body starts (every
    name except `title`);
  - the `dc:title` characters, then a newline after `</title>` and after
    `</head>`;
  - a tab before `li`, `dd`, `dt`, `td`, `th` and `frame`;
  - a newline after each block element.
- `SafeContentHandler` replaces code points that XML 1.0 forbids, and
  U+007F–U+009F, with U+FFFD. It does this per `characters` chunk, so a
  surrogate pair split across two chunks becomes two U+FFFD.
- `SecureContentHandler` throws:
  - at element depth 100;
  - at package-entry depth 10;
  - when more than 1,000,000 characters have been written and that is more
    than 100 × the bytes read.
- `WriteOutContentHandler` writes a chunk whole if it fits within the limit.
  Otherwise it writes the part that fits and throws.

`crates/froe/src/tika/sink.rs` models this chain.

## 2. The `OSGi` dispatch

The tika-parsers bundle's activator registers its own `DefaultParser` as a
service. Oak's `DefaultParser` loads parsers through that service. A parse
therefore passes these parsers:

`CompositeParser` → Oak's `DefaultParser` → the bundle's `DefaultParser` →
the leaf parser.

Each of them adds an `X-Parsed-By` value, so there are four values. Types
handled by the configuration's own `EmptyParser` get two values:
`CompositeParser` and `EmptyParser`. Each value is one more newline in the
XHTML head.

A plain class-path run records three values and does not match Oak.

## 3. Every parser the image dispatches to

`registry::TYPES` lists the 223 types that
`AutoDetectParser.getSupportedTypes` reports in the running image, with the
leaf parser for each. The table below groups them by parser.

The "image" column records what the image does with the probe inputs and
with the parser's `parse` method read up to its first failure:

- **text**: the parser writes document text.
- **nothing**: the parser writes no text at all.
- **fails**: every parse throws.

| Leaf parser (`org.apache.tika.parser.`) | Types | Image | froe |
|---|---|---|---|
| `gdal.GDALParser` | 114 | nothing: no `gdalinfo`, returns before any event | **exact** (`""`) |
| `EmptyParser` | 20 | empty XHTML document | **exact** |
| `odf.OpenDocumentParser` | 17 | text | **exact** (`odf::parse_odf`, [`tika-zipdocs.md`](tika-zipdocs.md)); pictures go through `registry` (§8.3) |
| `executable.ExecutableParser` | 6 | fails: `NoClassDefFoundError` POI `IOUtils` | **exact** (Failed) |
| `microsoft.OldExcelParser` | 5 | fails: POI `OldExcelExtractor` | **exact** (Failed) |
| `odf.FlatOpenDocumentParser` | 4 | text | **exact** (`flatodf::parse_flat_odf`, [`tika-zipdocs.md`](tika-zipdocs.md)) |
| `image.HeifParser` | 4 | fails: `com.drew` metadata-extractor | **exact** (Failed) |
| `chm.ChmParser` | 3 | fails: the extractor throws, or `new HtmlParser()` throws `NoClassDefFoundError` (TagSoup) before any entry is decompressed | **exact** (Failed, with the image's throwable; `chm::parse_chm`, [`tika-docs.md`](tika-docs.md)) |
| `wordperfect.WordPerfectParser` | 3 | text | **exact** (`wordperfect::parse_wordperfect`, [`tika-docs.md`](tika-docs.md)) |
| `audio.AudioParser` | 3 | metadata-only head | **exact** (`audio::parse_audio`, [`tika-media.md`](tika-media.md)) |
| `csv.TextAndCSVParser` (`text/plain`, `text/csv`, `text/tsv`) | 3 | fails ("Failed to detect the character encoding") unless an HTML `<meta charset>` is found or `Content-Type` names a charset: only the HTML encoding detector is loaded; a sniffed table fails (`NoClassDefFoundError`, commons-csv) | **exact** (`registry::text_and_csv` over `tika_text`'s reader, [`tika-text.md`](tika-text.md)), top level and embedded |
| `mif.MIFParser` | 2 | text when the HTML encoding detector finds a `<meta charset>` and the version line is `<MIFFile ` + digits ≥ 8; fails otherwise | **exact** (`mif::parse_mif`, [`tika-docs.md`](tika-docs.md)) |
| `microsoft.TNEFParser` | 2 | fails: POI `HMEFMessage` | **exact** (Failed) |
| `audio.MidiParser` | 2 | text (meta events) | **exact** (`midi::parse_midi`, [`tika-media.md`](tika-media.md)) |
| `xml.DcXMLParser` (`application/xml`, `image/svg+xml`) | 2 | text | **exact** (`dcxml`, over the Xerces port `xml::sax`, [`tika-xml.md`](tika-xml.md)) |
| `image.BPGParser` | 2 | fails: POI `IOUtils` | **exact** (Failed) |
| `apple.AppleSingleFileParser` | 1 | embedded parse | **exact** (`applefile::parse_applefile`, [`tika-misc.md`](tika-misc.md)) |
| `dif.DIFParser` | 1 | text | **exact** (`dif`, [`tika-xml.md`](tika-xml.md)) |
| `geo.topic.GeoParser` | 1 | nothing: no gazetteer/model | **exact** (`""`) |
| `asm.ClassParser` | 1 | text (class outline, ASM 9.9.1) | **exact** (`class::parse_class`, [`tika-misc.md`](tika-misc.md)) |
| `mbox.MboxParser` | 1 | text | **exact** (`mbox::parse_mbox`, [`tika-misc.md`](tika-misc.md)); its messages' `TextAndCSVParser` parse is ported (§8.3) |
| `microsoft.onenote.OneNoteParser` | 1 | text; FSSHTTPB fails (`NoClassDefFoundError`, POI) or falls back to the string dump | **exact** (`onenote::parse_onenote`, [`tika-onenote.md`](tika-onenote.md)); decided refusals where the walk outgrows the stack or heap (§7) |
| `pdf.PDFParser` | 1 | text | **exact** (§5) |
| `rtf.RTFParser` | 1 | text | **exact** (§4) |
| `crypto.TSDParser` | 1 | fails: Bouncy Castle | **exact** (Failed) |
| `indesign.IDMLParser` | 1 | text | **exact** (`idml::parse_idml`, [`tika-zipdocs.md`](tika-zipdocs.md)) |
| `microsoft.xml.SpreadsheetMLParser` | 1 | text | **exact** (`spreadsheetml`, [`tika-xml.md`](tika-xml.md)) |
| `microsoft.ooxml.xwpf.ml2006.Word2006MLParser` | 1 | fails: POI `XWPFRelation` | **exact** (Failed) |
| `microsoft.xml.WordMLParser` | 1 | text | **exact** (`wordml`, [`tika-xml.md`](tika-xml.md)) |
| `dbf.DBFParser` | 1 | text | **exact** (`dbf::parse_dbf`, [`tika-misc.md`](tika-misc.md)) |
| `xml.FictionBookParser` | 1 | text | **exact** (`fictionbook`, [`tika-xml.md`](tika-xml.md)); embedded binaries go through `registry` (§8.3) |
| `font.AdobeFontMetricParser` | 1 | text | **exact** (`afm::parse_afm`, [`tika-misc.md`](tika-misc.md)) |
| `font.TrueTypeParser` | 1 | head only (metadata) | **exact** (`ttf::parse_ttf`, [`tika-misc.md`](tika-misc.md)) |
| `grib.GribParser` | 1 | fails: `ucar` NetCDF | **exact** (Failed) |
| `hdf.HDFParser` | 1 | fails: `ucar` NetCDF | **exact** (Failed) |
| `isatab.ISArchiveParser` | 1 | `STUDY null`, then fails (no encoding detector under `OSGi`) | **exact** (`isatab::parse_isatab`, [`tika-docs.md`](tika-docs.md)) |
| `microsoft.MSOwnerFileParser` | 1 | text | **exact** (`msowner::parse_ms_owner`, [`tika-misc.md`](tika-misc.md)) |
| `netcdf.NetCDFParser` | 1 | fails: `ucar` NetCDF | **exact** (Failed) |
| `wordperfect.QuattroProParser` | 1 | fails: POI `DocumentInputStream` | **exact** (Failed) |
| `xliff.XLIFF12Parser` | 1 | text | **exact** (`xliff`, [`tika-xml.md`](tika-xml.md)) |
| `xliff.XLZParser` | 1 | text | **exact** (`xlz::parse_xlz`, [`tika-zipdocs.md`](tika-zipdocs.md)) |
| `mp3.Mp3Parser` | 1 | text (ID3, lyrics); fails with POI `IOUtils` on any MPEG frame | **exact** (`mp3::parse_mp3`, [`tika-media.md`](tika-media.md)) |
| `image.ICNSParser` | 1 | fails: POI `IOUtils` | **exact** (Failed) |
| `image.WebPParser` | 1 | fails: `com.drew` | **exact** (Failed) |
| `image.ImageParser` (`image/x-jbig2`) | 1 | head only (metadata) | **exact** (`jbig2::parse_jbig2`, [`tika-media.md`](tika-media.md)) |
| `iptc.IptcAnpaParser` | 1 | text | **exact** (`anpa::parse_anpa`, [`tika-misc.md`](tika-misc.md)); a format-less message is `Undecidable::JvmHistory` unless `parse_blob` knows the singleton's format |
| `video.FLVParser` | 1 | head only (metadata) | **exact** (`flv::parse_flv`, [`tika-media.md`](tika-media.md)) |

froe reproduces all 223 types exactly through `registry`, up to the
refusals §7 lists. The parsers marked **exact**
with a module name are ported as their own modules, each with a
`parse_<format>` entry point of [`parse`](#6-integrator-api)'s signature
and a `parse` that `registry::run` dispatches to, so both give the same
result.

For a "fails" parser, the missing class is the first thing its `parse`
touches, and that happens before any input-dependent branch. Each such
parser is listed in `registry::unlinked_class`. `GribParser` sets
`Content-Type` to its own type before it fails, which changes nothing.

Every type not in the table is refused, with `Unsupported`.

## 4. RTF (`rtf.RTFParser`, `TextExtractor`)

The RTF port is a line-by-line port of `TextExtractor`.
`crates/froe/src/tika/rtf/` documents each piece. These Tika quirks are
kept, because the text depends on them:

- `\b1` ends bold, the same as `\b0`.
- `unread(-1)` pushes back `0xFF`.
- Parameters wrap like a Java `int`. `\u` takes the low 16 bits.
- Buffered bytes are kept or dropped by the group state current when they
  are pushed.
- A list level outside 0–8 throws `ArrayIndexOutOfBoundsException`, so the
  result is Failed.
- `\bin` is skipped; inside a picture it is read into the embedded
  object, and past the 20 MiB limit (`TikaMemoryLimitException`, nothing
  read) or past the end (`EOFException`, everything read) the exception
  is recorded as `X-TIKA:EXCEPTION:embedded_stream_exception`, the object
  is reset, and the parse goes on.

Charsets come from `\ansicpg` and `\fcharset`. Their canonical names are
resolved as `CharsetUtils.forName` resolves them in the image's JDK; a name
it cannot resolve falls back to US-ASCII. Decoding uses the JDK's own
decoders (`charsets::decode_fixed`); every name the tables give is a
canonical charset of the image's JDK (a unit test checks them all).

Embedded objects behave as follows:

- `\objdata` completion links `RTFObjDataParser` against POI. The result is
  `NoClassDefFoundError`, so the parse is Failed.
- A `\pict` that is empty, or that starts with PNG, JPEG, GIF, BMP, TIFF,
  WMF or EMF magic, adds nothing.
- A picture whose shape properties carry a non-empty `wzDescription` (the
  first value `metadata.get` answers, collected from `{\sp{\sn}{\sv}}`
  exactly as `RTFEmbObjHandler` does) adds nothing either: the name becomes
  the resource name, so detection is skipped, Oak's `TypeDetector` answers
  `application/octet-stream`, and `EmptyParser` writes no body.
- Any other picture goes through the image's default detector and then a
  recursive parse of the detected type, keeping its body only.
  - Under `OSGi` that detector is `DefaultDetector` →
    [`DefaultDetector`(`OverrideDetector`, `MimeTypes`), `MimeTypes`], and
    no container detectors load. `tika/detect/` ports it: the
    tika-mimetypes.xml 1.28.5 magic table (`GenDetectTables.java`), the
    root-XML step and `TextDetector`.
  - `registry::parse_embedded_body` runs the detected type's parser. The
    parse writes through `EmbeddedContentHandler(BodyContentHandler(…))`:
    it has its own `SecureContentHandler` and no write limit, and its
    body events are replayed into the outer XHTML handler.
    `TikaException` is swallowed.
  - Every detected type's parser runs (`TextAndCSVParser` included).

**Verification** (`tests/tika_rtf_tests.rs`), each vector at four write
limits (none, 0, half, length − 1), 0 differences in every corpus:

- `rtf/`: 1500 vectors (`GenRtf.java`: random fragment documents, byte
  mutations, the JDK's `RTFEditorKit` output). 5998 comparisons agree, 2
  vectors refused (pictures detected as a type froe does not parse).
- `rtf-multibyte/`: 300 vectors in code pages 932, 936, 949 and 950 and
  the matching `\fcharset`s, with malformed sequences, decoded by
  `JdkCharsets`; `charset-decodes.txt`, the image's JDK decodes of every
  request froe made over `rtf/` and `rtf-multibyte/`, cross-checks it.
  1200 comparisons agree, none refused.
- `rtf-pict/`: pictures of every kind with and without descriptions. 2092
  comparisons agree, none refused (the pictures detected as text now go
  through `TextAndCSVParser`).
- `detect/`: 3303 byte prefixes, each answered by the image's `OSGi`
  detector. All match.
- `reuse/` (`tests/tika_reuse_tests.rs`): 40 groups, 141 values parsed
  with one `Metadata`, as Oak's `newBinary` does (Content-Type and
  Content-Encoding set once per property). All agree.

## 5. PDF (`pdf.PDFParser`)

`crates/froe/src/tika/pdf/` ports the whole path, split as PDFBox is:

| Module | Ports |
|---|---|
| `cos.rs` | the COS object model |
| `parser/` | `BaseParser`, `COSParser` (lenient, brute-force repairs, trailer rebuild), `PDFParser`, `XrefTrailerResolver`, xref and object streams, `PDFStreamParser` |
| `filter/` | Flate (`crate::zlib::Inflater` driven as `FlateFilter` drives `java.util.zip.Inflater`: 2048-byte reads, 1024-byte `inflate` calls, earlier output kept on a later `DataFormatException`), LZW, ASCIIHex, ASCII85, RunLength, PNG/TIFF predictors, Identity crypt |
| `crypt/` | `StandardSecurityHandler` with the empty password: V1/2/4/5, R2–6, RC4, AES-128/256, SHA-384/512 |
| `font_data/` | standard-14 AFMs, encodings, glyph lists, `CMapParser` and all predefined CMaps, JDK Unicode tables |
| `font/` | `PDFontFactory`, Type1, TrueType (FontBox TTF parser), Type3, Type0 with CIDFontType0/2, and `FontMapperImpl` over the image's fixed font set (8 DejaVu fonts and PDFBox's LiberationSans, shipped as the tables PDFBox reads) |
| `page/`, `text/` | `PDPageTree`/`PDResources`, `PDFStreamEngine`, `LegacyPDFStreamEngine`, `TextPosition`, `PDFTextStripper` as `PDF2XHTML` configures it, and JDK 21's `java.text.Bidi` for `handleDirection` |
| `extract/` | Tika's `PDFParser.parse`, `extractMetadata`, `AbstractPDF2XHTML`/`PDF2XHTML` (pages, paragraphs, annotations, bookmarks, AcroForm values, actions, deferred `IOException`s), XMP through jempbox 1.8.17 |

Tika reads the password from a `PasswordProvider` or the metadata key
`org.apache.tika.parser.pdf.password`; Oak sets neither, so it is `""`. A
wrong password throws `EncryptedDocumentException`: Failed.

**Verification** (`tests/tika_pdf_tests.rs`, every vector at four write
limits, text and metadata counts):

- `pdf/`: 792 documents (`GenPdf.java`, `GenPdfExtended.java`): standard
  14, TrueType, Type0, Type3, CJK with predefined CMaps, rotated pages and
  text, multiple columns, RC4/AES encryption including wrong passwords,
  ActualText, diacritics, ligatures, right-to-left text, docinfo, XMP,
  bookmarks, AcroForm, annotations, mutations, and an inflation bomb that
  trips `SecureContentHandler`'s ratio check. 3168 comparisons agree, 0
  refused, 0 differ.
- `pdf-xmp/`: 82 crafted XMP packets, all agree.
- `pdf-gaps/`: 75 documents for embedded files, the AcroForm fixup, XFA,
  dates and XMP encodings, plus 510 PDFBox and 56 jempbox date vectors.
  74 agree; 1 refused as `JvmHistory` (an identity hash code in
  `COSDictionary.toString`).
- Each layer has its own vectors from the image's PDFBox: `pdf-filter/`
  (4047), `pdf-crypt/` (9 documents, 1519 handlers), `pdf-font-data/`,
  `pdf-parser/` (529 cases, 6 refused), `pdf-font/` (24,720 lines,
  2808 font lookups), `pdf-text/` (hook logs for every corpus document,
  120,643 bidi strings).

Closed since the first port:

- XMP is parsed as Tika's `XMLReaderUtils.buildDOM` parses it, over the
  Xerces port's lexical events (`sax::parse_dom`): any encoding the image
  decodes, comments, CDATA sections and empty entity reference nodes.
- Dates: PDFBox's `DateConverter` and jempbox's, in full, over ports of
  `GregorianCalendar` (hybrid, lenient and not), `SimpleDateFormat`
  (English names, `DecimalFormat` numbers, zone names, the default
  century) and `java.util.TimeZone` (the image's tzdb, `javatime/zones.tsv`),
  rewritten clean-room from probes (WP11).
- Embedded files and file-attachment annotations go through
  `ParsingEmbeddedDocumentExtractor` (name trees in JDK 21 `HashMap`
  order, tree bins included); `AcroFormDefaultsProcessor` changes shared
  objects in place; field value streams, non-ASCII button digits,
  octal-escaped metadata and `COSBase.toString` are exact.
- XFA: `XFAExtractor` over the JDK's `StAX` reader (`sax::parse_stax`:
  fresh buffers, 64000 entity expansions, external DTDs and entities
  refused by `accessExternalDTD`), then Tika's AcroForm fallback.
- `cos::Real` keeps the `BigDecimal`'s float, double and `long` values, so
  `COSFloat.intValue` is exact.
- The brute-force repair paths are ported, including JDK 21's `HashMap`
  iteration order (`crate::java_hash`'s `JavaHashMap`, through
  `pdf/parser`'s `KeyedHashMap`).
- Embedded Type 1 (PFA/PFB), bare CFF, CID-keyed CFF and OpenType CFF
  programs are ported.
- On the image-only filters: image XObjects and inline images are never
  decoded on the text path. A non-image stream that names an image filter
  behaves as follows:
  - JPX and JBIG2 fail (there is no ImageIO reader);
  - CCITTFax is ported;
  - DCT is ported: PDFBox's `DCTFilter` over the JDK's `JPEGImageReader`
    (its Java metadata parser and state machine) and libjpeg 6b, with an
    embedded ICC profile through `LittleCMS` and the image's glibc 2.39
    `exp`/`log`/`pow`/`log10` (both the FMA and the SSE2 builds). A
    transform the two builds disagree on is the CPU's decision
    (`Undecidable::Deployment`), and a corrupt profile that drives C past
    a table reads earlier native allocations (`Undecidable::JvmHistory`);
    no vector reaches either.

What PDF still refuses:

- **Limits the JVM decides** (`Undecidable::Heap` or `StackDepth`, through
  `PdfError::Undecidable`):
  - outputs over 256 MiB;
  - object-stream skips between about 300 MB and the heap size;
  - more than 4M distinct CIDs in `W`/`W2`, `CMap` ranges over 2M
    mappings, Type 1 `Subrs` over 16M entries or charstrings over 64 MiB,
    Type 1 charstrings expanding past 4M items, CFF copies padded past
    64 MiB, `kern` tables over 1M subtables (Heap);
  - page trees nested deeper than 1000 (`PDPageTree`) or 2048
    (`checkPagesDictionary`), `CMap` tokens nested past 256, Type 1
    subroutines nested past 500, CFF subroutines past 200, and `seac`
    past 200 (StackDepth);
  - xref streams over 50M rows (Heap).
- **Inputs on which PDFBox never returns** (`Undecidable::Hang`):
  - a TIFF predictor with empty rows;
  - a `W` range ending at `Integer.MAX_VALUE`;
  - a font whose `readCode` consumes no byte (`showText` never advances).

  Once `PDF2XHTML` has recorded an exception and no write limit applies, a
  StackDepth or Heap refusal is Failed instead: either way the parse ends
  in an exception.

  Oak extracts a blob of up to 16384 bytes in the committing thread with
  no timeout, so the commit would hang, and froe must refuse. A larger
  blob gets `TextExtractionError` after Oak's 60 s timeout.
- **Other:** `COSFloat.toString` in a string context.

Reproduced since (each pinned by a vector from the image):

- `/Adobe.PubSec` fails as the image does: without Bouncy Castle,
  `PDEncryption` throws `NoClassDefFoundError`
  (`org/bouncycastle/cms/CMSException`); another `/Filter`, a string one
  in `PDFDocEncoding` included, is "No security handler for filter".
- Text and Unicode mappings stay Java strings to the handler, unpaired
  surrogates included; font strings decode as `COSString.getString`.
- Font key sets use `crate::java_hash`'s `JavaHashSet`, JDK 21's
  `HashMap` order with tree slots, so `HashMap` order holds at any size (CID widths
  included).
- Diacritics and presentation forms: `mergeDiacritic` only takes one
  unit and the NFKC tables cover every unit that reaches them.
- `getCodesFromUnicode(" ")`: the `CMap` keeps the codes of its last own
  mapping to a space.
- Substitutes: the image's fonts are all TrueType and none matches a CJK
  collection, so neither path occurs.
- Predefined `CMap` names resolve as Felix resolves `CMapParser`'s
  resources: a FontBox jar entry (directories as empty streams) or the
  `IOException`; a resource outside FontBox's packages is the
  deployment's (`Undecidable::Deployment`).
- `uniXXXX` glyph names use `Integer.parseInt(_, 16)` (signs, every
  `Nd` digit, fullwidth letters).
- A string `/Subtype (Image)` XObject is read as the image's
  `PDImageXObject` (only `/Filter`).

## 6. Integrator API

```rust
pub fn froe::tika::parse(
    content: &[u8],
    media_type: &str,           // the Content-Type Oak sets (mapped jcr:mimeType)
    metadata: &mut Metadata,    // Oak's per-property Metadata; Content-Encoding if set
    options: Options<'_>,       // write_limit: maxExtractLength (None for -1); charsets
) -> Result<String, ExtractionError>
```

- `Ok(text)` is the string Oak indexes.
- `Err(Failed { .. })` means Oak indexes `TextExtractionError`.
- `Err(Undecidable { cause, .. })` means the image's own outcome depends on
  `cause` — the JVM's stack or heap, the wall clock, a parse that never
  returns, an earlier parse's state, or the deployment — a decided
  refusal.
- `registry::leaf_parser(media_type)` answers which parser a type reaches.
- Each ported module's `parse_<format>` gives the same result as `parse`
  for its types; the corpus tests run both.

The module is not yet wired into the document maker.

`JavaCharsets` (`tika/charsets.rs`) is the parsers' seam to
`java_charset` (the Xerces port drives its incremental decoder directly,
§8.5):

- `decode(canonical_name, bytes) -> Option<Vec<u16>>`, with JDK
  `CodingErrorAction.REPLACE` semantics over the complete input.
- `None` is a name the image has no charset for. The parsers outside PDF
  that decode by a fixed name (RTF, MP3, FLV, TrueType, `MSOwnerFile`,
  mbox, OneNote, MIF) no longer go through the seam: they call
  `charsets::decode_fixed`, whose every name is pinned by a unit test as
  a canonical charset of the image's JDK, so no input reaches a missing
  charset.

Its production implementation is `crate::java_charset::JdkCharsets`
(§8.5); the tests use it too.

## 7. Not reproduced, and why

Every outcome but text and Failed is a decided refusal.

**Decided refusals** (`ExtractionError::Undecidable`): the image's own
outcome depends on something froe cannot know.

| Cause | Where |
|---|---|
| `StackDepth` | PDF (§5); FLV AMF values nested past 1000; ASM annotation values or dynamic constants nested past 1000; OneNote walks past 256 frames (a cycle that writes text under a write limit included), property sets and arrays and file node lists nested past froe's bounds |
| `Heap` | PDF (§5); a TrueType font whose tables, read again for each record naming them, make fontbox hold more than 256 MiB (a lower bound of its `cmap` maps and glyph arrays, `GSUB` and `name` objects under JDK 21 sizes); a MIDI track (`MidiParser`, `AudioParser`) allocated past the input's end beyond 64 MiB; an AFM `StartCharMetrics` list (`new ArrayList(count)`) beyond 64 MiB and under the JVM's array limit, past which it is `OutOfMemoryError` whatever the heap; a zip `mimetype` entry past 256 MiB (`IOUtils.toString`, ODF and IDML); ASM unknown attribute copies one loop holds past 64 MiB; OneNote property data, global ID copies and dependency overrides past 2^31 entries |
| `Hang` | PDF (§5); a OneNote fragment chain that loops without growing |
| `JvmHistory` | an ANPA message naming no wire service (the singleton's format; `parse_blob` decides it when the caller knows); Xerces reading its thread's pooled entity buffer or a recycled `QName` past what this parse wrote (`xml/state.rs`, `element.rs`, `document11.rs`, `input.rs` — the n8018 XML vectors); SAX only, as the `StAX` reader XFA uses starts fresh (zeroed buffers; a name it fails to scan fails the tag the same way whatever the `QName` held) |

**froe's gaps:** none. The last ones closed, and with them
`ExtractionError::Unsupported` and its rule, `R-tika-gap`, were removed:
DCT data with an embedded ICC profile (`LittleCMS` is
ported, `pdf/filter/dct/lcms`); ODF pictures read read by read
(`odf/picture.rs`, `registry/entry.rs`). The picture's `TikaInputStream`
pulls the zip stream as Java does: 8192, then the room its `mark(65536)`
grows the buffer by, then 65536 a read. Each event is weighed against
the position beneath once the reads serving it were made. A failing
entry throws at the parser's first read asking past the data, which
takes what it has written along to the next entry's throw. The 20480-char
bursts the image's read log shows are `CSVSniffer`'s `mark(20000)`, which
grows `BufferedReader`'s buffer to 20000 chars. The readers follow the
stream:
- read by read: `TextAndCSVParser` and `MIFParser` through
  `java_charset::stream` (MIF loses the lines of the fill that throws),
  Xerces through `SliceStream`, and `IptcAnpaParser` through
  `zip::BufferedEntry`, a model of the JDK `BufferedInputStream` over the
  entry (its `mark`s, growth and refills, `TikaInputStream.skip`, and
  reads the inflater's input fills bound): `getSection` catches the throw
  and comes back empty, and a picture of exactly 512 KiB leaves the `-1`
  unread, so the body's second read throws `IndexOutOfBoundsException`;
- flagging their reads past the data: RTF, mbox (8192-byte fills), DBF,
  AppleSingle, `WPInputStream`'s and `AFMParser`'s byte reads, the JDK's
  MIDI reader (which stops at the end of the track), `Mp3Parser`'s frame
  scan, and the `ZipInputStream` of a nested ODF, IDML or XLZ (its
  512-byte fills); a Java `Error` such a parser meets before that read
  still escapes (a DBF picture: `NoClassDefFoundError:
  org/apache/poi/util/IOUtils`, which `getCharset` meets first);
- by the bytes they report read: the rest, which read their input whole,
  to the `-1`, before writing (class, TTF, OneNote, CHM, PDF), or write
  no body text (audio, FLV, JBIG2 images, owner files).

Pinned in the image (`odf-picture-*.odt`, `odf-picture-reads.zip`):
`SecureContentHandler` between 1 540 972 and 1 540 974 chars; the text
written before the failure of text (139 264 picture chars), SVG, mbox,
RTF, AFM (with and without the newline after `EndFontMetrics`), ANPA
(under and over 512 KiB), MIDI, MIF, WordPerfect and nested XLZ
pictures, each at the limit either side; intact ANPA pictures of 70 KiB
and of exactly 512 KiB; and a failing picture inside an ODT picture
(neither is written; the package parses). Every probe of a read-all-first
parser (class, TTF, OneNote, MP3) wrote nothing of a failing picture, as
the rule says. In the same probes, `XLZParser`'s inner
`XHTMLContentHandler` passes `html` and `body` to the outer one — only
`head` and `frameset` are `XHTMLContentHandler`'s `AUTO` elements — so an
inner head lands in the outer body (written when XLZ is a picture) and
each `.xlf` entry nests two elements deeper: 48 entries meet
`SecureContentHandler`'s 100 levels, as the image shows. The harness
`OakParse` writes one head newline fewer than Oak: its class-path
`DefaultParser` holds the leaves directly, while Oak's, under OSGi, holds
the bundle's `DefaultParser`, so Oak records one `X-Parsed-By` value more
(as the corpus outputs `extract.jsp` wrote in the bundle show, and as
froe does).

Closed since: what a failed parse throws. Oak's
`FulltextBinaryTextExtractor.parseStringValue0` (disassembled from the
image's `oak-lucene` bundle) answers the constant `TextExtractionError`
and caches `ExtractedText.ERROR` for every throwable, `LinkageError` or
not; the throwable's text reaches only its `INFO` and `DEBUG` log lines,
never the index or the repository. What does reach Oak's output is its
class: no Tika class catches a Java `Error`, so an embedded document's
`Error` fails its container where an exception is swallowed. Every corpus
check now requires froe's failure to be an `Error` exactly where the
image's throwable is one (`ExtractionError::is_java_error`, whose test of
the reason no longer takes PDFBox's `Error: …` messages for one). That
found two gaps, now closed: `ChmParser` (`chm/extractor.rs` ports
`ChmExtractor`'s constructor — the ITSF and ITSP headers, the PMGL walk,
the control data and the reset table — so a file it accepts, or whose zip
entry's read throws, which it catches, fails with `NoClassDefFoundError`
and one it refuses with the extractor's exception: the image's throwable
for all 300 corpus files, and CHM pictures in ODTs and in ODTs inside
ODTs, probed in the image); and an AFM `StartCharMetrics` count of
`Integer.MAX_VALUE - 1` or more, which the image's HotSpot refuses with
`OutOfMemoryError: Requested array size exceeds VM limit` whatever its
heap (probed). The `Error` texts are the image's `toString()`
(`java.lang.NoClassDefFoundError: <class>`, probed for every unlinked
parser, MP3, OneNote, DBF, CSV tables, RTF objects —
`org/apache/poi/poifs/filesystem/Ole10NativeException` — and
`QuattroProParser`, whose class is POI's `DocumentInputStream`). Other
exceptions keep descriptive reasons: their text is diagnostics only, and
some of the image's carry the parser's identity hash
(`Unexpected RuntimeException from …@<hash>`), which no port can know.

Also closed: the `String` API (`tika::parse` and `Document::finish`
return a `JavaString` of UTF-16 units, lone surrogates kept; Oak's path,
`parse_blob`, already answered units); the detectors' regular
expressions (the magic and glob patterns run to completion on
`crate::regex`, which an adversarial-input test shows finishes every one;
its depth and length bounds would be `StackDepth` and `Heap`) and
resource names (`mime/uri.rs` follows `java.net.URI`'s RFC 2396 parser —
authorities, IPv4 and IPv6 literals with scope ids, and `decode`'s UTF-8
replacement of malformed escapes — pinned by 33 package names probed in
the image); a picture whose failing entry a reading parser meets with no
write limit, or under one its text does not pass; zip entries past 256 MiB (the SAX entries stream, a
picture whose parser reads nothing past the detector's prefix is inflated
without being held, and `mimetype`, which `IOUtils.toString` holds whole,
is `Undecidable::Heap` past 256 MiB); ignorable whitespace in a body
(`XHTMLContentHandler` writes it, filtered, without starting the body);
RTF `\bin` in a picture; the AMF `HashMap`'s tree bins and Julian dates;
`ImageParser`'s name translation (over the metadata Oak hands it); the
`Content-Type` charset parameter of `MIFParser` and `ISArchiveParser`
(the latter then fails linking commons-csv); MIF's first fill (froe runs
the reader); ASM's dynamic constants; the ASM and OneNote work budgets
(the loops are followed, with cycles and shared subtrees taken
once where their effect provably repeats; fontbox's became the decided
`Heap` above). Proved unreachable and turned
into non-error paths: a charset the image lacks (fixed names, pinned), an
unpaired surrogate in a metadata value or user-defined name (Xerces fails
the parse first, pinned against the image), a type no parser lists (Tika's
own `CompositeParser` lookup, supertypes then the `AutoDetectParser`'s
fallback `EmptyParser`, which records only itself in `X-Parsed-By`, is
followed and pinned against the image) and a listed parser froe does not dispatch (`TextAndCsv` is a
variant; a unit test checks every row).

Metadata values only the head reads (TrueType names, the class title,
XLIFF and XLZ attributes) keep an unpaired surrogate as U+FFFD
(`metadata::head_value`), which is what `SafeContentHandler` writes for
the title; values a handler compares stay strict.

## 8. Integration of the ported leaf parsers

The parsers marked **exact** with a module name in §3 are complete,
verified and dispatched. 8.1, 8.3, 8.5 and the first bullet of 8.4 are
done, and so is `TextAndCSVParser` (8.3); 8.2 and the second bullet of
8.4 remain open.

### 8.1 Registry (`registry.rs`) — done

Each parser has a `LeafParser` variant, a `leaf_parser` arm on the short
class name (the second column of `TYPES`), a `run` arm
`LeafParser::X => <module>::parse(content, document, options)`, and a
`class_name` arm returning `org.apache.tika.parser.<short name>`.

| Short class name | Module |
|---|---|
| `odf.OpenDocumentParser` | `odf` |
| `odf.FlatOpenDocumentParser` | `flatodf` |
| `indesign.IDMLParser` | `idml` |
| `xliff.XLZParser` | `xlz` |
| `xml.DcXMLParser` | `dcxml` |
| `xml.FictionBookParser` | `fictionbook` |
| `dif.DIFParser` | `dif` |
| `microsoft.xml.WordMLParser` | `wordml` |
| `microsoft.xml.SpreadsheetMLParser` | `spreadsheetml` |
| `xliff.XLIFF12Parser` | `xliff` |
| `audio.AudioParser` | `audio` |
| `audio.MidiParser` | `midi` |
| `mp3.Mp3Parser` | `mp3` |
| `video.FLVParser` | `flv` |
| `image.ImageParser` (only `image/x-jbig2` reaches it) | `jbig2` |
| `font.AdobeFontMetricParser` | `afm` |
| `font.TrueTypeParser` | `ttf` |
| `asm.ClassParser` | `class` |
| `microsoft.MSOwnerFileParser` | `msowner` |
| `iptc.IptcAnpaParser` | `anpa` |
| `dbf.DBFParser` | `dbf` |
| `apple.AppleSingleFileParser` | `applefile` |
| `mbox.MboxParser` | `mbox` |
| `wordperfect.WordPerfectParser` | `wordperfect` |
| `chm.ChmParser` | `chm` |
| `mif.MIFParser` | `mif` |
| `isatab.ISArchiveParser` | `isatab` |
| `microsoft.onenote.OneNoteParser` | `onenote` |

Each module's `parse_<format>` wraps the same `parse` in
`embedded::parse_leaf`. `tests/tika_leaf` runs every corpus through both
and requires the same verdict, except the `BlobStream::Remaining` and
`BlockList` corpora of 8.2, which `froe::tika::parse` cannot express.

### 8.2 The stream Oak hands Tika

Three parsers read past `available()` or depend on a reader's first fill:

- `anpa` (`IptcAnpaParser` mark/reset);
- `class` (ASM `ClassReader.readStream`);
- `mif` (`AutoDetectReader`'s `BufferedReader`).

Oak's stream returns `min(len, remaining)` per read; see `tika-misc.md`
for the details. Its `available()` depends on how the binary is stored:

- the remaining bytes for an inline segment value or a data-store record;
- 0 for a segment block list (`Segment.MEDIUM_LIMIT`, 16512 bytes, and
  over).

`oakstream::BlobStream` models this, and `parse_anpa_from`,
`parse_class_from` and `parse_mif_from` take it. Their `parse` assumes
`BlobStream::segment(len)`, a segment store without a data store.

When a data store holds the binary, the integrator must pass
`BlobStream::Remaining`: add the stream to `Options`, or to the
registry's `run`.

`IptcAnpaParser` also keeps its format across parses on one parser
instance (`parse_anpa_after`). Oak's parser is a singleton, so the
integrator must keep that state per repository run.

### 8.3 Embedded documents — done

`registry::parse_embedded_body` parses an embedded document through `run`
and replays its body events into the container's `XHTMLContentHandler`;
`parse_embedded_raw_body` replays them into the handler below it, as
`FictionBookParser` passes it. The parser is chosen by
`tika::mime::composite_lookup`, which also normalizes aliases.
`tika::detect`'s generated supertype table gives the same supertype for
every registered type (`mime` tests); the two stay separate.

- `embedded::parse_embedded` (`wordml`, `applefile`, `onenote`, `mbox`)
  calls `parse_embedded_body`, with the container's `Options`.
- `odf/picture.rs` calls it too. An entry whose data fails past the
  detector's prefix fails the container at the next entry, unless the
  write limit or `SecureContentHandler` stops it first (§7).
- `mbox` hands each message, as `message/rfc822`, to `parse_embedded`.
  The type resolves through `text/x-tika-text-based-message` to
  `text/plain`, so to `TextAndCSVParser`.
- `TextAndCSVParser` (`registry/text_and_csv.rs`) reads with
  `tika_text::text_and_csv`: `HtmlEncodingDetector`, then the
  `Content-Type` charset; `CSVSniffer` only for a base type of
  `text/plain`, `text/csv` or `text/tsv` (a table fails with
  `NoClassDefFoundError`, commons-csv being absent); then one paragraph,
  a `characters` call per `read(char[4096])`. An embedded stream answers
  `available()` to the end (`BlobStream::Remaining`); the top-level parse
  takes the blob's (`parse_blob`). `tika_text`'s 2538 single-valued
  vectors agree through `parse_blob`
  (`the_tika_parse_chain_extracts_what_the_images_oak_extracted`), and
  every mbox, RTF-picture and ODF-picture vector agrees.

### 8.4 Sink changes (`sink.rs`)

- **`Document::characters_raw`** — done. It writes characters without
  the `SafeContentHandler` filter, through `SecureContentHandler` and the
  write limit. `TextContentHandler`, FictionBook and DIF write below
  `XHTMLContentHandler`, so the image keeps C1 controls there. The 72 C1
  refusals in `xml` and the one in `dif` now agree.
- **A UTF-16 result** — done. A write limit can split a surrogate pair,
  and Oak then indexes a lone surrogate. `parse` and `finish` return a
  `JavaString` (UTF-16 units); `to_rust_string` gives a Rust `String`
  where no surrogate is unpaired.

### 8.5 Charsets — done

`crate::java_charset` is froe's one implementation of the image's JDK
charsets (all 173), and every parser reaches it:

- `JavaCharsets::decode` decodes a whole input; its production
  implementation is `crate::java_charset::JdkCharsets`
  (`CharsetDecoder.decode(ByteBuffer)` with `REPLACE`: one
  `decode(in, out, true)`, `flush`, the output grown to `2n + 1` on
  overflow). The PDF port uses it; the other parsers decode their fixed
  names with `charsets::decode_fixed` or, the Xerces port, incrementally.
- Xerces reads through `InputStreamReader`, so its chunking and error
  positions depend on an incremental decoder: `xml::decoder`'s
  `StreamDecoder` drives `java_charset`'s `CharsetDecoder` for whatever
  charset the name resolves to (`Charset::for_name`), multi-byte ones
  included.

The tests use `JdkCharsets` throughout. `fixtures/tika/charsets.txt` and
`charset-decodes.txt` stay as cross-checks of it (the RTF tests), the
image's own answers for the names and decodes the RTF parser uses.

### 8.6 Not parsers

HTML, EPUB, iWork, feeds and archives or packages are not among the
image's types:

- TagSoup, commons-compress and ROME are absent;
- Oak's configuration gives zip, gzip and tar to `EmptyParser`.

`text/plain`, `text/csv` and `text/tsv`, the encoding detectors, and
`TXTParser` belong to the `tika_text` port.
