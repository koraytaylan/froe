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
| `chm.ChmParser` | 3 | fails: the extractor throws, or `new HtmlParser()` throws `NoClassDefFoundError` (TagSoup) before any entry is decompressed | **exact** (Failed; `chm::parse_chm`, [`tika-docs.md`](tika-docs.md)) |
| `wordperfect.WordPerfectParser` | 3 | text | **exact** (`wordperfect::parse_wordperfect`, [`tika-docs.md`](tika-docs.md)) |
| `audio.AudioParser` | 3 | metadata-only head | **exact** (`audio::parse_audio`, [`tika-media.md`](tika-media.md)) |
| `csv.TextAndCSVParser` (`text/plain`, `text/csv`, `text/tsv`) | 3 | fails ("Failed to detect the character encoding") unless an HTML `<meta charset>` is found: only the HTML encoding detector is loaded | refused; as an embedded parse, ported for an mbox message; otherwise fails where the image does (no `<meta>` and no `charset` parameter) and is refused |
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
| `microsoft.onenote.OneNoteParser` | 1 | text; FSSHTTPB fails (`NoClassDefFoundError`, POI) or falls back to the string dump | **exact** (one refusal: a self-referencing cycle under a write limit; `onenote::parse_onenote`, [`tika-onenote.md`](tika-onenote.md)) |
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
| `wordperfect.QuattroProParser` | 1 | fails: POI `POIFSFileSystem` | **exact** (Failed) |
| `xliff.XLIFF12Parser` | 1 | text | **exact** (`xliff`, [`tika-xml.md`](tika-xml.md)) |
| `xliff.XLZParser` | 1 | text | **exact** (`xlz::parse_xlz`, [`tika-zipdocs.md`](tika-zipdocs.md)) |
| `mp3.Mp3Parser` | 1 | text (ID3, lyrics); fails with POI `IOUtils` on any MPEG frame | **exact** (`mp3::parse_mp3`, [`tika-media.md`](tika-media.md)) |
| `image.ICNSParser` | 1 | fails: POI `IOUtils` | **exact** (Failed) |
| `image.WebPParser` | 1 | fails: `com.drew` | **exact** (Failed) |
| `image.ImageParser` (`image/x-jbig2`) | 1 | head only (metadata) | **exact** (`jbig2::parse_jbig2`, [`tika-media.md`](tika-media.md)) |
| `iptc.IptcAnpaParser` | 1 | text | **exact** (`anpa::parse_anpa`, [`tika-misc.md`](tika-misc.md)); refuses a format-less message whose outcome depends on earlier parses |
| `video.FLVParser` | 1 | head only (metadata) | **exact** (`flv::parse_flv`, [`tika-media.md`](tika-media.md)) |

froe reproduces 220 of the 223 types exactly through `registry`; only the
three `TextAndCSVParser` types are refused. The parsers marked **exact**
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
- `\bin` is skipped, up to a 20 MB limit.

Charsets come from `\ansicpg` and `\fcharset`. Their canonical names are
resolved as `CharsetUtils.forName` resolves them in the image's JDK; a name
it cannot resolve falls back to US-ASCII. Decoding is delegated to the
caller's [`JavaCharsets`](#6-integrator-api).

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
  - The picture is refused only when the detected type's parser is one
    froe does not run.

**Verification** (`tests/tika_rtf_tests.rs`), each vector at four write
limits (none, 0, half, length − 1), 0 differences in every corpus:

- `rtf/`: 1500 vectors (`GenRtf.java`: random fragment documents, byte
  mutations, the JDK's `RTFEditorKit` output). 5998 comparisons agree, 2
  vectors refused (pictures detected as a type froe does not parse).
- `rtf-multibyte/`: 300 vectors in code pages 932, 936, 949 and 950 and
  the matching `\fcharset`s, with malformed sequences. The test's charset
  stand-in answers every decode request from `charset-decodes.txt`, which
  the image's JDK produced for exactly the requests froe makes (recorded
  with `FROE_RECORD_CHARSETS`). 1200 comparisons agree, none refused.
