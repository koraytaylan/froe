# ttf vectors

The corpus for `font.TrueTypeParser` (`application/x-font-ttf`), checked by `tests/tika_misc_tests.rs` from `../ttf.zip`.

The image's DejaVu fonts (`/usr/share/fonts/truetype/dejavu`): the two
smallest whole, and every font rebuilt without outlines (empty `glyf`, zero
`loca`) at its own and at 300 glyphs; synthetic fonts exercising each
table fontbox 2.0.35's `TTFParser` reads (name encodings and bad offsets,
`post` formats, `cmap` formats 0–14, `kern`, `GSUB`, vertical tables,
`VORG`, `DSIG`, `CFF `, unknown and missing tables); then seeded byte
mutations, truncations, directory bit flips and a duplicated tag.

## Regenerating

The generator is deterministic (seed 20261209) and runs on the host with
Python 3.9 (`python3 gen_ttf.py <dejavu-dir> <out-dir>`). The `.expected` files are what the pinned
image's Tika 1.28.5 (`apache/sling:14`, Temurin 21.0.10) wrote for each
input read as Oak reads a binary: the inputs were placed in the Sling's
`/corpus/misc/ttf` and `../misc/oakextract.jsp` stored each one as a
binary property, parsed it from Oak's blob stream and wrote a status line
(`OK`, or `ERROR` and the exception class) and the text as UTF-16 code
units in hex; `NNNN.type` is the `jcr:mimeType` Oak passes. The vectors
are packed with `python3 ../misc/pack.py <out-dir> ../ttf.zip dejavu=2 reduced=4 dir=2`; the archive thins some kinds to every n-th vector (`dejavu=2 reduced=4 dir=2`) to keep the fixtures small.
