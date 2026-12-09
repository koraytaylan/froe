# midi vectors

The corpus is `../midi.zip`, for `audio.MidiParser` (`audio/midi`, `application/x-midi`), checked by `tests/tika_midi_tests.rs`.

`GenMidi.java` writes standard MIDI files through `MidiSystem.write`
(types 0 and 1, PPQ and SMPTE divisions, text, lyric, marker and other meta
events in ISO-8859-1), raw hand-built files (running status, sysex, bad
header lengths, unknown file types and frame codes, over-long variable
quantities, short tracks), and random bytes; then 260 seeded mutations of
the valid ones (`Mutate.java`). Seed 20261210.

## Regenerating

The generator is deterministic (a fixed `java.util.Random` seed). It runs
inside the apache/sling:14 image, whose JDK 21.0.10 also wrote the real-format
files:

    javac -d /tmp/c *.java && java -Djava.awt.headless=true -cp /tmp/c GenMidi <out dir>

The archive holds the vectors as flat files, deflated. Each `NNNN.bin` gets
its `NNNN.type` (the `jcr:mimeType` Oak passes). The
`NNNN.expected` files are what the image's Tika 1.28.5 wrote for each input
through the running Sling's `extract.jsp`: a status line (`OK`, or `ERROR`
and the exception class) and the text as UTF-16 code units in hex.
