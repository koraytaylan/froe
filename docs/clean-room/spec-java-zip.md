# Clean-room spec: `java.util.zip` as froe needs it (Inflater, Deflater, ZipInputStream, InflaterInputStream, BufferedInputStream, CRC32)

Behavioural specification for re-implementing, without reading OpenJDK
source, the parts of the pinned image's Java zip stack that froe must
reproduce byte for byte. The image is
`apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9`
(Temurin 21.0.10+7, linux/amd64). "Java" below means that JVM.

The compression engine underneath is **zlib 1.3.1** as published by its
authors (https://github.com/madler/zlib, tag `v1.3.1`, zlib licence). The
JDK's bundled copy is byte-identical to that tag apart from a prepended
Oracle licence header (checked file by file over `deflate.c/h`,
`trees.c/h`, `inflate.c/h`, `inffast.c/h`, `inftrees.c/h`, `inffixed.h`,
`zutil.c/h`, `zlib.h`, `zconf.h`, `adler32.c`, `crc32.c`; the JDK's own
change log lists only two file renames). Temurin links that bundled copy
(not the OS `libz`), and builds it with no optional compile-time switches
(no `FASTEST`, `LIT_MEM`, `UNALIGNED_OK`, debug). **Implementers may
therefore use upstream zlib 1.3.1 itself as the normative reference for
every compression and decompression decision** (it is permissively
licensed and public); this spec covers what Java layers on top, which is
what must be re-derived by observation.

## 1. Scope

Build only what froe's consumers use.

| Surface | Consumers in froe | Needed |
|---|---|---|
| Inflater, raw (`nowrap = true`), call-by-call | `tika::zip` (ZIP entry data), `tika::pdf::filter::flate` (PDFBox `FlateFilter`) | setInput, inflate(into a caller-sized buffer), finished, needsInput, needsDictionary, getRemaining, getBytesRead, getBytesWritten, "output pending" (see §2.4), reset |
| Inflater, zlib-wrapped, whole input | `index::lucene::term_lookup::compressed` (Lucene `compressingCodec` stored-field chunks), `tests/lucene_language/inflate.rs` (fixture bundles) | decode a complete stream; report finished + bytes consumed, "needs input" (truncated), "needs dictionary" (+ the header's dictionary id), or the zlib error message; an output cap froe adds |
| Deflater, level 9, zlib-wrapped, `finish()` then repeated `deflate` | `zlib::lucene` → `index::lucene::codec::compressing_stored_fields` (writer of Oak's `compressingCodec`) | constructor(level, nowrap), reset, setInput, finish, deflate(buf, off, len) with NO_FLUSH, finished, needsInput |
| Deflater, every level/strategy/flush/raw, setLevel/setStrategy mid-stream, reuse after reset | only the vector tests (`zlib/vector_tests.rs`, `deflate-vectors.tsv`) | optional: keep only if the full vector corpus is to keep passing |
| ZipInputStream over a byte array, UTF-8 names | `tika::zip` → ODF, IDML, XLZ, ANPA parsers, `tika::zip::read_archive` (also used by tests to unpack fixture packs) | getNextEntry, read, available, closeEntry (implicit), entry name/method/sizes/CRC, every exception |
| InflaterInputStream behaviour as used by ZipInputStream (512-byte fills) | same | as §3.3 |
| BufferedInputStream (8192 initial) over a zip entry: read, mark, reset, skip, available | `tika::zip::buffered` (TikaInputStream wrapping a zip entry for an embedded parser) | §4 |
| CRC-32 (`java.util.zip.CRC32`) | `checksum` (segment-tar entries, Lucene file footers, ZIP CRC checks, tooling digest) | standard CRC-32 |
| Adler-32 | zlib wrapper trailer | standard Adler-32 (RFC 1950) |

Not needed: gzip, ZipFile, ZipOutputStream, `setDictionary`, Deflater with
a preset dictionary, `Z_RLE`/`Z_FIXED`/partial flush (unreachable from
Java), ByteBuffer overloads, JAR/manifest handling.

## 2. Inflater (`java.util.zip.Inflater`)

### 2.1 Construction and wrapper
- `nowrap = false`: zlib format (RFC 1950): 2-byte header, deflate data,
  4-byte big-endian Adler-32 of the output, checked.
- `nowrap = true`: raw deflate (RFC 1951): no header, no trailer.

### 2.2 Input and counters
- `setInput(bytes)` replaces any unconsumed input (it does not append).
- `getRemaining()` = input bytes given and not yet consumed.
  `needsInput()` is true exactly when that is 0.
- `getBytesRead()` / `getBytesWritten()` = totals since construction or
  `reset()`. **A call that throws still adds the input it consumed and the
  output it had produced into the caller's buffer before failing** to these
  totals (verify by probe: compare counters before/after a throwing call).
  The output of a throwing call is not reported to the caller (the call
  returns nothing) but the bytes may already sit in the caller's buffer.
- After the stream ends, bytes past the end of the deflate data (and, for
  zlib format, past the trailer) remain unconsumed: `getRemaining()` reports
  them. ZipInputStream relies on this to push them back.

### 2.3 One `inflate(buffer)` call
Each call is exactly one zlib `inflate` call with flush mode
`Z_PARTIAL_FLUSH` over (all remaining input, the caller's whole buffer).
Therefore **how much input a call consumes and how much output it yields
is zlib 1.3.1's behaviour for that input/output pair**, and that is
load-bearing: ZipInputStream's 512-byte fills and PDFBox's 2048/1024 buffer
pattern decide which call meets an error and how much output survives.
Outcomes:
- zlib "stream end": returns the bytes written; `finished()` becomes true.
- zlib "OK": returns the bytes written (may be 0 only if no progress).
- zlib "need dictionary" (zlib header with FDICT): returns 0,
  `needsDictionary()` becomes true; the header's dictionary Adler-32 is then
  what `getAdler()` reports (consumed: the 2 header bytes + 4 id bytes).
- zlib "buffer error" (no progress possible): returns 0, consumes nothing,
  not an error.
- zlib "data error": throws `java.util.zip.DataFormatException` whose
  message is zlib's message string verbatim (list in §2.5).
- A zero-length output buffer: returns 0, but zlib still progresses through
  headers and block headers without output space, so input can be consumed
  *(probed, WP6: `inflater/text6/raw/1048576/0,3`, the zero-length call
  consumed 53 bytes)*.

### 2.4 Output pending
Java tracks whether the last call filled the caller's buffer completely
without finishing the stream ("pending output"). It is not public API, but
it is observable through InflaterInputStream (§3.3): when it is set, the
stream does **not** fetch more compressed input before the next inflate
call even if `needsInput()` is true (zlib may still hold decoded bytes).
`reset()` clears finished, dictionary-needed, input and counters, but
**keeps the pending-output flag** as it was (verify by probe: a reused
`ZipInputStream` across entries where the previous entry's last read filled
the buffer exactly; vectors in `tika/zip.zip` cover it).

### 2.5 Error messages (zlib 1.3.1 `msg` strings that can surface)
`incorrect header check`, `unknown compression method`, `invalid window
size`, `invalid block type`, `invalid stored block lengths`, `too many
length or distance symbols`, `invalid code lengths set`, `invalid bit
length repeat`, `invalid code -- missing end-of-block`, `invalid
literal/lengths set`, `invalid distances set`, `invalid literal/length
code`, `invalid distance code`, `invalid distance too far back`,
`incorrect data check`. The decision order and the point in the stream at
which each fires are zlib's (see zlib 1.3.1 and §6 probes); notable ones
froe pins: the zlib header checks are in the order mod-31 check, method 8,
window size, then dictionary flag; in a dynamic block header all count bits
are read before "too many length or distance symbols"; truncation is never
an error at this level (the call just stops with input exhausted).
`toString()` form: `java.util.zip.DataFormatException: <msg>`
(confirmed in the image for `invalid block type`).

### 2.6 Whole-input helper froe needs
Given a complete buffer and a wrapper: feed everything at once, call
inflate repeatedly into chunks, stop at finished (report output and bytes
consumed = input length − remaining), at needs-dictionary (report the
dictionary id), when a call yields 0 bytes with the stream unfinished
(report "needs input" with the output so far), or at an error. froe adds
an output cap (error when more than the cap would be produced); this is
froe's own guard, not Java's.

## 3. ZipInputStream (stream-mode ZIP reading)

Constructed as Tika does: over the binary's bytes, default charset UTF-8.
Internally: a 512-byte compressed-input buffer, a 512-byte push-back buffer
in front of the source, a raw Inflater. Format reference: PKWARE
APPNOTE.TXT (local file header, data descriptor, ZIP64 extra 0x0001).

### 3.1 getNextEntry
1. If an entry is open, it is first read to its end (as by repeated
   512-byte reads); any exception from that propagates out of
   getNextEntry.
2. CRC accumulator and inflater are reset.
3. Read exactly 30 bytes (local header). If the source ends first →
   returns null (end of entries, **no exception**). If the first 4 bytes
   are not `PK\3\4` (0x04034b50 LE) → returns null.
4. General-purpose flags (offset 6), method (8), CRC (14), compressed size
   (18), size (22), name length (26), extra length (28).
5. Read the name fully (EOF here → `java.io.EOFException`). Decode as
   UTF-8 strictly (both with and without flag bit 11). Malformed UTF-8 →
   `java.lang.IllegalArgumentException` with message
   `malformed input off : <offset>, length : <n>` (observed in the image
   for bytes FF FE: `malformed input off : 0, length : 1`; **froe currently
   carries the message `java.nio.charset.MalformedInputException`, which
   does not match; the vectors only compare the class**). The offsets and
   lengths are not those of a plain decoder; the image gives, with flag
   bit 11 set or clear alike *(probed: STORED local header, the name as the
   only malformed field)*:

   | name bytes | `off`, `length` |
   |---|---|
   | `FF FE` | 0, 1 |
   | `41 FF` | 1, 1 |
   | `41 42 80` | 2, 1 |
   | `C3` | 1, 1 |
   | `41 C3` | 2, 1 |
   | `C3 41` | 1, 1 |
   | `E2 82` | 1, 1 |
   | `E2 82 41` | 0, 3 |
   | `F0 9F 98` | 0, 1 |
   | `C0 AF` | 0, 1 |
   | `ED A0 80` | 0, 3 |
   | `F4 90 80 80` | 0, 4 |
   | `F8 88 80 80 80` | 0, 1 |
   | `E0 80 80` | 0, 3 |

   A truncated sequence at the end of the name therefore reports an
   offset *past* its lead byte (`C3` → 1, `E2 82` → 1) where the same
   bytes followed by an ASCII byte report the lead byte's offset and the
   whole sequence's length. An implementation must reproduce this table;
   further forms should be probed before they are relied on.
6. Flag bit 0 (encrypted) → `java.util.zip.ZipException: encrypted ZIP
   entry not supported` (checked after the name is decoded).
7. Flag bit 3 (data descriptor): if method ≠ 8 → `ZipException: only
   DEFLATED entries can have EXT descriptor`; CRC/sizes are unknown (-1)
   until the end of the data. Otherwise CRC and both sizes come from the
   header (unsigned 32-bit).
8. Read the extra field fully. Only when the header's size or compressed
   size is 0xFFFFFFFF: walk extra records (2-byte tag, 2-byte length); a
   record with tag 0x0001 and length ≥ 16 supplies size (first 8 bytes LE)
   and compressed size (next 8). A record overrunning the extra stops the
   walk (verify by probe the exact tolerance of malformed extras).
9. For STORED (0) the entry's remaining count is the size.

### 3.2 read (entry data)
- No current entry → -1. Unknown method (neither 0 nor 8) → the first read
  throws `ZipException: invalid compression method` (getNextEntry itself
  succeeds).
- **STORED**: reads at most min(request, remaining) from the source; source
  EOF → `ZipException: unexpected EOF`. The CRC is updated with what was
  read; on the read that brings remaining to 0, if CRC ≠ header CRC →
  `ZipException: invalid entry CRC (expected 0x<hex> but got 0x<hex>)`
  (lower-case hex, no padding) — that read's bytes are lost to the caller.
  After that, reads return -1.
- **DEFLATED**: InflaterInputStream behaviour (§3.3); delivered bytes update
  the CRC. When inflation ends (the read that would return -1), the end of
  entry processing (§3.4) runs inside that read; its exception is thrown
  from that read.
- `available()`: 1 while the current entry's data has not reached its end,
  0 after it (and after the last entry). Before the first getNextEntry
  Java answers 1 (verify by probe; froe answers 0 there, unused).

### 3.3 InflaterInputStream behaviour (as configured by ZipInputStream)
For a read request into a buffer of n > 0 bytes, repeat until a call
yields output: if the inflater is finished or needs a dictionary → end of
data (-1). If it needs input and has no pending output (§2.4) → *fill*:
read up to 512 bytes from the source (through the push-back buffer); if
the source is at EOF → `java.io.EOFException: Unexpected end of ZLIB input
stream` (confirmed in the image); otherwise give exactly those bytes to
`setInput`. Then one inflate call into the caller's n bytes. A
`DataFormatException` becomes `java.util.zip.ZipException` with the same
message. The number of bytes read from the source per fill is "whatever
one read of the source returns, at most 512" — for a byte-array source,
min(512, bytes left), after first draining any pushed-back bytes. A read
that starts with pushed-back bytes takes them and then, if the request is
not yet met, reads the source for the rest in the same call, as the
`PushbackInputStream` Javadoc says *(probed, WP6, `zip/basic/512`)*.

froe also needs to know, per entry, the decompressed offset at each fill
(where a read of the entry stops short), and the source position (bytes
consumed from beneath), which Tika's `SecureContentHandler` uses.

### 3.4 End of a DEFLATED entry
1. The inflater's unconsumed input is pushed back to the source (the push
   back capacity is 512; exceeding it → `java.io.IOException: Push back
   buffer is full`, unreachable in practice).
2. If flag bit 3: read a descriptor. Normal case 16 bytes; if the
   inflater's bytes written or bytes read exceed 0xFFFFFFFF, 24 bytes
   (ZIP64: 8-byte sizes). If its first 4 bytes are `PK\7\8` (0x08074b50)
   they are the signature and CRC/csize/size follow; otherwise the
   descriptor had no signature, the first 4 bytes are the CRC, the sizes
   follow, and the 4 unused trailing bytes are pushed back. EOF while
   reading → `EOFException`.
3. Checks, in this order:
   `ZipException: invalid entry size (expected <size> but got <written> bytes)`,
   `ZipException: invalid entry compressed size (expected <csize> but got <read> bytes)`,
   `ZipException: invalid entry CRC (expected 0x<hex> but got 0x<hex>)`
   (decimal sizes; written/read = inflater counters, i.e. compressed bytes
   *excluding* the pushed-back tail).
After an exception at entry end, the next getNextEntry continues from
where the source stands (verify by probe).

*Amended after the WP6 follow-up by probe* (`TikaZipProbe.java`):
- **STORED entry whose CRC fails** (`callers.tsv.gz`: `damaged/crc/*/stored`; callers fuzz):
  - The read that finds the mismatch throws, and the bytes it copied are lost to the caller.
    How many depends on that read's request size.
  - The entry is then closed: later reads return -1, and `available()` stays 1 until such a
    -1 read.
  - DEFLATED and truncated entries keep throwing on every read (`damaged/*/*/deflated`,
    `truncated/*`).
- **Entries past 4 GiB** (`large.tsv.gz`: 16 streamed archives of 4 GiB + 1000 zero bytes,
  STORED and DEFLATED):
  - The 24-byte descriptor of step 2 is read once the inflated or compressed count passes
    0xFFFFFFFF, with or without its signature.
  - A 16-byte descriptor in that place is read as 24 bytes and fails with
    `invalid entry size (expected 193340853072 but got 4294968296 bytes)`.
  - Size, compressed-size and CRC damage give the step-3 messages with the 64-bit values.
  - ZIP64 extras (§3.1) give both sizes to a STORED entry past 4 GiB and to a DEFLATED one.

### 3.5 Read-size independence
Except for which read a terminal exception is attached to (and for STORED,
which bytes are lost with it), the delivered byte sequence does not depend
on the caller's read sizes. froe models "throws after all data" vs "throws
within the last read" (`EntryEnd`).

*Probed in the WP6 follow-up* (`callers.tsv.gz`, `m`, `x` and `d` runs), on the request sizes
of the ODF reader's callers:
- commons-io 2.21.0 `IOUtils.toString(InputStream, Charset)` (the mimetype entry) reads
  through a `StreamDecoder` in 8192-byte requests, each followed by the leftover size.
- `XMLReaderUtils.parseSAX` over a `CloseShieldInputStream` reads 1 byte at a time for the
  first few bytes, then 28, then about 8192.
- froe's 8192-byte `read_to_end` returns the same bytes, end, position and past-end point on
  every vector.

## 4. BufferedInputStream over a zip entry (TikaInputStream)

Tika wraps the zip stream (behind a close shield) in a `BufferedInputStream`
of initial capacity 8192. Public contract: Javadoc of
`java.io.BufferedInputStream` (mark/reset, `read(byte[],int,int)` iterates
until the request is satisfied, the source returns -1, or the source's
`available()` returns 0). Observable details froe reproduces (verify each
by probe with a recording source stream that logs every read(len) request):
- A read that finds the buffer empty, with no mark, and a request ≥ the
  buffer capacity, reads directly from the source into the caller (buffer
  bypassed).
- Otherwise it refills: the request to the source is (capacity − current
  position), the buffer having been compacted or discarded per mark state.
- With a mark set and the buffer full: if the mark is not at the buffer's
  start, the marked region is moved to the front; else if capacity ≥ the
  mark limit the mark is dropped; else capacity grows (doubling, capped at
  the mark limit).
- `reset()` without a valid mark → `IOException`.
- Tika's skip reads in 4096-byte steps; the type detector marks 64 KiB,
  reads up to 64 KiB, resets.
Since the zip stream's `available()` is 1 until entry EOF, multi-step
reads continue until satisfied or EOF; a single source read returns at most
what the inflater produced before it next needs input (§3.3).

*Probed in the WP6 follow-up under the real Tika 1.28.5 stack* (`TikaZipProbe.java`,
`callers.tsv.gz` `a` and `t` runs, callers fuzz):
- `TikaInputStream.get` asks the zip stream for 8192, 8192, 16384, 32768 and then 65,536
  bytes as its buffer grows.
- `MimeTypes.detect` marks the stream and resets it in a `finally`. So it resets even when a
  read throws, and the bytes buffered before the throw stay readable.
- `TikaInputStream` wraps the zip stream's exception in `TaggedIOException`, with the zip
  exception as its cause.

## 5. Deflater (`java.util.zip.Deflater`)

Normative engine: zlib 1.3.1 `deflate` with window bits 15 (negated for
`nowrap`), memory level 8, method 8. Output must be byte-identical to
zlib 1.3.1 driven with the exact same sequence of (input, output space,
flush) calls — deflate output depends on output-buffer sizes at level 0
and on flush points, so a port must replay the Java caller's buffers.

Java-level behaviour (verify each by probe; the public Javadoc states the
constants and most semantics):
- Levels -1..9 (−1 = 6); anything else → `IllegalArgumentException`.
  Strategies DEFAULT 0, FILTERED 1, HUFFMAN_ONLY 2. Flush constants
  NO_FLUSH 0, SYNC_FLUSH 2, FULL_FLUSH 3 (zlib's numbers).
- The constructor always starts with the default strategy; a strategy (or
  level) set later is applied **at the next deflate call, instead of
  compressing**: that call performs zlib's parameter change (zlib manual,
  `deflateParams`: if the compression function or strategy changes and the
  stream has been used, input so far is compressed with the old settings
  as if by a `Z_BLOCK` flush), writes whatever that produces, and returns.
  *(Probed, WP6, `deflater/51`, `deflater/55`.)* When the compression
  function or the strategy changes on a stream that has started, that call
  compresses the input given so far with the old settings, so it **does
  consume** it. With no function or strategy change (a level 6 → 9 change)
  it consumes nothing, and on a fresh stream it consumes nothing: fresh
  Deflater + `setStrategy(FILTERED)` + input → first `deflate` returns 0
  with `getBytesRead() == 0`. If that call runs out of output space, the
  change stays pending and is retried on the next call.
- After `finish()`, every deflate call uses zlib's finish mode regardless
  of the flush argument. `finished()` becomes true when zlib reports stream
  end. zlib "buffer error" (no progress) returns 0.
- A parameter change after the stream has finished → `InternalError`
  (froe: `DeflateStreamError`; verify the message by probe).
- `reset()`: new stream, same level and strategy, counters to 0;
  `needsInput()` true. zlib keeps the window memory across reset; output
  is nevertheless a pure function of the call sequence.
- `getBytesRead/Written` count consumed input / produced output.
- Repeated SYNC_FLUSH calls with no new input and a buffer that keeps
  coming back full keep appending empty stored blocks (zlib behaviour);
  callers must not loop on that with buffers < 8 bytes.

Lucene 4.7.2 `CompressionMode.HIGH_COMPRESSION` (Apache-2.0, the caller
froe needs): a Deflater(level 9, zlib wrapper) per compressor; per chunk:
reset, setInput(chunk), finish; empty chunk → write VInt 0 only; otherwise
deflate into a reusable output array starting at 64 bytes, growing it with
Lucene's `ArrayUtil.grow`/`oversize` rule when full, until finished; write
VInt(total) then the bytes. At level 9 the bytes do not depend on the
array sizes.

zlib header bytes per level (RFC 1950 FLEVEL as zlib sets it): `78 01`
(levels 0–1 or HUFFMAN_ONLY), `78 5e` (2–5), `78 9c` (6/−1), `78 da` (7–9).

## 6. CRC-32 and Adler-32
- CRC-32: ISO-HDLC / IEEE 802.3 (reflected polynomial 0xEDB88320, init and
  final XOR 0xFFFFFFFF), as `java.util.zip.CRC32` Javadoc states ("CRC-32
  of a data stream", RFC 1952 §8). Incremental update must equal one-shot.
  Check value "123456789" → 0xCBF43926.
- Adler-32: RFC 1950 §8.2, initial 1.

## 7. Public references
- RFC 1950 (zlib), RFC 1951 (deflate), RFC 1952 §8 (CRC-32).
- zlib manual (zlib.h comments, https://zlib.net/manual.html):
  `deflateInit2`, `deflate` flush semantics, `deflateParams`,
  `deflateReset`, `inflate` return codes. zlib 1.3.1 source (zlib licence)
  is the normative algorithm for output bytes, call-by-call progress and
  error messages.
- Java SE 21 Javadoc: `java.util.zip.Inflater`, `Deflater` (+ "Constant
  Field Values"), `InflaterInputStream`, `ZipInputStream`, `ZipEntry`,
  `ZipException`, `DataFormatException`, `CRC32`, `java.io.BufferedInputStream`,
  `PushbackInputStream`.
- PKWARE APPNOTE.TXT §4.3.7 (local header), §4.3.9 (data descriptor),
  §4.5.3 (ZIP64 extra).
- Lucene 4.7.2 `CompressionMode`, `ArrayUtil.oversize` (Apache-2.0).
- PDFBox 2.0.35 `FlateFilter` (Apache-2.0) for the 2048/1024 call pattern.

## 8. Black-box probe plan
Run in the image (`podman run --rm --pull=never --network none … java
Probe.java`). Existing generators already do most of this and should be
reused as they are froe-authored black-box programs:
`crates/froe/tests/fixtures/zlib-deflate/ZlibVectors.java`,
`crates/froe/tests/fixtures/tika/zip/GenInflate.java`,
`crates/froe/tests/fixtures/tika/zip/GenZip.java`.
Additional probes needed for this spec:
1. Inflater counters across a throwing call: corrupt streams at many
   offsets, output buffers 1, 7, 512, 1024, 65536; record (returned,
   remaining, bytesRead, bytesWritten, exception message) per call.
2. Pending-output flag: inflate with output buffers that exactly fill, then
   `needsInput()`; ZipInputStream entries whose decompressed size is a
   multiple of the read size; reuse across entries.
3. Zero-length inflate buffer: counters before/after.
4. ZipInputStream messages, not only classes: malformed names (several
   invalid UTF-8 shapes and offsets), truncated name/extra/descriptor,
   bad sizes/CRC with and without descriptors, ZIP64 descriptor, unknown
   method, encrypted flag; record `getClass().getName()` and `getMessage()`.
5. `available()` before the first entry, during, at EOF, after end.
6. BufferedInputStream: recording source returning short reads (simulate
   512-byte fill bounds) and `available()` 1/0; sequences of mark(n),
   read(k), reset, skip; log every source read request size.
7. Deflater: setLevel/setStrategy before first use, mid-stream with small
   output buffers (1, 6, 37), after finish (exception class/message);
   reset reuse; SYNC/FULL flush with buffers ≥ 8.
8. Lucene HIGH_COMPRESSION: sizes 0..256 KiB, fresh and reused
   compressors.
Differential corpus: keep the existing TSV/zip vectors; add the probes
above as new vector files (they are black-box data).

## 9. Existing tests / fixtures that must keep passing
- `crates/froe/src/zlib/vector_tests.rs` with
  `crates/froe/tests/fixtures/zlib-deflate/{deflate-vectors.tsv,
  deflate-boundary-vectors.tsv, inflate-vectors.tsv}` (and
  `vector_inputs.rs`, which mirrors `ZlibVectors.java`'s seeded inputs).
- `crates/froe/src/tika/zip/tests.rs` with
  `crates/froe/tests/fixtures/tika/zip.zip` (`zip/README.md`).
- `crates/froe/src/tika/pdf/filter/tests.rs` with
  `crates/froe/tests/fixtures/tika/pdf-filter.pack.zip` (Flate vectors).
- `crates/froe/tests/fixtures/lucene-4-7-compressing-codec` via
  `lucene_writer_tests.rs` (HIGH_COMPRESSION `.fdt`/`.fdx` byte equality)
  and the compressed stored-fields reader tests.
- odf/idml/xlz/anpa fixture corpora (`tests/fixtures/tika/{odf,idml,xlz}.zip`),
  which run through the zip reader.
- Unit tests in `zlib/java_inflater.rs`, `zlib/java_deflater.rs`,
  `zlib/lucene.rs`, `tika/zip/buffered.rs`, `checksum.rs` (these restate
  behaviour; re-validate them against probes rather than copying them).

## 10. Acceptance criteria
- All vector files above pass unchanged (deflate bytes identical;
  inflate traces identical per call; zip read results identical).
- Lucene `compressingCodec` writer output byte-equal to the fixture.
- Every exception class and message in §2.5, §3 and §5 equals the probe
  output (including fixing the malformed-name message noted in §3.1 step 5:
  every row of its table, as a test, with the exact class and message).
- CRC-32 / Adler-32 match RFC check values and the vectors.
- No code, table or comment derived from OpenJDK sources; the zlib engine
  is either upstream zlib 1.3.1 (or a port of it) carrying the zlib
  licence notice and marked as altered, or an implementation proven
  identical on the vector corpus.
