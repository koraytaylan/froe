# zlib deflate as the image's JDK runs it

What `java.util.zip.Deflater` writes, byte for byte, in the pinned image —
and what Lucene 4.7.2's `CompressionMode.HIGH_COMPRESSION` writes on top of
it — specified closely enough that `crates/froe/src/zlib/` reproduces every
output the image's JVM produces, for any input and any call pattern Java can
issue. The inflate side is zlib's own `inflate.c`, behind a port of
`java.util.zip.Inflater`, so its call-by-call progress and its verdicts on
damaged streams are the image's too.

Deflate output is *not* determined by the format: RFC 1951 admits many
encodings of the same data, and which one zlib picks depends on its match
finder, its block-splitting rule, its tree construction tie-breaks, and — for
level 0 and for flushes — on how the caller sized its buffers. A
"compatible" deflater produces a valid stream with different bytes; anything
froe stores that Oak would have compressed must therefore come from a port of
the exact zlib the image runs, driven exactly as Java drives it.

## 1. Provenance

### 1.1 Which zlib

The pinned image
(`docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9`,
linux/amd64) runs Temurin 21.0.10+7 (`/opt/java/openjdk/release`:
`JAVA_RUNTIME_VERSION="21.0.10+7-LTS"`, `SOURCE_REPO="https://github.com/adoptium/jdk21u.git"`).
OpenJDK's `make/autoconf/lib-bundled.m4` defaults Linux builds to the
*system* zlib, but Temurin builds with the bundled one, and the binary shows
it:

* `/opt/java/openjdk/lib/libzip.so` has no `libz.so` dependency (no
  `libz.so` string in the library at all), so `deflate`/`inflate` are
  defined inside it;
* it embeds `" deflate 1.3.1 Copyright 1995-2024 Jean-loup Gailly and Mark Adler "`
  and `" inflate 1.3.1 Copyright 1995-2024 Mark Adler "`.

The image also ships Ubuntu 24.04's `libz.so.1.3`, which the JDK does not
load. The ported source is therefore the JDK's bundled copy,
`src/java.base/share/native/libzip/zlib/` at adoptium/jdk21u tag
`jdk-21.0.10+7` (`README`: "zlib 1.3.1"), compiled without `LIT_MEM`,
`UNALIGNED_OK`, `FASTEST`, `ZLIB_DEBUG`, `FORCE_STATIC` or `FORCE_STORED`
(`make/modules/java.base/lib/CoreLibraries.gmk` adds none of them). zlib's
deflate is integer-only and has no architecture-specific paths in 1.3.1, so
the amd64 output is the output on every architecture.

### 1.2 The Java driver

`java/util/zip/Deflater.java` and `share/native/libzip/Deflater.c` at the
same tag:

* `init` calls `deflateInit2(strm, level, Z_DEFLATED, nowrap ? -MAX_WBITS : MAX_WBITS, DEF_MEM_LEVEL, strategy)`
  with `MAX_WBITS = 15` and `DEF_MEM_LEVEL = 8` — a 32 KiB window, a
  32768-entry hash, a 16384-entry symbol buffer, a 64 KiB pending buffer,
  always. The constructor passes `DEFAULT_STRATEGY`; any other strategy can
  only be set afterwards.
* `setLevel`/`setStrategy` only record the change and set `setParams`. The
  next `deflate` call then runs `deflateParams(strm, level, strategy)`
  **instead of** `deflate` (`doDeflate`), with the caller's input and output
  buffers; `Z_OK` clears `setParams`, `Z_BUF_ERROR` keeps it for the next
  call, anything else throws `InternalError`. `deflateParams` itself runs
  `deflate(strm, Z_BLOCK)` first when the compression function or the
  strategy changes and the stream has been used (`last_flush != -2`).
  Consequence: a `Deflater` given `setStrategy(FILTERED)` makes one call that
  reads and writes nothing before compression starts.
* `finish()` turns every later `deflate` into `Z_FINISH`, whatever flush the
  caller passed. `NO_FLUSH = 0`, `SYNC_FLUSH = 2`, `FULL_FLUSH = 3`,
  `FINISH = 4` are zlib's numbers; `Z_PARTIAL_FLUSH`, `Z_BLOCK` (other than
  through `deflateParams`), `Z_RLE` and `Z_FIXED` are unreachable from Java.
