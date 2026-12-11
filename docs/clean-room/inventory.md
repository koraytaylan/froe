# Clean-room inventory: OpenJDK-derived code in froe

Status: dirty-room analysis of `develop` at `d9e31da` (2026-12-10).
**Programme complete** (close-out audit of `develop` at `2f6157fc`,
2026-12-11; §7). Every R-row is closed: its code is deleted or replaced by
its package's reviewed clean-room rewrite. The quarantined `docs/analysis`
sections (§4) are withdrawn. The whole-programme interop run passed on
2026-12-11: `interop_full`, all 22 phases from a fresh `generate`, on
`6ccf75e5` (merged in `29d91121`).
Audience: the project owner and the clean-room coordinator. **Implementers
must not read this file's "JDK origin" column as a design hint. They work only
from the `spec-*.md` files, `process.md`, public documentation and black-box
probes.**

## How the classification was made

Each froe module that names a JDK class was read together with the OpenJDK
21.0.10 (`jdk21u`, tag `jdk-21.0.10-ga`) file it follows. The licence was
taken from that file's actual header, not from the module. The image's
third-party notices (`/opt/java/openjdk/legal/*/*.md`) were also checked.

Every entry gets one of four classifications:

| Classification | Meaning | Action |
|---|---|---|
| **GPL-derived: rewrite** | Translated or closely derived from a JDK source file under GPLv2 with the Classpath Exception, or under GPLv2 only. The derivation shows in its structure, its names, or tables copied by hand from source. | Delete it and re-implement clean-room from the spec. |
| **permissive-origin port: keep** | Derived from code that the JDK bundles but that is licensed permissively upstream (zlib, IJG libjpeg, LittleCMS MIT, Apache Xerces, Arm optimized-routines, fdlibm), or from Apache/BSD projects (Lucene, Tika, PDFBox, Oak, Felix, ASM). | Keep it. Re-attribute it to the upstream source and add the upstream notice. Any JDK-specific glue inside it is listed separately as rewrite. |
| **independent / black-box: keep** | Written from Javadoc, public standards or probes. It does not mirror JDK code. | Keep it. Some entries need their comments scrubbed (noted per row). |
| **data: kept** | Tables or vectors obtained by running the JDK (or from Unicode, IANA or CLDR data). | Keep it. Regeneration through the public API is recommended wherever the current dump format mirrors JDK internals. |

Unless a path starts with `crates/` or `tests/`, it is relative to
`crates/froe/src/`. Two abbreviations are used:

* `LA` = `index/lucene/analysis`
* `HX` = `index/lucene/analysis/custom/filters/compound/hyphenation/xml`

## 1. GPL-derived entries (rewrite)

**Closed (2026-12-11).** All rows below, R23b, R29b, R35b, R41b, R57 and
R58 included, were cut over and rewritten (§7.1). The paths are kept as a
record; several were deleted and later re-added by the clean-room rewrite.

Line counts are approximate. "Crate?" asks whether a permissively licensed
crate reproduces the exact Java behaviour.

