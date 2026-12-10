# Tika's small leaf parsers

What froe reproduces of seven Tika 1.28.5 leaf parsers as the pinned image
(`apache/sling:14`, Temurin 21.0.10, OSGi wiring) runs them for Oak, and
where it refuses. Each port lives under `crates/froe/src/tika/<name>/`,
exposes `parse_<name>(content, media_type, metadata, options)` through
`embedded::parse_leaf`, and is checked against the corpus
`crates/froe/tests/fixtures/tika/<name>.zip` (generator and README in
`<name>/`) by `tests/tika_misc_tests.rs` at four write limits. The
expected results come from the image's Tika reading each input as Oak
does: stored as a binary in the Sling's repository and parsed from Oak's
blob stream (`misc/oakextract.jsp`; see "The stream Oak hands Tika"). All share the sink's XHTML model: the head is one
newline per metadata value present at the first element (four
`X-Parsed-By` under OSGi), then the title.

| Parser | Module | Corpus | Agree / refused / differ |
|---|---|---|---|
| `microsoft.MSOwnerFileParser` | `msowner` | 309 | 1236 / 0 / 0 |
| `iptc.IptcAnpaParser` | `anpa` | 430 (+16 data-store) | 1664 / 14 / 0 (+ corpus-order test; data-store 64 / 0 / 0) |
| `font.AdobeFontMetricParser` | `afm` | 328 | 1312 / 0 / 0 |
| `dbf.DBFParser` | `dbf` | 532 | 2128 / 0 / 0 |
| `mbox.MboxParser` | `mbox` | 316 | 1264 / 0 / 0 |
| `apple.AppleSingleFileParser` | `applefile` | 336 | 1344 / 0 / 0 |
| `asm.ClassParser` | `class` | 292 | 1168 / 0 / 0 |
| `font.TrueTypeParser` | `ttf` | 433 | 1732 / 0 / 0 |

The mbox messages whose `<meta>` names ISO-8859-15 decode through
`crate::java_charset` (`JdkCharsets`, as every test harness uses); the
14 ANPA refusals depend on the format a previous parse left.

Every exception a parse throws reaches Oak as a failed extraction; the
ports answer `Failed` wherever the Java code throws (EOF,
`ArrayIndexOutOfBounds`, `IllegalArgument`, `NullPointer`, memory limits).

## MSOwnerFileParser

54 bytes: a signed length byte, the ASCII name (`new String(bytes,
US_ASCII)`, bytes above 0x7F as U+FFFD), then at 54 the same length again
and, after one byte, the name as UTF-16LE (decoded through `charsets`).
Both set `MODIFIER` (`meta:last-author`, `Last-Author`); the body is empty.
A negative length, a length of 54 (`substring` past the name), a mismatch
or a short input fails.

## IptcAnpaParser

A literal port of `parse`, `getSection` (mark / `available()` / reset),
`scanFormat`, `parseHeader`, `parseBody` and `parseFooter`, quirks
included: the last body byte dropped, `dy tex` probes, the Reuters caret
insertion, Bloomberg tabs, `substring` exceptions on short author and
source lines. `FORMAT` is an instance field that outlives a parse: when no
keyword names the dialect, the answer depends on the previous message the
same parser instance saw. `parse_anpa` refuses when the three possible
remembered dialects give different text; `parse_anpa_after(…, previous)`
answers for a known history. The footer dates (`CREATED`/`MODIFIED`)
are metadata only and are kept raw.

Each section reads `min(maxsize, available())` bytes, so the stream
decides the text: on a segment binary of 16512 bytes or more `available()`
is 0 and every section is empty (no title, no text, the footer's
exceptions never thrown). `parse_anpa` assumes a segment-store binary of
the content's length; `parse_anpa_from(…, previous, stream)` takes the
stream (a data-store binary answers the remaining bytes); the corpus has
16 vectors of 16511 to 70000 bytes, and `anpa-datastore.zip` the same 16
parsed from a `ByteArrayInputStream`, checked with
`BlobStream::Remaining`.

## AdobeFontMetricParser

fontbox 2.0.35 `AFMParser.parse(reduced=false)` ported token by token
(whitespace tokenizer, every keyword, char metrics, kerning, composites,
`hexToString`), plus `extractCreationDate` (the first comment line
matching `Creation\s+Date` — `.`/`\s` excluding line terminators —,
`substring(indexOf(':') + 2)`). Metadata: `Content-Type`, the title (full
name, or removed), `AvgCharacterWidth` (fontbox's f32 average, JDK
`Float.toString`), `DocVersion`, the optional names,
`FontUnderlineThickness`; the body is `h1 Comments` and one paragraph per
comment.

`StartCharMetrics` sizes `new ArrayList(count)` before it reads a metric:
a negative count is `IllegalArgumentException`; a count of
`Integer.MAX_VALUE - 1` or more is `OutOfMemoryError: Requested array size
exceeds VM limit` whatever the heap (the image's HotSpot, probed: `- 2` is
`Java heap space` under `-Xmx64m`); an `Object[]` past 64 MiB below that
is `Undecidable::Heap`. The `Error` matters where the AFM is embedded: it
fails the container, which swallows an exception.

