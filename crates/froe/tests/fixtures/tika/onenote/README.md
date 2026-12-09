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

See `docs/analysis/tika-onenote.md`.
