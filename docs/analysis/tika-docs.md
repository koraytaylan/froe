# Tika document parsers: WordPerfect, CHM, MIF, ISA-Tab

What the pinned image's Tika 1.28.5 (`apache/sling:14`, Temurin 21.0.10)
hands Oak 1.90.0 for four document formats, and how froe reproduces it.
The chain around the leaf parser (XHTML head newlines, `SafeContentHandler`,
write limit, four `X-Parsed-By` values under `OSGi`) is in
`tika-parsers.md`. Code: `crates/froe/src/tika/{wordperfect,chm,mif,isatab,htmlcharset}/`.
Vectors: `crates/froe/tests/fixtures/tika/{wordperfect,chm,mif,mif-blocklist,isatab}.zip`,
with READMEs and generators in the directories of the same names.

Sources read, all at the image's versions: `tika-parsers-1.28.5`
(`org/apache/tika/parser/wordperfect/`, `chm/`, `mif/`, `isatab/`,
`html/HtmlParser.java`, `html/HtmlEncodingDetector.java`) and
`tika-core-1.28.5` (`detect/AutoDetectReader.java`,
`sax/XHTMLContentHandler.java`, `metadata/WordPerfect.java`,
`extractor/EmbeddedDocumentUtil.java`).

| Parser | API | Image | froe |
|---|---|---|---|
| `wordperfect.WordPerfectParser` | `wordperfect::parse_wordperfect` | text | **exact** |
| `chm.ChmParser` | `chm::parse_chm` | fails on every input | **exact** (Failed) |
| `mif.MIFParser` | `mif::parse_mif`, `mif::parse_mif_from` | text when an HTML `<meta charset>` is found and the version line is `<MIFFile ` + digits ≥ 8; fails otherwise | **exact** |
| `isatab.ISArchiveParser` | `isatab::parse_isatab` | `STUDY null`, then fails | **exact** |

## 1. WordPerfect (`WordPerfectParser`)

