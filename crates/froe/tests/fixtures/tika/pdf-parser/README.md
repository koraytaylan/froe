# PDF parser fixtures

What PDFBox 2.0.35 (the image's, as Tika 1.28.5 runs it) makes of 850
PDFs: `PDDocument.load(stream, "", MemoryUsageSetting.setupMainMemoryOnly())`.
`src/tika/pdf/parser/fixtures.rs` compares froe's loader against them.

- `NNNN.pdf`: the input.
- `NNNN.expected`: either `ERROR <IO|RUNTIME|ERROR> <exception class>`, or `OK`
  followed by:
  - `version`: the raw bits of `COSDocument.getVersion()` in hex;
  - `encrypted` and `permissions` (`getCurrentAccessPermission().getPermissionBytes()`);
  - `trailer`, then `obj <number> <generation>` for every parsed pool
    object, ordered by key.

Values are serialized canonically:

| Object | Form |
| --- | --- |
| reference | `R<number>,<generation>` |
| integer | `i<value>` |
| real | `f<float bits in hex>` |
| name | `/<name>`, `\uXXXX` for anything but printable ASCII and for `\` |
| string | `<hex bytes>` |
| array | `[ ... ]` |
| dictionary | `<< /Key value ... >>` in entry order |
| stream | its dictionary, then `stream <hex of the raw, decrypted bytes>` |

Cases `0000`–`0168` are hand-made. They cover:

- headers;
- `startxref` values;
- xref entries and sections;
- trailers;
- `/Root` variants;
- direct, indirect, wrong and missing stream `/Length`;
- `endstream`/`endobj` variants;
- object syntax corners;
- incremental updates and `/Prev` loops;
- object streams, xref streams (`/W`, `/Index`) and hybrid files;
- truncations;
- garbage before and after;
- files without an xref (rebuilt trailer, page tree repair);
- PDFBox-written files, plain and encrypted (RC4 40 and 128, AES 128 and
  256, empty user password).

Cases `0169`–`0528` are byte mutations of seven base files, from a fixed
seed.

Cases `0529`–`0573` reach the repair paths whose outcome depends on Java's
data structures and object identity, and `0574`–`0813` mutate them:

- brute-force trailer candidates (catalogs and infos) whose
  `COSObjectKey`s share a hash bin large enough to be treeified, and
  same-number catalogs whose comparison is not transitive;
- xref rows pointing at other objects, which `validateXrefOffsets`
  corrects in `HashMap` iteration order;
- several object streams found by the brute-force search;
- page trees with shared objects (self kids, shared `/Kids` arrays,
  the catalog as its own pages root, direct kids compared by `equals`);
- bare `R` values, with and without a `0 0 obj`;
- object-stream offsets that skip past the end (an `EOFException`), or
  beyond the image's heap (an `OutOfMemoryError`, `ERROR ERROR`).

Cases `0814`–`0819` list an object-stream entry whose body is `endobj`
(Java `null`): each reference to it reads the stream again, replacing the
catalog `initialParse` holds; `0820`–`0849` mutate them.

Only cases `0000`–`0162` and `0529` onwards regenerate byte for byte: the
PDFBox-written files carry the time and random IDs, and the mutations of
them follow. New cases are appended.

`hashmap.txt` records `java.util.HashMap` iteration orders (JDK 21) of
`Long` and `COSObjectKey` keys after random puts, removes, `putAll` and
`clear` (`GenPdfParser hashmap`), and `reals.txt` the `COSFloat` float
bits, double bits and `longValue` of hand-picked and random tokens, or
`IO` (`GenPdfParser reals`).

To regenerate, compile `../generator/GenPdfParser.java` against the image's
classpath and run `GenPdfParser generate <dir>`, then `GenPdfParser dump <dir>`.

## Packed

Every file named here but this README is checked in packed, as
`../pdf-parser.pack.zip` (see "Packed directories" in `../README.md`): a
deflated zip holding the stored zip `pdf-parser.zip` of the files, byte for
byte, which the tests read with froe's `ZipInputStream` port. After
regenerating the files here as above, run `python3
../generator/pack_fixtures.py pack pdf-parser` from `tests/fixtures/tika`
(then `verify pdf-parser`) and delete them, keeping this README; `expand
pdf-parser` writes them back.
