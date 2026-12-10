# OneNote vectors (`microsoft.onenote.OneNoteParser`)

The corpus, `../onenote.zip`, is a deflated zip of 480 inputs (`zip -9 -X`). Each is `NAME.bin`, with `NAME.type` (`application/onenote; format=one`) and `NAME.expected`, the image's result (format: `../README.md`).

`gen_onenote.py` writes the whole corpus deterministically, using its own fixed `random.Random` seeds:

    python3 -I gen_onenote.py <work>/onenote/all

The inputs were then split into directories of at most 200 and passed through `sling.sh extract onenote/<dir> -1 1` in the running pinned image.

| Names | What |
|---|---|
| `s000`–`s139` | [MS-ONESTORE] 2010 sections (see below) |
| `m000`–`m239` | truncations, byte and `int` overwrites, deletions and duplications of the sections |
| `a000`–`a089` | alternative-packaging (FSSHTTPB) files: defined, undefined and compound packaging headers, with ASCII, UTF-16LE and Latin-1 strings |
| `e000`–`e009` | edge cases (see below) |

Each section contains:

- the header;
- the root list, with the object space manifest;
- revision manifests with one to three revisions and global ID tables;
- object groups declaring pages, titles, outlines, rich text in both encodings, hyperlinks, authors, timestamps, property arrays and nested sets, images, `<ifndf>` file data, and file data stores with embedded data.

The edge cases are:

- `e000`: a legacy file version without the alternative-packaging GUID;
- `e001`: 295 bytes;
- `e002`: only the 1024-byte header;
- `e003`: one byte;
- `e004`: a 1 MB dump whose strings straddle the 1,000,000-byte buffer boundary;
- `e005`: garbage;
- `e006` and `e007`: self-referencing objects, without text and with text;
- `e008`: file data that runs past the end of the file;
- `e009`: file data larger than the file.

The image's results:

| Status | Count |
|---|---|
| `OK` | 253 |
| `ERROR TikaException` | 189 |
| `ERROR NoClassDefFoundError` | 35 (alternative packaging; POI is absent) |
| `ERROR StackOverflowError` | 2 (`e006`, `e007`) |
| `ERROR TikaMemoryLimitException` | 1 (`e009`) |

froe refuses one input, `e007`: under a write limit, whether the image hits the limit or overflows its stack first depends on its thread stack.

## Shared subtrees

`../onenote-dag.zip` holds sections whose outline elements each refer to the next one twice, so the walk revisits the innermost object 2^depth times. `gen_dag.py` writes them (`python3 -I gen_dag.py <this directory> <out> 10,14`, then `a14`, `t14`, `a10`, `m10`, `t10` kept): `aNN` ends in an author with `AuthorMostRecent` flags on every level, `mNN` also has text two levels up, `tNN` ends in rich text. The expected results come from `Probe.java` (the leaf parser over a `ByteArrayInputStream`, with the four `X-Parsed-By` values the dispatch adds); `t14`'s, whose text passes 1 000 000 characters at more than 100 per input byte, from `AutoDetectParser`, whose `SecureContentHandler` throws `Zip bomb detected!` there (its head shifted by the two `X-Parsed-By` values `AutoDetectParser` itself adds, as checked on `t10`). Tika takes 70 s for `a10` and 440 s for `a16`; froe walks a shared subtree once when that walk wrote nothing.

See `docs/analysis/tika-onenote.md`.
