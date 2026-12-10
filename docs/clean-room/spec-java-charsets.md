# Clean-room spec: JDK charsets, `InputStreamReader` and `BufferedReader` as froe observes them

Target: the behaviour of Eclipse Temurin 21.0.10+7 inside the pinned image
`docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9`
(173 charsets from `Charset.availableCharsets()`, no third-party
provider). Everything below is stated as observable input/output. Facts
marked "(verify by probe)" must be confirmed in the image before they
are relied on; the probe plan in section 6 says how.

Text is UTF-16 code units throughout. A decoded value can contain
unpaired surrogates (Java's can), so the implementation must produce a
sequence of 16-bit units, not Rust `String`s.

## 1. Scope: who needs what

| Consumer (froe path) | API surface needed | Error mode | Input shape |
|---|---|---|---|
| Tika parsers via `crate::tika::JavaCharsets`, `tika::charsets::decode_fixed`, PDF (`tika/pdf/extract/utf8.rs`, `pdf/parser/objects.rs`, `pdf/parser/pages.rs`, `pdf/extract/strings.rs`, `pdf/text/strings.rs`, `pdf/font_data/cmap/java_text.rs`), RTF (`tika/rtf/codepages.rs` names) | "decode a whole byte array" (`new String(bytes, cs)` / `CharsetDecoder.decode(ByteBuffer)` with REPLACE) | REPLACE | whole input at once, then flush |
| HTML/text extraction (`tika_text/mod.rs`, `tika_text/csv_sniffer.rs`), MIF (`tika/mif/mod.rs`), Tika text-and-CSV registry (`tika/registry/text_and_csv.rs`) | `InputStreamReader` + `BufferedReader` (`read()`, `read(cbuf,off,len)`, `mark(1)`, `reset()`, `ready()`), any charset an HTML `meta` or `Content-Type` names | REPLACE | streamed; the blob stream's `available()` is either "all remaining" or always 0; zip-entry streams that may throw at their end |
| Xerces XML (`tika/xml/java_reader.rs`, `tika/xml/input.rs` JDK part) | `InputStreamReader`, optionally wrapped in `BufferedReader` (no mark), single-character and chunked reads | REPLACE | streamed over Xerces' rewindable stream, whose `available()` changes during the parse |
| Hyphenation grammar reader (`index/lucene/analysis/custom/charsets/mod.rs`, `filters/compound/hyphenation/xml/jdk_reader.rs`, `decode.rs`) | `InputStreamReader(stream, name)`, name lookup, "unsupported encoding" | REPLACE | streamed over Xerces' stream |
| Hunspell (`index/lucene/analysis/language/hunspell/charset.rs`) | `Charset.forName` (with exact exception class + message), `InputStreamReader(stream, charset.newDecoder())`, `BufferedReader.readLine` | REPORT (throws first error) | streamed, `available()` = remaining |
| Lucene word lists / synonyms (`index/lucene/analysis/custom/resources.rs`) | UTF-8 only; both REPORT (`IOUtils.getDecodingReader`) and REPLACE readers; `readLine` | both | streamed, `available()` = remaining |

Not needed: encoders (froe never encodes through a JDK charset except
`String.getBytes(UTF_8)` in `URLEncoder`, see `spec-java-io-text.md`),
direct buffers, `Charset.canEncode`, `CharsetDecoder.detectedCharset`,
custom replacement strings.

## 2. Required behaviour

### 2.1 Charset name resolution (`Charset.forName`)

1. The 173 charsets, their canonical names and aliases are listed in
   Appendix A (dumped from `Charset.availableCharsets()` and
   `Charset.aliases()`, public API).
2. A name resolves when it equals a canonical name or an alias ignoring
   ASCII case only (no Unicode case folding, no trimming, no
   punctuation normalisation: `UTF8` resolves because it is an alias;
   `utf 8` does not). `utf_8` does **not** resolve: `UTF_8` is not among
   the image's aliases of `UTF-8`, so `Charset.forName("utf_8")` throws
   `UnsupportedCharsetException: utf_8` and `new InputStreamReader(in,
   "utf_8")` throws `UnsupportedEncodingException: utf_8` (probed by
   WP4a: `for-name/1932`, `reader-name/6` in
   `src/java_charset/data/names.tsv`; `questions/wp4a.md`).
3. When no charset matches:
   - `null` -> `IllegalArgumentException("Null charset name")`
     (not reachable from froe consumers, listed for completeness).
   - The name is checked only after lookup fails. A name is *illegal*
     if it is empty, or its first character is not an ASCII letter or
     digit, or any later character is not an ASCII letter, digit, `-`,
     `+`, `:`, `_` or `.`. Illegal -> `java.nio.charset.IllegalCharsetNameException`
     with the name as message (empty message for the empty name).
     Legal but unknown -> `java.nio.charset.UnsupportedCharsetException`
     with the name as message. (Probed: `"1bad name"` -> Illegal,
     `"nosuch"` -> Unsupported, `""` -> Illegal with empty message.)
   - `new InputStreamReader(in, String name)` turns both into
     `java.io.UnsupportedEncodingException` with the name as message
     (probed for `"nosuch"` and `"1 bad"`).
4. `availableCharsets()` order (only used by tests) is case-insensitive
   by canonical name.

### 2.2 The decoding driver (common to all charsets)

A decoder consumes bytes and produces UTF-16 units. At each position it
produces one of: characters (1 or 2 units) consuming *k* bytes; "need
more input" (the bytes left are a valid prefix of a longer sequence);
a *malformed* error of length *n*; an *unmappable* error of length *n*.

- **REPLACE** (what `new String`, `Charset.decode`, `InputStreamReader(in, charset)`
  and `InputStreamReader(in, name)` use): each error writes the
  replacement `U+FFFD` (one unit, for all 173 charsets; verify by probe)
  and skips exactly *n* bytes. Decoding resumes at the next byte; the
  bytes inside an error of length 1 that follow are decoded afresh.
- **REPORT** (what `charset.newDecoder()` gives): the first error stops
  decoding; it surfaces as `java.nio.charset.MalformedInputException`
  or `java.nio.charset.UnmappableCharacterException` whose message is
  `Input length = n`.
- **End of input:** when input ends while the decoder is waiting for
  more bytes, *all* remaining bytes form **one** malformed error of
  length = number of bytes left (e.g. UTF-32 `00 00 41` at the end ->
  one U+FFFD, `MalformedInputException` length 3; UTF-8 `E1 80` -> one
  U+FFFD, length 2).
- **Stateful decoders** (ISO-2022-*, EBCDIC SO/SI, UTF-16/32 byte-order
  detection, x-JISAutoDetect's choice, ISCII's held character) keep
  their state across buffer boundaries within one stream and return to
  the initial state on reset (start of every whole-array decode; end of
  every `InputStreamReader` stream).
- **Whole-array decode** (`new String(bytes, cs)`, `CharsetDecoder.decode(ByteBuffer)`):
  decode everything with end-of-input set, then *flush*. Only
  `x-ISCII91` emits anything on flush (its held character, see 2.3.14).
  Empty input gives empty output.
- **Output room:** a character that needs two units is never split; a
  decoder with room for only one unit stops before it. This is
  observable through `InputStreamReader` read sizes (2.4).
- **Error versus full output (REPORT):** when the output fills just as
  the next sequence is erroneous, whether the decoder reports the error
  or overflow first differs by family, and a reporting reader shows it
  (it throws in the read that meets the error, 2.4 item 6). WP4a probed
  its families (`reader.tsv.gz`, the `*-report` readers;
  `questions/wp4a.md`):
  - single-byte charsets stop for room before looking at the next byte,
    even an erroneous one;
  - UTF-8 stops for room before a two-byte form whose bytes are all
    present, even a malformed one; a three-byte form checks its bytes
    first; a four-byte form checks its second and third bytes, then the
    room for a surrogate pair, then its fourth byte;
  - UTF-16 and UTF-32 report malformed input before checking room.

  **WP4b:** the multi-byte families' order is not yet probed. Pin it per
  family with reporting reads whose output fills exactly at an erroneous
  sequence (single and double units), before relying on any order.

### 2.3 Decoder families

Appendix A assigns each charset to one family. Families describe
behaviour only; mapping data (which byte sequence gives which unit, and
which unmapped sequences are malformed vs unmappable and of what length)
must come from black-box dumps (section 5), not from JDK sources.

#### 2.3.1 SB — single-byte table (102 charsets)
Every byte maps to one unit through a 256-entry table, or is
unmappable with length 1. No state. No malformed errors.

#### 2.3.2 ASCII (`US-ASCII`)
Bytes 00–7F map to themselves; 80–FF are malformed, length 1.

#### 2.3.3 LATIN1 (`ISO-8859-1`)
Every byte maps to the unit of the same value. Never an error.

#### 2.3.4 DB — mixed single/double-byte table (21 charsets: `Big5`, `EUC-KR`, `GB2312`, `GBK`, `Shift_JIS`, `windows-31j`, `x-IBM942/942C/943/943C/948/949/949C/950/1381`, `x-Johab`, `x-mswin-936`, `x-PCK`, `x-windows-949/950`, `x-Big5-Solaris`)
- A byte is either a single-byte character (1 unit) or a potential
  lead byte.
- A lead byte as the last byte available: wait for more input (at end
  of input: malformed length 1).
- A mapped lead+trail pair: 1 unit, 2 bytes.
- An unmapped pair: **malformed length 1** (only the lead byte is
  skipped; the second byte is decoded afresh) when the first byte is
  not a lead byte of any mapped pair, or when the second byte is itself
  a lead byte or a mapped single-byte character; otherwise
  **unmappable length 2**. (Probed: Shift_JIS `82 20` -> `FFFD 0020`,
  `85 40` -> `FFFD 0040`, `A0` alone -> malformed 1; `82 A0 82` -> `3042 FFFD`.)
- The complete per-pair outcome is captured by a 256×256 black-box
  table (unit, or error kind + length), which is exact because the
  decoder is stateless.
- **`Big5` depends on the JVM's history (decision O2).** In a fresh JVM,
  `Big5` rejects `F9 D6`–`F9 DC`: `F9` is malformed 1 and the next byte
  starts a new step (`F9 D9` -> `FFFD FFFD`). Once the same JVM has
  decoded anything with `x-Big5-Solaris` (`Charset.forName` alone does
  not do it), `Big5` maps those seven pairs as `x-Big5-Solaris` does,
  to U+7881, U+92B9, U+88CF, U+58BB, U+6052, U+7CA7, U+5AFA; `F9 DD`
  stays malformed. Coordinator decision O2 (2026-12-10): "Big5's
  F9D6–F9DC change after the JVM has used x-Big5-Solaris is JVM history
  (a decided cause per the owner's rules); froe reproduces a fresh JVM,
  documented in the spec and SCOPE/ARCHITECTURE where JVM-history causes
  are listed." froe's `Big5` is the fresh-JVM one; a vector run that
  used `x-Big5-Solaris` before `Big5` must not pin these seven pairs.

#### 2.3.5 DB-ONLY — pairs only (`JIS_X0212-1990`, `x-JIS0208`, `x-IBM300`, `x-IBM834`)
No single-byte characters: every position consumes a pair. An unmapped
pair is unmappable length 2. A trailing odd byte is the end-of-input
malformed error.

#### 2.3.6 DB-EUCSIM (`x-IBM970`, `x-IBM1383`)
As DB, except: a lead byte `8E` or `8F` is **malformed length 1 at
once**, even as the last available byte (no waiting); an unmapped pair
is unmappable length 2 unless its lead is `8E`/`8F` (malformed 1).
(verify by probe)

#### 2.3.7 EBCDIC-SOSI — shifted EBCDIC DBCS (`x-IBM930/933/935/937/939/1364`)
- Starts in single-byte mode. `0E` (SO) enters double-byte mode, `0F`
  (SI) returns; SO/SI produce no output.
- SO while already in double-byte mode, or SI while in single-byte mode:
  malformed length 1.
- Single-byte mode: table lookup; unmapped -> unmappable length 1.
- Double-byte mode: pairs; a lead as the last available byte waits;
  an unmapped pair is unmappable length 2 when both bytes are in
  `41`–`FE` or the pair is `40 40`, otherwise malformed length 2.
- Mode survives buffer boundaries; reset returns to single-byte mode.
  (Probed: `0E 45 41 0F C1` -> `4E00 0041`; `0E 0E` -> malformed 1;
  `0F` -> malformed 1; `0E 41` at end -> one U+FFFD.)

#### 2.3.8 EUC-JP family (`EUC-JP`, `x-euc-jp-linux`, `x-eucJP-Open`)
- `00`–`7F`: itself.
- `8E` + byte: JIS X 0201 katakana from a single-byte table (2 bytes);
  a second byte below `80`, or unmapped -> **unmappable length 2**
  (the ASCII byte is consumed; probed `8E 20` -> one U+FFFD).
- `8F` + 2 bytes: JIS X 0212 (3 bytes); unmapped -> unmappable 3.
  `x-euc-jp-linux` has no JIS X 0212: every `8F x y` is unmappable 3.
- Any other byte >= `80` + 1 byte: JIS X 0208 (2 bytes); unmapped ->
  unmappable 2. `x-eucJP-Open` consults a second (vendor) JIS X 0208
  table when the first has no mapping.
- Sequences cut by the end of available input wait (end of input ->
  one malformed of the remainder; probed `8F A1` -> malformed 2,
  `A1` -> malformed 1).

#### 2.3.9 EUC-TW (`x-EUC-TW`)
- `00`–`7F`: itself.
- `8E` + plane byte + 2 bytes (4 bytes, waits until 4 are available):
  plane byte not one of the CNS 11643 planes the charset knows ->
  malformed 2; either of the last two bytes outside `A1`–`FE` ->
  malformed 4; unmapped -> unmappable 4. Mapped values may be
  supplementary (planes map to U+2xxxx) -> surrogate pair.
- Other byte >= `80` + 1 byte (plane 1): both bytes must be in
  `A1`–`FE` else malformed 1; unmapped -> unmappable 2. If a plane-1
  value is ever supplementary only its first unit is written
  (verify by probe whether any such code exists; probably none).
  (Probed: `8E A2 A1 A1` -> `4E42`; `8E A1` at end -> malformed 2.)

#### 2.3.10 HKSCS family (`Big5-HKSCS`, `x-Big5-HKSCS-2001`, `x-MS950-HKSCS`, `x-MS950-HKSCS-XP`)
- Single-byte characters from the base table (Big5 or MS950).
- Lead + trail: a trail byte outside `40`–`FE` -> **unmappable 2** (the
  trail byte is consumed even if ASCII). Lookup order: HKSCS BMP table,
  then HKSCS supplementary table (result U+20000 + value, written as a
  surrogate pair; `x-MS950-HKSCS-XP` has none), then the base
  double-byte table; unmapped -> unmappable 2.

#### 2.3.11 IBM-EUC (`x-IBM964`, `x-IBM33722`, `x-IBM29626C`) (verify every length by probe)
- `x-IBM964`: bytes <= `9F` (except `8E`, `8F`) from a single-byte
  table. `8E` + plane + 2 bytes (4): plane must be `A2`, `AC` or `AD`
  (else malformed 2); third byte outside `A1`–`FE` malformed 3, fourth
  malformed 4. `8F` -> malformed 1. `A1`–`FE` lead + trail in
  `A1`–`FE` (else malformed 2). `FF` (and `A0`) -> malformed 1.
  Unmapped -> unmappable of the sequence length.
- `x-IBM33722`: like 964 for single bytes and `A1`–`FE` pairs; `8E` +
  1 byte in `A1`–`FE` (2 bytes; else malformed 2); `8F` + 2 bytes in
  `A1`–`FE` (3 bytes; malformed 2 / 3).
- `x-IBM29626C`: bytes below `A0` other than `8E`/`8F` map to
  themselves; `8F` + 2 bytes (3); anything else + 1 byte (2); no
  malformed errors; unmapped -> unmappable of the sequence length.

#### 2.3.12 ISO-2022-JP family (`ISO-2022-JP`, `ISO-2022-JP-2`, `x-windows-50220`, `x-windows-50221`, `x-windows-iso2022jp`)
- Any byte >= `80`: malformed 1.
- Escape sequences (no output): `ESC ( B` ASCII; `ESC ( J` JIS X 0201
  Roman (`5C` -> U+00A5, `7E` -> U+203E, rest ASCII); `ESC ( I`
  halfwidth katakana; `ESC $ @` and `ESC $ B` JIS X 0208;
  `ESC $ ( D` JIS X 0212 — only `ISO-2022-JP-2`, `x-windows-50220`,
  `x-windows-50221` know it (probed); for the other two
  `ESC $ (` is malformed 3 and `D` is then decoded as text (probed:
  `ESC $ ( D 30 21` -> `FFFD 0044 0030 0021`).
  `ESC ( x` / `ESC $ x` with unknown x -> malformed 3; `ESC $ ( x`
  with x != `D` (where 0212 is known) -> malformed 4; `ESC` + other
  -> malformed 2. An incomplete escape waits.
- `0E` (SO): halfwidth katakana mode, remembering the current mode;
  `0F` (SI): back to the remembered mode.
- Katakana modes (after `0E`, or after `ESC ( I`; both decode alike):
  every byte `00`–`5F` other than `0E`, `0F` and `1B` -> U+FF40 + byte
  value, control bytes included (`21` -> U+FF61, `0A` -> U+FF4A);
  `60`–`FF` -> malformed 1. With no output room, `60`–`7F` report
  overflow first and `80`–`FF` report malformed first. (Probed:
  `trie/ISO-2022-JP/kana/` rows of `java_charset/data/multi-byte.tsv`.)
- State: one mode (ASCII, Roman, katakana, JIS X 0208, JIS X 0212) plus
  the mode `0E` saved; an escape sets the mode only.
- JIS X 0208/0212 modes: pairs; unmapped -> unmappable 2; a single byte
  left waits (at end: malformed 1). The windows variants use Microsoft
  tables.
- Reset -> ASCII. (Probed: `ESC $ B 30 21 ESC ( B 41` -> `4E9C 0041`;
  `0E 21 0F 41` -> `FF61 0041`.)

#### 2.3.13 ISO-2022-CN family (`ISO-2022-CN`, `x-ISO-2022-CN-CNS`, `x-ISO-2022-CN-GB`) and ISO-2022-KR
ISO-2022-CN:
- Not shifted: each byte outputs the unit of the same value, including
  bytes `80`–`FF` (Latin-1 passthrough; probed `41 E9` -> `0041 00E9`).
- `0E`/`0F` toggle the shifted state. Shifted: pairs, each byte's high
  bit forced on, decoded by the SO designation (GB 2312 by default);
  unmapped -> unmappable 2.
- Escapes: `ESC $ A` (3 bytes) and `ESC $ ) A` (4) designate GB 2312;
  `ESC $ ) G` (4) designates CNS 11643 plane 1; `ESC $ * H` and
  `ESC $ + I` (4) are accepted. **Every escape sequence resets the SO
  designation to GB 2312 unless it is `ESC $ ) G`** (probed: after
  `ESC $ ) G`, `ESC $ * H` makes the next shifted pair decode as GB 2312).
  `ESC N b1 b2` / `ESC O b1 b2` emit one character from CNS plane 2 / 3
  (4 bytes; unmapped -> unmappable 4). A byte with the high bit set
  inside an escape -> malformed 2 (second byte) or 3 (third); other
  unknown escapes malformed 2/3/4 by position. Incomplete escapes wait.
ISO-2022-KR:
- `0E`/`0F` toggle shifted; `ESC $ ) C` (4 bytes) is consumed anywhere;
  `ESC N`/`ESC O` + 2 bytes emit **U+FFFD as ordinary output, no error**
  (4 bytes; probed `1B 4E 41 41` decodes "ok" under REPORT to `FFFD`);
  any other `ESC x` -> malformed 2; `ESC` waits until 3 more bytes are
  available.
- Shifted: pairs (high bits forced on) via KS C 5601; an unmapped pair
  emits U+FFFD **without an error**. Not shifted: unit = byte value
  (Latin-1 passthrough).

#### 2.3.14 ISCII (`x-ISCII91`)
Per-byte table (IS 13194:1991 / ISCII-91 to Unicode Devanagari) with
context rules; these are observable and must be pinned by vectors:
- Bytes mapping to U+0901, U+0907, U+0908, U+090B, U+093F, U+0940,
  U+0943, U+0964 are *held back* until the next byte: if the next
  byte is the nukta (U+093C) the pair becomes U+0950, U+090C, U+0961,
  U+0960, U+0962, U+0963, U+0944, U+093D respectively (probed
  `A1 E9` -> `0950`); otherwise the held character is written before
  the next character.
- Halant + halant -> halant, ZWNJ (U+200C); halant + nukta -> halant,
  ZWJ (U+200D) (verify by probe: exact unit sequence).
- An unmapped byte with no character held is unmappable 1. With a
  character held, the decoder writes the held character and then
  U+FFFF, as ordinary output with **no error** even under REPORT
  (`A1 81` -> `0901 FFFF`).
- Bytes `EF` and `F0` with no character held write U+FFFD as ordinary
  output (no error) and swallow the next byte (`EF 41` and `F0 41` ->
  `FFFD FFFD`). After a held character, `EF` writes the held character
  and one U+FFFD (`A1 EF` -> `0901 FFFD`). (Probed: `iscii/` vectors of
  `iscii-pairs.tsv.gz`; the full behaviour is the probe-explored state
  machine `java_charset/data/iscii.tsv`.)
- `reset()` (O1, nothing froe does depends on it): the image's reset
  appears not to clear a held character. froe creates a fresh decoder
  for every decode and every reader, and its reset returns to the
  initial state; no vector pins the image's behaviour.
- **End of stream differs by API**: a whole-array decode writes a held
  character at the end (`41 A1` -> `0041 0901`); `InputStreamReader`
  drops it (`41 A1` -> `0041`), because the reader resets rather than
  flushes at end of stream (pinned by `java_charset/tests/mod.rs`
  test `the_multi_byte_families_decode_through_the_driver`).

#### 2.3.15 x-JISAutoDetect
Decodes Japanese text in an encoding it guesses once per stream:
- Leading bytes below `80` other than `ESC` (`1B`) are copied as
  themselves until the first other byte.
- At that byte, the guess is made from exactly the bytes the decoder
  holds at that moment (from that byte to the end of the current input
  window: for `InputStreamReader`, the rest of its 8192-byte buffer as
  filled by the read that brought the byte in; for a whole-array
  decode, the rest of the array):
  1. If decoding the window as ISO-2022-JP meets no error (running out
     of input is not an error) -> ISO-2022-JP.
  2. Else if decoding it as EUC-JP meets an error -> Shift_JIS.
  3. Else if decoding it as Shift_JIS meets an error, or EUC-JP decoded
     further (consumed more bytes) than Shift_JIS -> EUC-JP; if
     Shift_JIS decoded further -> Shift_JIS.
  4. Else (equal progress): if neither made any progress, wait for more
     input; otherwise EUC-JP if the EUC-JP output contains at least two
     hiragana (U+3040–U+309F) or at least two halfwidth katakana
     (U+FF65–U+FF9F), else Shift_JIS.
  The trial decodes write into a scratch area sized to the window and
  stop at their first "output full" or error (verify by probe).
- The chosen decoder (fresh state) then decodes the rest of the stream;
  the choice persists until reset (end of stream).
- Consequence: the result depends on where the stream's reads cut the
  input. froe's hyphenation grammar reader refuses this charset
  (`CharsetLookup::Undecidable`); Hunspell and HTML extraction model the
  cuts. Pinned by `tests/fixtures/lucene-language/jis/` vectors and
  `hyphenation/xml/reader_cases.rs`.

#### 2.3.16 SJIS-0213 (`x-SJIS_0213`, `x-MS932_0213`)
Single bytes from a table; other bytes lead a pair. A pair maps to one
unit, or to two units (a surrogate pair, or a base letter plus a
combining mark — JIS X 0213 composed characters). An unmapped pair is
**unmappable**: length 1 when the second byte is itself a mapped
single-byte character, else length 2. A lead as the last byte waits.

#### 2.3.17 GB18030 (`GB18030`, alias `gb18030-2022`)
Mapping per the **GB 18030-2022** standard (JDK 21 default; the image
does not set `jdk.charset.GB18030`; verify by probe that the mapping is
2022, e.g. via the 18 code points that moved between 2005 and 2022).
- `00`–`7F`: itself. `80` and `FF` as first byte: malformed 1.
- First byte `81`–`FE`: second byte below `30` -> malformed 1;
  `7F`, `FF` or `3A`–`3F` -> malformed 2; `40`–`7E`/`80`–`FE` -> two-byte
  table (1 unit).
- Second byte `30`–`39` -> four-byte form (waits for 4 bytes): third
  byte not `81`–`FE` -> malformed 3; fourth not `30`–`39` -> malformed 4.
  Linear index = ((b1−0x81)×10 + (b2−0x30))×126 + (b3−0x81))×10 + (b4−0x30):
  indexes for the BMP follow the standard's four-byte ranges (published
  table, also in ICU's `gb-18030-2022.ucm`); `90 30 81 30` … `E3 32 9A 35`
  -> U+10000 … U+10FFFF (surrogate pair); every other four-byte value
  -> malformed 4. (Probed: `84 31 A4 39` -> U+FFFF, `E3 32 9A 36` ->
  malformed 4, `81 30 81` at end -> malformed 3, `81 30 81 20` ->
  malformed 4.)
- Note: the two-byte table may contain U+FFFD as a *mapped* value (no
  error under REPORT) — preserve whatever the black-box dump shows.

#### 2.3.18 UTF-8 (`UTF-8`)
- `00`–`7F`: itself. `80`–`C1` and `F5`–`FF` as first byte: malformed 1.
- `C2`–`DF` + continuation (`80`–`BF`): 1 unit; next byte not a
  continuation -> malformed 1.
- `E0`–`EF` (3 bytes): E0 followed by `80`–`9F`, or a non-continuation
  second byte -> malformed 1; non-continuation third byte -> malformed 2;
  a value in U+D800–U+DFFF (i.e. `ED A0`–`ED BF` + continuation) ->
  **malformed 3, one U+FFFD for all three bytes**.
- `F0`–`F4` (4 bytes, surrogate pair out): F0 with second byte outside
  `90`–`BF`, F4 with second byte outside `80`–`8F`, or a
  non-continuation second byte -> malformed 1; non-continuation third
  -> malformed 2; non-continuation fourth -> malformed 3.
- With fewer bytes than the sequence needs available, the checks above
  are applied to the bytes present (an already-invalid prefix is
  reported at once); otherwise the decoder waits (end of input -> one
  malformed of all remaining bytes).
- `EF BB BF` is **not** stripped: it decodes to U+FEFF (callers strip it
  themselves).
- Probed vectors (REPLACE output / REPORT result): `ED A0 80 41` ->
  `FFFD 0041` / malformed 3; `ED A0 41` -> `FFFD 0041` / malformed 2;
  `E1 80`(end) -> `FFFD` / malformed 2; `F0 80 41` -> `FFFD FFFD 0041`;
  `F0 90 80`(end) -> `FFFD` / malformed 3; `C0 80` -> `FFFD FFFD`;
  `F5 80 80 80` -> 4× `FFFD`; `E0 80 80` -> 3× `FFFD`;
  `F4 90 80 80` -> 4× `FFFD`; `E1 41` -> `FFFD 0041`;
  `F0 90 41` -> `FFFD 0041` / malformed 2.

#### 2.3.19 CESU-8 (`CESU-8`)
As UTF-8 but with no four-byte forms (`F0`–`FF` first bytes malformed
1 each), and three-byte encodings of surrogates are **accepted** and
decoded unit by unit (paired or not). Probed: `ED A0 80 ED B0 80` ->
`D800 DC00`; `F0 90 80 80` -> 4× `FFFD`.

#### 2.3.20 UTF-16 family (`UTF-16`, `UTF-16BE`, `UTF-16LE`, `x-UTF-16LE-BOM`)
- Byte-order mark handling at the first two bytes after reset:
  `UTF-16`: `FE FF` -> big-endian, `FF FE` -> little-endian, mark
  consumed; otherwise big-endian. `x-UTF-16LE-BOM`: same, default
  little-endian (probed: `FE FF 00 41` -> `0041`, i.e. a big-endian
  mark switches it to big-endian). `UTF-16BE`/`UTF-16LE`: no mark
  processing (`FE FF` decodes as U+FEFF, the swapped one as U+FFFE).
  A mark later in the stream is ordinary U+FEFF.
- Lone low surrogate unit: malformed 2. High surrogate followed by a
  unit that is not a low surrogate: **malformed 4, both units consumed
  under one U+FFFD** (probed `D8 00 00 41` -> `FFFD`, the `A` is lost).
  High surrogate at end of input: malformed 2 (end rule). Odd last byte:
  malformed 1 (end rule). A surrogate pair needs room for 2 units.

#### 2.3.21 UTF-32 family (`UTF-32`, `UTF-32BE`, `UTF-32LE`, `X-UTF-32BE-BOM`, `X-UTF-32LE-BOM`)
- Mark check on the first 4 bytes after reset (waits until 4 are
  present): `UTF-32`: `00 00 FE FF` -> BE, `FF FE 00 00` -> LE, mark
  consumed; otherwise BE. `UTF-32BE` and `X-UTF-32BE-BOM`: a BE mark is
  **consumed** (unlike UTF-16BE); an LE mark is decoded as data.
  `UTF-32LE` and `X-UTF-32LE-BOM` mirror that. (Probed for all five.)
- Value 0..FFFF -> one unit, **including surrogate values, which pass
  through as lone units without error** (probed `00 00 D8 00` -> `D800`);
  10000..10FFFF -> surrogate pair; anything else (including values with
  the top bit set) -> malformed 4.
- Fewer than 4 bytes at the end: one malformed of the remainder
  (probed `00 00 41` -> malformed 3).

### 2.4 `InputStreamReader` read behaviour (observable chunking)

Observable through: where `x-JISAutoDetect` decides; how many
characters each `read` returns (Tika `characters()` boundaries, Xerces
buffer loads and the "entity length" error column); which lines a
REPORT reader delivers before it throws; whether a zip-entry stream is
read past its end.

1. The reader reads the byte stream in requests of at most 8192 bytes
   into a byte window; unconsumed bytes (an incomplete sequence) are
   kept at the window's front and the request asks only for the free
   space.
2. `read(cbuf, off, len)` with `len == 0` returns 0 without reading.
3. A single-character read (`read()`, or `read(cbuf, off, 1)`) decodes
   up to two units and keeps the second for the next read (so a
   surrogate pair is never split by single reads). A held unit is
   returned first by any later read; if that read wanted more than one
   unit it continues only if the reader is `ready()`.
4. A multi-character read decodes into the caller's space. When the
   decoder needs more input it requests more bytes only if (a) nothing
   has been produced yet in this read, or (b) the stream's
   `available()` is positive (an `available()` that throws counts as
   0). It returns as soon as the caller's space is full, or when output
   exists and `available()` is 0.
5. When the stream returns end-of-file, the remaining bytes are decoded
   with end-of-input (remainder malformed as in 2.2), the decoder is
   then **reset without a flush**, and end-of-file (-1) is returned
   once no characters remain.
6. Under REPORT the read that meets an error throws; the characters it
   had decoded in that call are lost; earlier reads' characters were
   delivered.
7. `ready()` is true if a held unit exists, undecoded bytes remain in
   the window, or `available()` > 0.
8. Byte-stream models froe needs (behaviour of the streams, not of the
   JDK): "remaining" (`ByteArrayInputStream`, inline segment value,
   file); "zero" (`available()` always 0: block-list segment value);
   and Tika zip-entry streams whose `available()` is positive until a
   read asks past the data, which then returns the rest or throws.

### 2.5 `BufferedReader` behaviour

1. 8192-unit buffer, filled by one `read` of the underlying reader into
   the whole free buffer, repeated while that read answers 0. After the
   end (-1) every later call that needs units asks the reader again;
   nothing remembers the end. (Probed, WP4a follow-up:
   `BufferedReaderProbe.java`, `buffered-reader.tsv.gz`,
   `buffered-reader-fuzz-seed-20261212.tsv.gz`; a scripted reader logs
   every `read` and `ready()` call.)
2. `read()` returns the next unit, filling when empty; -1 at end.
   `skip(n)` consumes across fills until `n` units or the end, without
   consulting `ready()`.
3. `read(cbuf, off, len)`: if the buffer is empty, `len >= 8192`, no
   mark is set and no `\n` is owed to a line that ended at `\r` (item 5),
   it reads directly from the underlying reader; otherwise it copies from
   the buffer (filling if empty). Then, while the last step delivered at
   least one unit, fewer than `len` units were delivered and the
   underlying reader is `ready()`, it repeats. A step that delivers 0
   units (the reader below answering 0 to a direct read) ends the loop at
   once **without** a `ready()` call; a first step of 0 returns 0
   (probed: `fuzz/0`, `fuzz/41`, `pick/360`). Returns -1 only if nothing
   was available at all. Whether a read of exactly 8192 units goes direct
   or through a fill is not observable: both ask the reader below for
   8192. An exception of the reader below propagates unchanged, and the
   units this call had already gathered are lost.
4. `mark(limit)` / `reset()`: reset returns to the mark if the mark is
   still valid; a mark becomes invalid only when a fill happens after
   `limit` or more units have been read past it (so with `mark(1)`,
   reading one unit and resetting always works if no fill happened in
   between). A fill that keeps a marked stretch moves it to the buffer's
   front and reads only into the space left; when the limit exceeds the
   buffer size the buffer grows to the limit at that fill. `reset()`
   keeps the mark, so it can be reset to again. `reset()` without a valid
   mark throws `IOException("Mark invalid")`, and with no mark ever set
   `IOException("Stream not marked")` (both probed). MIF relies on this
   (`tika/mif/mod.rs`, `docs/analysis/tika-docs.md` "Version").
5. `readLine()`: a line ends at `\n`, `\r`, or `\r\n` (Javadoc); the
   terminator is not returned; a final line without a terminator is
   returned; no empty line after a final terminator; `null` at end.
   A `\r` at the end of one fill followed by `\n` at the start of the
   next is still one terminator. More generally, a line ended at `\r`
   makes the next `read()`, `read(cbuf…)`, `readLine()`, `skip()` and
   `ready()` drop a `\n` that comes next, even when it arrives with a
   later fill. In that state `ready()` with an empty buffer asks the
   reader below `ready()`, fills only if it says true, and then answers
   from the buffer or a second `ready()` call. `mark` records the state
   and `reset` restores it.
6. Tika's `AutoDetectReader` pattern used by froe: `mark(1)`, read one
   unit, `reset()` unless it was U+FEFF.

### 2.6 Where permissive crates fall short

- **encoding_rs** (and `encoding`, `charset`, `chardetng` consumers)
  implements the WHATWG Encoding Standard, not the JDK:
  - Labels: WHATWG maps `iso-8859-1`/`latin1`/`ascii`/`us-ascii` to
    windows-1252, `gb2312` to GBK, `euc-kr`/`ks_c_5601-1987` to
    windows-949, `big5` to Big5-HKSCS, `shift_jis` to a windows-31j-like
    table, `utf-16` to UTF-16LE. Every one of those differs from the JDK
    charset of the same name. Many JDK charsets (EBCDIC SB and DBCS, IBM
    EUC, JIS X 0212, ISO-2022-CN/KR, ISCII, CESU-8, UTF-32, x-JISAutoDetect,
    x-SJIS_0213, Mac charsets except x-mac-cyrillic/macintosh, most
    `IBMxxx`) are absent.
  - UTF-8: encoding_rs (and Rust `String::from_utf8_lossy`) use
    "maximal subpart" replacement. Identical to the JDK except for
    encoded surrogates: `ED A0 80` is one U+FFFD in Java, three in
    encoding_rs; `ED A0 41` is one + `A` in Java, two + `A` in
    encoding_rs.
  - UTF-16: encoding_rs emits U+FFFD then the following unit for an
    unpaired high surrogate; Java swallows the following unit (2.3.20).
    encoding_rs's `decode()` lets a BOM override the label; Java's
    UTF-16BE/LE never do. Output is UTF-8, so lone surrogates from
    UTF-32/CESU-8/UTF-16 (which Java can emit) are not representable.
  - Multi-byte error lengths: WHATWG "prepends" an ASCII trail byte
    after an error; Java does that in some families (DB, SJIS-0213 with
    length 1) but consumes the ASCII byte in others (EUC-JP `8E 20`,
    HKSCS trail outside `40`–`FE`, DB unmappable pairs, EBCDIC).
  - GB18030: WHATWG's index differs from GB 18030-2022 as Java 21 uses
    it in places, and error lengths differ (WHATWG re-emits bytes).
  - ISO-2022-JP: WHATWG's decoder has different state rules (e.g.
    output-flag errors for consecutive escapes; no SO/SI katakana; no
    JIS X 0212).
  - Conclusion: no crate gives exact JDK behaviour for any multi-byte
    family; for single-byte tables a crate's data may coincide but must
    still be checked against the black-box dump. Use generated tables
    and implement the families above.
