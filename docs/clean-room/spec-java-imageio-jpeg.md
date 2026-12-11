# Clean-room spec: `javax.imageio` JPEG reading as PDFBox's `DCTFilter` drives it (plus the ICC / LittleCMS glue and the ImageIO reader registry)

Behavioural specification for re-implementing, without reading OpenJDK
source, what the pinned image's `DCTFilter` (PDFBox 2.0.35) obtains from the
JDK 21 `JPEGImageReader` for any byte string. Reference: the image
`apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9`
(Temurin 21.0.10+7, linux/amd64, glibc 2.39).

## 0. Provenance split (what may be ported from where)

| Layer | Origin | Licence of the origin | How to (re)build it |
|---|---|---|---|
| `DCTFilter.decode` and helpers (`readImageRaster`, `getNumChannels`, `getAdobeTransform`, `getAdobeTransformByBruteForce`, `fromYCCKtoCMYK`, the CMMException catch of PDFBOX-5732) | PDFBox 2.0.35 `org.apache.pdfbox.filter.DCTFilter` | Apache-2.0 | port from PDFBox source freely |
| `JPEGImageReader` Java state machine (`setInput`, `checkTablesOnly`, `gotoImage`, `hasNextImage`, `readNativeHeader`, `setImageData`, `getImageTypes`, `readInternal`, `readRaster`, `checkColorConversion`, `resetLibraryState`) | `com/sun/imageio/plugins/jpeg/JPEGImageReader.java` | GPLv2 + CE | **this spec** |
| Java JPEG metadata parser (`JPEGMetadata`, `JPEGBuffer`, `MarkerSegment` and subclasses, `JPEGHuffmanTable` checks) | `com/sun/imageio/plugins/jpeg/*.java`, `javax/imageio/plugins/jpeg/JPEGHuffmanTable.java` | GPLv2 + CE | **this spec** (§2.6) |
| `ImageInputStream` over the bytes | `javax/imageio/stream/ImageInputStreamImpl.java`, `MemoryCacheImageInputStream`/`FileCacheImageInputStream` | GPLv2 + CE | **this spec** (§2.2) + public Javadoc |
| Native glue (source manager, header reading with colour-space adjustments, ICC chunk assembly, `readImage` checks, error text routing) | `src/java.desktop/share/native/libjavajpeg/imageioJPEG.c` | GPLv2 + CE | **this spec** (§2.3–§2.5) |
| libjpeg 6b (marker reader, Huffman sequential/progressive decoding, coefficient controller with block smoothing, ISLOW IDCT, upsampling, colour deconversion, master selection) | `src/java.desktop/share/native/libjavajpeg/jd*.c, jc*.c, jidctint.c, jutils.c…` — each file carries only the IJG notice ("Copyright (C) 1991-1998, Thomas G. Lane. This file is part of the Independent JPEG Group's software") under a "reserved comment block"; `legal/jpeg.md` = IJG release 6b licence | IJG | **port from upstream IJG libjpeg 6b** (ijg.org `jpegsrc.v6b.tar.gz`), applying the JDK deltas listed in §2.4 as behaviour |
| ICC profile acceptance (`ICC_Profile.getInstance(byte[])`, `ProfileDataVerifier`, header checks), `ICC_ColorSpace.fromRGB`, `ColorConvertOp`, `getData`, and the LittleCMS wrapper (`LCMS.java`, `LCMSTransform.java`, `LCMS.c` error handler) | `java/awt/color/*.java`, `sun/java2d/cmm/**`, `share/native/liblcms/LCMS.c` | GPLv2 + CE | **this spec** (§2.7–§2.8) |
| LittleCMS 2.17 engine | `share/native/liblcms/cms*.c` (JDK copy: Oracle GPLv2+CE preamble followed by the original Little CMS MIT notice, "Copyright (c) 1998-2024 Marti Maria Saguer") | MIT upstream | **port from upstream lcms2 2.17** (github.com/mm2/Little-CMS, tag `lcms2.17`), built as the JDK builds it: `CMS_DONT_USE_FAST_FLOOR` and `CMS_NO_HALF_SUPPORT` defined (verify in the JDK build logs/flags by probe of behaviour if needed) |
| `exp`, `log`, `pow`, `log10` that LittleCMS calls | glibc 2.39 libm (Ubuntu 2.39-0ubuntu8.7), whose `exp`/`log`/`pow` are Arm optimized-routines code; `log10` is fdlibm | Arm optimized-routines: MIT OR Apache-2.0 WITH LLVM-exception; fdlibm: Sun permissive notice (glibc's own copies carry the LGPL-2.1+ header — do **not** port from glibc's files) | port from Arm optimized-routines `math/exp.c`, `log.c`, `pow.c` and their data files, and fdlibm `e_log10.c`; pin against `libm.txt` (§5) |
| sRGB profile used as the conversion target | JDK `sRGB.pf` (an LCMS-generated "sRGB built-in" profile) | data | keep as dumped data (`crates/froe/src/tika/pdf/filter/dct/lcms/sRGB.pf`); re-dump with `ICC_Profile.getInstance(ColorSpace.CS_sRGB).getData()` |

## 1. Scope