Ported line by line: `WPPrefixAreaExtractor`, `WPPrefixArea`,
`WPInputStream`, `WPDocumentAreaExtractor`, `WP5DocumentAreaExtractor`,
`WP6DocumentAreaExtractor`, `WP5Charsets`, `WP6Charsets` (the tables are
dumped from the image's classes, not retyped).

- **Prefix.** Bytes 0–15: file id (4 Latin-1 characters, never checked),
  document-area pointer (little-endian Java `int`, so possibly negative),
  product type, file type, major and minor version, encryption word, index
  pointer. For major version 2 the file size is the `int` at bytes 20–23 if
  the input has them, else -1. Fewer than 16 bytes: `EOFException`.
- **Checks.** Major version other than 0 (5.x) or 2 (6+):
  `UnsupportedFormatException`. Non-zero encryption word:
  `EncryptedDocumentException`. Both before any output.
- **Metadata.** `Content-Type` is already set, so only the seven (six
  without a non-negative file size) `wordperfect:*` values are added. They
  are in the head, so they add newlines.
- **Document area.** The stream is re-read from offset 0 up to the pointer
  (past the end: `EOFException`, no output; negative: no skip). Then each
  byte is a code. A function cut short by the end of input throws
  `EOFException` after whatever was already written.
- **Quirks kept.**
  - 6+: codes 1–32 are `DEFAULT_EXTENDED_INTL_CHARS[c]`, so the space
    (32) is `ß` and the tab (9) `â`; only 128 is a space.
  - Text is flushed in 4096-character chunks as `characters` outside any
    `p`. A paragraph code writes `<p>` + the rest of the buffer + `</p>`.
  - Extended characters (5.x: 192, 6+: 240) outside a table give a space.
  - 6+ variable-length functions skip `size - 4` bytes (none if
    `size < 4`); 5.x skips `size` bytes. 208's subgroups give a space, a
    tab or a paragraph; 213 a space; 224 a tab; 198 a tab; 180–207 (but
    198) end a paragraph; 138 skips to 139; 255 skips to the next 255;
    undo groups (241) are kept (deleted content is included).

**Verification.** 800 vectors (`gen_wordperfect.py`), each compared at
four write limits: 3200 comparisons agree, 0 refused, 0 differ. 590 parse,
210 throw.

## 2. CHM (`ChmParser`)

Every CHM parse throws in the image, with no text written, so froe answers
`Failed` for every input. The reasons, read from `ChmParser.parse` and
confirmed by the vectors:

1. `new ChmExtractor(stream)` parses the ITSF/ITSP headers, the PMGL chain,
   LZXC control data and reset table (`chm/extractor.rs`). It throws on a
   malformed file (`TikaException`, `ChmParsingException`, runtime
   exceptions, which `CompositeParser` wraps in a `TikaException` naming
   the parser and its identity hash). An `IOException` from the stream
   (a zip entry's read) is caught and logged, and the parse goes on.
2. `xhtml.startDocument()` writes nothing.
3. No `HtmlParser` is among Oak's parsers, so `ChmParser` calls
   `new HtmlParser()`. Its static `HTML_SCHEMA = new HTMLSchema()` needs
   TagSoup, which is absent. The parse throws
   `NoClassDefFoundError: org/ccil/cowan/tagsoup/Schema` (seen with
   `HtmlInit` on the class path; under `OSGi` the vectors record
   `java.lang.NoClassDefFoundError`). `parsePage` catches only
   `IOException`, and the error is raised before the first entry is
   extracted.

So the LZX decoder (`ChmLzxBlock`, `ChmLzxState`, `ChmSection`) and the
per-entry extraction never run in the image. They have no effect on what
Oak indexes, and they are not ported: no vector could check them.

Which of the two throws a file meets matters where the CHM is embedded:
the `NoClassDefFoundError` is an `Error`, which fails the container (an
ODT whose picture it is, and an ODT holding that ODT), while the
container swallows the extractor's exception. A picture whose entry's
read throws reaches `new HtmlParser()` whatever its bytes. The port
follows the constructor field by field, as Java reads them (wrapping
`int` arithmetic, `long`s cast to `int`, sign-extended "unsigned"
reads), and answers the image's `toString()`.

**Termination.** The extractor's constructor is bounded by the input:
- `ChmCommons.copyOfRange` checks the bounds before it allocates;
- the reset table keeps at most 5000 addresses;
- the `LZXC` search is a linear KMP;
- each directory entry moves the cursor forward;
- the PMGL chain stops at a block number already seen. A block's successor
  is read from the chunk at its offset, so the chain visits each distinct
  chunk at most once.

So no input hangs, and the answer is `Failed` for all of them.

**Verification.** 300 vectors (`gen_chm.py`: well-formed ITSF v3 files
with entries in both sections, and mutations): 250 `NoClassDefFoundError`,
50 extractor exceptions, all with empty text. 1200 comparisons agree, each
failing with the image's kind of throwable; `chm/throwables.txt` records
what the image's `AutoDetectParser` threw for each, which froe's reason
matches exactly (up to the identity hash of the one `RuntimeException`).
CHM pictures (accepted, refused, failing, and nested in an ODT picture)
are pinned in `odf-picture-reads.zip`.

## 3. MIF (`MIFParser`) and `HtmlEncodingDetector`

Ported: `MIFParser`, `MIFExtractor`, `MIFContentHandler`, the parts of
`AutoDetectReader` and `java.io.BufferedReader` the text depends on, and
`HtmlEncodingDetector` with `CharsetUtils.isSupported`/`forName`
(`tika/htmlcharset/`, shareable with other parsers that read through
`AutoDetectReader` with the parser's detector).

- **Detection.** `HtmlEncodingDetector` is the only detector that can
  answer in the image (ICU4J and juniversalchardet are absent). It reads
  the first 8192 bytes as US-ASCII, replaces comments
  (`<!--.*?(-->|$)`, `.` stopping at line ends) and searches
  `(?is)<\s*meta(?:/|\s+)([^<>]+)`, then the head as it is. In each
  match's attributes it tries every `\bcharset\s*=\s*(?:['"]\s*)?([-_:.a-z0-9]+)`:
  names in `StandardCharsets_unsupported_by_IANA.txt` are skipped,
  `x-user-defined` is `windows-1252`, and the first name the JDK supports
  wins, as `CharsetUtils.forName` resolves it (the 914 names, and the IANA
  list, are dumped from the image). The patterns are matched by hand,
  following the backtracking that can change a group. Without one,
  `AutoDetectReader` falls back on the `charset` parameter of the
  `Content-Type` (`MediaType.parse`, its charset-first pattern included,
  then `CharsetUtils.forName`). Neither: `TikaException`, no text.
- **Reader.** The input is decoded in that charset with the JDK's
  `REPLACE` semantics by froe's `InputStreamReader` and `BufferedReader`
  ports (`java_charset::stream`). `AutoDetectReader` marks with a
  read-ahead limit of 1 and reads past one U+FEFF.
- **Version.** The first line, up to its first `>`, must match
  `<MIFFile (\d*)` with digits giving at least 8. `<MIFFile 8.00>` and
  `<MIFFile 9.00>` fail (`.` is not a digit); `<MIFFile >` throws
  `NumberFormatException`. Then `reset` returns to char 0, so the extractor
  sees the U+FEFF again. The mark survives only if `readLine` found the
  line's end inside `BufferedReader`'s first fill: an input that is one
  unterminated line throws `IOException: Mark invalid`.
- **First fill.** `AutoDetectReader` adds no `BufferedInputStream` (Oak's
  blob stream supports `mark`), so `InputStreamReader`'s `StreamDecoder`
  reads the blob stream directly, 8192 bytes at a time, and every Oak blob
  stream returns `min(8192, remaining)` (`tika-misc.md`, "The stream Oak
  hands Tika"). `StreamDecoder.implRead` into the reader's 8192 chars reads
  on only while chars fit and `available()` is positive. Over a stream
  answering what remains (a segment binary under 16512 bytes, a data-store
  binary, a `ByteArrayInputStream`) the first fill is the first 8192 chars
  (8191 when a surrogate pair straddles the end, which no terminator can
  be at) or the whole input: the line must end before char 8192. Over a
  block-list segment binary (16512 bytes or more, `available()` 0) it is
  what the first 8192 bytes decode to, an incomplete trailing sequence
  held back: the terminator must be among those chars. froe runs the
  reader itself over the stream's `available()`, so the first fill is
  exact for every charset. `parse_mif` assumes the segment store without a
  data store (`BlobStream::segment`), `parse_mif_from` takes the stream.
- **Metadata.** `Content-Encoding` becomes the charset; `Content-Type`
  becomes `application/x-mif` (the `HashSet`'s first element), which does
  not change the count.
- **Extractor.** Lines as `readLine` splits them. A line with `<` and no
  `>` opens `group(1)` of `<(\S*).*` (trimmed); a trimmed line starting
  with `>` ends the innermost open tag, popping it only if the word after
  the last space names it, and does nothing with none open; any other line
  matching `(<(\S*))(\s)(.*)(\>).*` is a whole tag whose value runs to the
  last `>`, loses one leading `` ` `` and one trailing `'`, and is escaped
  by commons-lang3 `escapeXml` (`&quot; &amp; &lt; &gt; &apos;`). U+0085,
  U+2028 and U+2029 stop `.`.
- **Handler.** `Para` opens and closes a `p`. Characters pass while a
  `String` is open, whole or multi-line. Page types are counted, and the
  four page counts are set at the end, before the head if nothing was
  written (then they add head newlines). Deep `Para` nesting reaches
  `SecureContentHandler`'s depth limit.

**Verification.** 926 vectors, 228 of them with text: 3703 comparisons
agree, 0 differ. 120 of them have a first line ending at chars 2000–8200,
most of them over 8192 bytes; `mif-blocklist.zip` holds those 120 as the
image parsed them from a `ByteArrayInputStream` whose `available()`
answers 0 (`mif/blocklist.jsp`): 480 comparisons agree. One comparison is refused: a write limit that cuts a
surrogate pair (`sink.rs` refuses those).

## 4. ISA-Tab (`ISArchiveParser`)

`ISArchiveParser.parse` does the following in order:

1. It spools the input to a temporary file.
2. It looks for exactly one `i_*.txt` beside the file, in the JVM's
   temporary directory, and finds none. Tika's spool files are named
   `apache-tika-*`; froe assumes the directory holds no investigation file.
3. It starts the document and writes `h2` "STUDY " + the
   `Study Identifier` metadata value (`null` unless the caller's metadata
   carries one).
4. It opens `AutoDetectReader` with
   `TikaConfig.getDefaultConfig().getEncodingDetector()`.

Under `OSGi` that is tika-core's default configuration. Its service loader
sees no encoding detector, because the detectors live in the tika-parsers
bundle. Detection therefore fails for every input, including those with a
valid `<meta charset>` (13 vectors carry one that `HtmlEncodingDetector`
would accept). Without a `charset`
parameter on `Content-Type`, the parse throws `TikaException` after the
heading.

froe writes the heading, then returns `Failed`. The heading is visible only
to a write limit that stops the parse first.

**Verification.** 300 vectors: 1200 comparisons agree, 0 refused, 0
differ. A unit test covers a caller-supplied `Study Identifier`.

## 5. Not reproduced, and why

- **Duplicate detection code, left as is.** `mbox/sniff.rs` carries its
  own copy of `HtmlEncodingDetector`'s logic, which `htmlcharset` now
  ports in full (comments, `meta` backtracking, the IANA-unsupported
  list, `CharsetUtils` resolution). It could move onto `htmlcharset` once
  the mbox owner is done with it; not touched here.
- **WordPerfect 6+ file size: an assumption about the stream.** The file
  size is read after `skip(4)`, and `BufferedInputStream.skip` skips only
  bytes that are already buffered. froe assumes that the first buffered
  read returns the first 24 bytes whenever the input has them. That holds
  for the byte-array, file and segment-blob streams the image reads.
  Otherwise the image would record a file size of -1, which is one head
  newline fewer.
- **ISA-Tab: an assumption about the temporary directory.** froe assumes
  the JVM's temporary directory holds no `i_*.txt` file. If it held exactly
  one, the image would parse it as the investigation.
