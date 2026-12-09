# MIF vectors (`mif.MIFParser`)

806 inputs, `NNNN.bin` with `NNNN.type` (`application/vnd.mif` or
`application/x-maker`), sometimes `NNNN.encoding` (a `Content-Encoding`),
and `NNNN.expected`, the image's result (format: `../README.md`).

`gen_mif_isatab.py` writes this corpus and `../isatab/`:
`python3 -I gen_mif_isatab.py <work>/docs/mif <work>/docs/isatab 300 500`
(deterministic, `random.Random(20261210)`), then `sling.sh extract` on each
directory of at most 300 inputs in the running pinned image.

- `0000`–`0299`: MIF files of versions 1.00 to 2015 and malformed version
  lines, with pages, paragraphs and strings, in UTF-8, Latin-1 or UTF-16LE,
  some with a BOM, CR, LF or CRLF line ends; a fifth carry an HTML
  `<meta charset>` or a near miss (`charset` without `meta`, `meta` without
  `charset`, a `<meta charset>` past the first 8192 bytes); a quarter are
  mutated.
- `0300`–`0305`: MIF with a `<meta charset>` and versions 8.00, 9.00, 2019.
- `0306`–`0805`: the text path. A `<meta charset>` in one of eight forms
  (quotes, `http-equiv`, `<meta/`, spaces around `=`, inside a comment,
  split by a comment, behind an IANA-unsupported name) naming one of 16
  names (canonical, aliases, IANA-unsupported ones, `x-user-defined`,
  unknown ones); integer and other version lines, sometimes after the meta
  line, sometimes past 3000 or 9000 characters; tag lines of every kind the
  extractor tells apart (open, close with and without the tag's name,
  whole tags with backquoted, quoted and `>`-holding values, `PageType`s,
  `U+0085` and `U+2028` in lines, tabs, vertical tabs, stray `>`), nesting
  past `SecureContentHandler`'s depth, BOMs, and bytes flipped in the
  single-byte encodings.

679 throw (`TikaException`: no charset, version below 8 or not digits,
a lost reader mark; and the nesting limit), 127 are `OK`.

Vectors 0806–0925 (`python3 -I gen_mif_isatab.py <mif> <isatab> 300 500 120`,
the last 120) have a first line ending at chars 2000–8200, in UTF-8,
ISO-8859-1 or windows-1251, most over 8192 bytes: whether
`BufferedReader`'s mark survives `readLine` depends on how many chars its
first fill decodes. `extract.jsp` hands Tika a `ByteArrayInputStream`,
whose `available()` answers what remains (a segment binary under 16512
bytes, a data-store binary); `../mif-blocklist.zip` holds the same 120
inputs as `blocklist.jsp` (`extract.jsp` with `available()` answering 0,
as a block-list segment binary does) parsed them, installed as
`/apps/froe/tika/docsblocklist.html.jsp` and called with the
`docsblocklist` selector.

`crates/froe/src/tika/htmlcharset/names.rs` and `iana.rs` come from the
image: `javac -cp <tika-parsers>:<tika-core> -d /tmp/c DumpHtmlCharsets.java
&& java -cp /tmp/c:<tika-parsers>:<tika-core>:<sling commons.log>
DumpHtmlCharsets > htmlcharsets.txt` (`run.sh`, offline), then
`python3 mkhtmlnames.py htmlcharsets.txt names.rs iana.rs` and `rustfmt`.

## Packing

The vectors are stored as `../mif.zip` (deflated, sorted, fixed timestamps:
`python3 -I mkzip.py <dir with the vectors> ../mif.zip`), which `tests/tika_leaf`
reads; only this README and the generators stay loose.