| # | Entry | froe path(s) | ~lines | JDK origin | Licence (header) | Consumers | Pinning tests / fixtures | Crate? | Spec |
|---|---|---|---|---|---|---|---|---|---|
| R1 | Regex parser | `regex/parser/*`, `regex/source.rs` | 2070 | `java.util.regex.Pattern` (parser) | GPLv2+CE | all regex users | `regex/corpus.tsv` (524), `regex/tests.rs` | no (`regex`, `fancy-regex`, `pcre2` differ) | spec-java-regex |
| R2 | Regex node graph / study / predicates | `regex/node.rs`, `study.rs`, `predicate.rs` | 840 | `Pattern` inner node classes, `TreeInfo`, `CharPredicates`, `ASCII` | GPLv2+CE | internal | same | no | spec-java-regex |
| R3 | Regex matcher core | `regex/matcher/*` | 1460 | `Pattern` `match` methods | GPLv2+CE | internal | same | no | spec-java-regex |
| R4 | Reusable `Matcher` + replacement | `regex/java_matcher.rs`, `regex/replacement.rs`, API in `regex/mod.rs` | 750 | `java.util.regex.Matcher` | GPLv2+CE | Lucene pattern tokenizer/filters, value constraints, index rules, Hunspell, Tika MIME | `tests/fixtures/java-regex-matcher/*`, `regex/matcher_tests.rs` | no | spec-java-regex |
| R5 | Grapheme classifier | `regex/grapheme.rs` | 141 | `jdk.internal.util.regex.Grapheme` (code-point lists copied) | GPLv2+CE | `\X`, `\b{g}` | corpus `pred-*` | no (`unicode-segmentation` applies GB9c) | spec-java-regex |
| R6 | HashMap / HashSet incl. tree bins | `java_hash.rs`, `java_hash/tree_bin.rs` | 1333 | `java.util.HashMap` (incl. `TreeNode`) | GPLv2+CE | writer (child order, permission store, privileges, namespaces, users, versioning, index maintenance), Lucene writer and codec, property index | `java_hash/tests.rs`, `long_tests.rs`, `users/tests/membership.rs`, `session_order_tests.rs` | no | spec-java-hash-collections |
| R7 | `ConcurrentHashMap` key set (single-threaded) | `java_hash/concurrent_set.rs`, `concurrent_set/red_black.rs` | 813 | `java.util.concurrent.ConcurrentHashMap` (incl. `TreeBin`) | GPLv2+CE (JSR-166 public-domain origin notice) | `writer/index/lucene_directory/listing.rs` | `tests/fixtures/java-concurrent-hash-set/*` | no | spec-java-hash-collections |
| R8 | `Set.copyOf` / `Set.of` order | `java_hash/immutable_set.rs` | 107 | `java.util.ImmutableCollections` | GPLv2+CE | `index/lucene/documents/old_format.rs` | in-file tests | no | spec-java-hash-collections |
| R9 | PDF HashMap (2nd copy) | `tika/pdf/parser/java_map.rs` (+ tests) | 1020 | `HashMap` | GPLv2+CE | PDF xref, rebuild, resolver | `pdf-parser.pack.zip` (`hashmap.txt`) | no | spec-java-hash-collections |
| R10 | PDF font HashMap order (3rd copy) | `tika/pdf/font/java_hash.rs` | 734 | `HashMap` | GPLv2+CE | CID metrics, TrueType, CFF, Type 1 | in-file vectors | no | spec-java-hash-collections |
| R11 | Tika `HashMapOrder` (4th copy) | `tika/jlang/hash_map.rs` (+ tests) | 497 | `HashMap` | GPLv2+CE | `tika/flv/amf.rs`, `tika/mime/media.rs` | `jlang/hash_map/tests.rs` | no | spec-java-hash-collections |
| R12 | `Inflater` driver | `zlib/java_inflater.rs` | 387 | `Inflater.java`, `Inflater.c` | GPLv2+CE | zip stream, PDF Flate, Lucene term lookup | `fixtures/zlib-deflate/inflate-vectors.tsv`, `tika/zip.zip` | no | spec-java-zip |
| R13 | `Deflater` driver | `zlib/java_deflater.rs` | 330 | `Deflater.java`, `Deflater.c` | GPLv2+CE | `zlib/lucene.rs` (stored-fields compression) | `deflate-vectors.tsv`, `deflate-boundary-vectors.tsv` | no | spec-java-zip |
| R14 | `ZipInputStream` / `InflaterInputStream` / `PushbackInputStream` | `tika/zip/stream.rs`, `tika/zip/mod.rs` | 594 | `ZipInputStream`, `InflaterInputStream`, `PushbackInputStream`, `ZipUtils`, `ZipCoder`, `ZipEntry` | GPLv2+CE | ODF, IDML, XLZ, ANPA, fixture unpacking | `tika/zip/tests.rs`, `tika/zip.zip` | no | spec-java-zip |
| R15 | `BufferedInputStream` model | `tika/zip/buffered.rs` | 255 | `java.io.BufferedInputStream` | GPLv2+CE | ANPA, embedded entries | in-file tests, zipdocs corpora | no | spec-java-zip |
| R16 | Charset decoders + decode driver | `java_charset/{mod,complete,single_byte,double_byte,euc,gb18030,hkscs,ibm_euc,iscii,iso2022_jp,iso2022_cn_kr,jis_auto_detect,sjis_0213,unicode}.rs` | 2800 | `sun.nio.cs.*`, `sun.nio.cs.ext.*` (about 25 decoder classes), `CharsetDecoder` | GPLv2+CE | every Tika parser, tika_text, MIF, Hunspell, hyphenation, word lists | `java_charset/tests.rs`, `tests/fixtures/java_charset/*.tsv`, `jdk-decoders.txt`, Hunspell charset vectors | no (`encoding_rs` is WHATWG) | spec-java-charsets |
| R17 | `StreamDecoder` + `BufferedReader` (3 copies) | `java_charset/stream.rs`, `tika/xml/decoder.rs`, `HX/java_reads.rs` | 450 + 315 + 150 | `sun.nio.cs.StreamDecoder`, `BufferedReader` | GPLv2+CE | text, MIF, Hunspell, both XML parsers | `tika_text` tests, `tika/xml/decoder_tests.rs`, `HX/reader_cases.rs` | no | spec-java-charsets |
| R18 | `StreamTokenizer` | `writer/content_edit/system/stream_tokenizer.rs` | 421 | `java.io.StreamTokenizer` | GPLv2+CE | CND import (`cnd.rs`) | in-file and `cnd.rs` tests | no | spec-java-io-text |
| R19 | Collation locale resolution | `LA/custom/filters/collation/locales.rs` | 154 | `Locale`, `ResourceBundle.Control`, `CollatorProviderImpl` | GPLv2+CE | `collationKey` filter | `collation-locales.txt` (8680) | no | spec-java-collator |
| R20 | Collation rule parser and merge | `collation/pattern.rs` | 345 | `PatternEntry`, `MergeCollation` | GPLv2+CE + Taligent/IBM | same | `collation.*` vectors | no (`icu_collator` implements UCA) | spec-java-collator |
| R21 | Collation rule pre-normalisation | `collation/quotation.rs` | 456 | `NormalizerImpl` (single-quotation decomposition) | GPLv2+CE + IBM/ICU | same | same | no | spec-java-collator |
| R22 | Collation tables | `collation/tables.rs` | 434 | `RBTableBuilder`, `RBCollationTables`, `UCompactIntArray`, `ComposedCharIter` | GPLv2+CE + Taligent/IBM | same | same | no | spec-java-collator |
| R23 | Collation elements and keys | `collation/elements.rs` | 246 | `CollationElementIterator`, `RuleBasedCollator` | GPLv2+CE + Taligent/IBM | same | same | no | spec-java-collator |
| R23b | Collation key building (found in the WP9 review, 2026-12-11; the file was taken as Lucene-side and kept) | `collation/collator.rs` `Collator::key` (the level runs, ignorable offsets, French reversal and level assembly) | ~55 | `RuleBasedCollator` (collation keys) | GPLv2+CE + Taligent/IBM | `collationKey` filter | `collation.*` vectors, `wp9-collator/collator-hand.tsv.gz` | no | spec-java-collator §6.2 |
| R24 | Collation NFD/NFKD | `collation/normalizer.rs` | 240 | `NormalizerBase` | GPLv2+CE + IBM/ICU | same | same | yes: `unicode-normalization` / `icu_normalizer` pinned to Unicode 15.0 | spec-java-normalizer |
| R25 | Thai dictionary break iterator | `LA/custom/filters/thai/breaker.rs`, `thai/tables.rs` | 445 + 343 | `RuleBasedBreakIterator`, `DictionaryBasedBreakIterator`, `BreakDictionary`, `CompactByteArray`, `SupplementaryCharacterData` | GPLv2+CE + Taligent/IBM | `thaiword`, `ThaiAnalyzer`, final sigma | `thai.*`, `lucene-language/thai/data.z`, `lower-case-sigma.vectors.txt` | no (UAX #29 differs) | spec-java-breakiterator |
| R26 | Base word break iterator (2nd port) | `LA/language/stemmers/word_breaks.rs` | 286 | `RuleBasedBreakIterator`, `StringCharacterIterator` | GPLv2+CE + Taligent/IBM | stemmers, Hunspell lower-casing | stemmers `data.z` | no | spec-java-breakiterator |
| R27 | Locale lower-casing, JDK final sigma | `LA/language/stemmers/jvm.rs`, `LA/custom/analyzers/legacy/lower_case.rs`, `to_lower_case_root` in `LA/language/hunspell/text.rs` | ~340 | `ConditionalSpecialCasing`, `StringUTF16.toLowerCase` | GPLv2+CE | stemmers, legacy French/Dutch, Hunspell | `lower-case-sigma.vectors.txt` | no | spec-java-string-character |
| R28 | Factory number parsing | `LA/custom/java.rs` (`parse_int`) | ~60 of 260 | `Integer.parseInt` | GPLv2+CE | analysis factory arguments | `construction.*` vectors | small | spec-java-string-character, spec-java-number-text |
| R29 | Other `parseInt` copies | `tika/jlang/mod.rs` (`parse_int`), `java/numbers.rs` (`parse_java_i32`) | ~70 | `Integer.parseInt` | GPLv2+CE | FLV, ID3v2, GC journal, manifest, ISO 8601 | caller tests | small | spec-java-number-text |
| R29b | Hexadecimal `parseInt` copy (found in the kept-file audit, 2026-12-11) | `LA/custom/char_filters/mapping_rules.rs` `parse_hexadecimal` | ~24 | `Integer.parseInt(s, 16)` | GPLv2+CE | `MappingCharFilter` rules (`\uXXXX`) | `mapping` analysis vectors | small (or call `crate::java_number`) | spec-java-number-text |
| R30 | Bidi engine | `tika/pdf/text/bidi/{mod,explicit,implicit,brackets}.rs` | ~1630 | `jdk.internal.icu.text.BidiBase`, `BidiLine` | GPLv2+CE + IBM/ICU | `PDFTextStripper.handleDirection` | `bidi/tests.rs`, `bidi-vectors.txt` | likely: `unicode-bidi` (to be verified differentially), or port upstream ICU4J (Unicode licence) | spec-java-bidi |
| R31 | `Date.toString` | `tika/jlang/date.rs` | 144 | `Date`, `JulianCalendar`, `BaseCalendar` | GPLv2+CE | FLV AMF | `date.rs` tests | no | spec-java-legacy-datetime |
| R32 | `GregorianCalendar` | `tika/javatime/calendar.rs` | 413 | `GregorianCalendar`, `Calendar`, `CalendarBuilder`, `JulianCalendar`, `BaseCalendar` | GPLv2+CE + Taligent/IBM | PDF/XMP dates, `simple_date` | in-file tests, `pdfbox-dates.txt`, `jempbox-dates.txt`, `pdf-xmp/dates.txt` | no | spec-java-legacy-datetime |
| R33 | `SimpleDateFormat` | `tika/javatime/simple_date.rs` | 713 | `SimpleDateFormat`, `DecimalFormat`, `DigitList`, `DateFormatSymbols` | GPLv2+CE + Taligent/IBM | PDF/XMP dates | same | no | spec-java-legacy-datetime |
| R34 | `TimeZone` / `ZoneInfo` | `tika/javatime/zone.rs` | 511 | `ZoneInfo`, `SimpleTimeZone`, `TimeZone` | GPLv2+CE (+ Taligent/IBM) | calendar, dates | in-file tests | no | spec-java-legacy-datetime |
| R35 | `java.net.URI` acceptance (1st copy) | `java/uri.rs` | 540 | `java.net.URI` (parser; character masks copied verbatim) | GPLv2+CE | CND import, templates | `tests/fixtures/java-uri-verdicts.tsv` | no (`url` and `fluent-uri` implement RFC 3986) | spec-java-net-uri-url |
| R36 | URI `getPath` (2nd copy) | `tika/mime/uri.rs` | 576 | `java.net.URI` | GPLv2+CE | Tika MIME detection | `tika_mime_tests.rs`, `mime.zip`, `detect.pack.zip` | no | spec-java-net-uri-url |
| R37 | URI resolve / normalise / toString (3rd copy) | `HX/java_uri.rs` | 764 | `java.net.URI` | GPLv2+CE | `HX/system_id.rs` | `HX` vector and image cases | no | spec-java-net-uri-url |
| R38 | URL parse and open | `HX/url.rs` | 825 | `URL`, `URLStreamHandler`, `sun.net.www.ParseUtil`, `IPAddressUtil`, protocol handlers | GPLv2+CE | hyphenation entity resolution | `url.rs` tests, `hyphenation-xml*.txt` | no | spec-java-net-uri-url |
| R39 | `jar:` and `jrt:` connections | `HX/jar.rs`, `HX/jrt.rs` | 272 | `JarURLConnection`, `URLJarFile`, `JavaRuntimeURLConnection`, `ImageReader` | GPLv2+CE | `url.rs` | `hyphenation-xml-image-files.expected.txt` | no | spec-java-net-uri-url |
| R40 | `file:` opener, `File` normalisation | `HX/external.rs`, normalisation in `LA/custom/image_files.rs` | ~174 | `FileURLConnection`, `UnixFileSystem.normalize` | GPLv2+CE | hyphenation, MappingCharFilter | `mapping-image-files.*`, `image-file-exists.txt` | trivial | spec-java-net-uri-url |
| R35b | IPv6 literal parser (found in the WP12 review, 2026-12-11) | `java/net/uri.rs` `ipv6`, `after_gap`, `hex_sequence` (and the `hex_digits`/`at_gap` helpers they use) | ~110 | `java.net.URI` (the IPv6 reference parser) | GPLv2+CE | `java::net` URI parsing (U1, U2, U3) | `java/net/tests.rs` `uri*.tsv.gz`, `resolve*.tsv.gz` | no | spec-java-net-uri-url §2.4, `questions/wp12.md` |
| R41 | `jdk.xml` limit bookkeeping | `tika/xml/state.rs` (`Limits`); `tika/xml/entity.rs` limit checks; `HX/reads.rs` name limit and recycled-buffer refusal | ~250 | `XMLLimitAnalyzer`, `XMLSecurityManager`, `JdkConstants`, `BufferAllocator`, `ThreadLocalBufferAllocator` | GPLv2+CE | all XML parsing | `tika/xml.zip` `c*`/`l*` families, `HX/reader_cases.rs` | no | spec-jdk-xml |
| R42 | SJSXP (StAX) behaviour | `tika/xml/sax.rs` `parse_stax` and the `stax` branches in `entity.rs`, `document.rs`, `element.rs`, `document11.rs`, `input.rs` | ~60 | `XMLStreamReaderImpl`, `PropertyManager`, `XMLInputFactoryImpl` | GPLv2+CE | `tika/pdf/extract/xfa.rs` | PDF packs with XFA | no | spec-jdk-xml |
| R41b | Pooled-buffer tracking (found in the WP13 review, 2026-12-10) | `tika/xml/state.rs` `Entity::written`/`fresh` and the checks reading them; their initialisers in `tika/xml/entity.rs`; `tika/xml/input.rs` UCS reader `written`, the `fresh` argument of `Reader::ucs`, the byte-store helper; `HX/reads.rs` the `odd` per-byte map, its updates in `read_ucs2`, and the module doc's buffer-pool paragraph | ~120 | `ThreadLocalBufferAllocator`, `BufferAllocator` (the scanned entity's and the UCS reader's pooled buffers) | GPLv2+CE | all XML parsing (C1, C2, C4) | `tika/xml` `pool.tsv` (WP13), `HX/reader_cases.rs` | no | spec-jdk-xml §3.4, §4 |
| R43 | Class-name validation | `LA/custom/osgi/class_name.rs` | 247 | `Class.c`, `check_classname.c`, HotSpot `systemDictionary.cpp` | GPLv2+CE; **GPLv2 only** (HotSpot) | OSGi `for_name` | `class_name.rs` tests, `classpath-resolution.*` | no | spec-jdk-classloading |
| R44 | Platform-loader resource rules | `builtin_resource` in `LA/custom/osgi/mod.rs` (the rest is Felix, keep) | small | `BuiltinClassLoader.findResource` | GPLv2+CE | resources, analyzers, DTD lookup | `osgi/tests.rs` | n/a | spec-jdk-classloading |
| R45 | DCTFilter + `JPEGImageReader` state | `tika/pdf/filter/dct/mod.rs` | 586 | `JPEGImageReader.java` (+ PDFBox `DCTFilter`, Apache) | GPLv2+CE + Apache-2.0 | PDF `DCTDecode` | `dct/tests.rs` over `pdf-dct.pack.zip` (4340 vectors) | no | spec-java-imageio-jpeg |
| R46 | Native JPEG glue | `dct/native.rs` | 695 | `imageioJPEG.c` (+ libjpeg `jdapimin`, `jdinput`) | GPLv2+CE + IJG | dct | same | no | spec-java-imageio-jpeg |
| R47 | JPEG metadata parser | `dct/metadata.rs` | 876 | `JPEGMetadata`, `JPEGBuffer`, `MarkerSegment` and subclasses, `JPEGHuffmanTable` | GPLv2+CE | dct | same | no | spec-java-imageio-jpeg |
| R48 | `ImageInputStream` model | `dct/stream.rs` | 141 | `ImageInputStreamImpl`, `MemoryCacheImageInputStream` | GPLv2+CE | dct | same | no | spec-java-imageio-jpeg |
| R49 | `ICC_Profile` acceptance | `dct/icc.rs` | 164 | `ICC_Profile.getInstance`, `ProfileDataVerifier` | GPLv2+CE | dct | same | no | spec-java-imageio-jpeg |
| R50 | `readImage` / scan driving | `dct/scan.rs` | 329 | JDK `readImage` glue over libjpeg `jdmaster`, `jdinput`, `jdcoefct` | GPLv2+CE + IJG | dct | same | no | spec-java-imageio-jpeg |
| R51 | JDK LittleCMS glue | `dct/lcms/mod.rs` (error handler and format) and parts of `dct/lcms/transform.rs` | ~210 | `LCMS.c`, `LCMS.java`, `LCMSTransform`, `ICC_ColorSpace`, `ColorConvertOp` | GPLv2+CE | dct | same | no | spec-java-imageio-jpeg |
| R52 | `AffineTransform` width mapping | `tika/pdf/font/affine.rs` | 156 | `java.awt.geom.AffineTransform` | GPLv2+CE | Type 1 / Type 1C fonts | `affine.rs` test, pdf-font/pdf-text vectors | no (`euclid` differs on signed zero and NaN) | spec-java-awt-geom |
| R53 | `Path2D` segment model | `Shape` in `tika/pdf/font/charstring.rs` | ~90 | `java.awt.geom.Path2D` | GPLv2+CE | charstring `seac` | charstring tests | no | spec-java-awt-geom |
| R54 | SMF (MIDI) reader | `tika/midi/smf.rs` | 425 | `StandardMidiFileReader`, `Track`, `Sequence`, `MetaMessage` | GPLv2+CE | MIDI, audio | `tika_midi_tests.rs` + `midi.zip` (563) | no | spec-java-sound |
| R55 | RIFF audio readers | `tika/audio/riff.rs` | 370 | `RIFFReader`, `WaveExtensibleFileReader`, `WaveFloatFileReader` | GPLv2+CE | audio | `tika_audio_tests.rs` + `audio.zip` (581) | no | spec-java-sound |
| R56 | WAVE/AU/AIFF readers | `tika/audio/sun.rs` | 270 | `WaveFileReader`, `AuFileReader`, `AiffFileReader`, `SunFileReader` | GPLv2+CE | audio | same | no | spec-java-sound |
| R57 | `Properties.load` key/value split (found in the kept-file audit, 2026-12-11) | `java/properties.rs` `split_java_property` | ~38 | `Properties.load` | GPLv2+CE | `store/manifest.rs`, `index/lucene/layout.rs` | `java/properties.rs` tests and the callers' tests | no | the `Properties.load(Reader)` Javadoc (key, separator and whitespace rules); probe edge cases first |
| R58 | `Random.nextInt(bound)` body (found in the kept-file audit, 2026-12-11) | `java/random.rs` `JavaRandom::next_int`; the private copy in `tika/pdf/text/bidi/tests.rs` | ~20 + ~20 | `Random.nextInt(int)` | GPLv2+CE | approximate counter, bidi test vectors | `approximate_counter` tests, bidi vector regeneration | no | spec-java-random (the `@implSpec` procedure of `nextInt(int)`) |

**Total to rewrite: about 30,000 lines in 56 entries** (plus the later-found R23b, R29b, R35b, R41b, R57 and R58, a few hundred lines). By area:

| Area | ~lines |
|---|---|
| Regex | 5,300 |
| Text/i18n (collation, break iterators, bidi, casing) | 5,200 |
| Hash collections (four HashMap copies) | 4,500 |
| JPEG / ImageIO / AWT / sound | 4,300 |
| Charsets and readers | 4,100 |
| URI / URL / XML limits / class loading | 3,800 |
| Legacy date/time and number parsing | 1,850 |
| zip drivers | 1,550 |

## 2. Permissive-origin ports and independent code (keep)

| Entry | froe path(s) | ~lines | Origin | Licence | Note |
|---|---|---|---|---|---|
| zlib deflate engine | `zlib/deflate/*`, `zlib/trees.rs`, `zlib/trees/tree_construction.rs` | 2120 | zlib 1.3.1 `deflate.c`, `trees.c` (the JDK copy is byte-identical to upstream apart from an Oracle header) | zlib | **Done (WP-L):** re-attributed to madler/zlib v1.3.1, all 16 files verified identical to upstream apart from the header, marked as altered; notice in `THIRD-PARTY.md`/`LICENSES/zlib-1.3.1.txt`. No crate is bit-identical (`zlib-rs` follows zlib-ng; `libz-sys` main bundles zlib 1.4). |
| zlib inflate engine | `zlib/inflate/*`, `zlib/adler32.rs` | 1424 | zlib 1.3.1 | zlib | Same as the deflate engine. |
| libjpeg 6b decoder core | `tika/pdf/filter/dct/{markers,entropy,output}.rs` (+ IJG parts of `scan.rs`, `native.rs`) | ~1550 | jpeg-6b `jdmarker.c`, `jdhuff.c`, `jdphuff.c`, `jidctint.c`, `jdsample.c`, `jdcolor.c`, … | IJG (the JDK copy carries the IJG notice only) | **Done (WP-L):** re-attributed to IJG 6b and checked against `jpegsrc.v6b`; the JDK's deltas (unknown marker as warning, duplicate scan component, APP0 rule, saved APP1) are listed in the file headers and `THIRD-PARTY.md`; the IJG README is `LICENSES/IJG-jpeg-6b-README.txt`, and `NOTICE` carries the "based in part on the work of the Independent JPEG Group" line. |
| LittleCMS 2.17 engine | `dct/lcms/{curve,interpolate,link,lut,mpe,number,optimize,pcs,pipeline,profile,tags,types}.rs` | ~4450 | lcms2 2.17 | MIT (the JDK copy adds an Oracle GPL preamble) | **Done (WP-L):** re-attributed to upstream lcms2 2.17 (all 29 JDK files identical to it apart from the preamble); notice in `LICENSES/lcms2-2.17.txt`. |
| libm for LCMS | `dct/lcms/libm/*` | 964 | Arm optimized-routines `exp`/`log`/`pow`; fdlibm `log10` | MIT OR Apache-2.0 WITH LLVM-exception; Sun permissive | **Done (WP-L):** algorithms and table constants match Arm optimized-routines `v24.01` in its default configuration (glibc's copies differ only by macros and removed `#if` branches); `log10` matches netlib fdlibm. Re-cited; `LICENSES/arm-optimized-routines.txt`. |
| Xerces ports | `HX/{mod,content,declarations,document,dtd,entities,input,namespaces,setup,subset,version,xerces_uri,system_id,chars,loads}.rs` and the rest of `HX/reads.rs`; `tika/xml/*` (except R41/R41b/R42); `tika/pdf/extract/xmp/dom.rs` | ~14,000 | JDK-internal Xerces (`com.sun.org.apache.xerces.internal.*`) | Apache-2.0 (header: Oracle copyright + Apache text) | Keep. **Done (WP-L):** Xerces NOTICE in `NOTICE`, the message texts listed in `THIRD-PARTY.md`. |
| Xerces-reader half of decoding | `HX/decode.rs` (Xerces readers) | ~450 | Xerces `impl/io` | Apache-2.0 | Keep. The JDK seam goes through R16/R17. |
| `NFC` for `(?c)` | `regex/normalization.rs` | 100 | UAX #15 over dumped tables | public | independent |
| Unicode table glue | `regex/unicode/mod.rs`, `names.rs` | 306 | — | — | independent; review after the rewrite |
| Hand-matched fixed patterns | `LA/custom/char_filters/mapping_rules.rs`, `tika/htmlcharset/mod.rs`, `tika/detect/regex.rs` | ~750 | Lucene/Tika patterns, public regex semantics | Apache-2.0 | independent, except `mapping_rules.rs` `parse_hexadecimal` (R29b) |
| `String.hashCode`, MapRecord hash | `hashing.rs` | 154 | Javadoc formula; Oak | — | independent |
| `java.util.Random` | `java/random.rs`; `JavaRandom` in `tika/pdf/text/bidi/tests.rs` | 125 | LCG published in the `Random` Javadoc | — | independent, except `next_int` and its test copy (R58). `approximate_counter.rs` used to return 0 for bound ≤ 1 without drawing; **fixed (WP-L)**, `nextInt(1)` now consumes a draw as Java's does. |
| HashMap `toString` / closed-form order | `tika/flv/amf.rs`, `LA/custom/arguments.rs`, test spread helpers | small | Javadoc formats, probe facts | — | independent; could reuse the new collections module |
| `Double.toString` (segment store) | `content/property.rs` `double_to_text` | 100 | Javadoc (JDK 19+) rule over Rust shortest digits | — | independent; agrees with Java |
| `Float`/`Double.toString` in Tika | `tika/javanum/mod.rs`, `tika/pdf/cos.rs` `java_float_string`, `tika/jlang/mod.rs` | ~600 | Javadoc | — | independent. The two latent subnormal bugs are **fixed (WP-L)**: `javanum` and `cos.rs` now delegate to `jlang`, tested against the image for float bits 1–80 and double bits 1–30. |
| `Double.parseDouble`, integer/BigDecimal helpers | `java/floating.rs`, the rest of `java/numbers.rs`, `writer/content_edit/model.rs`, `session/conversion.rs`, `session/constraints.rs` | ~600 | Javadoc grammar and `toString` rules | — | independent |
| Calendar helpers | `tika/javatime/mod.rs` | 155 | Hinnant `civil_from_days` (public domain) | — | independent |
| Jackrabbit ISO 8601 | `java/iso8601.rs` | 314 | jcr-commons | Apache-2.0 | permissive port |
| PDFBox / jempbox dates | `tika/pdf/extract/dates.rs`, `xmp/date.rs` | 578 | PDFBox, jempbox | Apache-2.0 | Rewire to the new calendar API. |
| `Properties.load` | `java/properties.rs` | 199 | Javadoc grammar (restructured) | — | Keep, except `split_java_property` (R57; kept-file audit, 2026-12-11). Comment scrubbed (WP-L). |
| `URLEncoder` | `java/url_encoder.rs` | 232 | Javadoc rules + vectors | — | Keep. Comment scrubbed (WP-L). |
| Charset seams | `tika/charsets.rs`, `LA/custom/charsets/mod.rs`, `tika/pdf/extract/utf8.rs`, `LA/language/hunspell/charset.rs` | ~450 | API use | — | independent |
| Charset table loader | `java_charset/tables.rs` | 270 | froe format, but keyed by JDK private field paths | — | **Done:** retired in WP4b; the clean-room `java_charset/table.rs` reads the probe-generated tables (spec-java-charsets §4.2). |
| CRC-32, MD5, SHA-256, SHA-384/512 | `checksum.rs`, `md5.rs`, `sha256.rs`, `tika/pdf/crypt/sha512.rs` | ~900 | RFC 1952, RFC 1321, FIPS 180-4 | — | independent |
| AES / JCE behaviour | `tika/pdf/crypt/aes.rs` | 520 | FIPS-197 cipher; padding hold-back and exception texts are JDK facts | — | Keep. `CipherCore` comments rewritten as observable behaviour (WP-L); re-establish the facts by the probes in spec-java-crypto. |
| JCA algorithm-name lists | `DIGEST_ALGORITHMS`, `PBKDF2_ALGORITHMS` in `writer/content_edit/users/validators.rs` | ~60 | hand-transcribed from `SunEntries`/`KnownOIDs`/`SunJCE` | facts | Keep as data. **Checked (WP-L):** both lists equal what the image's public JCA API reports (`Security.getProviders()` services plus `Alg.Alias.*` keys); comments re-cited to that probe. |
| Image file-system model | `LA/custom/image.rs` | 474 | Linux semantics + probe data | — | independent |
| OSGi / Felix delegation | `LA/custom/osgi/mod.rs` (except R44), `tables.rs` | ~550 | Felix 7.0.5 | Apache-2.0 | permissive port |
| Lucene/Tika/PDFBox/ASM ports | e.g. `zlib/lucene.rs`, `tika/pdf/filter/{flate,predictor,mod}.rs`, `tika/class/*` (ASM, BSD-3), `tika/midi/mod.rs`, `tika/audio/{mod,stream}.rs`, `tika/jbig2/mod.rs`, `tika/ttf/cmap.rs`, `LA/language/thai/mod.rs`, `LA/custom/filters/thai/mod.rs`, `collation/{mod,collator}.rs`, `LA/custom/analyzers/legacy/dutch.rs`, `char_array_set.rs` | — | Apache-2.0 / BSD-3 | — | Keep. Where these call a rewritten entry, they need re-pointing only. |
| JDK exception values | `LA/custom/error.rs` and similar message constants | — | observable message formats | — | independent |

## 3. Data, kept

These tables were dumped from a running JDK or derived from Unicode, IANA or
CLDR data. **(R)** marks dumps whose current format mirrors JDK internals, or
whose generator reflects on private fields. Keep the data, but regenerate it
through the public API when the consuming module is rewritten.

* Regex / Unicode:
  * `regex/unicode/{general_category,properties,case_mapping,script,block}.rs` (WP1 deleted `decomposition.rs` and `composition.rs`), `regex/unicode/names.bin` (R: `scripts/GenerateRegexTables.java` uses `--add-opens` for the `forName` key sets; since WP1 it no longer reads `jdk.internal.icu`).
  * `LA/unicode/lower_case.rs`, `tests/fixtures/java-lower-case-table.tsv`.
  * *(Deleted by WP1: `LA/custom/data/jdk/jdk21-character.bin` and `collation-normalization.bin`, replaced by `src/java/unicode/{character,normalization}.txt`; the PDF `hex_digits.rs`, `presentation_forms.rs`, `diacritics.rs` and the `CHARACTER` table of `directionality.rs`. The generators no longer write them.)*
  * *(Deleted by WP8: `LA/language/stemmers/data/jvm-characters.tsv`; the stemmers read `src/java/unicode/` through `crate::java`.)*
* Break iteration and collation:
  * *(Deleted by WP8: `LA/language/stemmers/data/jvm-word-breaks.tsv`, `LA/custom/data/jdk/WordBreakIteratorData`, `LA/custom/data/jdk/thai/{WordBreakIteratorData_th,thai_dict}`; replaced by the black-box model data `src/java/break_iterator/word-break.txt` and the word list `thai-words.txt`.)*
  * *(Replaced by WP9: `LA/custom/data/jdk/collation-rules.txt` is now `collation-rules.tsv`, re-dumped through the public `RuleBasedCollator.getRules()` by `tests/fixtures/clean-room/wp9-collator/CollatorProbe.java data`.)*
* Bidi and PDF Unicode: `tika/pdf/text/bidi/tables.rs`; `tika/pdf/font_data/unicode/*.rs` (+ `tika/pdf/text/unicode.rs` accessor).
* Time zones:
  * `tika/javatime/zones.txt` (IANA tzdb; R: dumped by reflection, the layout mirrors `ZoneInfo`).
  * `tika/javatime/zone_names.txt` (CLDR; R).
* Charsets: `java_charset/data/charsets.bin` (1.0 MB; R: `GenerateCharsetTables.java` reflects on private decoder fields). Retired: deleted with the earlier multi-byte port in WP4b; the generator was deleted after the WP4b review.
* XML and class loading:
  * `LA/custom/data/jdk/xml-chars.txt`, `xerces-encoding-map.txt` (Apache origin anyway).
  * `LA/custom/data/jdk/osgi-classes.txt`, `LA/custom/data/osgi/bundles.txt`, `files.rs`.
* Image recordings: `LA/custom/data/image/{files,jrt}/{listing.txt,contents.bin}`, `image/jar/opens.txt`. See §6: the `contents.bin` files contain verbatim prefixes of JDK files.
* JPEG / colour:
  * `tika/pdf/filter/dct/lcms/sRGB.pf` (re-dumpable via `ICC_Profile.getInstance(CS_sRGB).getData()`).
  * `dct/lcms/libm/tables.rs` (Arm optimized-routines data).
  * Static zlib tables inside `zlib/trees.rs` and `zlib/inflate/tables.rs` (zlib licence).
* Other: the Unicode `Nd` zero tables in `java/numbers.rs`, `tika/jlang/mod.rs` and `tika/odf/support.rs`; the tiny-subnormal test vectors in `tika/jlang`.
* Black-box vectors and their generators: all of them, including
  * `regex/corpus.tsv`, `tests/fixtures/java-regex-matcher/*`, `crates/froe-cli/tests/interop/judge/RegularExpressionVectors.java`;
  * `tests/fixtures/{java-uri-verdicts.tsv,java-url-encoder-vectors.tsv,image-file-exists.txt}`;
  * `tests/fixtures/zlib-deflate/*`, `tests/fixtures/java_charset/{hashes,malformed,roundtrip}.tsv`, `tests/fixtures/java-concurrent-hash-set/*`;
  * the `tests/fixtures/tika/*` packs (`zip.zip`, `xml.zip`, `pdf-*.pack.zip`, `audio.zip`, `midi.zip`, `jbig2.zip`, `mime.zip`, …);
  * the `lucene-custom-analysis` and `lucene-language` vectors (`collation*`, `thai.*`, `lower-case-sigma.vectors.txt`, `data.z` packs, `jdk-decoders.txt`, `classpath-resolution.*`, `hyphenation-xml*.txt`).

### Owner decisions on data

**Resolved:** the owner decided that JDK-derived data may be committed freely. All three items below are kept as data; their provenance is recorded in `THIRD-PARTY.md`. A rewrite that needs one of them in another shape regenerates it through the public API.

1. **Thai break resources.** `LA/custom/data/jdk/WordBreakIteratorData`, `LA/custom/data/jdk/thai/WordBreakIteratorData_th` and `thai/thai_dict` are verbatim JDK runtime resources.
   * The two `WordBreakIteratorData*` files are build outputs compiled from GPLv2+CE rule sources, in a JDK-private format.
   * `thai_dict` content is MIT-style (Royal Institute / NECTEC); retain the `thaidict.md` notice.
   * Recommendation: replace them with black-box products (a plain Thai word list, and per-code-point break classes fitted from probes). See spec-java-breakiterator.
2. **Image recordings.** `LA/custom/data/image/{files,jrt}/contents.bin` (~4 MB each) and `osgi-files/.../metacity-theme-1.xml` redistribute verbatim bytes of GPLv2+CE JDK files inside an Apache-2.0 crate.
3. **Algorithm-name lists.** The `validators.rs` algorithm-name lists should be regenerated by probe; currently they are transcribed from source.

## 4. Quarantine: documents implementers must not read

**Withdrawn at close-out (2026-12-11, process.md §5 step 4).** The whole-file
entries below are now one-line pointers to their spec, and each listed section
is deleted or replaced by a one-line pointer. The list is kept as a record.

Extracted from JDK source:

* `docs/analysis/java-regex.md`: whole file (pseudo-code with JDK internal names; §10 prescribes a "structural port").
* `docs/analysis/java-charsets.md`: whole file.
* `docs/analysis/lucene-collation.md`: whole file.
* `docs/analysis/zlib-deflate.md`: §1.2 (Java driver) and the `Inflater`/`Inflater.c` paragraph in §3. The zlib parts are fine if they cite upstream.
* `docs/analysis/tika-zipdocs.md`: "Sources read" paragraph and §1 (the zip layer).
* `docs/analysis/lucene-thai-word-filter.md`: "Sources", "Iterator quirks reproduced", "Unreached branches".
* `docs/analysis/lucene-language-thai.md`: §1 source table, §2, §3, §6.
* `docs/analysis/lucene-language-stemmers.md`: the "Lower-casing" bullet.
* `docs/analysis/lucene-language-hunspell.md`: §6 "Decoding" paragraphs; ~l.150–160.
* `docs/analysis/lucene-custom-analysis.md`:
  * ~l.750–760 (final sigma);
  * the §3 hyphenation bullets "The JDK's reader's reads" and "System identifiers";
  * "The image's files";
  * the "Refused, decided" items on `BufferAllocator`/`URLJarFile`;
  * §7 "Classes" step 1.
* `docs/analysis/tika-xml.md`: §2 "Input" (StreamDecoder) and "Buffers" bullets.
* `docs/analysis/tika-docs.md`: MIF "First fill" bullet.
* `docs/analysis/tika-media.md`: §1 AudioParser, §2 MidiParser; ~l.221–225.
* `docs/analysis/tika-parsers.md`: §5 DCT bullet (~l.296–310), DCT gap note (~l.420), ~l.348–349, ~l.660–675.
* HashMap internals paragraphs:
  * `write-session-semantics.md` §4.3 (~l.561–581) and ~l.1263;
  * `write-registration-and-blobs.md` §0.3 (~l.90–115) and ~l.503;
  * `write-user-management.md` ~l.535–560;
  * `write-index-lifecycle.md` ~l.1239–1242;
  * mild: `write-access-control.md` §2.5.1 (also miscounts "eight" names, the true count is nine), `lucene-4-7-codec.md` ~l.2046–2056, `index-lucene-storage.md` ~l.118–130.
* Module doc comments and in-code comments of every R-entry (they go with the code). Their `git log -p` history is also off-limits.

Dirty-room tools (generators that reflect on JDK internals). These must not be handed to implementers; their outputs are data:

* `scripts/GenerateRegexTables.java` (deleted after WP7 landed: the clean-room engine reads its own probe-dumped tables in `regex/data/`, and the generator's old `regex/unicode/` outputs are gone)
* `tests/fixtures/java_charset/GenerateCharsetTables.java` (deleted after the WP4b review, with the Hunspell `CharsetTries.java` and `pack_charsets.py`)
* `CollationData.java`, `StemmersJudge.java` (its reflective `tables` and `breaks` modes removed after the WP8 review), `ThaiJudge.java`; `ThaiBreakData.java` and `WordBreakData.java` were deleted after the WP8 review (the public-API sigma vectors moved to `SigmaVectors.java`)
* `TzDump.java`, `ZoneNames.java`
* `tests/fixtures/tika/generator/PdfFontDataTables.java` and `PdfFontDataVectors.java` (they reflect on `jdk.internal.icu.impl.UBiDiProps` for the bidi classes they dump), and `PdfBidiVectors.java` (its reflective `tables` mode, which only the deleted R30 port read, was removed at close-out; its `vectors` mode uses public `java.text.Bidi` and PDFBox only)

Tests whose comments or identifiers restate JDK internals (the vectors stay; implementers get the vectors only, and the harness is rewritten):

* `regex/tests.rs`, `regex/matcher_tests.rs`
* `java_hash/tests.rs`, the `concurrent_set` and `immutable_set` tests
* the `tika/pdf/font/java_hash.rs` tests, `tika/jlang/hash_map/tests.rs`
* the unit tests in `java_inflater.rs`, `java_deflater.rs`, `buffered.rs`
* `collation/tests.rs`

## 5. Spec files

| Spec | Covers entries |
|---|---|
| spec-java-regex.md | R1–R5 |
| spec-java-hash-collections.md | R6–R11 (+ `String.hashCode`, `toString` formats) |
| spec-java-random.md | `java.util.Random` (published algorithm; consumers' needs) |
| spec-java-zip.md | R12–R15 (+ zlib engine contract, CRC-32, Adler-32) |
| spec-java-charsets.md | R16–R17 (173-row charset/alias table) |
| spec-java-io-text.md | R18, `Properties`, `URLEncoder` |
| spec-java-collator.md | R19–R23 |
| spec-java-normalizer.md | R24 and the NFC/NFKC needs of regex and PDF |
| spec-java-breakiterator.md | R25–R26 (+ data replacement) |
| spec-java-string-character.md | R27–R28, `Character` predicates, exception messages |
| spec-java-bidi.md | R30 |
| spec-java-number-text.md | R28–R29, `Double`/`Float.toString`, `parseDouble`, `BigDecimal` subset |
| spec-java-legacy-datetime.md | R31–R34 (+ ISO 8601, Tika `DateUtils`) |
| spec-java-net-uri-url.md | R35–R40 |
| spec-jdk-xml.md | R41, R41b, R42 (+ per-file licence map of the JDK XML stack) |
| spec-jdk-classloading.md | R43–R44 |
| spec-java-imageio-jpeg.md | R45–R51 (+ which layers come from IJG/lcms2/Arm upstream) |
| spec-java-awt-geom.md | R52–R53 |
| spec-java-sound.md | R54–R56 |
| spec-java-crypto.md | AES/JCE behaviour, JCA name availability (keep entries; re-derivation by probe) |

## 6. Surprising findings and risks

1. **The regex engine is not clean-room despite its header.** `regex/mod.rs` says it was "written from the specification (never from the JDK source)". But that specification (`docs/analysis/java-regex.md`) was itself read from the OpenJDK sources and prescribes a structural port. The node kinds map one-to-one onto `Pattern`'s inner classes, and commit `ec3f578` calls it "a port of the JDK 21 matcher's design". A paraphrase layer does not make code clean.
2. **Duplication multiplies the GPL surface.** froe has:
   * four HashMap ports (~3.6k lines);
   * three `java.net.URI` parsers (one copies the JDK's bitmask constants verbatim);
   * three `StreamDecoder` copies;
   * two word-break iterators;
   * two or three lower-casing paths;
   * three `Double.toString`, three `Float.toString` and at least five `parseInt` implementations.

   The rewrite should produce one module per JDK behaviour (see process.md).
3. **(Resolved in WP-L: re-attributed; `NOTICE`, `THIRD-PARTY.md` and `LICENSES/` added.)** **zlib is clean once re-attributed.** The JDK's bundled zlib 1.3.1 is byte-identical to upstream apart from an Oracle GPL header. Re-attributing it to madler/zlib makes the 3.5k-line engine permissive. **froe currently ships no zlib, IJG, LittleCMS, Xerces or Arm notices at all**, and the zlib and IJG licences require them.
4. **(Resolved in WP-L: it matches upstream Arm `v24.01` and fdlibm; re-cited.)** **The libm port must be checked.** It may have been read from glibc's LGPL-2.1+-headed copies of Arm optimized-routines. It must be confirmed identical to upstream Arm and re-cited.
5. **HotSpot code is GPLv2 without the Classpath Exception.** `osgi/class_name.rs` transliterates part of `systemDictionary.cpp`.
6. **Latent bugs found during the analysis (confirmed against the image):**
   * *(Fixed in WP-L.)* `tika/javanum` `float_to_string` mis-renders the float subnormals with bits 21, 29 and 71 (`3.0E-44`; Java prints `2.9E-44`).
   * *(Fixed in WP-L.)* `tika/pdf/cos.rs` `java_float_string` mis-renders all nine tiny subnormals (`Float.MIN_VALUE` comes out as `1.0E-45`, Java prints `1.4E-45`).
   * *(Fixed in WP6: the class and message match, checked by `wp6-zip/names.tsv.gz`.)* A malformed UTF-8 zip entry name raises `IllegalArgumentException: malformed input off : 0, length : 1` in Java. froe reports `MalformedInputException`; the tests compare the class only. *(Lives in R14; left to the rewrite. spec-java-zip §3.1 now carries a probed table of offsets and lengths, and §10 requires it.)*
   * *(Fixed in WP-L, test replaced by probed vectors.)* `Properties.store` rendering in `index/lucene/layout.rs` writes U+007F–U+00FF raw, where the JDK escapes them as `\uXXXX`. A layout test asserts the non-JDK form.
   * froe reads `.properties`/manifest files as UTF-8 (`load(InputStream)` is ISO-8859-1).
   * The hyphenation XML reader enforces only the name limit, not the `jdk.xml` entity-expansion/size limits (which apply even without secure processing). An expansion bomb behaves differently.
   * *(Fixed in WP-L.)* `approximate_counter` skips a `Random` draw for bound ≤ 1.

   The unmarked ones are out of scope for this analysis. The specs record the Java behaviour, so the rewrite will fix them unless the owner decides otherwise.
7. **Nondeterministic Java behaviour.** `Set.copyOf` order depends on a per-JVM random salt. froe pins salt 0, which probes confirm is one of the outcomes Java produces. The persisted `indexRules` order of old-format index definitions depends on it.
8. **The highest-risk rewrites are:**
   * HashMap/ConcurrentHashMap tree bins (order depends on red-black tree shape);
   * JPEG metadata buffer-window error quirks;
   * collation rule pre-normalisation overflow faults (reproduced as exact AIOOBE messages);
   * `x-JISAutoDetect` (output depends on read cut points);
   * Thai dictionary segmentation.

   For each of these the owner may need to accept residual divergence on adversarial inputs.
9. **Kept-file audit (dirty-room analyst, 2026-12-11).** After the WP9 review found
   JDK-derived key building in a file kept as Lucene-side (R23b), every kept file next to
   or called by an R-entry area was checked. The check covered the Lucene analysis tree,
   the Tika tree outside the R-rows, `java/`, `java_number/`, the hashes and the writer's
   Java helpers.
   * **Method.** Each file's history was read; 429 of the files came in with a single
     import commit, so history alone decides little. Each file was matched against the
     non-public member names of the OpenJDK 21.0.10 sources. Every function that
     reproduces JDK behaviour was compared with the JDK method it models.
   * **Three small regions are JDK-derived:** R29b, R57 and R58 (§1), about 100 lines.
   * **Comments only:** 22 comments in kept files that named JDK-internal classes or
     methods were neutralised.
   * **Everything else is clean:** it follows Lucene, Tika, PDFBox, Oak, Jackrabbit or
     Felix code, public standards, the Javadoc or probe data. The `Integer.parseInt`
     copies in `tika/javanum/mod.rs` and `tika/odf/support.rs` are independent in
     structure, so they are not R-entries.

## 7. Close-out audit (2026-12-11)

Dirty-room analyst, on `develop` at `2f6157fc`.

### 7.1 R-rows

* **Paths.** Every R-row path that is gone has a deletion commit. Every R-row path that exists was either deleted by its cut-over and re-added by the rewrite, or rewritten in place by its package. The in-place rewrites are `java_hash.rs`, `java_hash/concurrent_set.rs` and `java_hash/immutable_set.rs` (WP3), and `java_charset/mod.rs` and `java_charset/stream.rs` (WP4a).
* **Partial-function rows.** R27, R28/R29, R41/R41b/R42, R44, R53, R23b, R29b, R35b, R57 and R58: the cut functions are gone or replaced by the reviewed rewrites.
* **Removed lines that survive.** For each cut-over or rewrite commit, every removed line of 40 or more characters that still appears verbatim in the tree was checked. Every survivor falls into one of these groups:
  * public API signatures rebuilt from callers;
  * observable Java, zlib, libjpeg or LittleCMS messages;
  * constants fixed by a standard or a spec (Unicode general categories, the UTF-16 surrogate formula, civil-date arithmetic, JPEG limits);
  * the generated-file headers of permissive data;
  * test-harness code;
  * generic Rust idiom.

  None is a leftover of an old port.

### 7.2 Recursive leftover check

The check covered `crates/`, `docs/` and `scripts/`. It looked for:

* the JDK-private identifiers that the similarity reviews listed, in both their Java and snake-case forms;
* the module paths that the cut-overs deleted;
* comments citing JDK source files, `jdk21u` paths or line numbers.

**No region needs an independent rewrite.**

Hits outside `docs/clean-room/` and the withdrawn analysis sections, all benign:

* **Data and fixtures.** JDK class names appear in recorded image data (`osgi-classes.txt`, `jrt/listing.txt`) and in Unicode character names.
* **Ordinary words.** Some clean-room names coincide with ordinary words, for example `last_strong` in `java/bidi/sequence.rs`, a UAX #9 term, and `default_century_start` in `tika/javatime/date_format.rs`.
* **Build facts.** `tika/pdf/filter/dct/lcms/number.rs` names the LittleCMS compile flags from the JDK's makefile (a build fact, not code).
* **Test inputs.** `GenPdfDct.java` and `pdf-dct/README.md` name a test ICC profile from the JDK's test tree as a probe input.

Follow-ups (none is port code). Items 1–3 were applied in the close-out follow-up; item 4 was left by decision:

1. **Comments that cite the withdrawn whole-file documents.** These comments name `docs/analysis/java-regex.md` or `java-charsets.md`, which are now pointer stubs. Each should cite `spec-java-regex.md` or `spec-java-charsets.md` instead. The sections map as follows:
   * java-regex §1.2 and "site B" → spec §1;
   * §5.9 → spec §6.9;
   * §9 → spec §9;
   * §12 → spec §10.

   The comments are in:
   * `writer/content_edit/session/constraints.rs`;
   * `LA/custom/filters/java_pattern.rs` (two);
   * `index/lucene/documents/name_pattern.rs`;
   * `index/value_pattern.rs`;
   * `crates/froe-cli/tests/interop/content_edit_session.rs`;
   * fixtures `lucene-custom-analysis/families_pattern_bounds.py`, `java-regex-matcher/README.md` and `MatcherVectors.java` (two), `java_charset/README.md`, and `tika/xml/README.md`.
2. **Dirty-room generators not listed in §4** (now listed there). These reflect on `jdk.internal.icu.impl.UBiDiProps` to dump bidi classes (data: kept):
   * `tests/fixtures/tika/generator/PdfBidiVectors.java` (its `tables` mode);
   * `PdfFontDataTables.java`;
   * `PdfFontDataVectors.java`.

   `PdfBidiVectors.java`'s header still describes "froe's port of `java.text.Bidi`", and its `tables` mode writes tables for the deleted R30 port; only its `vectors` mode still feeds `pdf-text/bidi-vectors.txt`. Treat all three as dirty-room tools. Drop or annotate the stale `tables` mode.
3. **Unused export flags.** `tests/fixtures/lucene-custom-analysis/run.sh` still passes `--add-exports`/`--add-opens` for `jdk.internal.icu.*`, `sun.text` and `sun.util.locale.provider`. No source in that directory uses them any more, so they can be dropped.
4. **Historical plan.** `docs/plans/0012-complete-content-edits/tasks/1201-implement-java-regex.md` and `SCOPE.md` still name `regex/parser.rs` and `java-regex.md`. Left as they are.

### 7.3 Quarantined documents

Every §4 entry is handled:

* **Whole files.** `java-regex.md`, `java-charsets.md` and `lucene-collation.md` are now one-line pointer stubs, and the links to them in `docs/` point to the specs.
* **Partial sections** are replaced by pointers in these files:
  * `zlib-deflate.md`, `tika-zipdocs.md`, `lucene-thai-word-filter.md` and `lucene-language-thai.md`;
  * `lucene-language-stemmers.md`, `lucene-language-hunspell.md` and `lucene-custom-analysis.md`;
  * `tika-xml.md`, `tika-docs.md`, `tika-media.md` and `tika-parsers.md`;
  * the HashMap paragraphs of `write-session-semantics.md`, `write-registration-and-blobs.md`, `write-user-management.md`, `write-index-lifecycle.md`, `write-access-control.md` and `lucene-4-7-codec.md`.
* **Already rewritten by their packages:** `index-lucene-storage.md` ~l.118–130, the `HashMap` line of `tika-media.md`, and the hash-set and DCT-gap lines of `tika-parsers.md`.

`docs/` has no dangling relative links or anchors.
