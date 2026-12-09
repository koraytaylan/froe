# Tika vectors

The text the pinned image (`apache/sling:14`, Tika 1.28.5, PDFBox 2.0.35,
Temurin 21.0.10) hands Oak 1.90.0 for a binary, as `froe::tika::parse`
must reproduce it. `docs/analysis/tika-parsers.md` explains the chain.

## Packed directories

The directories below (`rtf/`, `probe/`, `rtf-multibyte/`, `rtf-pict/`,
`detect/`, `reuse/`, `pdf/`) and `pdf-parser/`, `pdf-filter/`,
`pdf-font/`, `pdf-font-data/`, `pdf-crypt/`, `pdf-xmp/` and `pdf-text/`
are checked in packed, to keep the repository small: every file of
`<dir>/` but its `README.md` lives in `<dir>.pack.zip`, a deflated zip
(level 9) whose single entry `<dir>.zip` is a *stored* zip of the files by
path relative to `<dir>/`. Deflating the stored archive whole compresses
the thousands of small, similar vectors together, which per-file
compression cannot. Nothing is dropped or digested: the packs hold the
inputs and the expected results byte for byte, and the tests compare
exactly as they did against the loose files.

- Pack after (re)generating a directory as described below:
  `python3 generator/pack_fixtures.py pack <dir>` (deterministic: fixed
  timestamps, sorted names), check with `python3
  generator/pack_fixtures.py verify <dir>`, then delete the packed files
  (keep `<dir>/README.md`).
- Expand one to look at or regenerate it: `python3
  generator/pack_fixtures.py expand <dir>`, or by hand `unzip
  <dir>.pack.zip && unzip <dir>.zip -d <dir>`.
- The tests read the pack with froe's own `ZipInputStream` port
  (`froe::tika::zip::read_archive`; `tests/tika_vectors/mod.rs`'s
  `Corpus` for the integration tests, `src/tika/test_fixtures.rs` for the
  unit tests). Without a pack they read the loose directory, so delete
  (or move away) `<dir>.pack.zip` to test freshly generated loose files.

The leaf parsers' corpora (`<parser>.zip`, see their READMEs) are plain
per-file zips read by `tests/tika_leaf`; they are not packs.

## Layout

- `rtf/NNNN.rtf` — 1500 RTF inputs; `NNNN.expected` is the image's result.
  A few carry `NNNN.encoding` (the `Content-Encoding` Oak would set).
- `probe/` — one input per leaf parser (`zNN-<parser>.bin`, the bytes
  `hello garbage\n`) and well-formed samples for the text-capable ones
  (`aNN-*.bin`); `.type` is the `Content-Type`, `.meta` the metadata names
  with their value counts after the parse.
