# misc tooling

Shared by the corpora of `tests/tika_misc_tests.rs` (`msowner`, `anpa`,
`anpa-datastore`, `afm`, `dbf`, `mbox`, `applefile`, `class`, `ttf`).

* `oakextract.jsp` — `generator/extract.jsp` reading each input as Oak
  does: the bytes are stored as a binary property under
  `/content/froemiscblobs` in the running Sling, and the image's Tika
  parses `new CountingInputStream(new LazyInputStream(binary stream))`,
  the stream oak-search's `FulltextBinaryTextExtractor` builds around
  `blob::getNewStream` (a `SegmentStream`: `available()` is the remaining
  bytes below 16512 bytes and 0 from there). Installed as the script of a
  resource type and called with `?dir=/corpus/misc/<corpus>&limit=-1`.
* `pack.py` — packs a vector directory into `<corpus>.zip` (deflated,
  sorted, fixed timestamps), optionally thinning kinds to every n-th
  vector.

`anpa-datastore.zip` holds the 16 ANPA vectors of 16511 bytes and more
(`anpa` 0414–0429) as `generator/extract.jsp` parses them, from a
`ByteArrayInputStream` — what a data-store binary presents
(`available()` the remaining bytes).