- `rtf-pict/`: pictures of every kind with and without descriptions. 1644
  comparisons agree; 112 vectors refused, all of them detected as a type
  whose parser froe does not dispatch yet (TextAndCSV 86, DcXML 20, and
  Mp3, Audio, CHM, MIF and ISArchive).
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
| `filter/` | Flate (own inflater, zlib 1.3.1's verdicts per 2048-byte read), LZW, ASCIIHex, ASCII85, RunLength, PNG/TIFF predictors, Identity crypt |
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
- `pdf-xmp/`: 82 crafted XMP packets. 81 agree, 0 differ; 1 refused only because the test charset table lacks ISO-8859-15.
- Each layer has its own vectors from the image's PDFBox: `pdf-filter/`
  (4047), `pdf-crypt/` (9 documents, 1519 handlers), `pdf-font-data/`,
  `pdf-parser/` (529 cases, 6 refused), `pdf-font/` (24,720 lines,
  2808 font lookups), `pdf-text/` (hook logs for every corpus document,
  120,643 bidi strings).

Closed since the first port:

- XMP is parsed as Tika's `XMLReaderUtils.buildDOM` parses it, so
  comments, CDATA, entity references and DOCTYPEs are handled. Dates
  follow jempbox under the image's `en_US`/`GMT` defaults.
- `cos::Real` keeps the `BigDecimal`'s float, double and `long` values, so
  `COSFloat.intValue` is exact.
- The brute-force repair paths are ported, including JDK 21's `HashMap`
  iteration order.
- Embedded Type 1 (PFA/PFB), bare CFF, CID-keyed CFF and OpenType CFF
  programs are ported.
- On the image-only filters: image XObjects and inline images are never
  decoded on the text path. A non-image stream that names an image filter
  behaves as follows:
  - JPX and JBIG2 fail (there is no ImageIO reader);
  - CCITTFax is ported;
  - DCT fails with libjpeg's "Not a JPEG file".

What PDF still refuses:

- **DCT data that does start a JPEG.** Decoding it needs libjpeg.
- **Limits the JVM decides:**
  - outputs over 256 MiB;
  - object-stream skips between about 300 MB and the heap size;
  - more than 4M distinct CIDs in `W`/`W2`;
  - page trees nested deeper than 2048;
  - xref streams over 50M rows;
  - Type 1 subroutines nested past 500, CFF subroutines past 200, and
    `seac` past 200 (stack overflow).
- **Inputs on which PDFBox never returns:**
  - a TIFF predictor with empty rows;
  - a `W` range ending at `Integer.MAX_VALUE`.

  Oak extracts a blob of up to 16384 bytes in the committing thread with
  no timeout, so the commit would hang, and froe must refuse. A larger
  blob gets `TextExtractionError` after Oak's 60 s timeout.
- **Other:**
  - `/Adobe.PubSec` security;
  - a word whose bidi reversal leaves an unpaired surrogate;
  - a CJK substitute scored by PANOSE, or an OpenType substitute (neither
    occurs with the image's fonts);
  - `COSFloat.toString` in a string context.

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
- `Err(Unsupported { .. })` means froe must keep refusing. This replaces
  today's `R-tika-parser` refusal for the types listed as **exact** in §3.
- `registry::leaf_parser(media_type)` answers which parser a type reaches.
- Each ported module's `parse_<format>` gives the same result as `parse`
  for its types; the corpus tests run both.

The module is not yet wired into the document maker.

`JavaCharsets` (`tika/charsets.rs`) is the only seam to `java_charset`:

- `decode(canonical_name, bytes) -> Option<Vec<u16>>`, with JDK
  `CodingErrorAction.REPLACE` semantics over the complete input.
- `None` makes the parse `Unsupported`.

The tests use single-byte tables dumped from the image's JDK
(`fixtures/tika/charsets.txt`).

## 7. Not reproduced, and why

- **The PDF refusals listed in §5.**
- **RTF pictures detected as a type froe does not dispatch** (§4).

## 8. Integration of the ported leaf parsers

The parsers marked **exact** with a module name in §3 are complete,
verified and dispatched. 8.1, 8.3 and the first bullet of 8.4 are done;
8.2, the second bullet of 8.4, 8.5 and `TextAndCSVParser` remain open.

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
  detector's prefix is reproduced only where no parser reads it.
- `mbox` hands each message, as `message/rfc822`, to `parse_embedded`.
  The type resolves through `text/x-tika-text-based-message` to
  `text/plain`, so to `TextAndCSVParser`. For exactly that type,
  `mbox::message_text` reads the message as the image does (verified on
  every mbox vector); its charset detection is `htmlcharset`. Any other
  embedded `TextAndCSVParser` parse goes to `registry::text_and_csv`,
  which throws (swallowed) where `AutoDetectReader` finds no charset and
  refuses where the image reads text.
- Open: `TextAndCSVParser` itself (the `tika_text` port).

### 8.4 Sink changes (`sink.rs`)

- **`Document::characters_raw`** — done. It writes characters without
  the `SafeContentHandler` filter, through `SecureContentHandler` and the
  write limit. `TextContentHandler`, FictionBook and DIF write below
  `XHTMLContentHandler`, so the image keeps C1 controls there. The 72 C1
  refusals in `xml` and the one in `dif` now agree.
- **A UTF-16 result.** A write limit can split a surrogate pair. Oak then
  indexes a lone surrogate, which a Rust `String` cannot hold. `finish`
  refuses this today (1 MIF, 12 ODF/flat-ODF and 2 XML vectors). To close
  it, `parse` must return `Vec<u16>`, or the caller must index the lossy
  form exactly as Lucene 4.7.2 analyzes a lone surrogate.

### 8.5 Charsets

`JavaCharsets::decode` decodes a whole input; every parser except the
Xerces port uses it.

Xerces reads through `InputStreamReader`, so its chunking and error
positions depend on an incremental decoder. `xml::decoder::JavaDecoder`
(`decode_loop` over `src`/`dst` with the JDK's buffer sizes) is that
hook, and `xml::decoder::jdk_decoder` is the place to plug the
`java_charset` port in.

The 85 remaining `xml` refusals are multi-byte charsets that only this
hook can serve. The tests use tables dumped from the image
(`fixtures/tika/leaf-charsets/tables.txt` and `xml/tables/`).

### 8.6 Not parsers

HTML, EPUB, iWork, feeds and archives or packages are not among the
image's types:

- TagSoup, commons-compress and ROME are absent;
- Oak's configuration gives zip, gzip and tar to `EmptyParser`.

`text/plain`, `text/csv` and `text/tsv`, the encoding detectors, and
`TXTParser` belong to the `tika_text` port.
