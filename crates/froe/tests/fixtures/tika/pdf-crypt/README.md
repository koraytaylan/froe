# PDF decryption vectors

What `PDFBox` 2.0.35's standard security handler, as the pinned image
(`apache/sling:14`, Temurin 21) runs it, makes of encrypted PDFs opened
with the password `""` (Tika 1.28.5's default). `tika::pdf::crypt`'s tests
(`crates/froe/src/tika/pdf/crypt/tests.rs`) replay every line.

## Files

- `<name>.pdf` — documents `PDFBox` wrote with `PDDocument.protect`
  (`StandardProtectionPolicy`): RC4 40-bit revision 2 and 3, RC4 128-bit,
  AES-128 (`AESV2`), AES-256 (`AESV3`, revision 6), owner and user
  password both empty (RC4 and AES-256), and a user password `secret`
  (AES-128 and AES-256, which `""` cannot open). Each has an annotation,
  an Info dictionary, a page content stream and an XMP metadata stream.
- `<name>.vectors` — the document's `/Encrypt` dictionary and `/ID` as
  stored, the handler `PDDocument.load(bytes, "")` prepared (or the
  exception), then every indirect object but `/Encrypt`: as stored in the
  file and as `PDFBox` holds it after decryption.
- `handlers.txt` — 1519 cases: the documents' dictionaries and crafted
  ones (`AESV2` and a `/V2` crypt filter with `/EncryptMetadata false`,
  RC4 64- and 96-bit keys, an empty owner password with a user password
  for revisions 3 and 6, hand-built revision 5), then 1500 random
  mutations of them (`/V`, `/R`, `/Length` incl. reals and values past
  `int`, `/O` `/U` `/OE` `/UE` `/Perms` truncated, extended, flipped or of
  the wrong type, `/CF` `/CFM` `/StmF` `/StrF` `/EncryptMetadata`
  `/Filter` variants, removed keys, odd `/ID` arrays). Each case gives
  what `new PDEncryption(dict)`, `getSecurityHandler()` and
  `prepareForDecryption(encryption, id, StandardDecryptionMaterial(""))`
  produce — with `COSParser.prepareDecryption`'s wrapping of runtime
  exceptions — and, for a prepared handler, strings
  (`SecurityHandler.decrypt`), nested objects (signature dictionaries,
  `/CF` dictionaries) and streams (`decryptStream`, `/Type /Metadata`,
  `/XRef`, unencrypted `<?xpacket ` metadata), valid ciphertext and
  random bytes of every awkward length, before and after.

## Notation

One object per token run, tokens separated by spaces: `n` null, `t`/`f`,
`i<long>`, `r<float bits, 8 hex digits>`, `/<UTF-8 hex>` a name,
`s<hex>` a string, `R<number>.<generation>`, `[ … ]`, `<< /key value … >>`,
`S << … >> x<hex>` a stream (dictionary, raw bytes). A `RESULT` is
`OK <key hex> <permission bits> <AES 0/1> <decrypt metadata 0/1>` or
`ERR <exception class> <message>`; a payload line is
`STR|OBJ|STM <number> <generation> <before> | OK <after>` or
`| ERR <exception class> <message>`.

## How they were generated

`crates/froe/tests/fixtures/tika/generator/GenPdfCrypt.java`, in the image,
offline, with `/a` the image's launcher artifacts and `$CP` the class path
in the scratch `cp.txt` (`pdfbox`, `fontbox`, `commons-*`,
`jcl-over-slf4j`, `org.apache.sling.commons.log`):

```sh
podman run --rm --network none -v <artifacts>:/a:ro -v <out>:/w -v <generator>:/g:ro \
  --entrypoint sh apache/sling:14 -c \
  'javac -cp $CP -d /tmp/c /g/GenPdfCrypt.java && java -cp /tmp/c:$CP GenPdfCrypt /w/out 1500'
```

The fuzzing is seeded (`java.util.Random(20261209)`), but `PDFBox` draws
AES initialization vectors and revision-6 salts from `SecureRandom`, so a
rerun writes different (equally valid) files. To read the stored bytes the
generator loads each document a second time with the trailer's `/Encrypt`
renamed `/Encryp_` (same length, offsets intact).

## Packed

Every file named here but this README is checked in packed, as
`../pdf-crypt.pack.zip` (see "Packed directories" in `../README.md`): a
deflated zip holding the stored zip `pdf-crypt.zip` of the files, byte for
byte, which the tests read with froe's `ZipInputStream` port. After
regenerating the files here as above, run `python3
../generator/pack_fixtures.py pack pdf-crypt` from `tests/fixtures/tika`
(then `verify pdf-crypt`) and delete them, keeping this README; `expand
pdf-crypt` writes them back.
