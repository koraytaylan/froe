# afm vectors

The corpus for `font.AdobeFontMetricParser` (`application/x-font-adobe-metric`), checked by `tests/tika_misc_tests.rs` from `../afm.zip`.

The 14 standard AFM files from the image's `pdfbox-2.0.35.jar`, synthetic
metrics files exercising every keyword fontbox's `AFMParser` reads (comments
with `Creation Date`, char metrics, kerning, composites), and seeded
mutations of both.

## Regenerating

The generator is deterministic (seed 20261209) and runs on the host with
Python 3.9 (`python3 gen_afm.py <pdfbox-2.0.35.jar> <out-dir>`). The `.expected` files are what the pinned
image's Tika 1.28.5 (`apache/sling:14`, Temurin 21.0.10) wrote for each
input read as Oak reads a binary: the inputs were placed in the Sling's
`/corpus/misc/afm` and `../misc/oakextract.jsp` stored each one as a
binary property, parsed it from Oak's blob stream and wrote a status line
(`OK`, or `ERROR` and the exception class) and the text as UTF-16 code
units in hex; `NNNN.type` is the `jcr:mimeType` Oak passes. The vectors
are packed with `python3 ../misc/pack.py <out-dir> ../afm.zip std=2 synth=2`; the archive thins some kinds to every n-th vector (`std=2 synth=2`) to keep the fixtures small.
