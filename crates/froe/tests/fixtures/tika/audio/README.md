# audio vectors

The corpus is `../audio.zip`, for `audio.AudioParser` (`audio/basic`, `audio/vnd.wave`, `audio/x-aiff`), checked by `tests/tika_audio_tests.rs`.

`GenAudio.java` writes WAVE, AIFF, AIFF-C and AU files through
`AudioSystem.write` (every encoding, bit depth and channel count the JDK
accepts), hand-built WAVE files (PCM, IEEE float, `WAVE_FORMAT_EXTENSIBLE`
with channel masks, `LIST`/`fact` chunks), hand-built AIFF and AU headers
(odd lengths, unknown encodings, compression types), MIDI files (which
`SoftMidiAudioFileReader` reads as audio), and random bytes; then 260 seeded
mutations of the valid ones (`Mutate.java`: truncation, overwritten bytes,
flipped bits, inserted bytes, cut ranges). Seed 20261209. The type cycles
through the three media types.

## Regenerating

The generator is deterministic (a fixed `java.util.Random` seed). It runs
inside the apache/sling:14 image, whose JDK 21.0.10 also wrote the real-format
files:

    javac -d /tmp/c *.java && java -Djava.awt.headless=true -cp /tmp/c GenAudio <out dir>

The archive holds the vectors as flat files, deflated. Each `NNNN.bin` gets
its `NNNN.type` (the `jcr:mimeType` Oak passes). The
`NNNN.expected` files are what the image's Tika 1.28.5 wrote for each input
through the running Sling's `extract.jsp`: a status line (`OK`, or `ERROR`
and the exception class) and the text as UTF-16 code units in hex.
