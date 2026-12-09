# Default-detector vectors

`../mime.zip` holds `NAME.bin` and `NAME.expected` pairs, checked by
`crates/froe/tests/tika_mime_tests.rs` against `froe::tika::mime::detect`.

- `NAME.bin`: the `resourceName` on the first line (empty for none), a
  newline, then the content.
- `NAME.expected`: the type the running image's
  `TikaConfig.getDefaultConfig().getDetector()` gives a
  `TikaInputStream` of the content with that `resourceName` set (and no
  `Content-Type`), as `MediaType.toString` writes it. The probe page
  that recorded them (`detect.jsp`, run inside the pinned Sling image by
  the harness of `../README.md`) does exactly that.

`gen_mime.py` (seed 20261215) draws the inputs from the image's own
`tika-mimetypes.xml`: content built to satisfy a random clause of a random
magic, XML with the registry's root elements (declarations, prefixes,
truncation, malformed bytes), HTML, text in several alphabets and random
bytes, under names with every kind of glob, upper-case extensions and the
URI forms `MimeTypes.detect` treats specially (escapes, query, fragment,
`http:` schemes, opaque URIs, illegal characters). It generated 1600
inputs; the archive keeps 525: one per distinct detected type, a seeded
sample of 120 others, and the two that alone reached a line of the port
(an HTML magic under an XML match, a URI fragment).

The archive is a deflated zip of the flat files, read with froe's own
`ZipInputStream` port.
