# CHM vectors (`chm.ChmParser`)

300 inputs, `NNNN.bin` with `NNNN.type` (the three CHM types in turn) and
`NNNN.expected`, the image's result (format: `../README.md`).

`python3 -I gen_chm.py <work>/docs/chm 300` (deterministic,
`random.Random(20261211)`), then `sling.sh extract docs/chm -1 1` in the
running pinned image. The writer lays out ITSF v3 files as HTML Help
Workshop does (header section 0, ITSP, PMGL chunks of 0x200–0x1000 bytes,
sometimes a PMGI chunk, ControlData/LZXC, the reset table, an LZX Content
stream of uncompressed blocks, `.html`/`.htm`/other files in sections 0 and
1, `/#SYSTEM`, `/$FIftiMain`); 35 % are mutated (truncated, header fields,
flipped bytes, broken LZXC or reset table, PMGL free space and next block,
random bytes).

Every input throws, with no text: 250 `NoClassDefFoundError` (the extractor
reads the file, then `new HtmlParser()` needs TagSoup), 41 `TikaException`
and 9 `ChmParsingException` (the extractor rejects the file). A class-path
check (`ChmExtractor` on the files) confirms that the extractor lists the
generated entries and returns section-0 files byte for byte; its LZX
decoder does not return the compressed files' bytes from these streams,
which the image never reaches.

## Packing

The vectors are stored as `../chm.zip` (deflated, sorted, fixed timestamps:
`python3 -I mkzip.py <dir with the vectors> ../chm.zip`), which `tests/tika_leaf`
reads; only this README, the generators and `throwables.txt` stay loose.

## Throwables

`throwables.txt` holds, per vector, the `toString()` of what the pinned
image's `AutoDetectParser` threw (Oak's `tika-config.xml`, the scratch
`OakParse` harness, JDK 21.0.10): `tests/tika_chm_tests.rs` checks froe's
reason against it, up to the identity hash in the one
`Unexpected RuntimeException from …ChmParser@<hash>`.