- **encoding_rs single-byte tables** for windows-125x/ISO-8859-x/KOI8:
  JDK windows-1252 leaves `81` (probed) and `8D 8F 90 9D` (verify by probe) unmappable (U+FFFD,
  unmappable 1) whereas WHATWG maps them to C1 controls. Similar
  differences for other windows-* tables.
- **oem_cp / codepage-437 / yore**: single-byte tables only; usable as a
  cross-check, not as the source of truth.

## 3. Public references

- Javadoc (Java SE 21): `java.nio.charset.Charset` (`forName`,
  `availableCharsets`, legal charset names), `CharsetDecoder`
  (`decode(ByteBuffer, CharBuffer, boolean)` contract, `flush`,
  `reset`, `CodingErrorAction`), `CoderResult`,
  `MalformedInputException`, `UnmappableCharacterException`,
  `IllegalCharsetNameException`, `UnsupportedCharsetException`,
  `java.io.InputStreamReader`, `java.io.BufferedReader` (`readLine`,
  `mark`, `reset`, `read(char[],int,int)` "reads repeatedly while ready"),
  `java.lang.String(byte[], Charset)`.
- JDK 21 "Supported Encodings" page (canonical names / aliases).
- Unicode Standard ch. 3 (D92 UTF-8 well-formedness table; U+FEFF BOM),
  RFC 3629 (UTF-8), RFC 2781 (UTF-16), UTS #37/UAX #19 (UTF-32),
  Unicode TR #26 (CESU-8).
