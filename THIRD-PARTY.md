# Third-party components

froe is licensed under the [Apache License, Version 2.0](LICENSE). Some of
its code is a Rust translation of other open-source software, and some of
its data was taken from other works. This file lists each such component:

- what froe takes from it and where that lives;
- its licence;
- where the full licence text is.

The attribution notices that the Apache-licensed works require are
collected in [`NOTICE`](NOTICE).

Each crate directory (`crates/froe`, `crates/froe-cli` and
`crates/froe-export`) links to `LICENSE`, `NOTICE`, this file and
`LICENSES/` through symlinks, so the packages `cargo package` builds carry
them too. The release archives copy them as well.

Paths below are relative to `crates/froe/src/` unless stated otherwise.

## Translated code under non-Apache licences

### zlib 1.3.1

| | |
|---|---|
| **Upstream** | `zlib-1.3.1.tar.gz` from zlib.net (madler/zlib tag `v1.3.1`) |
| **Licence** | zlib licence. Copyright (C) 1995-2024 Jean-loup Gailly and Mark Adler. Full text: [`LICENSES/zlib-1.3.1.txt`](LICENSES/zlib-1.3.1.txt). |
| **In froe** | `zlib/deflate/`, `zlib/trees.rs`, `zlib/trees/`, `zlib/inflate/`, `zlib/adler32.rs` |

These files are **an altered version of zlib, not the original software**:

- the C code is translated into Rust;
- only the paths `java.util.zip.Deflater` and `Inflater` reach are kept. Gzip wrapping, preset dictionaries, `Z_RLE`/`Z_FIXED`, `infback` and `Z_BLOCK`/`Z_TREES` inflation are left out.

The pinned image's JDK bundles the same release. Its copy is textually
identical to upstream apart from a prepended licence header; this was
checked file by file for `deflate.c/h`, `trees.c/h`, `inflate.c/h`,
`inffast.c/h`, `inftrees.c/h`, `inffixed.h`, `zutil.c/h`, `zlib.h`,
`zconf.h` and `adler32.c`.

### The Independent JPEG Group's software, release 6b

| | |
|---|---|
| **Upstream** | `jpegsrc.v6b.tar.gz` from ijg.org |
| **Licence** | IJG licence. Copyright (C) 1991-1998, Thomas G. Lane. The release's README, which its terms require to accompany any distribution of its source, is [`LICENSES/IJG-jpeg-6b-README.txt`](LICENSES/IJG-jpeg-6b-README.txt). |
| **In froe** | `tika/pdf/filter/dct/markers.rs`, `entropy.rs`, `output.rs`, and the libjpeg parts of `scan.rs` and `native.rs` |

**This software is based in part on the work of the Independent JPEG
Group.**

Changes from the original files, as the IJG terms ask them to be
indicated:

- The decoder is translated into Rust.
- Only decompression is kept: baseline and progressive Huffman decoding, the integer IDCT, fancy upsampling, block smoothing, and the colour conversions to RGB/grey. Arithmetic decoding, scaling, quantisation, merged upsampling and all compression code are left out.
- It reproduces the behaviour of the copy the pinned image's JDK bundles. Those files carry only the IJG notice and differ from 6b as follows:
  - an unknown marker is a warning, not an error;
  - a scan naming one component twice is rejected;
  - any `APP0` that is neither JFIF nor JFXX still counts as JFIF;
  - `APP1` is saved.

### Little CMS 2.17

