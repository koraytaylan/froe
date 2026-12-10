# PDFBox `DCTDecode` vectors

`vectors.txt` holds 4340 vectors over 1032 base JPEG streams. Each one is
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
- **Crafted ICC profiles that reach LittleCMS** (section 10 of the
  generator). Each is embedded in a grey, a YCbCr, an RGB and a CMYK
  stream:
  - matrix-shaper RGB profiles, v2 and v4: `curv` gammas and tables
    (linked, identity, non-monotonic, descending), `para` types 0 to 4,
    and singular, zero, negative and large colorant matrices;
  - grey profiles with gamma, `para`, table and `lut16` curves;
  - `lut8`, `lut16`, `mAB`/`mBA` and `mpet` profiles with `Lab` or
    `XYZ` PCS;
  - the `prtr`, `scnr`, `spac`, `link`, `abst` and `nmcl` classes, and
    the CMYK, CMY, YCbr, HSV, Lab, XYZ, 2CLR and 6CLR colour spaces;
  - header variants: every rendering intent and an invalid one, a bad
    class, and versions 0, 2.0, 4.4, 5.0, 5.1 and 127;
  - corruptions: duplicate, unknown, non-ASCII, truncated and
    mis-typed tags, bad counts and offsets, bad `clrt` tables and
    unwritable pipelines.

  One profile is also split over three APP2 segments. Some are fuzzed
  at random bytes, and some are put in progressive streams that are cut,
  or corrupted, at each marker after the first scan.

- **Real ICC profiles** (section 11): every ICC file in the image beyond
  the JDK's five, that is PDFBox's `ISOcoated_v2_300_bas.icc` (1 MB, a
  v2 CMYK printer profile of `lut16` tags, in 17 APP2 segments, on a
  CMYK and a YCbCr stream, each fuzzed 30 times), and jdk21u's
  `test/jdk/java/awt/color/ICC_Profile/ValidateICCHeaderData/invalidSRGB.icc`
  (the JDK's `sRGB.pf` with a zero class, rebuilt from it) on all four
  streams. Neither the image nor the jdk21u tree holds a real `lut8`,
  `mpet` or named-colour profile; the crafted ones above stand in.

Each base is kept intact. Each is also truncated at random points and at
segment boundaries, and corrupted at random bytes and in marker
segments. Some are prefixed with an LF, with 4094 to 8192 filler bytes,
or with a second image.

The port refuses one vector, and the test requires that no other is
refused: its raster is 900,000,000 bytes, which is beyond
`MAXIMUM_DECODED`. The JVM heap decides this one (`Undecidable::Heap`).
The test also requires that over 500 decodes (525 today) reach glibc's
`exp`/`log`/`pow`/`log10`; none of them differs between the FMA and SSE2
builds (which `Undecidable::Deployment` would refuse), and none drives
`LittleCMS` beyond a table (`Undecidable::JvmHistory`).

## How they were generated

```sh
S=<scratch>/dct     # run.sh mounts it at /w and the image's artifacts at /a
CP=$(cat $S/cp.txt) # pdfbox, fontbox, commons-logging over slf4j …
podman run --rm --pull=never --network none -v <artifacts>:/a:ro -v $S:/w \
  --entrypoint sh docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9 \
  -c "javac -d /tmp/c -cp $CP /w/GenPdfDct.java && java -cp /tmp/c:$CP GenPdfDct /w"
```

The generator source is `../generator/GenPdfDct.java`. It is
deterministic, seeding `java.util.Random` with `20261210` (and section
10 with `20261211`, section 11, which comes last, with `20261212`).
It runs offline
in the image, and each decode has a timeout; none of these vectors timed
out.

## glibc's `exp`, `log`, `pow` and `log10`

`libm.txt` pins `dct/lcms/libm` (checked by its `image_glibc` test) with
30340 results of the image's glibc 2.39: 5350 `exp`, 6392 `log`, 6527
`log10` and 12071 `pow`. Each line is `f x [y] fused rounded`, all hex
bits: `f` is `e`, `l`, `g` (`log10`) or `p`; `fused` is the result with
the FMA builds the CPU selects, `rounded` the one with
`GLIBC_TUNABLES=glibc.cpu.hwcaps=-FMA,-AVX2,-FMA4` (the SSE2 builds).
90 lines have the two differ. The inputs are edge cases (zeros,
subnormals, infinities, NaNs, the overflow and underflow bounds, inputs
near 1, negative bases, integral and non-integral exponents) and seeded
random values; the results come from Perl (`CORE::exp`, `CORE::log`,
`POSIX::log10`, `POSIX::pow`), whose `pow` multiplies integral
operands itself, so lines with both operands integral are dropped. A
further 296,892 seeded inputs, not kept, matched too.

## Packed

`vectors.txt` and `libm.txt` live in `../pdf-dct.pack.zip`. To edit it, run
`python3 ../generator/pack_fixtures.py expand pdf-dct`. To repack, run
`python3 ../generator/pack_fixtures.py pack pdf-dct` and then `verify`.
After repacking, delete the expanded file.
