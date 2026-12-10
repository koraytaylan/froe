## `files/`: what an XML system identifier reads

The hyphenation grammar's XML reader (`PatternParser`'s SAX parser) opens
the external DTDs and entities a grammar names with
`new URL(expanded system identifier).openStream()`. For a `file:` URL that
is `FileURLConnection`: a directory gives its listing, sorted with the
default locale's collator (`en_US`), each name followed by `\n`; a file
gives its bytes; anything else fails with `FileNotFoundException`
(`(No such file or directory)`, `(Permission denied)`,
`(Not a directory)`). Relative identifiers expand against the Sling
process's `user.dir`, `/opt/sling`, and relative paths open from it.

`image::open_url_file` answers those reads from the two files under `files/`.

### Origin

Extracted from the pinned image by `ImageFiles.java` (fixture directory),
run by `run.sh` as the Sling process runs: uid 999, gid 999, no further
groups, working directory `/opt/sling`, in a fresh offline container.
The reducer `image_files.py` turns its output into these files:

```sh
python3 crates/froe/tests/fixtures/lucene-custom-analysis/image_files.py \
  <ImageFiles output> crates/froe/src/index/lucene/analysis/custom/data/image/files
```

### `files/listing.txt`

One entry per line, sorted by path, the path front-coded against the
previous line:

```text
<shared prefix length> <suffix> <d|f|l> <mode octal> <uid> <gid> <size | -> target> [<carried>] [!<offset>:<bits hex>]
```

- Directories hold no size. Their children follow from the listing.
- Links hold their target.
- Files hold their size and, when the Sling user may read them, how many
  of their first bytes `contents.bin` carries, in line order.
- `!offset:bits` marks the first four-byte UTF-8 sequence past the
  carried ones whose bits `UTF8Reader` rejects as soon as its read meets
  them (a value past U+10FFFF): its offset and the bits it reports. Where
  the reads before it fail depends on it.

The listing has 1,337 entries, those of the JDK and the bundles and the
four directories above them. 52 KB.

### `files/contents.bin`

The carried bytes, 4,100,395 bytes in all: each readable file of the JDK
and the bundles up to where a UTF-8 scan of it must stop (its first
malformed sequence or character XML forbids, plus a margin for the reads
under way), a file with markup (`<` or `&`) up to that stop whole, as
`ImageFiles` carried it: 121 of the 507 files whole, the other 386
(binaries and archives, mostly) up to that point.

No parse reads past the carried bytes: what a grammar can make of a
partly carried file is fixed by the file, which holds no markup before its
stop (`custom::filters::compound::hyphenation::xml::sweep`).

The files are the image's own: the Temurin JDK (GPLv2 with the Classpath
Exception) and the Apache Sling and Oak bundles (Apache-2.0).

### What is refused

Every path outside `/opt/java/openjdk` and `/opt/sling/artifacts` is the
deployment's file system, and the port refuses it by path. The directories
above the two trees (`/`, `/opt`, `/opt/java`, `/opt/sling`) may be
walked through, not read.