* `finished` is set when `deflate` returns `Z_STREAM_END`; `Z_BUF_ERROR` is
  not an error to Java (it returns 0).
* `reset()` is `deflateReset` plus clearing `finish`/`finished` and the input;
  level and strategy stay.

### 1.3 Lucene

The image's `oak-lucene-1.90.0.jar` embeds Lucene (`Constants.LUCENE_MAIN_VERSION`
= `4.7`; the bundle's `Embed-Dependency` names `lucene-core` 4.7.2).
`javap -c` over `org/apache/lucene/codecs/compressing/CompressionMode$2`
(`HIGH_COMPRESSION`) and `CompressionMode$DeflateCompressor`:

* `newCompressor()` is `new DeflateCompressor(9)`, whose constructor is
  `new Deflater(9)` — **level 9, zlib-wrapped** (`nowrap` false) — and
  `compressed = new byte[64]`.
* `compress(bytes, off, len, out)`: `reset()`, `setInput(bytes, off, len)`,
  `finish()`; if `needsInput()` (only when `len == 0`) write `VInt(0)` and
  return; otherwise loop `count = deflate(compressed, total, compressed.length - total)`,
  `total += count`, until `finished()`, growing with
  `compressed = ArrayUtil.grow(compressed)` (= `grow(a, a.length + 1)` =
  `new byte[oversize(a.length + 1, 1)]` with the contents copied); then
  `writeVInt(total)` and `writeBytes(compressed, total)`.
* `ArrayUtil.oversize(min, 1)` on a 64-bit JVM (`Constants.JRE_IS_64BIT`,
  true in the image) is `(min + max(min >> 3, 3) + 7) & 0x7ffffff8`
  (`oversize(65, 1) = 80`, confirmed in the image).
* The `compressed` array is a field: a compressor reused by one writer starts
  each call with the array the previous call grew. The output space per call
  therefore depends on history; at level 9 it cannot change the bytes (only
  `deflate_stored` sizes blocks by output space, §2.5), and the port replays
  it anyway.

**Who uses it.** `org/apache/jackrabbit/oak/plugins/index/lucene/util/CompressingCodec`
(codec name `compressingCodec`) is a `FilterCodec` over `Lucene46Codec`
whose stored fields are `new CompressingStoredFieldsFormat("Lucene41", HIGH_COMPRESSION, 1024)`
and whose term vectors are `new CompressingTermVectorsFormat("Lucene41", "ctv", HIGH_COMPRESSION, 1024)`.
`LuceneIndexDefinition.createCodec()` selects it when the system property
`oak.lucene.compressing-codec` is set, and `Codec.forName` returns it for a
definition whose `codec` property is `compressingCodec` (it is registered in
`META-INF/services/org.apache.lucene.codecs.Codec`). The default `oakCodec`
keeps **uncompressed** `Lucene40` stored fields
([`lucene-4-7-codec.md`](lucene-4-7-codec.md) §3.4), so HIGH_COMPRESSION is
off the default path; it matters exactly when one of those two switches is
set. Neither format sets a preset dictionary.

## 2. The deflate algorithm, where it is load-bearing

Everything below is zlib 1.3.1 `deflate.c`/`trees.c`; the port follows it
function for function (`crates/froe/src/zlib/deflate/`, `trees.rs`,
`trees/tree_construction.rs`).

### 2.1 Parameters

`configuration_table` (good, lazy, nice, chain, function): 0 stored;
1 `{4,4,8,4}` fast; 2 `{4,5,16,8}` fast; 3 `{4,6,32,32}` fast;
4 `{4,4,16,16}` slow; 5 `{8,16,32,32}`; 6 `{8,16,128,128}`; 7 `{8,32,128,256}`;
8 `{32,128,258,1024}`; 9 `{32,258,258,4096}`, all slow. Level -1 is 6.
`Z_HUFFMAN_ONLY` uses `deflate_huff` at every level but 0; level 0 is
`deflate_stored` whatever the strategy. `Z_FILTERED` only changes
`deflate_slow`: a match of length ≤ 5 is dropped. `TOO_FAR = 4096`: a
length-3 match farther than that is dropped in `deflate_slow`. In
`deflate_fast`, `max_insert_length` is `max_lazy_match`.