## DBFParser

`DBFFileHeader` (version byte → MIME parameters, `IllegalArgument` on an
unknown column type, the `0x0D` terminator, the skip to the header
length), rows (`' '`/`*`, `0x1A` or the end stop, anything else fails),
cells: `C` ISO-8859-1 trimmed, `D` `MM/DD/YYYY` when `Integer.parseInt`
takes each part, `T` the Julian day in the hybrid Julian/Gregorian
calendar, others US-ASCII trimmed. When the first ten rows hold more than
20 bytes of character data `getCharset` reaches POI's `IOUtils` (and then
would construct `Icu4jEncodingDetector`), which the image lacks:
`NoClassDefFoundError: org/apache/poi/util/IOUtils`, reproduced as `Failed`
with that message. `Last-Modified` uses the year the parse runs in (metadata only).

## MboxParser

Lines as `BufferedReader` splits them (windows-1252: the five undefined
bytes become `?` in the message), a message per `From ` line, each handed
to `ParsingEmbeddedDocumentExtractor` with `outputHtml`: a
`package-entry` div. The embedded `message/rfc822` parse (Content-Type
override; `RFC822Parser` does not link) ends at `TextAndCSVParser`, whose
`AutoDetectReader` runs `HtmlEncodingDetector` (ported exactly: the
comment-stripping and `meta`/`charset` patterns over the first 8 KiB),
`UniversalEncodingDetector` (juniversalchardet absent: nothing) and
`Icu4jEncodingDetector` (absent). Without a `<meta>` charset the message
fails (swallowed): an empty div. With one, the message text (BOM dropped)
in a paragraph — the container's and the embedded handler's newlines both
follow it. A candidate charset is resolved through a table generated in
the image (`All.java`: every name and alias of every charset of the
image's JDK, with `CharsetUtils.forName`'s answer; ICU4J is absent) after
the IANA-unsupported list; a candidate not in it is unsupported and the
next candidate is tried. A charset `options.charsets` cannot decode is
refused.

## AppleSingleFileParser

Header, version `0x00020000`, entry table (negative count:
`IllegalArgument`; zero: `TikaException`), stable sort by offset,
`skipFully` between entries (negative: `IllegalArgument`), the real name
(over 1 GiB: `TikaMemoryLimitException`). The data fork goes to the
embedded parse without a `Content-Type`; Oak's `TypeDetector` makes it
octet-stream and `EmptyParser` writes nothing, so a success is the head
alone.

## ClassParser

The bundle imports `org.objectweb.asm` `[9.3,10)`; the image wires ASM
9.9.1. `ClassReader` (constant pool, `BootstrapMethods` scan, class
attributes, annotation skipping, type-annotation targets, field and
method headers, modified UTF-8 into a `maxStringLength` buffer, Java `int`
offset arithmetic) and `Type` (descriptor parsing without validation) are
ported with every out-of-bounds read failing. The visitor's API is ASM7:
a `Record` attribute with components or a `PermittedSubclasses` attribute
fails. Class flags print with method keywords (`ACC_SUPER` →
`synchronized`); the default package strips `null.` prefixes; constants
print as Java's `toString` (JDK 21 float/double digits). `readStream`
sizes its buffer by `available()` (4096 when that is under 256, at most
1 MiB) and returns the buffer itself when one read filled it, so a class
shorter than the buffer is zero-padded: on Oak's segment binaries (inline
below 16512 bytes, `available()` the remaining bytes) only classes under
256 bytes are, to 4096; `parse_class_from(…, stream)` takes another
stream (with `available()` 0, every class of at most 4096 bytes is padded
to 4096).
A dynamic constant as a static field's `ConstantValue` prints as
`ConstantDynamic.toString` (`name : descriptor handle [arguments]`), built
once each as ASM caches it; one among its own arguments recurses to
`StackOverflowError`. Attribute lengths may point back, so ASM can loop
through the same attributes billions of times and finish: froe skips the
whole periods of such a cycle (each iteration's effect depends on its
offset alone and repeats idempotently) and reads each member offset once.
Refused: annotation values or dynamic constants nested over 1000 deep (the
image's stack limit is unknown), and unknown attributes whose copies one
loop holds past 64 MiB (`Undecidable::Heap`).

## TrueTypeParser

`TrueTypeParser` hands the stream to fontbox 2.0.35's
`TTFParser.parse(InputStream)` (not on-demand): the whole font is read into
a `MemoryTTFDataStream`, the directory parsed (entries of length 0 other
than `glyf`, and entries ending past the file, are skipped; a repeated tag
keeps the last entry), then `parseTables` reads every table, reading what a
table depends on first (`hmtx` needs `hhea` and `maxp`, `loca` needs `head`,
`glyf` asks for `loca`, `hmtx`, `maxp`; `cmap` and `post` 2.5 ask for the
glyph count). Any read that runs out of data or meets fontbox's checks
fails the parse, so froe reproduces each reader's reads and checks, not the
values (only `head`, `hhea`/`vhea` metric counts, `maxp` glyph count and
the `name` records are kept):

* `head` 54 bytes, `hhea`/`vhea` 36, `maxp` 6 (+26 from version 1.0),
  `OS/2` 68, `VORG` its records; `hmtx`/`vmtx` the long metrics then the
  short ones while the table lasts; `loca` `numGlyphs + 1` offsets (format
  0/1, else failure; a single glyph with both offsets 0 fails); `post`
  the header, format 2.0's indexes and names (a name past the end ends the
  list silently, a missing length byte fails); `kern` format-0 subtables
  read in sequence;
