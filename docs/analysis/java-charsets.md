# JDK charset decoders as the image's JVM runs them

What `java.io.InputStreamReader` produces for any byte sequence in any of
the 173 charsets of the pinned image's JVM, reproduced in
`crates/froe/src/java_charset/`. Oak's text extraction
([`tika-text.md`](tika-text.md)) decodes a binary with whatever charset an
HTML `meta` names, so every charset Java can name is reachable.

## Provenance

- JVM: Eclipse Temurin 21.0.10+7 in
  `docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9`
  (`Charset.availableCharsets()`: 173 charsets, `java.base` and
  `jdk.charsets`).
- Logic: OpenJDK `jdk-21.0.10+7` sources — `sun.nio.cs.StreamDecoder`,
  `java.nio.charset.CharsetDecoder.decode` (`REPLACE`),
  `java.io.BufferedReader`, and the decoder classes: `SingleByte`,
  `DoubleByte` (plain, `DBCS_ONLY`, `EUC_SIM`, `EBCDIC` shift states),
  `UTF_8`, `CESU_8`, `UnicodeDecoder` (UTF-16 family), `UTF_32Coder`,
  `EUC_JP`, `EUC_TW`, `HKSCS`, `GB18030`, `ISO2022_JP` (and `-2`,
  `MSISO2022JP`, `x-windows-50220/50221`), `ISO2022_CN`, `ISO2022_KR`,
  `SJIS_0213` / `MS932_0213`, `JISAutoDetect`, `ISCII91`, `IBM964`,
  `IBM33722`, `IBM29626C`, `US_ASCII`, `ISO_8859_1`.
- Data: every table those classes index, dumped by reflection from the
  live decoders (`tests/fixtures/java_charset/GenerateCharsetTables.java`
  → `src/java_charset/data/charsets.bin`, 1.0 MB, 2013 records).
  Generated, not hand-copied, so it is the image's data whatever the JDK
  build changed.

## What is reproduced

- Each decoder's `decodeArrayLoop`, its `CoderResult`s (underflow,
  overflow, malformed/unmappable with the decoder's own length) and its
  state between calls (shift states, pending surrogates, BOM handling,
  `JISAutoDetect`'s guess per buffer).
- `CharsetDecoder.decode` with `REPLACE`: each error replaced by
  `U+FFFD` (all 173 decoders' replacement) and skipped by its length.
- `StreamDecoder`'s 8 KiB byte buffer and its `available()`-driven reads
  (`Availability::Remaining` / `Zero`), since decoders like
  `JISAutoDetect` and EBCDIC shift handling answer differently depending
  on where the input is cut; `BufferedReader`'s fill, `read`, `mark`.
- Output is UTF-16 code units (`Vec<u16>`), unpaired surrogates included.

## Verification

`cargo test -p froe --lib java_charset` against vectors made by
`GenerateCharsetVectors.java` in the image's JVM
(`tests/fixtures/java_charset/README.md`): per charset every single byte,
every lead byte 0x80–0xFF with every trail byte, 300 framed small inputs,
random inputs of 4000–70 000 bytes under both availabilities (2249 hash
lines), 55 malformed/truncated inputs each in full (9515 lines), and
round-trips of 120 encodable code points (171 lines). All pass. A
deliberately wrong error length in one decoder fails 11 vectors.

## Limits

- Decoding only; no encoders.
- Only the decoders `InputStreamReader` reaches over heap buffers
  (`decodeArrayLoop`); the direct-buffer loops are equivalent by
  construction in the JDK and not ported.
- `Charset::for_name` resolves names and aliases case-insensitively as
  `Charset.forName` does for the image's providers; there is no
  third-party charset provider in the image.
