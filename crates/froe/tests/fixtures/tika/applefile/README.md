# applefile vectors

The corpus for `apple.AppleSingleFileParser` (`application/applefile`), checked by `tests/tika_misc_tests.rs` from `../applefile.zip`.

AppleSingle v2 files with data and resource forks, real names, comments,
dates and Finder info in shuffled entry orders and with gaps, wrong
versions, header mutations, truncations, overlapping entries and oversized
real names.

## Regenerating

The generator is deterministic (seed 20261209) and runs on the host with
Python 3.9 (`python3 gen_applefile.py <out-dir>`). The `.expected` files are what the pinned
image's Tika 1.28.5 (`apache/sling:14`, Temurin 21.0.10) wrote for each
input read as Oak reads a binary: the inputs were placed in the Sling's
`/corpus/misc/applefile` and `../misc/oakextract.jsp` stored each one as a
binary property, parsed it from Oak's blob stream and wrote a status line
(`OK`, or `ERROR` and the exception class) and the text as UTF-16 code
units in hex; `NNNN.type` is the `jcr:mimeType` Oak passes. The vectors
are packed with `python3 ../misc/pack.py <out-dir> ../applefile.zip`.
