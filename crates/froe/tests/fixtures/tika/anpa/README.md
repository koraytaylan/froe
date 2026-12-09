# anpa vectors

The corpus for `iptc.IptcAnpaParser` (`text/vnd.iptc.anpa`), checked by `tests/tika_misc_tests.rs` from `../anpa.zip`.

ANPA-1312 messages in the AP, Reuters, NYT and Bloomberg dialects the parser
recognises (headers, keywords, metadata lines, bodies with quotes and the
RTR caret quirk, footers), plus truncations and mutations. Vector 0000
names Reuters, so the parser instance's remembered format is Reuters from
then on: `tika_misc_tests.rs` checks both the fresh-instance answer
(refusing when the remembered format would matter) and the corpus order.
Vectors 0414–0429 are 16511 to 70000 bytes: from 16512 bytes Oak's
segment store keeps a binary as a block list whose stream answers
`available()` with 0, so every section is empty; the same 16 parsed from a
`ByteArrayInputStream` (what a data-store binary presents) are
`../anpa-datastore.zip` (see `../misc/README.md`).

## Regenerating

The generator is deterministic (seed 20261209) and runs on the host with
Python 3.9 (`python3 gen_anpa.py <out-dir>`). The `.expected` files are what the pinned
image's Tika 1.28.5 (`apache/sling:14`, Temurin 21.0.10) wrote for each
input read as Oak reads a binary: the inputs were placed in the Sling's
`/corpus/misc/anpa` and `../misc/oakextract.jsp` stored each one as a
binary property, parsed it from Oak's blob stream and wrote a status line
(`OK`, or `ERROR` and the exception class) and the text as UTF-16 code
units in hex; `NNNN.type` is the `jcr:mimeType` Oak passes. The vectors
are packed with `python3 ../misc/pack.py <out-dir> ../anpa.zip`.