- RFC 1468 (ISO-2022-JP), RFC 1554 (ISO-2022-JP-2), RFC 1922
  (ISO-2022-CN), RFC 1557 (ISO-2022-KR); JIS X 0201/0208/0212/0213;
  CNS 11643; KS C 5601; GB 2312; GB 18030-2022 (and ICU
  `gb-18030-2022.ucm`, Unicode licence); IS 13194:1991 (ISCII);
  HKSCS-2008 mapping tables (HK government, public).
- IANA Character Sets registry (names/aliases, cross-check only).

## 4. Black-box probe plan

All probes run in the image with public API only
(`timeout 300 podman run --rm --pull=never --network none -v <dir>:/w:ro --entrypoint java <image> /w/X.java`):

1. **Names**: for each charset print canonical name, sorted aliases,
   `newDecoder().replacement()`, `maxCharsPerByte()`; try `forName` on
   each alias in random ASCII case and on a list of illegal / unknown
   names (print exception class + message). Also
   `new InputStreamReader(in, name)` for the same list.
2. **Mapping tables (black-box, replaces `charsets.bin`)**: for every
   charset, with a fresh REPORT decoder and end-of-input set, decode:
   every 1-byte input; every 2-byte input (65 536); for EUC/IBM-EUC/
   GB18030/EUC-TW the 3- and 4-byte shapes (`8E/8F` prefixes, all
   `b1 30–39 b3 30–39` combinations for GB18030). Record output units
   or error class + `getInputLength()`. For stateful charsets, repeat
   after each escape/shift prefix (e.g. `ESC $ B`, `0E`). These tables
   are the data the implementation consumes.
