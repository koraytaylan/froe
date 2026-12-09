# WordPerfect vectors (`wordperfect.WordPerfectParser`)

800 inputs, `NNNN.bin` with `NNNN.type` (one of the three
`application/vnd.wordperfect; version=…` types, in turn) and `NNNN.expected`,
the image's result (format: `../README.md`). 590 parse, 210 throw
(`UnsupportedFormatException` 55, `EncryptedDocumentException` 30, and
`TikaException` 125 — an `EOFException` in the prefix, the skip to the
document area or a function, wrapped by `CompositeParser`).

## How they were generated

1. `python3 -I gen_wordperfect.py <work>/docs/wordperfect/all 800`
   (deterministic, `random.Random(20261209)`), split into two directories
   of 400: WordPerfect 5.x and 6+ documents built field by field as
   `WPPrefixAreaExtractor` and the WP5/WP6 document-area extractors read them
   (prefix area, 6+ index header with the file size, text, controls,
   extended characters of every character set and out-of-range values,
   fixed- and variable-length functions, undo groups, page-number pairs,
   one-paragraph documents past the 4096-character flush), a third of them
   mutated (truncated, bytes flipped, other major versions, encrypted,
   document-area pointers past the end or negative, garbage tails, random
   bytes).
2. `sling.sh extract docs/wordperfect/p1 -1 1` (and `p2`) in the running
   pinned image (`extract.jsp`, see `../README.md`).

`charsets.rs` (`crates/froe/src/tika/wordperfect/`) comes from the image's
classes: `javac -d /tmp/c DumpWpCharsets.java && java -cp
/tmp/c:<tika-parsers>:<tika-core>:<sling commons.log> DumpWpCharsets >
wptables.txt` (run with `run.sh`, offline), then
`python3 mktables.py wptables.txt charsets.rs` and `rustfmt`.

## Packing

The vectors are stored as `../wordperfect.zip` (deflated, sorted, fixed timestamps:
`python3 -I mkzip.py <dir with the vectors> ../wordperfect.zip`), which `tests/tika_leaf`
reads; only this README and the generators stay loose.
