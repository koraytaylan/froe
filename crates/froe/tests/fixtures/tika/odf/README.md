# `odf.OpenDocumentParser` vectors

Checked by `crates/froe/tests/tika_odf_tests.rs` (and the other zip-based
document corpora, `../flatodf`, `../idml`, `../xlz`, come from the same
generator). Expected results: the running Sling of the pinned image
(`extract.jsp`, see `../README.md`), never a class-path run.

- `odf-NNNN` (1200 generated): `gen_zipdocs.py` (seed 20261211). All 17 OpenDocument
  types plus `application/vnd.sun.xml.writer` (OpenOffice 1.x namespaces);
  LibreOffice's entry order or shuffled ones; `mimetype`, `styles.xml`
  (headers, footers, styles), `content.xml` (paragraphs, headings with
  odd outline levels, spans with text styles and odd font weights, lists,
  tables with covered and repeated cells, notes, annotations, links,
  frames, images, binary data, `text:s`/`tab`/`line-break`, tables of
  contents, sections, MathML formulas), `meta.xml` (every field
  `OpenDocumentMetaParser` reads, duplicates, empty values, `rdf:Bag`,
  user-defined fields, statistics) before or after the content,
  manifests (some with `encryption-data`), thumbnails, pictures, macros,
  embedded objects; malformed XML; archive variations from its own zip
  writer (stored/deflated, data descriptors, wrong CRCs and sizes,
  corrupt deflate data, encrypted flag, unknown methods, truncation,
  malformed names, ZIP64 extras); a few empty or non-zip inputs.
- `pic-NNNN` (400 generated, seed 20261216): small documents whose
  `Pictures/` (and `Thumbnails/`, `x/Pictures/`) entries go through the
  default detector and the parser it selects: SVG (declarations,
  metadata, text, truncated, repeated), other XML roots, text, HTML, PDF,
  image and other magics, random bytes and empty entries, under names
  with matching, misleading or no extensions; stored or deflated, and
  sometimes in an archive broken as above.
- `probe-pNN-*` (9): hand-built with Python's `zipfile` to settle single
  questions (metadata before/after content, PNG/JPEG/GIF/SVG/zip
  pictures, thumbnails, metadata only); the archives are self-describing.

Regenerate:

    python3 -I gen_zipdocs.py OUT    # writes OUT/{odf,flatodf,idml,xlz}/*.bin,*.type
    # then, per directory of at most 400 inputs under work/zipdocs/:
    sling.sh extract zipdocs/<dir> -1 0

## Kept vectors

The generated corpora are thinned to keep the repository small. Per
directory, every `probe-*`, two vectors per distinct first line of
`.expected` (its status) and a seeded (20261217) sample proportional to
each name family are kept, then any vector that alone reached a line of
the port under `cargo llvm-cov` is added back. Kept: `odf.zip` 522 (385
`odf`, 128 `pic`, 9 `probe`), `flatodf.zip` 200, `idml.zip` 220 (3
`probe`), `xlz.zip` 300 (2 `probe`). Each archive is a deflated zip of the
flat `NAME.bin`/`.type`/`.expected` files, read with froe's own
`ZipInputStream` port; line coverage of `tika::{zip,odf,flatodf,idml,
xlz,mime}` equals that of the full corpora.

`ZIPDOCS_BIG=1` adds three archives whose text passes a million
characters (`SecureContentHandler`'s ratio); froe agreed on them, but
their 4 MB `.expected` files are not kept.