3. **Error-length corpus**: the existing
   `crates/froe/tests/fixtures/java_charset/malformed.tsv` inputs (55 per
   charset) under both REPLACE (full output) and REPORT (exception +
   length).
4. **Streaming**: an instrumented `InputStream` that logs each
   `read(b, off, len)` request/return and `available()` answer, wrapped
   in `InputStreamReader` and `BufferedReader`; drive with read sizes
   1, 2, 4096, 8192 and `readLine`, under "remaining" and "zero"
   availability; record per-read outputs. Covers 2.4/2.5 and the
   8191-unit read when a surrogate pair straddles the end.
5. **x-JISAutoDetect**: `tests/fixtures/lucene-language/jis/JisJudge.java`
   style — the same bytes read through streams with different read
   granularities; record which decoder's output results.
6. **ISCII**: every byte followed by every byte, whole-array vs
   `InputStreamReader`.
7. **BufferedReader mark**: `mark(1)`, read k units, `reset()`, for
   inputs whose first fill ends at various points; record exception
   messages.
8. **Differential random corpus**: the SplitMix64 generator already in
   `java_charset/tests/mod.rs` / `GenerateCharsetVectors.java` (hashes of
   random 4 000–70 000-byte inputs, both availabilities).

## 5. Data that stays and data to regenerate