* `cmap`: every subtable's header and the reads and range checks of
  formats 0, 2, 4, 6, 8, 10, 12, 13 (14 reads nothing; others fail);
* `GSUB`: script list (unsorted language tags fail), feature list
  (unsorted non-word tags end it), lookup list and the type-1 subtables'
  coverage tables (unknown coverage formats fail);
* `name`: records whose offset passes the table length are null (and
  remove their metadata name); strings decode as UTF-16 (byte order mark,
  else big-endian) for platforms 0 and 3/0–1, US-ASCII for 2/0,
  UTF-16BE (`ISO-10646-UCS-2`) for 2/1, ISO-8859-1 otherwise.

Then `head`, `hhea`, `maxp`, `post` must exist, a `CFF ` table fails, and
`loca`, `glyf`, `name`, `hmtx`, `cmap` must exist. Tika sets `Content-Type`,
`CREATED` and `MODIFIED` from `head`'s 1904-based seconds (Java `long`
arithmetic, hybrid calendar), `DocVersion` (`Float.toString`), and record by
record `FontFamilyName` (1), `FontSubFamilyName` (2), `FontName` and the
title (4), `PSName` (6), `Copyright` (0), `Trademark` (7); the text is the
head only. Every name decodes through `options.charsets` (`UTF-16`,
`US-ASCII`, `UTF-16BE`, `ISO-8859-1`, the JDK's REPLACE decoders).
fontbox reads, and keeps, a table again for each record that names it,
so a small font can make it hold gigabytes; froe reads each table once
per offset and counts, as a lower bound under JDK 21's object sizes with
compressed references, what fontbox keeps: the `cmap` subtables with
their glyph arrays and `characterCodeToGlyphId` tables and entries (a
node per distinct code and the boxed key outside `Integer`'s cache, for
formats 0, 2, 4, 6, 8, 12 and 13), the `GSUB` records and tables, and
the `name` records and strings. Refused (`Heap`): a font past 256 MiB of
those, whether the image's heap holds them being its own to decide.
Refused too: a decoded name that holds a lone surrogate (the JDK's
decoders never produce one). fontbox reads the whole stream first, so the stream model
does not matter.

## The stream Oak hands Tika

oak-search 1.90.0's `FulltextBinaryTextExtractor` parses
`new CountingInputStream(new LazyInputStream(blob::getNewStream))`. Both
wrappers delegate every call (including `available()` and `markSupported`),
the blob stream supports `mark`/`reset`, so `TikaInputStream.get` adds no
`BufferedInputStream`, and Tika's proxies (`TikaInputStream`,
`CloseShieldInputStream`) delegate too: the parser sees the blob stream's
own behaviour. `SegmentBlob.getNewStream` (oak-segment-tar 1.90.0):

| Binary | Stream | `read(b, off, len)` | `available()` |
|---|---|---|---|
| under 16512 bytes (`MEDIUM_LIMIT`): small/medium value record | `SegmentStream` over the inline bytes | `min(len, remaining)` | remaining |
| 16512 bytes or more, no data store: long value, list of 4 KiB blocks | `SegmentStream` over the block list | `min(len, remaining)` (blocks gathered per call) | 0 |
| external (data store): in-memory id or cached (`maxCachedBinarySize`) | `ByteArrayInputStream` | `min(len, remaining)` | remaining |
| external, `FileDataStore` record | `BufferedInputStream` (added by `DataStoreBlobStore.getStream`) over the file stream | fills `len` while the file has bytes | remaining |

`skip` skips up to the end and `mark`/`reset` work in every case. So the
read sizes never differ from a `ByteArrayInputStream`; only `available()`
does, and only for block-list binaries. Measured in the image's Sling
(whose repository has no data store): binaries of 0–16511 bytes are
`SegmentStream`s answering `available()` with the remaining bytes, from
16512 bytes `SegmentStream`s answering 0, every read returning
`min(len, remaining)`.

Of these parsers only `IptcAnpaParser` (`getSection`) and ASM's
`ClassReader.readStream` call `available()`; the others read with
`IOUtils.readFully`/`read`/`skipFully` loops, a `BufferedReader` (mbox) or
read the whole stream (fontbox), which no read size changes. froe models
the stream as `oakstream::BlobStream` (`Remaining` or `BlockList`):
`BlobStream::segment(length)` is the default the ANPA and class parsers
assume, `BlobStream::with_data_store(length)` the stream of a repository
with a `FileDataStore`; `parse_anpa_from` and `parse_class_from` take it.
Not modelled: other data stores (S3, Azure), whose streams froe has not
examined.
