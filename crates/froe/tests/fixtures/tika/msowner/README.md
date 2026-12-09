# msowner vectors

The corpus for `microsoft.MSOwnerFileParser` (`application/x-ms-owner`), checked by `tests/tika_misc_tests.rs` from `../msowner.zip`.

Valid owner files (ASCII and UTF-16LE names of every length), lengths that
run past the input, negative length bytes, mismatched repeats, truncations
and random bytes.

## Regenerating

The generator is deterministic (seed 20261209) and runs on the host with
Python 3.9 (`python3 gen_msowner.py <out-dir>`). The `.expected` files are what the pinned
image's Tika 1.28.5 (`apache/sling:14`, Temurin 21.0.10) wrote for each
input read as Oak reads a binary: the inputs were placed in the Sling's
`/corpus/misc/msowner` and `../misc/oakextract.jsp` stored each one as a
binary property, parsed it from Oak's blob stream and wrote a status line
(`OK`, or `ERROR` and the exception class) and the text as UTF-16 code
units in hex; `NNNN.type` is the `jcr:mimeType` Oak passes. The vectors
are packed with `python3 ../misc/pack.py <out-dir> ../msowner.zip`.
