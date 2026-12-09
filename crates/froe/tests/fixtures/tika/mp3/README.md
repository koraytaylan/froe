# mp3 vectors

The corpus is `../mp3.zip`, for `mp3.Mp3Parser` (`audio/mpeg`), checked by `tests/tika_mp3_tests.rs`.

`GenMp3.java` writes files with ID3 v2.2, v2.3 and v2.4 tags (every
text encoding, comments, genres by number and name, track and disc numbers,
extended headers, several tags in a row), ID3 v1 tags, Lyrics3 v2 blocks,
bodies with and without a valid MPEG audio frame header, and random bytes;
then 320 seeded mutations of the valid ones (`Mutate.java`). Seed 20261212.

## Regenerating

The generator is deterministic (a fixed `java.util.Random` seed). It runs
inside the apache/sling:14 image, whose JDK 21.0.10 also wrote the real-format
files:

    javac -d /tmp/c *.java && java -Djava.awt.headless=true -cp /tmp/c GenMp3 <out dir>

The archive holds the vectors as flat files, deflated. Each `NNNN.bin` gets
its `NNNN.type` (the `jcr:mimeType` Oak passes). The
`NNNN.expected` files are what the image's Tika 1.28.5 wrote for each input
through the running Sling's `extract.jsp`: a status line (`OK`, or `ERROR`
and the exception class) and the text as UTF-16 code units in hex.
