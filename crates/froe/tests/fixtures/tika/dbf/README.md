# dbf vectors

The corpus for `dbf.DBFParser` (`application/x-dbf`), checked by `tests/tika_misc_tests.rs` from `../dbf.zip`.

dBASE/FoxPro tables of every version byte and column type `DBFReader`
knows, with at most 20 bytes of character data in the first ten rows (more
makes the parser load ICU4J, absent from the image: `NoClassDefFoundError`,
which the `detect` vectors show), plus mutations and truncations. The
`Last-Modified` metadata depends on the year the image ran; only the text is
compared.

## Regenerating

The generator is deterministic (seed 20261209) and runs on the host with
Python 3.9 (`python3 gen_dbf.py <out-dir>`). The `.expected` files are what the pinned
image's Tika 1.28.5 (`apache/sling:14`, Temurin 21.0.10) wrote for each
input read as Oak reads a binary: the inputs were placed in the Sling's
`/corpus/misc/dbf` and `../misc/oakextract.jsp` stored each one as a
binary property, parsed it from Oak's blob stream and wrote a status line
(`OK`, or `ERROR` and the exception class) and the text as UTF-16 code
units in hex; `NNNN.type` is the `jcr:mimeType` Oak passes. The vectors
are packed with `python3 ../misc/pack.py <out-dir> ../dbf.zip table=2`; the archive thins some kinds to every n-th vector (`table=2`) to keep the fixtures small.
