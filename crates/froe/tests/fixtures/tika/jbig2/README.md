# jbig2 vectors

The corpus is `../jbig2.zip`, for `image.ImageParser` for `image/x-jbig2`, checked by `tests/tika_jbig2_tests.rs`.

`GenJbig2.java` writes 40 inputs of random bytes, every other one starting
with the JBIG2 file signature. The image's JDK has no ImageIO reader for
the type, so the output is the head alone whatever the content. Seed
20261213.

## Regenerating

The generator is deterministic (a fixed `java.util.Random` seed). It runs
inside the apache/sling:14 image, whose JDK 21.0.10 also wrote the real-format
files:

    javac -d /tmp/c *.java && java -Djava.awt.headless=true -cp /tmp/c GenJbig2 <out dir>

The archive holds the vectors as flat files, deflated. Each `NNNN.bin` gets
its `NNNN.type` (the `jcr:mimeType` Oak passes). The
`NNNN.expected` files are what the image's Tika 1.28.5 wrote for each input
through the running Sling's `extract.jsp`: a status line (`OK`, or `ERROR`
and the exception class) and the text as UTF-16 code units in hex.