- The reflection dump `charsets.bin` and its generator are retired:
  the dump was deleted with the earlier multi-byte port in WP4b, and
  the generator after the WP4b review. Every decoder now reads
  probe-generated data (public API only): `java_charset/data/names.tsv`,
  `single-byte.tsv`, `multi-byte.tsv`, `gb18030.tsv` and `iscii.tsv`.
- Black-box vectors (keep): `tests/fixtures/java_charset/hashes.tsv`,
  `malformed.tsv`, `roundtrip.tsv`; `tests/fixtures/tika/charsets.txt`,
  `charset-decodes.txt`; `tests/fixtures/lucene-custom-analysis/jdk-decoders.txt`;
  Hunspell `charset-vectors.tsv` and `jis/vectors.tsv` (inside the
  `data.z` packs); Tika `xml`/`mif` corpora.

## 6. Existing tests that must keep passing

- `crates/froe/src/java_charset/tests/` (the `hashes`, `malformed` and
  `roundtrip` vector tests in `fixtures.rs`, the WP4a probe corpora in
  `probes.rs` and `reader.rs`, and the multi-byte checks in `mod.rs`).
- `crates/froe/src/tika/charsets.rs` tests; `tika/rtf/tests.rs`;
  `tika/pdf/extract/utf8.rs` tests; `tika/xml/decoder_tests.rs`;
  `tika_text/tests.rs`; `tika/mif/extractor.rs` tests.