Consumer: `crates/froe/src/tika/pdf/filter/mod.rs` → `dct::decode(bytes)`,
reached when **any** PDF stream (page content, form, font, CMap, XMP…) names
`/DCTDecode` in its filter chain (`COSStream.createInputStream`). Image
XObjects are never decoded on the text path. One call:

`decode(encoded bytes) →` one of
- `OK(samples)`: the raster's bytes as `DataBufferByte.getData()` hands them
  out (pixel-interleaved, after DCTFilter's band handling, §2.9);
- `IO(message)`: an `IOException` (including `IIOException` and the
  `CMMException` that DCTFilter wraps) with its message;
- `RT(throwable.toString())`: a runtime exception escaping (e.g.
  `java.lang.IllegalArgumentException: …`);
- `Undecidable::Heap` (a raster larger than froe's `MAXIMUM_DECODED`, 256
  MiB — the JVM heap would decide), `Undecidable::Deployment` (glibc's FMA
  and SSE2 builds disagree for an ICC transform), `Undecidable::JvmHistory`
  (a corrupt profile would make LittleCMS read native memory beyond a
  table).

The decode is pure: no state survives between calls. Within one call a
single reader instance serves every attempt and **its state carries over
between attempts** (§2.1, §2.3).

Also in scope (ImageIO registry facts, §2.10): `JPXDecode` and
`JBIG2Decode` (`tika/pdf/filter/mod.rs`) and `image/x-jbig2`
(`tika/jbig2/mod.rs`) find no ImageIO reader.

## 2. Required behaviour

### 2.1 The DCTFilter sequence (PDFBox, restated for orientation)
1. Create an `ImageInputStream` over the bytes. If the first byte is
   `0x0A`, start at offset 1; otherwise at 0.
2. Get the image metadata of image 0 (§2.6) and its standard-tree
   `NumChannels` (the first SOF's component count). If getting it throws an
   `IOException` (incl. `IIOException`) or `NegativeArraySizeException`, the
   channel count is "unknown"; other throwables escape.
3. If the count is 3 or unknown: `read(0)` (decode to a `BufferedImage`,
   §2.5); if that throws an `IOException`, or the result has 4 bands
   (CMYK), fall back to `readRaster(0)`. Otherwise `readRaster(0)` directly.
4. 4 bands: get the Adobe transform from the metadata's native tree (§2.6);
   if that throws `IIOException` or `NegativeArraySizeException`, scan the
   bytes from offset 0 for `Adobe` preceded (9 bytes before the match end)
   by `FF EE` and a segment length ≥ 12 and take the signed byte at
   offset 11 of the segment; 0 if none. Transform 0: as is; 1 or 2: YCCK →
   CMYK per pixel in `float` (`R = Y + 1.402·Cr − 179.456`,
   `G = Y − 0.34414·Cb − 0.71414·Cr + 135.45984`,
   `B = Y + 1.772·Cb − 226.816`, each clamped to [0,255] and truncated,
   then `C = 255−R`, `M = 255−G`, `Y = 255−B`, K unchanged); any other value
   → `RT(java.lang.IllegalArgumentException: Unknown colorTransform)`.
   *Amended after WP15 by probe:* when the `FF EE` segment's length is **below 12**, the
   search goes on from just after the length, finds the same `Adobe` again, and never ends.
   Eleven `NoResult` inputs ran 1800 s each without finishing; this follows from PDFBox's own
   source. froe refuses exactly that case as `Undecidable::Hang` (§2.11).
5. 3 bands: swap bytes 0 and 2 of every pixel.
6. A `CMMException` anywhere becomes `IO(<CMMException toString()>)`.

### 2.2 The image input stream
- Positions are 64-bit; seeking to any position ≥ 0 is allowed, including
  past the end; seeking below 0 (the flushed position) throws
  `IndexOutOfBoundsException("pos < flushedPos!")`.
- `skipBytes(n)` moves by `n` and reports `n`, even past the end.
- `read()` returns −1 at or past the end; `read(buf, off, len)` returns
  what is available up to `len`, −1 at/after the end, 0 for `len == 0`;
  invalid `off/len` throw `IndexOutOfBoundsException` with message
  `off < 0 || len < 0 || off+len > b.length || off+len < 0!`.
- `readUnsignedShort` past the end throws `EOFException` (no message).
- `mark()`/`reset()` are a stack of positions; `reset()` with no mark does
  nothing.
(Public Javadoc of `ImageInputStream`/`ImageInputStreamImpl` documents
most of this; verify the messages by probe.)

### 2.3 Header reading and the state that carries over
The native side reads the stream through a buffer of up to **4096 bytes
per fill**. When the stream has no more data, a fill supplies the two bytes
`FF D9` (an EOI) instead and libjpeg merely warns. A libjpeg skip request
larger than the buffer skips the rest via the stream's `skipBytes` (which
never reports a short skip, so no EOI is inserted for skips). When a
header read or image read completes normally, unread buffered bytes are
"pushed back": the Java stream is repositioned to just after the last byte
libjpeg consumed. *Amended after WP15 by probe (`truncate/gray8/325`, `/327`):* only the
header read **with reset** (locating image 0) pushes back. The header read that starts a
`read`/`readRaster` does not: decoding continues from the same buffer, so when the SOS
header was completed from a fake EOI, the fake buffer's remaining `D9` is the first
entropy-coded byte (§2.11).

Reading a header:
- If the decoder is idle, it starts a new header: the marker reader is
  reset (SOI/SOF not seen, no components, no pending marker) and the
  buffer is emptied. If the decoder is *in the middle of* a header because
  an earlier attempt failed there, it **resumes** from the last
  synchronisation point of the marker reader — the failing marker is read
  again from its start, and the buffer from the failed attempt is reused
  (unless the Java side repositioned the stream, in which case the buffer
  is discarded and reading continues from the new Java position).
- Reaching an EOI before any SOF/SOS yields "tables only" (no image); the
  decoder becomes idle and pushes back.
- Reaching SOS completes the header: frame checks (§2.4), colour spaces
  (§2.4), ICC assembly (§2.5). Optionally (when Java asks to "reset") the
  decoder then goes idle again, discarding per-image state but **keeping
  quantisation and Huffman tables** defined so far. Tables persist for the
  life of the reader: a later attempt may decode with tables an earlier
  attempt defined (e.g. a tables-only stream followed by an abbreviated
  image).
- Any failure during `read`/`readRaster` resets the decoder to idle (tables
  kept, saved markers dropped) before the exception propagates.
- Errors are thrown as `IIOException` with libjpeg's formatted message
  (`IO(...)`); libjpeg warnings never throw.

The Java reader on top:
- Before locating image 0 it checks once whether the stream starts with a
  tables-only datastream: it reads a header (with reset); if tables-only,
  it re-reads the same bytes with the Java metadata parser as *stream
  metadata* (§2.6; its exceptions propagate), then looks for a following
  `FF D8` anywhere ahead (without moving); if found, image 0 starts at the
  position the metadata parser left; otherwise there is no image. If the
  header was an image, image 0 starts where the check began.
- Locating image 0 with no image: `IIOException("No image data present to read")`.
- `read`/`readRaster` seek to image 0's position and read the header again
  (without reset), then proceed (§2.5). Because of the resume rule above,
  after a failed attempt a later attempt may start mid-stream: e.g. a
  5-component image fails `read`, and the fallback `readRaster` reports
  `Not a JPEG file: starts with 0xff 0xd9` (959 of the pinned vectors end
  with a "Not a JPEG file" message produced this way).

### 2.4 libjpeg 6b as the JDK configures and modifies it
Port the following from upstream IJG 6b (behaviour is defined by that code
and ITU T.81):
- Marker parsing (`jdmarker.c`): SOI/SOF0/SOF1/SOF2 (SOF9/10 → the
  arithmetic flag), DHT, DQT, DRI, SOS, EOI, RSTn resync, APPn/COM skipping;
  all libjpeg error texts (e.g. `Not a JPEG file: starts with 0x%02x 0x%02x`,
  `Bogus marker length`, `Bogus Huffman table definition`,
  `Bogus DHT index %d`, `Bogus DQT index %d`,
  `Unsupported JPEG process: SOF type 0x%02x`,
  `Invalid JPEG file structure: two SOI markers` / `two SOF markers` /
  `SOS before SOF` / `missing SOS marker`, `Invalid component ID %d in SOS`,
  `Didn't expect more than one scan`, `Empty JPEG image (DNL not supported)`,
  `Quantization table 0x%02x was not defined`,
  `Huffman table 0x%02x was not defined`, `Invalid progressive parameters
  Ss=%d Se=%d Ah=%d Al=%d`, `Sampling factors too large for interleaved scan`,
  `Fractional sampling not implemented yet`, `Bogus sampling factors`,
  `Unsupported JPEG data precision %d`, `Too many color components: %d, max %d`,
  `Maximum supported image dimension is %u pixels` (65500),
  `Bogus JPEG colorspace`, `Unsupported color conversion request`,
  `Sorry, there are legal restrictions on arithmetic coding`,
  `Improper call to JPEG library in state %d`).
- Decoding: sequential and progressive Huffman (`jdhuff.c`, `jdphuff.c`),
  corrupt entropy data only warns; a marker inside entropy data pads with
  zeros for the rest of the scan; full-image coefficient buffering for
  multi-scan images with **block smoothing on** for progressive images;
  `JDCT_ISLOW` IDCT (`jidctint.c`) with 32-bit `INT32` arithmetic
  (wrapping) and the 10-bit range-limit mask; fancy upsampling
  (`jdsample.c` with context rows); no output scaling, no quantisation,
  no dithering; colour deconversion (`jdcolor.c`) YCbCr→RGB, YCCK→CMYK,
  gray, null.
- Colour-space defaults (`default_decompress_parms`): 1 component →
  grayscale; 3 → YCbCr if a JFIF marker was seen, else per the Adobe
  transform (0 → RGB, otherwise YCbCr), else component ids `R G B`
  (82,71,66) → RGB, else YCbCr; output RGB. 4 → CMYK unless an Adobe
  marker with transform ≠ 0 (→ YCCK); output CMYK. Other counts → unknown.

JDK configuration and deltas (behaviour; verify each by probe where noted):
- **Markers retained for the reader:** APP1 is recorded only as "present"
  (no data kept); APP2 is kept up to 65535 bytes (for ICC chunks); APP0
  and APP14 are examined; COM and others skipped.
- **APP0 delta:** every APP0 that is not a JFXX extension (`JFXX\0` in its
  first bytes) marks "JFIF seen" — including APP0s that are neither JFIF
  nor JFXX and JFIF headers shorter than 14 bytes (upstream 6b marks JFIF
  only for a real JFIF header).
- **APP14:** an `Adobe` segment of ≥ 12 bytes records "Adobe seen" and the
  transform byte (offset 11).
- **Colour-space adjustments after the header** (applied to the defaults
  above, in this order of cases):
  - YCbCr with an Adobe marker whose transform ≠ 1 → colour space and
    output colour space both "unknown".
  - YCbCr with no JFIF and no EXIF (EXIF = the first retained APP1/APP2
    marker is an APP1): if the first three component ids are not
    (1,2,3) **and** components 1 and 2 have the same sampling factors as
    component 0 → RGB (output stays RGB).
  - YCCK with an Adobe marker whose transform ≠ 2 → both "unknown".
  - CMYK: if components 1 and 2 both have a larger horizontal sampling
    factor than component 0, or both a larger vertical one → YCCK.
- **Arithmetic coding** is compiled out: an arithmetic SOF is accepted by
  the header reader and refused when decoding starts.
- **Buffered-image mode** for multi-scan images: the output equals the
  final pass over all scans; a single-scan image is decoded row by row. An
  error anywhere (a later scan header, a marker after the data, a second
  scan in a single-scan image) throws and the raster is lost — compute
  output only after all input is consumed.
- `readImage` checks that the destination band count equals libjpeg's
  output component count, else `IIOException("Invalid argument to native readImage")`.

### 2.5 ICC profile from APP2, destination and conversion
ICC chunks (ICC.1 Annex B.4): APP2 markers whose data is ≥ 14 bytes and
starts with `ICC_PROFILE\0`; byte 12 = sequence number, byte 13 = total
count. Assembly rules (each failure is
`IIOException("Invalid icc profile: <reason>")`):
- all chunks must agree on the count → else `inconsistent num_markers fields`;
- a sequence number greater than the count → `bad sequence number`;
- the same number twice → `duplicate sequence numbers`;
- no chunk with count > 0 → no profile;
- number of chunks ≠ count → `invalid number of icc markers`;
- chunks are taken in sequence order starting at 0 if a chunk numbered 0
  exists, else at 1; a gap → `missing sequence number`;
- each chunk's data length must be 14..65533 → `invalid data length`;
- total payload 0 → `found only empty markers`;
- the profile is the concatenation of each chunk's bytes after the 14-byte
  header.

Accepting the profile (`setImageData`, after every successful header):
1. `ICC_Profile.getInstance(bytes)` validation, in order (all failures are
   `IllegalArgumentException`): length < 132, tag count (offset 128) < 0 or
   > 100, declared size (offset 0) < 132 + 12·count or > actual length,
   `acsp` missing at 36, or any tag with offset < 132 or > size, or length
   < 0 or offset + length overflowing or > size → `Invalid ICC Profile Data`;
   class (offset 12) not one of `scnr mntr prtr link spac abst nmcl` →
   `Unknown profile class`; colour space (16) not one of XYZ, Lab, Luv,
   YCbr, Yxy, RGB, GRAY, HSV, HLS, CMYK, CMY, 2CLR–FCLR → `Unknown color
   space`; PCS (20): for `link` must be one of the colour spaces, else
   must be XYZ or Lab → `Unexpected PCS type`; rendering intent (bytes
   66–67) > 3 → `Unknown Rendering Intent`; then LittleCMS must open it,
   else `Invalid profile data` (LittleCMS errors during a successful open
   are ignored). Any such runtime failure → the profile is ignored (no
   colour space).
2. If a profile colour space is already held from an earlier header read
   of this reader: the old profile is serialised (`getData`, LittleCMS
   save-to-memory); if that fails → `CMMException` with the LittleCMS
   message (→ `IO(java.awt.color.CMMException: LCMS error N: …)`), or
   `Can not access specified profile.` if it fails without a message.
   Otherwise the old one is kept (the bytes are the same file's).
3. Otherwise the profile is kept only if an sRGB → profile transform
   (`fromRGB`: perceptual intent, 16-bit 3-channel input, 16-bit output of
   the profile's component count) builds without any LittleCMS error.
Component count of a profile: GRAY 1, 2CLR 2, CMYK and 4CLR 4, nCLR n
(5–9, A–F = 10–15), everything else 3.

Destination for `read` (first entry of `getImageTypes`):
- CMYK/YCCK images: with no profile, a built-in CMYK colour space is used;
  with a profile of ≠ 4 components → `IIOException("Unsupported Image Type")`.
- Band count: grayscale 1; RGB/YCbCr 3; CMYK/YCCK 4; otherwise
  `IIOException("Unsupported Image Type")`.
- `width·height > 2^31 − 3` → `IIOException("Can not read image of the size W by H")`;
  `bands·width > (2^31−1)/height` → `RT(java.lang.IllegalArgumentException: Invalid scanline stride)`;
  allocation > 256 MiB → froe `Undecidable::Heap`.
- Output colour space compatible with bands (CMYK any; GRAY needs 1; RGB
  needs 3) else `IIOException("Incompatible color conversion")`.
- With an RGB output, 3 components and a held profile: the profile must
  have 3 components, else at the first scan line
  `RT(java.lang.IllegalArgumentException: Numbers of source Raster bands and source color space components do not match)`
  (146 pinned vectors); then a profile → sRGB transform is built at the
  first scan line (relative colorimetric for a `prtr` class profile,
  perceptual otherwise; 8-bit 3-channel in and out) — failure →
  `CMMException` → `IO(...)` (e.g. `LCMS error 13: Couldn't link the profiles`) —
  and applied to every pixel of the final raster. "First scan line"
  timing matters for which error wins (§4): it is reached once the first
  output row's input has been consumed (one iMCU row of the first scan,
  two when block smoothing over a DC-only first scan needs the next row;
  for a first scan of a single iMCU row the decoder first reads on to the
  next scan header or EOI).
- RGB samples are then stored with red at byte offset 2 (BGR order in the
  buffer); DCTFilter's swap (§2.1 step 5) restores RGB order.

`readRaster`: no conversion, bands = component count (1–4; other counts →
`RT(java.lang.ArrayIndexOutOfBoundsException: Index N out of bounds for length 4)`
with N = count−1), libjpeg output colour space = the JPEG colour space;
`width·height > 2^31−1` → `RT(java.lang.IllegalArgumentException: Dimensions (width=W height=H) are too large)`;
the buffer size `(width·bands)·(height−1) + bands·width` computed in 32-bit
wrapping → negative → `RT(java.lang.NegativeArraySizeException: N)`;
allocation > 256 MiB → Heap; then the stride check as above.

### 2.6 The Java metadata parser (as far as DCTFilter observes it)
DCTFilter observes only: whether parsing image 0's metadata throws (and
what), the first SOF's component count, and the Adobe transform from the
native tree (which may itself throw). Required behaviour:
- It reads from image 0's position using its own 4096-byte window over the
  stream. The stream must start `FF D8 FF`, else `IIOException("Image format error")`.
  *Amended after WP15 by probe (`tiny/ffd8`):* fewer than three bytes also give
  `Image format error`.
- It walks markers: skips to the next `FF` (fill bytes `FF` collapsed); at
  the end of data it behaves as if it found EOI; RSTn and `FF 00` are
  stepped over; EOI ends the walk; afterwards the stream is repositioned to
  just after what it consumed.
- Segment length < 2 → `IIOException("Invalid segment length: N")` (N =
  length − 2). Needing more bytes than remain → `IIOException("Image Format Error")`
  or `Image format Error` (variant depends on whether the shortfall is
  met while buffering or while copying segment data — verify by probe).
- Per marker: SOF0–2 record component ids; SOS records selectors (a
  negative component count byte → `NegativeArraySizeException`); DQT with
  precision ≠ 0 → `IIOException("Unsupported element precision")`; DHT
  records per-table value counts; APP0 `JFIF\0` must be the first segment
  (`JFIF APP0 must be first marker after SOI`), `JFXX\0` needs a preceding
  JFIF (`JFXX encountered without prior JFIF!`); a JFXX JPEG thumbnail
  (code 0x10) is parsed as nested metadata (where a JFXX inside it →
  `JFXX markers not allowed in JFIF JPEG thumbnail`); APP2 ICC chunks join
  the JFIF segment if one exists (else are ordinary segments): a second
  complete profile → `> 1 ICC APP2 Marker Segment not supported`, a chunk
  number > count → `Image format Error; chunk num > num chunks`, a count
  mismatch → `Image format Error; icc num chunks mismatch`, a missing
  chunk at assembly → `Image Format Error: Missing ICC chunk num N`
  (chunk numbers ≥ 128 never match); APP14 `Adobe` records the transform
  byte (offset 11).
- In stream (tables-only) metadata, SOF, SOS, JFIF, JFXX, ICC and Adobe
  segments are refused: `IIOException("<SOF|SOS|JFIF|JFXX|ICC profiles|Adobe APP14 markers> not permitted in stream metadata")`.
- Consistency (image metadata only), else
  `IIOException("Inconsistent metadata read from stream")`: without SOF
  there may be no JFIF, Adobe or SOS segment; with SOF, the number of
  distinct scan selectors (if any) must equal the SOF component count; with
  JFIF the count must be 1 or 3 with ids 1..n in order, and an Adobe
  transform must be 0 (1 component) or 1 (3 components).
- **Quirk class (must be reproduced; establish by probe and the vector
  corpus):** the parser does not bound-check segment contents against the
  declared length. For SOF/SOS/DQT/DHT/APP14/JFIF it interprets the bytes
  it needs and then accounts the *declared* length as consumed, so when the
  declared length disagrees with the interpreted size the next marker scan
  resumes at a shifted position, possibly over stale bytes of its window;
  out-of-window reads surface as
  `RT(java.lang.ArrayIndexOutOfBoundsException: Index I out of bounds for length L)`
  and window copies as HotSpot `System.arraycopy` messages (`arraycopy:
  last source index … out of bounds for byte[…]` and the other four
  forms); `new byte[n]` with n < 0 → `NegativeArraySizeException: n`.
  A JFIF RGB thumbnail is skipped by width·height·3 bytes; JFXX palette
  (0x11) thumbnails by 768 + w·h, RGB (0x13) by 3·w·h.
  *Amended after WP15 by probe (`xor/rgbprog/*/128`; `grid/dht/*`, `grid/dqt/*`,
  `grid/jfif/*`, `steps/*/206`):*
  - SOF, SOS, DQT and DHT are not loaded at their declared length at once. They are read
    table by table, or field by field.
  - A longer declared length is skipped after what was read. A shorter one is still
    accounted, so the window counts more bytes than it holds.
  - Of a JFIF, only the thumbnail is skipped, not "the rest of the declared length". The
    rest of a longer JFIF is walked as markers.
  - Full detail in §2.11.
- Adobe transform from the native tree: building the tree validates every
  DHT table (value count 0 or > 256 → `RT(java.lang.IllegalArgumentException: Illegal lengths or values)`)
  in the main sequence and in JFXX JPEG thumbnails, and re-validates a JFIF
  ICC profile with `ICC_Profile.getInstance` (§2.5 step 1 exceptions
  propagate). The transform is the **last** Adobe segment of the first
  marker sequence in document order — a JFXX JPEG thumbnail's sequence if
  one exists — or 0 if none.

### 2.7 LittleCMS boundary (JDK glue)
- Error reporting: LittleCMS errors are delivered to a handler that keeps
  only the **first** error of a native call, formatted
  `LCMS error <code>: <text>` and truncated to 255 bytes; at the end of the
  call it is thrown as `java.awt.color.CMMException` even if the call
  otherwise succeeded. Codes and texts are LittleCMS's own
  (e.g. 13 "Couldn't link the profiles", 8 "Unsupported profile version
  '0x…'", "Corrupted tag '…'", "Channel count doesn't match. Profile is
  corrupted", "LUT is not suitable to be saved as LutBToA", "Unknown precision
  of '…'", "Unknown MPE type '…' found.", "Wrong input color space on
  transform", "Too few data; probably corrupted profile").
- Transform construction failing without any signalled error →
  `CMMException("Cannot get color transform")`.
- Pixel conversion: 8-bit values expanded to 16 bits and back with
  LittleCMS's standard formatters.

### 2.8 glibc maths
LittleCMS's parametric curves and some intents call `exp`, `log`, `pow`,
`log10`. The image's glibc selects FMA or SSE2 builds by CPU; results can
differ in the last bit. froe evaluates both; if a decode's output differs
between them → `Undecidable::Deployment`. (No pinned vector reaches it;
525 decodes do reach libm.)

### 2.9 Output bytes
Bands as decided above, pixel-interleaved, rows top to bottom; sample
values as libjpeg produces them (after any ICC conversion and DCTFilter's
YCCK→CMYK). Length = width·height·bands.

### 2.10 ImageIO reader registry
The image's JDK registers only its own `ImageReaderSpi`s (BMP, GIF, JPEG,
PNG, TIFF, WBMP); no jar adds `META-INF/services/javax.imageio.spi.ImageReaderSpi`.
Hence `ImageIO.getImageReadersByFormatName("JPEG2000")`/JPX and the JBIG2
lookups (by format name or by MIME type `image/x-jbig2`) return no reader:
PDFBox throws `MissingImageReaderException` before reading, and Tika's
`ImageParser` reads nothing for `image/x-jbig2`.

### 2.11 Probe findings folded in after WP15

Settled by `wp15-imageio-jpeg/ImageioJpegProbe.java` (public API only); case ids are those
of the vector files there (`questions/wp15.md`).

**Reader (§2.3)**
- **Tables-only datastream where image 0 should be** (`prefix/tables/0affd8ffd9`,
  `suffix/tables/ffd8`, `concat/tables/tables`). `read`/`readRaster` go on as if an image with
  no components had been read. `read` fails with an `IIOException`, so `DCTFilter` falls back.
  `readRaster` throws `ArrayIndexOutOfBoundsException: Index -1 out of bounds for length 4`.
- **Four channels without a profile** (`steps/r/7`, `/122`, `/149`, `/150`). `read` returns
  every sample inverted (`255 − x`); `readRaster` returns them as decoded.
- **Band-count failure** (`steps/rR/15`, `steps/rsr/15`). After a `read` fails with the
  band-count `IllegalArgumentException`, every later `read` or `readRaster` on that reader
  reads the header again and fails with the same exception.

**Metadata walk (§2.6)**
- **One byte to start each step.** Each step of the walk needs one byte to start from
  (`Image Format Error` otherwise). The data may then end quietly while looking for an `FF` or
  for the code after it. `FF 00` is stepped over everywhere, also before the first SOS
  (`tiny/*`).
- **Where the stream stands** (`steps/m/210`, `grid/fill/*`, `grid/fillwin/*`):
  - After `FF D8 FF` the 4096-byte window is compacted and topped up. The first marker's
    fill `FF`s are then stepped over without another top-up.
  - For every later marker, the fill `FF`s are stepped over one by one; then the marker's own
    `FF` is consumed and the window compacted and topped up before the code byte is read.
  - A later error or refusal leaves the stream one window past the marker.
- **Window loads.** A load tops the window up, then asks the stream for the rest past the
  window's end:
  - a count above 4096 fails with the stream's
    `IndexOutOfBoundsException: off < 0 || len < 0 || off+len > b.length || off+len < 0!`;
  - a shortfall at the end of the data is `Image Format Error`.

  COM, unknown, non-`Adobe` APP14 and ICC data are copied out (`Image format Error` when
  short) and are not limited by the window.
- **Overrun tables** (`grid/dht/*`, `grid/dqt/*`; `fuzz-1005` `fuzz/3461`, `fuzz-1017`
  `fuzz/19982`). A DHT, DQT, SOF or SOS whose contents run past the declared length is still
  accounted at the declared length, so the window counts `read − declared` more bytes than it
  holds. The next compaction copies the counted bytes from the read position:
  - past the array's end: `ArrayIndexOutOfBoundsException: arraycopy: last source index N
    out of bounds for byte[4096]`;
  - above 4096 at a full window: the stream's `IndexOutOfBoundsException`;
  - below 4096 with the stream ended first: `Image Format Error`.
- **DHT and DQT near the end of the data** (`grid/tail/*`; hold-out `fuzz-2005` `fuzz/42799`):
  - A DHT table's 17 count bytes are loaded.
  - Of its values, only those the declared length still covers are loaded. The rest are read
    straight from the array, without topping the window up: stale bytes past the data, then
    `ArrayIndexOutOfBoundsException: Index 4096 out of bounds for length 4096` past the array.
  - A DQT table's 65 bytes are loaded before its precision is checked, so a table cut short
    is `Image Format Error`, not `Unsupported element precision`.
- **DRI with a wrong declared length** (`grid/dri/*`; hold-out `fuzz-3002` `fuzz/43187`). The
  two interval bytes are read whatever the declared length, which is then counted off the
  window:
  - declared shorter: the window overcounts, as for overrun tables;
  - declared longer: the walk goes on right after the interval, and the window counts that
    many bytes fewer, losing as many at its end;
  - declared empty: the window is compacted and topped up before the interval is read.
- **Segment identification and JFIF** (`fuzz/1129`; `grid/jfif/*`):
  - The identifier (JFIF, JFXX, ICC, `Adobe`) is read whatever the declared length. A JFXX
    declared three bytes long is still JFXX.
  - The 14 JFIF field bytes are read whatever the declared length. The RGB thumbnail is
    skipped by 3·w·h bytes past them, even beyond the declared length. Nothing else is
    skipped. A skip beyond the data leaves the stream past its end.
- **JFXX JPEG thumbnail** (`grid/thumb/*`):
  - The window gives its bytes back, and the thumbnail is parsed straight from the stream
    with a window of its own. So it runs past the segment's end if the thumbnail's markers go
    on, and an error inside it leaves the stream where that parse stopped.
  - The walk then goes on from the segment's declared end with an empty window.
- **APP14 `Adobe`.** Five bytes `Adobe` identify the segment, and the whole declared length
  is loaded. The transform is the byte at offset 11 whatever the length; a shorter segment
  takes it from the bytes that follow.
- **ICC chunks** (`length/srgb3/4640/16`, `/17`):
  - `chunk num > num chunks` is checked on the first chunk too, on unsigned bytes.
  - A later chunk's count must equal the first one's.
  - When the declared count has arrived, the profile is assembled (`Missing ICC chunk num N`).
  - A chunk after a complete profile fails `> 1 ICC APP2 Marker Segment not supported`.
  - Incomplete chunk sets are dropped quietly.
  - At assembly, a chunk other than the first to arrive with no data bytes throws
    `ArrayIndexOutOfBoundsException: Index 0 out of bounds for length 0`; with one data byte,
    `arraycopy: length -1 is negative`. The first chunk to arrive may be empty.
- **Stream metadata** (`segment/tables/*`). `ICC_PROFILE\0` (12 bytes) is refused even
  without JFIF data after it, and five bytes `Adobe` are refused.
- **JVM history** (`concat/tables/tables`). An implicit `ArrayIndexOutOfBoundsException` loses
  its message once HotSpot has compiled the throwing path (`OmitStackTraceInFastThrow`).
  Either form is right; froe always reports the message.

**Not modelled (reader call sequences `DCTFilter` never makes; `questions/wp15.md`)**
- **A seek right after a failed call** (527 cases). The image's next call has no single
  fitting rule.
- **Metadata asked for twice in a row after a failed native header** (8 cases on two inputs
  with a JFIF declared 65,535 bytes long).
- **The stream position after a failed `getImageMetadata`** in
  `steps/mr/grid/dri/srgb/3/4070` (three bytes apart). Every later reader call sets the
  stream position itself, and the native buffer is dropped when the stream has moved, so
  `DCTFilter` cannot see it; the same input's decode conforms.

## 3. Public references
- ITU-T T.81 | ISO/IEC 10918-1 (JPEG), Annex B (syntax), F (sequential),
  G (progressive), K.8 (block smoothing is libjpeg's; see libjpeg docs).
- ITU-T T.871 (JFIF 1.02), incl. JFXX extensions.
- Adobe Technical Note #5116 (APP14 `Adobe` marker, transform values).
- ICC.1:2022 (v4.4) and ICC.1:2001-04 (v2), §7.2 header, Annex B.4
  (embedding in JPEG).
- IJG libjpeg 6b: `libjpeg.doc`, `structure.doc`, source (IJG licence).
- LittleCMS 2.17 API and tutorial; source (MIT).
- Java SE 21 Javadoc: `javax.imageio.ImageIO`, `ImageReader`
  (`read`, `readRaster`, `getImageMetadata`), `ImageInputStream`/
  `ImageInputStreamImpl`, **"JPEG Metadata Format Specification and Usage
  Notes"** (`javax/imageio/metadata/doc-files/jpeg_metadata.html`: native
  tree, `markerSequence`, `app14Adobe`, JFXX, ICC handling, colour-space
  inference rules), `javax.imageio.plugins.jpeg.JPEGHuffmanTable`,
  `java.awt.color.ICC_Profile`, `ICC_ColorSpace`, `CMMException`,
  `java.awt.image.ColorConvertOp`, `Raster.createInterleavedRaster`.
- PDFBox 2.0.35 `DCTFilter` source, PDFBOX-5732.
- Arm optimized-routines (`math/`), fdlibm `e_log10.c`.

## 4. Black-box probe plan
1. Reuse `crates/froe/tests/fixtures/tika/generator/GenPdfDct.java`
   (black-box generator: runs PDFBox `DCTFilter` in the image over seeded
   inputs and records `OK:<len>:<md5>`, `IO:<msg>`, `RT:<toString>`).
   Extend its corpus with targeted cases per rule above:
   - every APP0 variant (JFIF short/long, JFXX thumbnails 0x10/0x11/0x13,
     unknown APP0) × 3- and 4-component images × presence of APP1/APP2
     order (EXIF rule);
   - component ids and sampling factor combinations for the YCbCr→RGB and
     CMYK→YCCK adjustments; Adobe transforms 0/1/2/3/255;
   - ICC chunk sets with every assembly error; profiles failing each
     `getInstance` check; profiles of 1/2/3/4/n components on gray, YCbCr,
     RGB, CMYK images; profiles that fail `fromRGB`, fail `getData`, fail
     the profile→sRGB link; class `prtr` vs others;
   - stream metadata cases: tables-only stream followed by an image,
     followed by garbage, by two images;
   - declared-length mismatches in SOF/SOS/DQT/DHT/APP14/JFIF segments
     near 4096-byte window boundaries (pad with COM segments to place them);
   - failures that leave the decoder mid-header followed by the raster
     fallback (5-component images, unknown colour spaces, size limits).
2. To separate layers, also record in the probe: `reader.getImageMetadata(0)`
   outcome and `NumChannels`; `read(0)` outcome; `readRaster(0)` outcome
   (fresh reader for each), plus the stream position after each.
3. LittleCMS: for each crafted profile, record `ICC_Profile.getInstance`
   outcome, `getData()` outcome, `new ICC_ColorSpace(p).fromRGB(new
   float[]{0.5f,0.5f,0.5f})` outcome, and a `ColorConvertOp(iccCS, sRGB)`
   filter over a 256-colour test raster (bytes).
4. libm: regenerate `libm.txt` style lines with and without
   `GLIBC_TUNABLES=glibc.cpu.hwcaps=-FMA,-AVX2,-FMA4`.

## 5. Existing froe tests and fixtures that must keep passing
- `crates/froe/src/tika/pdf/filter/dct/tests.rs` (`image_vectors`) over
  `crates/froe/tests/fixtures/tika/pdf-dct.pack.zip` → `vectors.txt`
  (4340 vectors over 1032 bases, black-box; exactly one refused as Heap;
  > 500 reach libm; none Deployment/JvmHistory).
- `crates/froe/src/tika/pdf/filter/dct/lcms/libm/tests.rs` (`image_glibc`)
  over `libm.txt` (30340 black-box results).
- `crates/froe/tests/fixtures/tika/pdf-filter.pack.zip` and
  `crates/froe/src/tika/pdf/filter/` tests (filter chains reaching DCT,
  JPX/JBIG2 refusals).
- `crates/froe/tests/tika_jbig2_tests.rs` with `tests/fixtures/tika/jbig2.zip`.
- `crates/froe/tests/tika_pdf_tests.rs` (PDF documents whose non-image
  streams name `/DCTDecode`).
- Generator source: `crates/froe/tests/fixtures/tika/generator/GenPdfDct.java`,
  README `crates/froe/tests/fixtures/tika/pdf-dct/README.md`.

## 6. Acceptance criteria
- Every `vectors.txt` line reproduces exactly (length + MD5, or message),
  with the same single Heap refusal; `libm.txt` reproduces bit for bit for
  both variants.
- The new probe corpus of §4.1–§4.3 reproduces exactly.
- libjpeg and LittleCMS code is traceable to upstream IJG 6b and lcms2 2.17
  (and Arm optimized-routines / fdlibm for libm), not to the JDK copies;
  their notices are carried as their licences require.
