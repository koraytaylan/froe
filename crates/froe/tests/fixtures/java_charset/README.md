# JDK charset decoders — tables and vectors

Everything here comes from the JVM of the pinned image
`docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9`
(Eclipse Temurin 21.0.10+7, 173 charsets). See
`docs/analysis/java-charsets.md` for what the port covers.

## Mapping tables (retired)

`charsets.bin`, which `GenerateCharsetTables.java` dumped by reflection, was
deleted with the earlier multi-byte port in WP4b. The decoders now load
probe-generated data (public API only); see
`tests/fixtures/clean-room/wp4a-charsets/vectors.manifest` and
`tests/fixtures/clean-room/wp4b-charsets/vectors.manifest`. The generator
is kept only until the coordinator decides its removal.

## Vectors — `hashes.tsv`, `malformed.tsv`, `roundtrip.tsv`

`GenerateCharsetVectors.java` decodes, with every charset, through
`InputStreamReader` (the reader Tika uses: `StreamDecoder`, 8 KiB buffer,
`REPLACE` on malformed and unmappable input):

- `hashes.tsv` (2249 lines): per charset, every byte, every lead byte
  0x80–0xFF followed by every trail byte, 300 small framed inputs
  (SplitMix64 seeds 1..300), and random inputs of 4000, 9000, 20000 and
  70000 bytes (escape sequences, SS2/SS3, GB18030 four-byte shapes, BOMs,
  NULs), the large ones both with `available()` answering what remains and
  answering 0. Each line holds the UTF-16 length and a SHA-256 prefix.
- `malformed.tsv` (9515 lines): 55 hand-written malformed, truncated and
  boundary inputs per charset, output in full.
- `roundtrip.tsv` (171 lines): 120 code points each charset's encoder can
  encode, encoded by the JDK and decoded back.

```sh
F=$PWD/tests/fixtures/java_charset
timeout 580 podman run --rm --network none --entrypoint java -v $F:/w \
  docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9 \
  /w/GenerateCharsetVectors.java /w/hashes.tsv /w/malformed.tsv /w/roundtrip.tsv
```

The Rust test regenerates the same inputs (`src/java_charset/tests.rs`,
same SplitMix64 and `random`) and compares.