- `crates/froe/src/index/lucene/analysis/custom/charsets/mod.rs` tests
  (`jdk-decoders.txt`, >1000 vectors);
  `filters/compound/hyphenation/xml/reader_cases.rs`, `decode.rs` tests.
- `crates/froe/src/index/lucene/analysis/language/hunspell/charset.rs`
  tests and `hunspell/charset/tests/jis.rs`.
- `crates/froe/src/index/lucene/analysis/custom/resources.rs` callers'
  tests (word lists, synonyms).
- Integration: `cargo test -p froe` suites using the Tika corpora.

## 7. Acceptance criteria

1. All 173 charsets resolve by canonical name and every alias in any
   ASCII case; unknown/illegal names produce exactly the exception
   classes and messages of 2.1.
2. For every vector in the fixtures of section 6 and in a freshly
   generated probe-2 table, REPLACE output and REPORT exception/length
   are identical to the image.
3. Streaming outputs per read (2.4/2.5) match an instrumented-stream
   probe for: UTF-8, UTF-16, Shift_JIS, GB18030, an EBCDIC SO/SI
   charset, ISO-2022-JP, x-ISCII91, x-JISAutoDetect, under both
   availabilities and read sizes 1, 2, 4096, 8192.
4. Only one stream-reader implementation exists, serving `java_charset`,
   `tika/xml` and the hyphenation reader (today three copies).
5. No file in the implementation is derived from JDK source; tables are
   loaded from probe-generated data.

## Appendix A: charsets, families and aliases (from public API)

