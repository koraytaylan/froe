# PDFBox `DCTDecode` vectors

`vectors.txt` holds 3320 vectors over 581 base JPEG streams. Each one is
the result the image's PDFBox 2.0.35 `DCTFilter` gives for a stream:
`apache/sling@sha256:8722cd66…`, Temurin 21.0.10+7 with its bundled
libjpeg 6b and LittleCMS on x86_64.
`crate::tika::pdf::filter::dct::tests::image_vectors` checks
`dct::decode` against every vector.

## Format

- `B|id|hex`: a base input that later vectors refer to.
- `V|input|result`:
  - `input` is hex. It can instead be `@id` followed by edits applied in
    order:
    - `;tN` truncates to N bytes;
    - `;xP,V` XORs byte P with hex V;
    - `;pHEX` prepends bytes;
    - `;aHEX` appends bytes.
  - `result` is one of:
    - `OK:<length>:<md5 of the output>`;
    - `IO:<IOException message>`;
    - `RT:<Throwable.toString()>`.

    In a message, `\n` stands for a newline and `\x7c` for `|`.

## Coverage

- **Baseline and progressive streams from the generator's own encoder.**
  - Grey, 4:4:4, 4:2:2, 4:2:0, 4:1:1, 4:4:0 and odd sampling factors.
  - 2 to 5 components, CMYK and YCCK.
  - Many sizes and qualities.
  - Restart intervals, separate scans and DNL markers.
  - JFIF, Adobe (every transform, two segments, none), EXIF and
    component-id variants.
- **Streams from the JDK's `ImageIO` writer.** Optimised Huffman tables,
  restart intervals, rasters of 3 and 4 bands, and embedded ICC profiles
  (sRGB, grey, linear RGB, PYCC, XYZ).
- **Tables-only streams and stream concatenations.** An abbreviated
  stream on its own, then one followed by an image.

Each base is kept intact. Each is also truncated at random points and at
segment boundaries, and corrupted at random bytes and in marker
segments. Some are prefixed with an LF, with 4094 to 8192 filler bytes,
or with a second image.

The port refuses two kinds of vector, and the test counts them:

- 31 vectors whose embedded ICC profile passes the JDK's own checks
  (`ICC_Profile.getInstance`). LittleCMS then decides whether the profile
  loads, serialises and converts, and it converts the pixels too. The port
  does not reproduce LittleCMS, so these are `PdfError::Unsupported`.
- 1 vector whose raster is 900,000,000 bytes, which is beyond
  `MAXIMUM_DECODED`. The JVM heap decides this one
  (`Undecidable::Heap`).

## How they were generated

```sh
S=<scratch>/dct     # run.sh mounts it at /w and the image's artifacts at /a
CP=$(cat $S/cp.txt) # pdfbox, fontbox, commons-logging over slf4j …
podman run --rm --pull=never --network none -v <artifacts>:/a:ro -v $S:/w \
  --entrypoint sh docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9 \
  -c "javac -d /tmp/c -cp $CP /w/GenPdfDct.java && java -cp /tmp/c:$CP GenPdfDct /w"
```

The generator source is `../generator/GenPdfDct.java`. It is
deterministic, seeding `java.util.Random` with `20261210`. It runs offline
in the image, and each decode has a timeout; none of these vectors timed
out.

## Packed

`vectors.txt` lives in `../pdf-dct.pack.zip`. To edit it, run
`python3 ../generator/pack_fixtures.py expand pdf-dct`. To repack, run
`python3 ../generator/pack_fixtures.py pack pdf-dct` and then `verify`.
After repacking, delete the expanded file.