| | |
|---|---|
| **Upstream** | `lcms2-2.17.tar.gz` (mm2/Little-CMS tag `lcms2.17`) |
| **Licence** | MIT. Copyright (c) 1998-2024 Marti Maria Saguer. Full text: [`LICENSES/lcms2-2.17.txt`](LICENSES/lcms2-2.17.txt). |
| **In froe** | `tika/pdf/filter/dct/lcms/` (the engine modules; see that module's documentation) |

The code is translated into Rust and reduced to what a JPEG's embedded ICC
profile reaches. The image's JDK bundles this release unchanged apart from
a prepended licence header; this was checked file by file for every
`cms*.c` and `lcms2*.h`.

### Arm optimized-routines and fdlibm

| | |
|---|---|
| **Upstream** | Arm optimized-routines (`math/exp.c`, `log.c`, `pow.c`, `exp_data.c`, `log_data.c`, `pow_log_data.c`), and fdlibm `e_log10.c` |
| **Licence** | optimized-routines: `MIT OR Apache-2.0 WITH LLVM-exception`, Copyright (c) 1999-2022, Arm Limited. Full text: [`LICENSES/arm-optimized-routines.txt`](LICENSES/arm-optimized-routines.txt). fdlibm: "Copyright (C) 1993 by Sun Microsystems, Inc. All rights reserved. Developed at SunPro, a Sun Microsystems, Inc. business. Permission to use, copy, modify, and distribute this software is freely granted, provided that this notice is preserved." |
| **In froe** | `tika/pdf/filter/dct/lcms/libm/` |

The algorithms and tables follow Arm's code with its default
configuration: 128-entry tables, `EXP_POLY_ORDER` 5, `LOG_POLY1_ORDER` 12,
`POW_LOG_POLY_ORDER` 8, and `HAVE_FAST_FMA` set by `__FP_FAST_FMA`. The
table constants were checked against optimized-routines `v24.01`.

Which operations the compiler fuses into FMA instructions was observed
from the image's `libm.so.6` binary.

### ASM 9.9.1

| | |
|---|---|
| **Licence** | BSD-3-Clause. Copyright (c) 2000-2011 INRIA, France Telecom. Full text: [`LICENSES/ASM.txt`](LICENSES/ASM.txt). |
| **In froe** | `tika/class/reader.rs`, `tika/class/types.rs` (`ClassReader` and `Type`, as Tika's class parser drives them) |

### Snowball stemmers

| | |
|---|---|
| **Upstream** | The generated `org.tartarus.snowball.ext` classes of Lucene 4.7.2 |
| **Licence** | BSD-3-Clause. Copyright (c) 2001, Dr Martin Porter; Copyright (c) 2002, Richard Boulton. The licence text is in the Lucene licence file, [`LICENSES/lucene-4.7.2.txt`](LICENSES/lucene-4.7.2.txt). |
| **In froe** | `index/lucene/analysis/language/snowball/programs/*.java` (verbatim), interpreted by `index/lucene/analysis/language/snowball/` |

The other BSD-licensed parts of Lucene's analysis that froe ports are also
covered by that Lucene licence file and by Lucene's `NOTICE`:

- the KStem stemmer and its word lists (Krovetz / CIIR-UMass);
- Jacques Savoy's stop-word lists and light stemmers.

## Translated code under the Apache License 2.0

These works' attribution notices are reproduced in [`NOTICE`](NOTICE).
Where an upstream licence file carries more than the Apache License text
(addenda for bundled third-party code or data), that file is in
`LICENSES/`.

| Work | Version | froe takes | Licence file |
|---|---|---|---|
| Apache Jackrabbit Oak | 1.90.0 | segment-tar format, node store, commit hooks, security, query indexes, `oak-lucene` | Apache-2.0 |
| Apache Lucene | 4.7.2 (in `oak-lucene`) | codec, analysis, writer | [`LICENSES/lucene-4.7.2.txt`](LICENSES/lucene-4.7.2.txt) |
| Apache Jackrabbit | 2.22.3 | `jackrabbit-jcr-commons` (`ISO8601`, value and name helpers), `jackrabbit-spi-commons` (CND reader) | [`LICENSES/jackrabbit-spi-commons-2.22.3.txt`](LICENSES/jackrabbit-spi-commons-2.22.3.txt) |
| Apache Tika | 1.28.5 | `tika-core` (detection, MIME types and their data files), `tika-parsers` | [`LICENSES/tika-core-1.28.5.txt`](LICENSES/tika-core-1.28.5.txt), [`LICENSES/tika-parsers-1.28.5.txt`](LICENSES/tika-parsers-1.28.5.txt) |
| Apache PDFBox | 2.0.35 | PDF parsing and text extraction; the Adobe Glyph List, Zapf Dingbats list and standard-14 AFM data it ships | [`LICENSES/pdfbox-2.0.35.txt`](LICENSES/pdfbox-2.0.35.txt) |
| Apache FontBox | 2.0.35 | font parsing; the Adobe CMap resources it ships (as parsed data) | [`LICENSES/fontbox-2.0.35.txt`](LICENSES/fontbox-2.0.35.txt) |
| Apache JempBox | 1.8.17 | XMP date handling | [`LICENSES/jempbox-1.8.17.txt`](LICENSES/jempbox-1.8.17.txt) |
| Apache Felix Framework | 7.0.5 | OSGi class and resource delegation | [`LICENSES/felix-framework-7.0.5.txt`](LICENSES/felix-framework-7.0.5.txt) |
| Apache Commons Codec | 1.21.0 | lenient Base64 | Apache-2.0 |
| Apache Commons IO | 2.21.0 | the `HexDump` layout, and `IOUtils.skipFully` as Tika's parsers call it | Apache-2.0 |
| Apache Xerces Java | 2.12.2 (the JDK-internal copy, `com.sun.org.apache.xerces.internal`) | the XML scanners, DTD handling, readers, `XMLChar`, `EncodingMap`, the error message texts of `XMLMessages.properties` | Apache-2.0 |

froe ports no code from Apache POI or Apache Sling. It names their
classes only where it reproduces how the pinned image behaves without
them, for example the `NoClassDefFoundError` Tika's DBF parser raises
there.

## Data

### Unicode data

| | |
|---|---|
| **Licence** | Unicode License. Copyright (c) 1991-2022 Unicode, Inc. Full text: [`LICENSES/Unicode.txt`](LICENSES/Unicode.txt). |
| **In froe** | Unicode 15.0 character data: generated from the Unicode Character Database 15.0 (`UnicodeData.txt`, `CompositionExclusions.txt`) in `java/unicode/normalization.txt`, and (`extracted/DerivedBidiClass.txt`, `BidiBrackets.txt`) in `java/bidi/classes.txt` and `java/bidi/brackets.txt`; dumped from the pinned JDK in `java/unicode/character.txt`, `regex/data/`, `index/lucene/analysis/unicode/`, `index/lucene/analysis/custom/data/jdk/`, `index/lucene/analysis/language/stemmers/data/` and `tika/pdf/font_data/unicode/`. `tika/pdf/text/bidi-mirroring.txt` is PDFBox 2.0.35's copy of `BidiMirroring.txt` (Unicode 8.0), reduced to its mapping lines |

The time-zone display names in `tika/javatime/zone-names.tsv` come from
CLDR, under the same licence.

### Thai dictionary

| | |
|---|---|
| **Licence** | MIT-style. Copyright (C) 1982 The Royal Institute, Thai Royal Government; Copyright (C) 1998 National Electronics and Computer Technology Center. Full text: [`LICENSES/thai-dictionary.txt`](LICENSES/thai-dictionary.txt). |
| **In froe** | `index/lucene/analysis/custom/data/jdk/thai/thai_dict` |

### IANA time zone database

The rules in `tika/javatime/zones.tsv` derive from the IANA tz database,
which is in the public domain.

### Data dumped from the OpenJDK 21.0.10 runtime

Some tables were recorded by running programs against the pinned image's
Temurin 21.0.10+7 runtime. Their generators are in the repository, mostly
under `crates/froe/tests/fixtures/` and `scripts/`.

The OpenJDK runtime is licensed under GPL-2.0 WITH Classpath-exception-2.0.
These files are kept as data recording observed behaviour; none of them is
JDK source code.

| Data | Path |
|---|---|
| Charset names, aliases and single-byte tables | `java_charset/data/names.tsv`, `java_charset/data/single-byte.tsv` |
| Multi-byte charset decoding tables (probed step tables, the GB18030 four-byte ranges, the x-ISCII91 state machine) | `java_charset/data/multi-byte.tsv`, `java_charset/data/gb18030.tsv`, `java_charset/data/iscii.tsv` |
| Regex Unicode tables (names, blocks, scripts, casing, grapheme classes) | `regex/data/` |
| Collation rules (as `RuleBasedCollator.getRules()` returns them) | `index/lucene/analysis/custom/data/jdk/collation-rules.tsv` |
| Word-break tables | `index/lucene/analysis/language/stemmers/data/jvm-word-breaks.tsv` |
| Thai break-iterator resources | `index/lucene/analysis/custom/data/jdk/WordBreakIteratorData`, `.../thai/WordBreakIteratorData_th` |
| Time-zone transitions and display names (probed through public API by `tests/fixtures/clean-room/wp11-legacy-datetime/LegacyDateTimeProbe.java`) | `tika/javatime/zones.tsv`, `tika/javatime/zone-names.tsv` |
| The built-in sRGB ICC profile | `tika/pdf/filter/dct/lcms/sRGB.pf` |
| Xerces character and encoding tables | `index/lucene/analysis/custom/data/jdk/xml-chars.txt`, `xerces-encoding-map.txt` |
| JCA algorithm names | the lists in `writer/content_edit/users/validators.rs` |

The recordings of the image's file system also hold the first bytes of
some JDK runtime files, together with the class lists of the image's
framework:

- `index/lucene/analysis/custom/data/image/`;
- `index/lucene/analysis/custom/data/jdk/osgi-classes.txt`;
- `index/lucene/analysis/custom/data/jdk/osgi-files/`.

`docs/clean-room/inventory.md` records the provenance of each of these files.