### 2.2 The zlib header

`0x78`, then `level_flags << 6` rounded up to a multiple of 31, where
`level_flags` is 0 for `HUFFMAN_ONLY` or level < 2, 1 for levels 2–5, 2 for
6, 3 for 7–9: `78 01`, `78 5e`, `78 9c`, `78 da`. The trailer is the
big-endian Adler-32 of the input.

### 2.3 Matching

The hash is `((h << 5) ^ c) & 0x7fff` over three bytes; `longest_match`
skips a candidate unless the bytes at `best_len` and `best_len - 1` and the
first two bytes agree (the third is implied by the hash), compares from
offset 3 up to 258, keeps a candidate only if strictly longer, stops at
`nice_match` (clamped to the lookahead), quarters the chain once
`prev_length >= good_match`, and returns at most the lookahead. The match
finder reads up to 258 bytes past the data; zlib zeroes that region once
(`high_water`), and `deflateReset` does *not* reset `high_water`, so a reused
`Deflater` reads stale bytes there. Those bytes never reach the output — a
match into them is clamped to the lookahead and strings are only hashed over
real bytes — but the port keeps the same window memory rather than rely on
that argument (`R:` vectors exercise it).

### 2.4 Blocks

A block ends when the symbol buffer holds 16383 symbols
(`sym_end = (lit_bufsize - 1) * 3`), at a flush, or at the end. Each block
is emitted as the cheapest of stored (`stored_len + 4 <= opt_lenb`, only
while the block's bytes are still in the window), static
(`static_lenb <= opt_lenb`) and dynamic, with `opt_lenb`/`static_lenb`
rounded as `(bits + 3 + 7) >> 3`. Huffman trees: the heap breaks frequency
ties by node depth; lengths over 15 (7 for the bit-length tree) are repaired
by `gen_bitlen`'s overflow walk; `ct_data`'s frequency/code and parent/length
are unions and the construction depends on that. `_tr_tally_dist` is the
macro form, which does not count `matches`. A `SYNC_FLUSH`/`FULL_FLUSH` that
completes a block appends an empty stored block; `FULL_FLUSH` also clears the
hash. A call that fills the output sets `last_flush = -1`, so the next call
with the same flush and no input is *not* refused as a duplicate flush and
appends another empty stored block: a caller that keeps calling
`deflate(SYNC_FLUSH)` "while the buffer comes back full" never terminates
when the buffer is smaller than an empty stored block (≤ 6 bytes). The port
behaves identically; the vector generator keeps flushing buffers at 8 bytes
or more for that reason.

### 2.5 Level 0

`deflate_stored` copies blocks straight from `next_in` to `next_out` when
both have room for at least `min(pending_buf_size - 5, w_size) = 32768`
bytes (or, when flushing, for everything), and otherwise stages input in the
window and emits a block from the pending buffer once 32768 bytes (or a
flush's worth) are there. Block boundaries therefore follow the caller's
output-buffer sizes: the same input gives different bytes through a 512-byte
buffer than through a large one.

## 3. Inflate

`crates/froe/src/zlib/inflate/` is zlib 1.3.1's `inflate.c` (`mod.rs`),
`inffast.c` (`fast.rs`) and `inftrees.c` (`tables.rs`), raw and
zlib-wrapped, state machine for state machine: the same modes, the same
`inflate_fast` entry bounds (6 input, 258 output bytes) and bit-accumulator
give-back, so the input a call consumes and the output it produces match call
for call, and a damaged stream fails at the call where zlib fails it, with
zlib's `strm->msg`. Not ported, because `Inflater` never reaches them: the
gzip wrapper, `Z_FINISH`, `Z_BLOCK`/`Z_TREES`, `inflateSetDictionary`,
`inflateMark`.

`Inflater` (`java_inflater.rs`) is `java.util.zip.Inflater` of JDK 21 over
it: `inflate(byte[])` calls zlib with `Z_PARTIAL_FLUSH` and maps the result as
`Inflater.c`'s `checkInflateStatus` does (`Z_STREAM_END` sets `finished`,
`Z_NEED_DICT` sets `needDict`, `Z_BUF_ERROR` uses nothing, `Z_DATA_ERROR`
throws after counting the failing call's input and output into
`getBytesRead`/`getBytesWritten`); `setInput`, `needsInput`, `finished`,
`needsDictionary`, `getRemaining`, `getAdler`, `hasPendingOutput` and `reset`
(which, as in the JDK, keeps the pending-output flag). How much output a
`DataFormatException` takes with it depends on the caller's buffer sizes, so
every caller replays its Java caller's:

* `tika::zip::ZipInputStream` — `InflaterInputStream.read` with 512-byte
  fills (spec: `tika-zipdocs.md`);
* `tika::pdf::filter` `FlateDecode` — `PDFBox`'s `FlateFilter.decompress`,
  2048-byte input reads and 1024-byte `inflate` calls, keeping earlier output
  when a later call throws (spec: `tika-parsers.md` §5);
* the language-analysis test fixtures (`tests/lucene_language/inflate.rs`),
  which only need a complete stream.

`inflate()` decodes a whole input as `Inflater` with `setInput(all)` and
repeated `inflate(buffer)` does, and reports what Java would see: `finished()`
with `getRemaining()`, `needsInput()` with all the data before the cut,
`needsDictionary()` (with the header's dictionary id), or a
`DataFormatException` whose message is zlib's `strm->msg`. zlib's decisions on
damaged streams that the format does not imply, all pinned by the vectors:

* Header (zlib wrapper): the `% 31` check first ("incorrect header check"),
  then method 8 ("unknown compression method"), then `CINFO + 8 <= 15`
  ("invalid window size"), then `FDICT`.
* Dynamic header: all 14 count bits are read before "too many length or
  distance symbols" (`nlen > 286 || ndist > 30`).
* `inflate_table` accepts a code with no symbols — every use then consumes
  one bit and is invalid; for the code-length code that use decodes as
  length 0, so such a header fails later with "invalid code -- missing
  end-of-block" — and accepts an incomplete code only when its longest
  length is 1; otherwise "invalid code lengths set" / "invalid
  literal/lengths set" / "invalid distances set".
* A repeat code needs its extra bits before "invalid bit length repeat" is
  reported, so a cut there is "needs input".
* Fixed-code symbols 286/287 are "invalid literal/length code", distance
  symbols 30/31 "invalid distance code"; a distance beyond the output so far
  is "invalid distance too far back".
* After the last block the stream is byte-aligned; the zlib trailer is
  compared with the Adler-32 ("incorrect data check").

froe adds one refusal zlib does not have: an output limit
(`InflateError::OutputLimitExceeded`), so damaged input cannot allocate
without bound.

## 4. The API

```rust
use froe::zlib::{
    compress_like_lucene_high_compression, CompressionLevel, Deflater, FlushMode,
    Inflater, LuceneHighCompressionCompressor, Strategy, Wrapper, inflate, InflateOutcome,
};

// Lucene HIGH_COMPRESSION, one call on a fresh compressor: the bytes
// `compress(bytes, 0, len, out)` writes — VInt(length) + zlib stream,
// or the single byte 0 for empty input.
let written: Vec<u8> = compress_like_lucene_high_compression(chunk);

// One compressor per stored-fields (or term-vectors) writer, as Lucene keeps
// one `DeflateCompressor` per writer: call `compress` once per flushed chunk.
let mut compressor = LuceneHighCompressionCompressor::new();
let first = compressor.compress(first_chunk);

// Deflater, call for call: new Deflater(level, nowrap), setStrategy, setInput,
// deflate(buf, 0, len, flush), finish, finished, needsInput, reset.
let mut deflater = Deflater::new(CompressionLevel::BEST_COMPRESSION, Wrapper::Zlib);
deflater.set_strategy(Strategy::Filtered);
deflater.set_input(data);
deflater.finish();
let written = deflater.deflate(&mut buffer, FlushMode::None)?;

// Inflater, call for call: new Inflater(nowrap), setInput, inflate(buf),
// needsInput, finished, getRemaining, getBytesRead/Written.
let mut inflater = Inflater::new(Wrapper::Raw);
inflater.set_input(compressed);
let produced = inflater.inflate(&mut buffer)?; // Err: DataFormatException
```

**Integrated.** froe's Lucene writer writes Oak's `compressingCodec`
(`SegmentCodec::Compressing`, `index::lucene::codec::compressing_stored_fields`
with `OAK_COMPRESSING_STORED_FIELDS`): per stored-fields chunk — or per 1 KiB
slice of a chunk of 2 KiB or more — exactly what
`CompressingStoredFieldsWriter.flush` writes around
`compressor.compress(bufferedDocs.bytes, off, len, fieldsStream)`, through
one `LuceneHighCompressionCompressor` for the writer's lifetime. Lucene's own
`IndexWriter` with `Codec.forName("compressingCodec")` in the image's JVM
writes the same `.fdt` and `.fdx` over 12000 documents
(`tests/fixtures/lucene-4-7-compressing-codec`, compared by
`lucene_writer_tests.rs`); the file layout is
[`lucene-4-7-codec.md`](lucene-4-7-codec.md) §3.4. The term-vectors writer is
never opened, since no field Oak builds stores term vectors.

## 5. Verification

Vectors from the image's own classes, generated offline by
`crates/froe/tests/fixtures/zlib-deflate/ZlibVectors.java` (how: the
fixture's `README.md`) and replayed by `crates/froe/src/zlib/vector_tests.rs`:

* `deflate-vectors.tsv`: 8 400 `Deflater` runs — all eleven
  levels × three strategies zlib-wrapped and four levels raw, for eight input
  families at 24 boundary sizes from 0 B to 65537 B, plus 100 000 B, 256 KiB
  and 1 MiB inputs; output buffers of 1, 37, 512, 65536 bytes and fitting;
  chunked input with `NO_FLUSH`/`SYNC_FLUSH`/`FULL_FLUSH`; mid-stream
  `setLevel`/`setStrategy`; reuse after `reset()` — and 240
  HIGH_COMPRESSION runs (fresh and reused compressors, 0 B to 256 KiB).
* `deflate-boundary-vectors.tsv`: 130 crafted runs on both sides of
  `TOO_FAR` (a lone length-3 match at distance 4094–4098, all levels) and
  of `deflate_stored`'s 32768-byte direct-copy minimum (chunks and output
  room of 32766–32770 bytes). Changing either constant by ±1 fails them.
* `inflate-vectors.tsv`: 3 128 `Inflater` verdicts on valid,
  truncated, bit-flipped, overwritten, extended, random and hand-crafted
  streams, raw and zlib-wrapped.
* The `Inflater`'s call-by-call trace (every `inflate` call's output and
  remaining input, inputs fed in varied chunk sizes, mutated streams) is
  pinned by the `zip/` vectors of `tika-zipdocs.md` §6, replayed by
  `crates/froe/src/tika/zip/tests.rs`; its callers' vectors (`zip/`,
  `pdf-filter/`) pin it through them.

Every vector matches. Unit tests pin the header bytes per level, the empty
streams (`78 da 03 00 00 00 00 01`, raw `03 00`), a stored block, the
`InternalError` path, and the output limit.

## 6. Limits

* Preset dictionaries (`setDictionary`) are not ported: no caller in scope
  sets one. Inflating a stream that asks for one reports
  `NeedsDictionary`.
* gzip wrapping, `Z_RLE`, `Z_FIXED` and `Z_PARTIAL_FLUSH` are not reachable
  from `java.util.zip.Deflater` and are not ported.
* `Deflater` copies its input on `set_input`; Java keeps a reference, which
  differs only if a caller mutates the array between calls.
* Nothing here is irreproducible: deflate's output is a pure function of the
  call sequence (§2.3 covers the one place zlib reads memory past the data).
