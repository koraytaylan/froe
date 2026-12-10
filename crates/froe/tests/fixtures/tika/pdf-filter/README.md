# PDFBox stream-filter vectors

`vectors.txt` holds 5354 vectors. Each one is the result the image's PDFBox 2.0.35
(`apache/sling:14`, Temurin 21.0.10, whose bundled zlib is 1.3.1) gives
for `COSStream.createInputStream()` on a stream. The stream has a
`/Filter` value, further dictionary entries and encoded bytes.
`crate::tika::pdf::filter::tests::image_vectors` checks `decode_stream`
against every vector.

## Format

- `B|id|hex`: a base input that later vectors refer to.
- `V|filter|entries|input|result`:
  - `filter` and `entries` are written in PDF syntax: names, integers, booleans,
    reals, `null`, `[ ]` and `<< >>`, with tokens separated by spaces.
  - `input` is hex. It can instead be `@id` followed by edits applied in
    order: `;tN` truncates to N bytes, and `;xP,V` XORs byte P with hex V.
  - `result` is one of:
    - `OK:<length>:<md5 of the output>`;
    - `IO:<IOException message>`;
    - `RT:<Throwable.toString()>`.

    In a message, `\n` stands for a newline and `\x7c` for `|`.

## Coverage

- **Flate.**
  - Streams from `java.util.zip.Deflater` (every level and strategy, with
    sync/full flushes, some raw). Each one is kept intact and also
    truncated and corrupted at random points.
  - Hand-built streams that put an invalid literal/length code, an invalid
    distance code, a too-far distance, an invalid stored length or an
    invalid block type just before or after the 1024-byte output and
    2048-byte input boundaries of `FlateFilter.decompress`.
  - Dynamic-header errors.
  - Random garbage.
- **Predictors.** PNG 10–15 and TIFF 2 with odd `/Colors`,
  `/BitsPerComponent` and `/Columns` values: negative, zero, over 32, and
  bit counts of 3, 5, 7, 12 and 32. These cover negative row lengths and
  out-of-bounds row indices. TIFF predictors with empty rows are left
  out: PDFBox never returns on those.
- **LZW.** Streams from PDFBox's own encoder, read with `/EarlyChange`
  absent, 0, 1, 2 and 0.5, plus truncations, corruptions and random bits.
- **ASCIIHex, ASCII85 and RunLength.** Random and mutated inputs: invalid
  characters, NUL/tab/form-feed, `z` inside a group, a 0xFF byte, a
  missing `~>` and truncation.
- **Chains.** Duplicated and abbreviated filters, `/DecodeParms` and
  `/DP` arrays, `/F`, non-name filter entries, unknown filters, and
  `Crypt` with and without `/Name`.
- **CCITTFax.**
  - Group 4 data from PDFBox's own encoder.
  - Modified Huffman and Group 3 (1D and 2D-tagged, optionally
    byte-aligned) rows written with the decoder's own code tables.
  - Random bytes under odd `/K`, `/Columns`, `/Rows` and `/Height`
    values.

  Each is kept intact and also corrupted and truncated.
- **DCT.** Inputs with no JPEG start-of-image marker at the stream's
  start (after one optional LF) or 4096 bytes on. libjpeg fails on these
  with "Not a JPEG file". Inputs that have one were left out here when
  these vectors were generated; `../pdf-dct/` covers JPEG streams.
- **JPX and JBIG2.** The image has no `ImageIO` reader for either, so
  both throw `MissingImageReaderException` before reading.

## How they were generated

```sh
S=<scratch>/tika   # run.sh mounts the generator dir at /g, the image's artifacts at /a
CP=$(cat $S/cp.txt) # pdfbox, fontbox, jcl-over-slf4j, sling commons log …
$S/run.sh <work> "javac -d /tmp/c -cp $CP /g/GenPdfFilter.java && \
  java -cp /tmp/c:$CP GenPdfFilter /w/vectors.txt"
```

The generator source is `../generator/GenPdfFilter.java`. It is
deterministic: it seeds `java.util.Random` with `20261209` and uses
the JDK's own `Deflater`. It runs offline in the image
(`podman run --network none`).

## Packed

Every file named here but this README is checked in packed, as
`../pdf-filter.pack.zip` (see "Packed directories" in `../README.md`): a
deflated zip holding the stored zip `pdf-filter.zip` of the files, byte for
byte, which the tests read with froe's `ZipInputStream` port. After
regenerating the files here as above, run `python3
../generator/pack_fixtures.py pack pdf-filter` from `tests/fixtures/tika`
(then `verify pdf-filter`) and delete them, keeping this README; `expand
pdf-filter` writes them back.
