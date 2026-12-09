# flv vectors

The corpus is `../flv.zip`, for `video.FLVParser` (`video/x-flv`), checked by `tests/tika_flv_tests.rs`.

`GenFlv.java` writes FLV files with audio, video and script-data tags
whose `onMetaData` values are numbers, booleans, strings, dates, objects,
ECMA and strict arrays and the other AMF0 type markers, nested up to three
deep, with keys drawn from a small set (so some repeat), plus bad headers
and random bytes; then 230 seeded mutations of the valid
ones (`Mutate.java`). Seed 20261211.

## Regenerating

The generator is deterministic (a fixed `java.util.Random` seed). It runs
inside the apache/sling:14 image, whose JDK 21.0.10 also wrote the real-format
files:

    javac -d /tmp/c *.java && java -Djava.awt.headless=true -cp /tmp/c GenFlv <out dir>

The archive holds the vectors as flat files, deflated. Each `NNNN.bin` gets
its `NNNN.type` (the `jcr:mimeType` Oak passes). The
`NNNN.expected` files are what the image's Tika 1.28.5 wrote for each input
through the running Sling's `extract.jsp`: a status line (`OK`, or `ERROR`
and the exception class) and the text as UTF-16 code units in hex.
