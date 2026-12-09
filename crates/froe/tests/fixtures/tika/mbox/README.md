# mbox vectors

The corpus for `mbox.MboxParser` (`application/mbox`), checked by `tests/tika_misc_tests.rs` from `../mbox.zip`.

Mailboxes of one to forty messages, `From ` line quirks, LF/CR/CRLF line
ends, continuation headers, and bodies with and without `<meta charset>`
tags (the only way the embedded `message/rfc822` text parse finds a
charset in the image), plus mutations and truncations. The charset table
`src/tika/mbox/names.rs` came from `All.java` (in this directory), run in
the image: `javac -cp tika-core-1.28.5.jar All.java && java -cp
tika-core-1.28.5.jar:. All` (every name and alias of every JDK charset,
lower-cased, with `CharsetUtils.forName`'s answer).

## Regenerating

The generator is deterministic (seed 20261209) and runs on the host with
Python 3.9 (`python3 gen_mbox.py <out-dir>`). The `.expected` files are what the pinned
image's Tika 1.28.5 (`apache/sling:14`, Temurin 21.0.10) wrote for each
input read as Oak reads a binary: the inputs were placed in the Sling's
`/corpus/misc/mbox` and `../misc/oakextract.jsp` stored each one as a
binary property, parsed it from Oak's blob stream and wrote a status line
(`OK`, or `ERROR` and the exception class) and the text as UTF-16 code
units in hex; `NNNN.type` is the `jcr:mimeType` Oak passes. The vectors
are packed with `python3 ../misc/pack.py <out-dir> ../mbox.zip mbox=2`; the archive thins some kinds to every n-th vector (`mbox=2`) to keep the fixtures small.