| Canonical name | Family (section 2.3) | Aliases |
|---|---|---|
| `Big5` | DB | `csBig5` |
| `Big5-HKSCS` | HKSCS | `Big5_HKSCS`, `big5-hkscs`, `big5hk`, `big5hkscs` |
| `CESU-8` | CESU-8 | `CESU8`, `csCESU-8` |
| `EUC-JP` | EUC-JP | `Extended_UNIX_Code_Packed_Format_for_Japanese`, `csEUCPkdFmtjapanese`, `euc_jp`, `eucjis`, `eucjp`, `x-euc-jp`, `x-eucjp` |
| `EUC-KR` | DB | `5601`, `csEUCKR`, `euc_kr`, `euckr`, `ks_c_5601-1987`, `ksc5601`, `ksc5601-1987`, `ksc5601_1987`, `ksc_5601` |
| `GB18030` | GB18030 | `gb18030-2022` |
| `GB2312` | DB | `EUC_CN`, `euc-cn`, `euccn`, `gb2312`, `gb2312-1980`, `gb2312-80`, `x-EUC-CN` |
| `GBK` | DB | `CP936`, `windows-936` |
| `IBM-Thai` | SB | `838`, `cp838`, `ibm-838`, `ibm838` |
| `IBM00858` | SB | `858`, `PC-Multilingual-850+euro`, `ccsid00858`, `cp00858`, `cp858`, `ibm-858`, `ibm858` |
| `IBM01140` | SB | `1140`, `ccsid01140`, `cp01140`, `cp1140`, `ebcdic-us-037+euro`, `ibm-1140`, `ibm1140` |
| `IBM01141` | SB | `1141`, `ccsid01141`, `cp01141`, `cp1141`, `ebcdic-de-273+euro`, `ibm-1141`, `ibm1141` |
| `IBM01142` | SB | `1142`, `ccsid01142`, `cp01142`, `cp1142`, `ebcdic-dk-277+euro`, `ebcdic-no-277+euro`, `ibm-1142`, `ibm1142` |
| `IBM01143` | SB | `1143`, `ccsid01143`, `cp01143`, `cp1143`, `ebcdic-fi-278+euro`, `ebcdic-se-278+euro`, `ibm-1143`, `ibm1143` |
| `IBM01144` | SB | `1144`, `ccsid01144`, `cp01144`, `cp1144`, `ebcdic-it-280+euro`, `ibm-1144`, `ibm1144` |
| `IBM01145` | SB | `1145`, `ccsid01145`, `cp01145`, `cp1145`, `ebcdic-es-284+euro`, `ibm-1145`, `ibm1145` |
| `IBM01146` | SB | `1146`, `ccsid01146`, `cp01146`, `cp1146`, `ebcdic-gb-285+euro`, `ibm-1146`, `ibm1146` |
| `IBM01147` | SB | `1147`, `ccsid01147`, `cp01147`, `cp1147`, `ebcdic-fr-277+euro`, `ibm-1147`, `ibm1147` |
| `IBM01148` | SB | `1148`, `ccsid01148`, `cp01148`, `cp1148`, `ebcdic-international-500+euro`, `ibm-1148`, `ibm1148` |
| `IBM01149` | SB | `1149`, `ccsid01149`, `cp01149`, `cp1149`, `ebcdic-s-871+euro`, `ibm-1149`, `ibm1149` |
| `IBM037` | SB | `037`, `cp037`, `cpibm37`, `cs-ebcdic-cp-ca`, `cs-ebcdic-cp-nl`, `cs-ebcdic-cp-us`, `cs-ebcdic-cp-wt`, `csIBM037`, `ebcdic-cp-ca`, `ebcdic-cp-nl`, `ebcdic-cp-us`, `ebcdic-cp-wt`, `ibm-037`, `ibm-37`, `ibm037` |
| `IBM1026` | SB | `1026`, `cp1026`, `ibm-1026`, `ibm1026` |
| `IBM1047` | SB | `1047`, `cp1047`, `ibm-1047` |
| `IBM273` | SB | `273`, `cp273`, `ibm-273`, `ibm273` |
| `IBM277` | SB | `277`, `cp277`, `ibm-277`, `ibm277` |
| `IBM278` | SB | `278`, `cp278`, `csIBM278`, `ebcdic-cp-se`, `ebcdic-sv`, `ibm-278`, `ibm278` |
| `IBM280` | SB | `280`, `cp280`, `ibm-280`, `ibm280` |
| `IBM284` | SB | `284`, `cp284`, `cpibm284`, `csIBM284`, `ibm-284`, `ibm284` |
| `IBM285` | SB | `285`, `cp285`, `cpibm285`, `csIBM285`, `ebcdic-cp-gb`, `ebcdic-gb`, `ibm-285`, `ibm285` |
| `IBM290` | SB | `290`, `EBCDIC-JP-kana`, `cp290`, `csIBM290`, `ibm-290`, `ibm290` |
| `IBM297` | SB | `297`, `cp297`, `cpibm297`, `csIBM297`, `ebcdic-cp-fr`, `ibm-297`, `ibm297` |
| `IBM420` | SB | `420`, `cp420`, `csIBM420`, `ebcdic-cp-ar1`, `ibm-420`, `ibm420` |
| `IBM424` | SB | `424`, `cp424`, `csIBM424`, `ebcdic-cp-he`, `ibm-424`, `ibm424` |
| `IBM437` | SB | `437`, `cp437`, `cspc8codepage437`, `ibm-437`, `ibm437`, `windows-437` |
| `IBM500` | SB | `500`, `cp500`, `csIBM500`, `ebcdic-cp-bh`, `ebcdic-cp-ch`, `ibm-500`, `ibm500` |
| `IBM775` | SB | `775`, `cp775`, `ibm-775`, `ibm775` |
| `IBM850` | SB | `850`, `cp850`, `cspc850multilingual`, `ibm-850`, `ibm850` |
| `IBM852` | SB | `852`, `cp852`, `csPCp852`, `ibm-852`, `ibm852` |
| `IBM855` | SB | `855`, `cp855`, `cspcp855`, `ibm-855`, `ibm855` |
| `IBM857` | SB | `857`, `cp857`, `csIBM857`, `ibm-857`, `ibm857` |
| `IBM860` | SB | `860`, `cp860`, `csIBM860`, `ibm-860`, `ibm860` |
| `IBM861` | SB | `861`, `cp-is`, `cp861`, `csIBM861`, `ibm-861`, `ibm861` |
| `IBM862` | SB | `862`, `cp862`, `csIBM862`, `cspc862latinhebrew`, `ibm-862`, `ibm862` |
| `IBM863` | SB | `863`, `cp863`, `csIBM863`, `ibm-863`, `ibm863` |
| `IBM864` | SB | `864`, `cp864`, `csIBM864`, `ibm-864`, `ibm864` |
| `IBM865` | SB | `865`, `cp865`, `csIBM865`, `ibm-865`, `ibm865` |
| `IBM866` | SB | `866`, `cp866`, `csIBM866`, `ibm-866`, `ibm866` |
| `IBM868` | SB | `868`, `cp-ar`, `cp868`, `csIBM868`, `ibm-868`, `ibm868` |
| `IBM869` | SB | `869`, `cp-gr`, `cp869`, `csIBM869`, `ibm-869`, `ibm869` |
| `IBM870` | SB | `870`, `cp870`, `csIBM870`, `ebcdic-cp-roece`, `ebcdic-cp-yu`, `ibm-870`, `ibm870` |
| `IBM871` | SB | `871`, `cp871`, `csIBM871`, `ebcdic-cp-is`, `ibm-871`, `ibm871` |
| `IBM918` | SB | `918`, `cp918`, `ebcdic-cp-ar2`, `ibm-918` |
| `ISO-2022-CN` | 2022-CN | `ISO2022CN`, `csISO2022CN` |
| `ISO-2022-JP` | 2022-JP | `csISO2022JP`, `csjisencoding`, `iso2022jp`, `jis`, `jis_encoding` |
| `ISO-2022-JP-2` | 2022-JP | `csISO2022JP2`, `iso2022jp2` |
| `ISO-2022-KR` | 2022-KR | `ISO2022KR`, `csISO2022KR` |
| `ISO-8859-1` | LATIN1 | `819`, `8859_1`, `IBM-819`, `IBM819`, `ISO8859-1`, `ISO8859_1`, `ISO_8859-1`, `ISO_8859-1:1987`, `ISO_8859_1`, `cp819`, `csISOLatin1`, `iso-ir-100`, `l1`, `latin1` |
| `ISO-8859-13` | SB | `8859_13`, `ISO8859-13`, `iso8859_13`, `iso_8859-13` |
| `ISO-8859-15` | SB | `8859_15`, `923`, `IBM-923`, `IBM923`, `ISO-8859-15`, `ISO8859-15`, `ISO8859_15`, `ISO8859_15_FDIS`, `ISO_8859-15`, `L9`, `LATIN0`, `LATIN9`, `Latin-9`, `cp923`, `csISO885915`, `csISOlatin0`, `csISOlatin9` |
| `ISO-8859-16` | SB | `ISO8859_16`, `ISO_8859-16`, `ISO_8859-16:2001`, `csISO885916`, `iso-ir-226`, `l10`, `latin10` |
| `ISO-8859-2` | SB | `8859_2`, `912`, `ISO8859-2`, `ISO_8859-2`, `ISO_8859-2:1987`, `cp912`, `csISOLatin2`, `ibm-912`, `ibm912`, `iso-ir-101`, `iso8859_2`, `l2`, `latin2` |
| `ISO-8859-3` | SB | `8859_3`, `913`, `ISO8859-3`, `ISO_8859-3`, `ISO_8859-3:1988`, `cp913`, `csISOLatin3`, `ibm-913`, `ibm913`, `iso-ir-109`, `iso8859_3`, `l3`, `latin3` |
| `ISO-8859-4` | SB | `8859_4`, `914`, `ISO_8859-4`, `ISO_8859-4:1988`, `cp914`, `csISOLatin4`, `ibm-914`, `ibm914`, `iso-ir-110`, `iso8859-4`, `iso8859_4`, `l4`, `latin4` |
| `ISO-8859-5` | SB | `8859_5`, `915`, `ISO8859-5`, `ISO_8859-5`, `ISO_8859-5:1988`, `cp915`, `csISOLatinCyrillic`, `cyrillic`, `ibm-915`, `ibm915`, `iso-ir-144`, `iso8859_5` |
| `ISO-8859-6` | SB | `1089`, `8859_6`, `ASMO-708`, `ECMA-114`, `ISO8859-6`, `ISO_8859-6`, `ISO_8859-6:1987`, `arabic`, `cp1089`, `csISOLatinArabic`, `ibm-1089`, `ibm1089`, `iso-ir-127`, `iso8859_6` |
| `ISO-8859-7` | SB | `813`, `8859_7`, `ECMA-118`, `ELOT_928`, `ISO_8859-7`, `ISO_8859-7:1987`, `cp813`, `csISOLatinGreek`, `greek`, `greek8`, `ibm-813`, `ibm813`, `iso-ir-126`, `iso8859-7`, `iso8859_7`, `sun_eu_greek` |
| `ISO-8859-8` | SB | `8859_8`, `916`, `ISO8859-8`, `ISO_8859-8`, `ISO_8859-8:1988`, `cp916`, `csISOLatinHebrew`, `hebrew`, `ibm-916`, `ibm916`, `iso-ir-138`, `iso8859_8` |
| `ISO-8859-9` | SB | `8859_9`, `920`, `ISO8859-9`, `ISO_8859-9`, `ISO_8859-9:1989`, `cp920`, `csISOLatin5`, `ibm-920`, `ibm920`, `iso-ir-148`, `iso8859_9`, `l5`, `latin5` |
| `JIS_X0201` | SB | `JIS0201`, `JIS_X0201`, `X0201`, `csHalfWidthKatakana` |
| `JIS_X0212-1990` | DB-ONLY | `JIS0212`, `csISO159JISX02121990`, `iso-ir-159`, `jis_x0212-1990`, `x0212` |
| `KOI8-R` | SB | `cskoi8r`, `koi8`, `koi8_r` |
| `KOI8-U` | SB | `koi8_u` |
| `Shift_JIS` | DB | `csShiftJIS`, `ms_kanji`, `shift-jis`, `shift_jis`, `sjis`, `x-sjis` |
| `TIS-620` | SB | `tis620`, `tis620.2533` |
| `US-ASCII` | ASCII | `646`, `ANSI_X3.4-1968`, `ANSI_X3.4-1986`, `ASCII`, `IBM367`, `ISO646-US`, `ISO_646.irv:1991`, `ascii7`, `cp367`, `csASCII`, `iso-ir-6`, `iso_646.irv:1983`, `us` |
| `UTF-16` | UTF-16* | `UTF_16`, `UnicodeBig`, `unicode`, `utf16` |
| `UTF-16BE` | UTF-16* | `ISO-10646-UCS-2`, `UTF_16BE`, `UnicodeBigUnmarked`, `X-UTF-16BE` |
| `UTF-16LE` | UTF-16* | `UTF_16LE`, `UnicodeLittleUnmarked`, `X-UTF-16LE` |
| `UTF-32` | UTF-32* | `UTF32`, `UTF_32` |
| `UTF-32BE` | UTF-32* | `UTF_32BE`, `X-UTF-32BE` |
| `UTF-32LE` | UTF-32* | `UTF_32LE`, `X-UTF-32LE` |
| `UTF-8` | UTF-8 | `UTF8`, `unicode-1-1-utf-8` |
| `windows-1250` | SB | `cp1250`, `cp5346` |
| `windows-1251` | SB | `ansi-1251`, `cp1251`, `cp5347` |
| `windows-1252` | SB | `cp1252`, `cp5348`, `ibm-1252`, `ibm1252` |
| `windows-1253` | SB | `cp1253`, `cp5349` |
| `windows-1254` | SB | `cp1254`, `cp5350` |
| `windows-1255` | SB | `cp1255` |
| `windows-1256` | SB | `cp1256` |
| `windows-1257` | SB | `cp1257`, `cp5353` |
| `windows-1258` | SB | `cp1258` |
| `windows-31j` | DB | `MS932`, `csWindows31J`, `windows-932` |
| `x-Big5-HKSCS-2001` | HKSCS | `Big5_HKSCS_2001`, `big5-hkscs-2001`, `big5-hkscs:unicode3.0`, `big5hk-2001`, `big5hkscs-2001` |
| `x-Big5-Solaris` | DB | `Big5_Solaris` |
| `x-euc-jp-linux` | EUC-JP | `euc-jp-linux`, `euc_jp_linux` |
| `x-EUC-TW` | EUC-TW | `EUC-TW`, `cns11643`, `euc_tw`, `euctw` |
| `x-eucJP-Open` | EUC-JP | `EUC_JP_Solaris`, `eucJP-open` |
| `x-IBM1006` | SB | `1006`, `cp1006`, `ibm-1006`, `ibm1006` |
| `x-IBM1025` | SB | `1025`, `cp1025`, `ibm-1025`, `ibm1025` |
| `x-IBM1046` | SB | `1046`, `cp1046`, `ibm-1046`, `ibm1046` |
| `x-IBM1097` | SB | `1097`, `cp1097`, `ibm-1097`, `ibm1097` |
| `x-IBM1098` | SB | `1098`, `cp1098`, `ibm-1098`, `ibm1098` |
| `x-IBM1112` | SB | `1112`, `cp1112`, `ibm-1112`, `ibm1112` |
| `x-IBM1122` | SB | `1122`, `cp1122`, `ibm-1122`, `ibm1122` |
| `x-IBM1123` | SB | `1123`, `cp1123`, `ibm-1123`, `ibm1123` |
| `x-IBM1124` | SB | `1124`, `cp1124`, `ibm-1124`, `ibm1124` |
| `x-IBM1129` | SB | `1129`, `cp1129`, `ibm-1129`, `ibm1129` |
| `x-IBM1166` | SB | `1166`, `cp1166`, `ibm-1166`, `ibm1166` |
| `x-IBM1364` | EBCDIC-SOSI | `1364`, `cp1364`, `ibm-1364`, `ibm1364` |
| `x-IBM1381` | DB | `1381`, `cp1381`, `ibm-1381`, `ibm1381` |
| `x-IBM1383` | DB-EUCSIM | `1383`, `cp1383`, `cpeuccn`, `ibm-1383`, `ibm-euccn`, `ibm1383`, `ibmeuccn` |
| `x-IBM29626C` | IBM-EUC | `29626c`, `cp29626c`, `ibm-29626c`, `ibm-eucjp`, `ibm29626c` |
| `x-IBM300` | DB-ONLY | `300`, `cp300`, `ibm-300`, `ibm300` |
| `x-IBM33722` | IBM-EUC | `33722`, `cp33722`, `ibm-33722`, `ibm-33722_vascii_vpua`, `ibm-5050`, `ibm33722` |
| `x-IBM737` | SB | `737`, `cp737`, `ibm-737`, `ibm737` |
| `x-IBM833` | SB | `833`, `cp833`, `ibm-833`, `ibm833` |
| `x-IBM834` | DB-ONLY | `834`, `cp834`, `ibm-834`, `ibm834` |
| `x-IBM856` | SB | `856`, `cp856`, `ibm-856`, `ibm856` |
| `x-IBM874` | SB | `874`, `cp874`, `ibm-874`, `ibm874` |
| `x-IBM875` | SB | `875`, `cp875`, `ibm-875`, `ibm875` |
| `x-IBM921` | SB | `921`, `cp921`, `ibm-921`, `ibm921` |
| `x-IBM922` | SB | `922`, `cp922`, `ibm-922`, `ibm922` |
| `x-IBM930` | EBCDIC-SOSI | `930`, `cp930`, `ibm-930`, `ibm930` |
| `x-IBM933` | EBCDIC-SOSI | `933`, `cp933`, `ibm-933`, `ibm933` |
| `x-IBM935` | EBCDIC-SOSI | `935`, `cp935`, `ibm-935`, `ibm935` |
| `x-IBM937` | EBCDIC-SOSI | `937`, `cp937`, `ibm-937`, `ibm937` |
| `x-IBM939` | EBCDIC-SOSI | `939`, `cp939`, `ibm-939`, `ibm939` |
| `x-IBM942` | DB | `942`, `cp942`, `ibm-942`, `ibm942` |
| `x-IBM942C` | DB | `932`, `942C`, `cp932`, `cp942C`, `ibm-932`, `ibm-942C`, `ibm932`, `ibm942C`, `x-ibm932` |
| `x-IBM943` | DB | `943`, `cp943`, `ibm-943`, `ibm943` |
| `x-IBM943C` | DB | `943C`, `cp943C`, `ibm-943C`, `ibm943C` |
| `x-IBM948` | DB | `948`, `cp948`, `ibm-948`, `ibm948` |
| `x-IBM949` | DB | `949`, `cp949`, `ibm-949`, `ibm949` |
| `x-IBM949C` | DB | `949C`, `cp949C`, `ibm-949C`, `ibm949C` |
| `x-IBM950` | DB | `950`, `cp950`, `ibm-950`, `ibm950` |
| `x-IBM964` | IBM-EUC | `964`, `cp964`, `ibm-964`, `ibm-euctw`, `ibm964` |
| `x-IBM970` | DB-EUCSIM | `970`, `cp970`, `ibm-970`, `ibm-eucKR`, `ibm970` |
| `x-ISCII91` | ISCII | `ISCII91`, `ST_SEV_358-88`, `csISO153GOST1976874`, `iscii`, `iso-ir-153` |
| `x-ISO-2022-CN-CNS` | 2022-CN | `ISO-2022-CN-CNS`, `ISO2022CN_CNS` |
| `x-ISO-2022-CN-GB` | 2022-CN | `ISO-2022-CN-GB`, `ISO2022CN_GB` |
| `x-iso-8859-11` | SB | `iso-8859-11`, `iso8859_11` |
| `x-JIS0208` | DB-ONLY | `JIS0208`, `JIS_C6226-1983`, `JIS_X0208-1983`, `csISO87JISX0208`, `iso-ir-87`, `x0208` |
| `x-JISAutoDetect` | JIS-AUTO | `JISAutoDetect` |
| `x-Johab` | DB | `johab`, `ksc5601-1992`, `ksc5601_1992`, `ms1361` |
| `x-MacArabic` | SB | `MacArabic` |
| `x-MacCentralEurope` | SB | `MacCentralEurope` |
| `x-MacCroatian` | SB | `MacCroatian` |
| `x-MacCyrillic` | SB | `MacCyrillic` |
| `x-MacDingbat` | SB | `MacDingbat` |
| `x-MacGreek` | SB | `MacGreek` |
| `x-MacHebrew` | SB | `MacHebrew` |
| `x-MacIceland` | SB | `MacIceland` |
| `x-MacRoman` | SB | `MacRoman` |
| `x-MacRomania` | SB | `MacRomania` |
| `x-MacSymbol` | SB | `MacSymbol` |
| `x-MacThai` | SB | `MacThai` |
| `x-MacTurkish` | SB | `MacTurkish` |
| `x-MacUkraine` | SB | `MacUkraine` |
| `x-MS932_0213` | SJIS-0213 | `MS932-0213`, `MS932:2004`, `MS932_0213`, `windows-932-0213`, `windows-932:2004` |
| `x-MS950-HKSCS` | HKSCS | `MS950_HKSCS` |
| `x-MS950-HKSCS-XP` | HKSCS | `MS950_HKSCS_XP` |
| `x-mswin-936` | DB | `ms936`, `ms_936` |
| `x-PCK` | DB | `pck` |
| `x-SJIS_0213` | SJIS-0213 | `shift_jis:2004`, `shift_jis_0213:2004`, `sjis-0213`, `sjis:2004`, `sjis_0213`, `sjis_0213:2004` |
| `x-UTF-16LE-BOM` | UTF-16* | `UnicodeLittle` |
| `X-UTF-32BE-BOM` | UTF-32* | `UTF-32BE-BOM`, `UTF_32BE_BOM` |
| `X-UTF-32LE-BOM` | UTF-32* | `UTF-32LE-BOM`, `UTF_32LE_BOM` |
| `x-windows-50220` | 2022-JP | `cp50220`, `ms50220` |
| `x-windows-50221` | 2022-JP | `cp50221`, `ms50221` |
| `x-windows-874` | SB | `ms-874`, `ms874`, `windows-874` |
| `x-windows-949` | DB | `ms949`, `ms_949`, `windows-949`, `windows949` |
| `x-windows-950` | DB | `ms950`, `windows-950` |
| `x-windows-iso2022jp` | 2022-JP | `windows-iso2022jp` |