- `charsets.txt` — for every charset name the RTF parser asks for, what the
  image's JDK resolves it to, and the byte → UTF-16 table of each
  single-byte charset (the tests' stand-in for `java_charset`).
- `rtf-multibyte/NNNN.rtf` — 300 RTF documents in the double-byte code pages
  (`\ansicpg932/936/949/950`, `\fcharset128/129/130/134/136`): multi-byte
  text as `\'hh` escapes and raw bytes, sequences split by groups and
  control words, lone lead and trail bytes, font switches, `\u` with `\uc`
  fallbacks, multi-byte `\info` metadata; `.expected` as for `rtf/`.
- `charset-decodes.txt` — the exact JDK decode of every (charset, bytes)
  request froe's RTF parser makes over `rtf/` and `rtf-multibyte/` for a
  charset `charsets.txt` has no single-byte table for:
  `<canonical charset> <bytes, hex> <UTF-16 units, hex>` (`-` for none).
  `TableCharsets` consults it after the single-byte tables.
- `rtf-pict/` — 123 RTF documents whose `\pict` holds data that is not an
  image (`<data>-<description>[-object].rtf`: data RTF, PDF, XML, HTML,
  text, UTF-16 text, ZIP, gzip, OLE, PNG, WMF, random, one byte, empty;
  description `described` = a `wzDescription`, `named-pdf` = one naming a
  `.pdf`, `blank` = an empty one, `none` = no `\picprop`; `-object` = inside
  `\object`…`\result`), plus `rtf-twice`, `rtf-nested`, `rtf-bin`;
  `.expected` as for `rtf/`. `detected.txt` is `detect.jsp`'s output for
  the bare data: the type `EmbeddedDocumentUtil.getExtension` detects in
  Oak's parse, its extension and the leaf parser Oak's parser maps it to.
  `pNNNN.rtf` (400, `GenRtfPictures`) hold one to three pictures each
  between text, paragraphs and cells, with data drawn from the detection
  vectors, the small PDFs of `pdf/`, `GenRtf` documents (with pictures and
  objects of their own) and short texts; with or without a description,
  in or out of `\object`, hex or `\bin`.
- `detect/` — 3303 byte prefixes and the type the image's default detector
  (`TikaConfig.getDefaultConfig().getDetector()` under `OSGi`: a
  `DefaultDetector` of `OverrideDetector` and `MimeTypes`, no container
  detectors) gives each with no name and no type hint: `vectors.bin` holds
  each prefix as a 4-byte little-endian length and its bytes, `expected.txt`
  one type per line in the same order. The prefixes satisfy, truncate or
  mutate every magic of `tika-mimetypes.xml`, then random binary, text in
  several encodings and XML with every root-XML the table knows
  (well-formed, malformed, with prologs, in UTF-16). The magic table itself
  is `src/tika/detect/magic.txt`.
- `reuse/gNN/` — 40 groups of binaries Oak parses with ONE `Metadata` (the
  values of one multi-valued binary property): `group.type` (the
  `jcr:mimeType`, set once as `Content-Type`), optionally `group.encoding`
  (`Content-Encoding`, set once), the values `NN.bin` in name order (RTF with
  `\info` titles, authors, page and word counts; empty values; random bytes
  for `EmptyParser` types), and for each its `.expected` and `.meta` (the
  metadata after that parse).
- `pdf/NNNN.pdf` — 792 PDFs (`GenPdf` + `GenPdfExtended`) with `.expected`
  and `.meta` (metadata names and value counts after the parse). Index
  `i % 20` is the kind: 0–9 as before (standard 14 fonts, embedded DejaVu
  TrueType/Type 0, random layouts, document information, annotations,
  outlines, text fields, encryption with an empty user password, 9 =
  mutated), 10 Type 3 fonts (standard, private, `uniXXXX` glyph names,
  `/ToUnicode`), 11 rotated pages (`/Rotate` 0/90/180/270/-90/360/450/45)
  with rotated, skewed, mirrored and scaled text matrices, 12 columns
  written by row or by column with duplicated and overlapping text, 13
  non-embedded CID fonts over `UniJIS/UniGB/UniKS/UniCNS-UCS2-H`,
  `UniJIS/UniGB-UCS2-V`, `90ms-RKSJ-H/V`, `Identity-H/V` (CIDFontType0
  and 2, with and without `/ToUnicode`, `/W`, `/DW`, odd trailing bytes and
  unmapped codes), 14 encryption variants (RC4 40 and 128, AESV2, AESV3, a
  V4 RC4 crypt filter, `EncryptMetadata false` with RC4 128/AESV2/AESV3/V4
  RC4, owner and user password both empty, a user password Tika cannot
  supply → `EncryptedDocumentException`, permissions without extraction),
  15 `/ActualText` and `/MCID` marked content, combining and spacing
  diacritics, ligatures (U+FB00–FB04 and `/fi` `/fl` `/ff` `/ffi` glyph
  names), Hebrew and Arabic (also presentation forms) text, 16 document
  information with custom keys (strings, numbers, names, booleans, dates),
  XMP (`dc`, `xmp`, `pdf`, `xmpMM`, `pdfaid`; sometimes truncated) and
  nested outlines with destinations and actions, 17 every AcroForm field
  type (text, multiline, check box, radio, push button, combo and list
  boxes with export values and arrays, signature, typeless, hierarchy) with
  link and markup annotations, 18 a mix, 19 a mutated mix. `0790.pdf` is
  36 pages sharing one 2 KB Flate content stream that inflates to over
  1,000,000 characters (Tika's `SecureContentHandler` throws
  `TikaException`); `0791.pdf` is that stream on one page.
- `generator/` — the sources that wrote all of the above.

An `.expected` file is `OK`, `LIMIT` or `ERROR <throwable class>` on the
first line, then the handler's text as hexadecimal UTF-16 code units, four
digits each, 32 per line. A line `*<n>` repeats the line before it `n`
more times (`compact.py` folds runs that way; only `pdf/0790` and
`pdf/0791` need it). Oak indexes the text on `OK` and `LIMIT`, and
`TextExtractionError` on `ERROR`.

## How they were generated

Every step runs the image itself, offline (`podman run --network none`).

1. Inputs. With the image's launcher artifacts mounted at `/a`:
   - `javac -d /tmp/c GenRtf.java && java -Djava.awt.headless=true -cp /tmp/c GenRtf <out>/rtf 1500`
     (deterministic: `java.util.Random(20261209)`).
   - `java CharsetTables.java > charsets.txt`.
   - `python3 mkprobe.py <work> crates/froe/src/tika/registry.rs` for `probe/`.
   - `javac -cp $CP GenPdf.java GenPdfExtended.java && java -cp .:$CP GenPdf <out>/pdf 790 /usr/share/fonts/truetype/dejavu`
     (`$CP` = `pdfbox`, `fontbox`, `jcl-over-slf4j` and
     `org.apache.sling.commons.log` from `/a`; the DejaVu fonts are the
     image's) writes `pdf/`: 790 numbered documents and the two inflating
     ones. Deterministic, byte for byte: `java.util.Random(20261210)`, a
     seeded `/ID`, and encryption randomness (AES IVs, the AESV3 file key and
     salts) from a `SHA1PRNG` seeded from it.
   - `javac -d /tmp/r GenRtfMore.java`, then `java -cp /tmp/r GenRtfMore`
     `multibyte <out>/rtf-multibyte 300`, `reuse <out>/reuse 40` and
     `pictures <out>/rtf-pict` (which also writes the bare data to
     `<out>/rtf-pict-data/*.bin`). Deterministic (seeds in the source).
   - `src/tika/detect/magic.txt`: `javac -cp tika-core-1.28.5.jar -d /tmp/c
     GenDetectTables.java`, then `java -cp /tmp/c:tika-core-1.28.5.jar
     GenDetectTables magic.txt` (reads the default `MimeTypes` by
     reflection: the sorted magics with their clause trees and detector
     fields, the sorted root-XML list, supertypes and extensions).
   - `detect/`: `python3 gen_detect_vectors.py magic.txt <out>/vec`, then
     `detect.jsp` over `<out>/vec` (below), then `python3
     pack_detect_vectors.py <out>/vec <detect.jsp output> detect`.
   - `rtf-pict/pNNNN.rtf`: `javac -d /tmp/c GenRtf.java GenRtfPictures.java`,
     then `java -cp /tmp/c GenRtfPictures <out> 400 <out>/vec <pdf/>`.
2. Expected results. Start the image as Sling normally runs (so Tika is
   wired by `OSGi` exactly as Oak's `oak-search` bundle sees it), with the
   input directory mounted at `/corpus`; create a node with
   `sling:resourceType=froe/tika`; upload `extract.jsp` as
   `/apps/froe/tika/html.jsp`; then request
   `/content/<node>.html?dir=/corpus/<dir>&limit=-1&metadata=1` through the
   container's own `curl`. The JSP builds the `AutoDetectParser` as
   `FulltextBinaryTextExtractor.createDefaultParser` does (Oak's
   `tika-config.xml`, the Oak bundle's class loader as context loader) and
   writes `.expected` (and `.meta`) beside each input. `pdf/` was extracted
   with `metadata=1`, `rtf-multibyte/` and `rtf-pict/` without, then
   `python3 compact.py *.expected`. For `reuse/`, add `reuse=1`: every
   subdirectory is one property, parsed as
   `FulltextBinaryTextExtractor.newBinary` does — one `Metadata` given
   `Content-Type` (and `Content-Encoding`) once, before the first value,
   then every value parsed with it in turn. (Oak sets them once per
   property, not before each value: `newBinary` sets them and then loops
   over `property.getValue(Type.BINARIES)`.) `detect.jsp`, uploaded beside
   it and requested as `/content/<node>.detect.html?dir=/corpus/<dir>`,
   wrote `rtf-pict/detected.txt` from `rtf-pict-data/`.
3. `charset-decodes.txt`, in two phases. First record every decode froe
   asks for: `FROE_RECORD_CHARSETS=<requests> cargo test -p froe --test
   tika_rtf_tests multibyte` (the recording `JavaCharsets` answers what it
   lacks with U+FFFD and writes `<charset> <bytes>` lines). Then decode
   them in the image's JDK exactly as Tika's RTF `TextExtractor.pushBytes`
   does (`CodingErrorAction.REPLACE`, `decode(…, true)` into a 128-char
   buffer, `flush`, `reset`): `java CharsetDecodes.java <requests> >
   charset-decodes.txt`. Record again after a parser change and check the
   table is unchanged.

The `OSGi` run matters: there the tika-parsers bundle's activator
registers its own `DefaultParser`, so each parse records four
`X-Parsed-By` values (two on `EmptyParser` types) and the XHTML head gets
that many formatting newlines. A plain class-path run records three and
does not match Oak.
