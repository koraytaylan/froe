# `java.util.zip` vectors

Recorded in the pinned image's JVM (Temurin 21.0.10, bundled zlib 1.3.1)
and replayed by `crates/froe/src/tika/zip/tests.rs`. The four files are
kept in the deflated `../zip.zip`, which the tests read with the port
itself.

- `inflate-bases.bin`, `inflate-cases.txt` — `GenInflate.java` (seed
  20261209): 120 streams the image's `Deflater` writes (raw and
  zlib-wrapped, every level and strategy, flushes, preset dictionaries,
  trailing bytes, plus a zlib header naming an unknown method) and cases that truncate or corrupt them. Each case
  drives `Inflater.inflate` with fixed input and output chunk sizes and
  records the trace of every call (bytes produced, `getRemaining`, and for
  a `DataFormatException` the counters after it) with the output's CRC.
- `zip-archives.bin`, `zip-cases.txt` — `GenZip.java` (seed 20261210): 180
  archives written with `ZipOutputStream` and by hand (stored and deflated
  entries, data descriptors with and without signature, ZIP64 extras,
  UTF-8 and malformed names, encrypted flag, unknown methods, wrong CRCs
  and sizes, truncation), each read with `ZipInputStream` in varied read
  sizes; the record is every entry name and method, the data's CRC and
  length, and the exception class and message that ended the reads.

Regenerate (offline, image by digest):

    podman run --rm --network none -v "$PWD":/w --entrypoint sh \
      docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9 \
      -c 'cd /w && javac -d /tmp/c GenInflate.java GenZip.java && \
          java -cp /tmp/c GenInflate /w 120 && java -cp /tmp/c GenZip /w 180'
