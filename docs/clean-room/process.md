# Clean-room rewrite: process, rules and work packages

This document governs the rewrite of every entry that
[`inventory.md`](inventory.md) classifies as **GPL-derived: rewrite**
(R1–R56, about 30,000 lines). The goal is froe code whose only inputs are:

- behavioural specifications;
- public documentation;
- black-box observation of the pinned JDK.

Its outputs must be exactly as faithful as today's.

## 1. Roles

| Role | May read | Produces |
|---|---|---|
| **Dirty-room analyst** | Everything: OpenJDK source, the existing froe ports, `docs/analysis`, git history. | `spec-*.md`; answers to implementer questions (behaviour only); final similarity review. |
| **Clean-room implementer** | Only the material listed in §2.2. | New Rust modules, tests, probe programs, vectors. |
| **Coordinator** | Either side's outputs, but relays only material from §2.2 to implementers. | Work-package assignment, question log, provenance log, cut-over. |

A person or agent session that has read a JDK source file, or a froe port of
it, must not implement that area. Each session starts fresh; implementer
agents get no inherited context from dirty-room sessions. The quarantine is
**per area**. For example, someone who read `HashMap.java` may still
implement the regex engine if they never read `Pattern.java`, `Matcher.java`,
`Grapheme.java`, `CharPredicates.java`, froe's `regex/` or
`docs/analysis/java-regex.md`. Recording that history is the coordinator's
job (see the provenance log in §3).

## 2. Clean-room rules for implementers

### 2.1 Forbidden inputs

1. **No OpenJDK source** for the area: no `.java`, `.c`, `.cpp` or `.h` files and no `src.zip`. Avoid web pages that quote source, such as blog posts walking through `HashMap.java`. Also no decompiled or disassembled JDK classes or libraries (`javap -c`, decompilers, `objdump` of `libjava`).
2. **No existing froe port** of the area: none of the files listed for the R-entries, their tests' comments, their module docs, and **none of their git history** (`git log -p`, blame, old branches, PRs).
   - Implementers work in a checkout where the cut-over commit (§5) has already deleted those files.
   - They must not check out or diff earlier revisions of those paths.
3. **No quarantined documents.** This covers the files and sections listed in inventory §4, and `inventory.md` itself beyond its spec table.
4. **No dirty-room tools.** The generators listed in inventory §4 reflect on JDK internals, so implementers must not use them. Implementers may consume the **data** those tools produced (inventory §3).
5. **No reflection into JDK internals in your own probes.** That rules out `--add-opens`, `--add-exports`, `setAccessible`, `jdk.internal.*`, `sun.*` and `com.sun.*` classes, and private fields. A probe may use only public, documented API (`java.*` and `javax.*`), plus the public, documented `ImageIO`, `AudioSystem` and `MidiSystem` service APIs.

### 2.2 Allowed inputs

1. The `spec-*.md` for the work package, `process.md`, and the spec table in `inventory.md` §5.
2. Public documentation:
   - Java SE 21 API Javadoc and the JLS/JVMS;
   - The Unicode Standard 15.0 with its UAX/UTS documents (#9, #15, #29, #44) and UCD files;
   - RFC 1950/1951/1952, 2396, 3986, 1321;
   - FIPS-197 and FIPS 180-4;
   - ITU-T T.81, the JFIF 1.02 specification, Adobe TN 5116, ICC.1;
   - the SMF 1.0 and RIFF/WAVE/AIFF/AU format descriptions;
   - XML 1.0/1.1 and Namespaces;
   - the JAXP `jdk.xml` limits as documented in the `java.xml` module summary;
   - IANA tzdb and the IANA charset registry;
   - the OSGi Core specification;
   - textbook algorithms, for example the red-black tree in Cormen et al. ch. 13.
3. Permissively licensed upstream sources the specs name as allowed bases:
   - zlib 1.3.1 (madler);
   - IJG jpeg-6b;
   - lcms2 2.17;
   - Arm optimized-routines;
   - fdlibm;
   - Apache Xerces-J, Lucene 4.7.2, Tika, PDFBox, Oak, Felix and ASM;
   - permissive Rust crates (`unicode-normalization`, `icu_*`, `unicode-bidi`, …).

   Licence notices must be honoured.
4. **Black-box behaviour of the pinned image** through the harness (§4): `apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9`, Temurin 21.0.10+7.
5. The existing **black-box vectors and data** listed in inventory §3. Their generators may be used only if they use public API; regenerating them under §2.1.5 is preferred where the inventory marks them **(R)**.
6. The rest of froe: callers, `crate::` APIs, Oak/Lucene/Tika ports. This is how you learn which API surface consumers need.

### 2.3 Questions and contamination

- **Questions.** An implementer who needs a fact the spec does not give writes a question to the **question log** (`docs/clean-room/questions/<wp>.md`). The dirty-room analyst answers with observable behaviour only, ideally as a probe the implementer can run themselves, and never with code or JDK-internal structure. The log is kept as evidence.
- **Contamination.** If an implementer is exposed to a forbidden input, for example by accidentally opening an old file, they stop, record it in the provenance log, and the coordinator reassigns the area.
- **Specs are not sacred.** If a probe contradicts a spec statement (many are marked "verify by probe"), the probe wins. Record the correction in the question log; the analyst then amends the spec.

## 3. Provenance log

Each new module carries a header naming its spec, its public references and
its probe corpus, plus the statement "written clean-room; no JDK or prior-port
source consulted". The coordinator keeps
`docs/clean-room/provenance.md` with one row per work package. Each row
records:

- the implementer session(s) and the dates;
- an attestation that the §2.1 inputs were not consulted;
- the questions asked;
- the probe programs and vector files created;
- the result of the dirty-room similarity review (§6).

## 4. Differential test harness

Every work package uses one shared harness. It is built first (WP0); its
usage guide is [`harness.md`](harness.md).

1. **Probe runner.** This is a script under `tests/fixtures/clean-room/` that runs one or more single-file Java programs in the pinned image:
   - `podman run --rm --pull=never --network none … java Probe.java`, wrapped in `timeout`;
   - the container must not survive the run;
   - output is a TSV of `case-id`, input (hex or escaped), Java result, and exception class plus message when one is thrown.

   Probe sources are committed next to their output. They are public-API-only (§2.1.5), and a check greps them for `jdk.internal`, `sun.`, `setAccessible` and `--add-`.
2. **Corpora.** Every spec lists:
   - hand-picked edge cases;
   - systematic sweeps (for example every float bit pattern class, every code point, every byte pair of a DBCS);
   - **random differential fuzz**: seeded generators whose inputs are produced by the probe itself, so that Java and Rust see identical inputs.

   Vectors are stored compressed when large, as existing froe fixtures already are.
3. **Rust side.** A test helper loads a vector file and compares the result field by field, exception class and message included. Reports show the first divergences with their case ids.
4. **Gates.**
   - All new vectors pass.
   - Every pinning test named in the spec still passes, with its test body rewritten where inventory §4 says so.
   - The workspace test suite, clippy and the interop suite (`crates/froe-cli/tests/interop`) pass unchanged.
   - Byte-identical outputs that touch the segment store or Lucene indexes stay identical. The deflate vectors and Lucene codec fixtures guard this.
5. **Fuzz parity.** Each package with a parser runs a seeded random corpus of at least 10^5 cases (10^6 for regex, charsets and hash order) through both sides. CI keeps a fixed subset.

## 5. Cut-over mechanics

For each work package:

1. A dirty-room-free branch is created from `develop`.
2. The coordinator makes one commit that deletes the R-entry files. Callers are stubbed with `unimplemented!()` behind the existing internal API, or the API is narrowed to what the spec's "Scope" lists.
3. The implementer works on top of that commit only.
4. The package lands once the gates in §4.4 pass. Afterwards the quarantined `docs/analysis` sections for that area are deleted or replaced with a pointer to the spec.

Keep-classified files are not touched, except to re-point their calls. For
pure behaviour duplicates (the four HashMap copies, three URI parsers, three
`StreamDecoder` copies, two word-break iterators), the package replaces all
copies with one module.

## 6. Review

- **Correctness review.** Ordinary code review, done by a reviewer who obeys the clean-room rules for the area.
- **Similarity review.** Done by a dirty-room analyst *after* merge readiness. The analyst compares the new module against the JDK file and the old port for:
  - copied identifiers;
  - copied constants and tables not justified by the spec or data;
  - mirrored control structure.

  Findings go back to the implementer only as "rewrite region X independently", never as a diff.

## 7. Licence hygiene (not clean-room; dirty-room side may do it)

Work package **WP-L** should land before or alongside WP0:

- Add a `NOTICE` / `THIRD-PARTY` file carrying the notices of:
  - zlib 1.3.1 (zlib licence, marked as altered);
  - IJG jpeg-6b;
  - LittleCMS 2.17 (MIT);
  - Apache Xerces (the `XMLMessages` texts);
  - Arm optimized-routines and fdlibm;
  - the Thai dictionary (`thaidict.md`), if that data is kept.
- Re-attribute the provenance comments in `zlib/*`, `dct/{markers,entropy,output}.rs` and `dct/lcms/*` to the upstream sources, not the JDK copies. Verify the ported code against upstream.
- Confirm `dct/lcms/libm` matches upstream Arm optimized-routines, not glibc's LGPL-headed copies, then re-cite.
- Scrub JDK-internal comments in keep files: `java/properties.rs`, `java/url_encoder.rs`, `java_charset/tables.rs`, and the AES and validators comments.
- Owner decisions from inventory §3:
  - the Thai break resources;
  - the image `contents.bin` recordings;
  - regenerating the `validators.rs` lists by probe.

## 8. Work packages

Sizes:

| Size | Lines | Effort |
|---|---|---|
| **S** | < 1k new lines | ≈ 1 week |
| **M** | 1–2.5k | 1–2 weeks |
| **L** | 2.5–5k | 2–4 weeks |
| **XL** | > 5k, or an unusually hard behaviour to pin | 4–8 weeks |

Effort assumes one implementer (or agent team) plus probe time. Risk notes
mark where residual divergence on adversarial input may have to be accepted
by the owner.

| WP | Scope (inventory entries) | Spec(s) | Depends on | Size | Risk notes |
|---|---|---|---|---|---|
| **WP0** | Differential harness, probe runner, vector loader, public-API probe lint, CI wiring, provenance/question log skeletons | process.md | — | M | Foundation for every other WP. |
| **WP-L** | Licence hygiene (§7) | inventory | — | S | Dirty-room side. |
| **WP1** | Unicode foundation: `Character` predicates and the data accessor; Unicode 15.0 normaliser (NFD/NFKD/NFC, crate pinned to 15.0) shared by regex, collation and PDF (R24) | spec-java-string-character, spec-java-normalizer | WP0 | S | Pin the crate version and Unicode 15.0. |
| **WP2** | Number text: `Double`/`Float.toString` (one implementation; fixes the two subnormal bugs), `parseDouble`/`parseFloat` grammar, `Integer`/`Long.parse*` with messages, `BigDecimal` subset; replace R28/R29 and the duplicate `toString`s | spec-java-number-text | WP0 | S | Low. |
| **WP3** | Hash collections: one `HashMap`/`HashSet` order model (incl. tree bins, removal, `putAll`, `clear`), single-threaded `ConcurrentHashMap` key set, `Set.of`/`Set.copyOf` (salt 0), `toString` formats; replaces R6–R11 | spec-java-hash-collections | WP0 | L | Tree-bin and red-black shape: highest-risk ordering; needs the 10^6 fuzz. |
| **WP4** | Charsets: about 25 decoder families, REPLACE/REPORT, BOMs, stateful ISO-2022, `x-JISAutoDetect`, name/alias resolution; tables regenerated through public API (`charsets.bin` replacement); one `InputStreamReader`/`BufferedReader` model (replaces the three `StreamDecoder` copies, R16–R17) | spec-java-charsets | WP0 | XL | `x-JISAutoDetect` cut-point dependence. Split into WP4a (single-byte, Unicode family, readers) and WP4b (DBCS/EUC/ISO-2022/GB18030/HKSCS/JIS auto-detect) to run in parallel. |
| **WP5** | `StreamTokenizer` for the CND lexer (R18) | spec-java-io-text | WP0 | S | Low. |
| **WP6** | zip: `Inflater`/`Deflater` drivers over the kept zlib engine, `ZipInputStream`/`InflaterInputStream`/`PushbackInputStream`, `BufferedInputStream` (R12–R15) | spec-java-zip | WP0, WP4a (entry-name decoding) | M | Deflate output must stay byte-identical (Lucene stored fields). |
| **WP7** | Regex: parser, matcher, `Matcher` API, replacement, grapheme classification from probe dump, exceptions and messages (R1–R5) | spec-java-regex | WP1 | XL | Large quirk surface; the 524-case corpus plus matcher fixtures plus 10^6 fuzz. |
| **WP8** | Break iteration and casing: one word-break engine (root and `th` locales, Thai dictionary from a plain word list), JDK final-sigma lower-casing (R25–R27) | spec-java-breakiterator, spec-java-string-character | WP1 | L | Thai segmentation and data replacement (owner decision on resources). |
| **WP9** | Collator: locale resolution, rule parsing and merging, pre-normalisation, tables, elements and keys (R19–R23) | spec-java-collator | WP1 | L | Pre-normalisation overflow faults may need accepted divergence. |
| **WP10** | Bidi: evaluate `unicode-bidi` (or an ICU4J-upstream port) against the probe corpus; adapter for PDFBox's use (R30) | spec-java-bidi | WP1 | M | Multi-paragraph stitching, X9-removed levels. |
| **WP11** | Legacy date/time: hybrid `GregorianCalendar`, `TimeZone` resolution over public-API-regenerated zone data, `SimpleDateFormat` English parsing for the PDFBox/jempbox patterns, `Date.toString` (R31–R34) | spec-java-legacy-datetime | WP2 | L | DST gap/overlap and zone-name scan order "verify by probe"; tests depend on the current date (default century). |
| **WP12** | `java.net`: one RFC 2396 + JDK-deviation URI parser (acceptance, `getPath`, resolve/normalize/toString), `URL` parsing and `file`/`jar`/`jrt`/`mailto` opening, `File` normalisation (R35–R40) | spec-java-net-uri-url | WP0, WP4a (percent-decoding to UTF-8) | L | Three consumers with different index units (UTF-16 vs code point). |
| **WP13** | `jdk.xml` limits and SJSXP behaviour inside the kept Xerces ports (R41–R42); decide on the hyphenation reader's missing entity limits | spec-jdk-xml | WP0 | S | Small, but it touches two large kept parsers. |
| **WP14** | Class-name validation and platform-loader resource visibility (R43–R44) | spec-jdk-classloading | WP0 | S | Origin includes GPLv2-only HotSpot code; strict quarantine. |
| **WP15** | JPEG: `JPEGImageReader`/`imageioJPEG` behaviour, metadata parser, `ImageInputStream`, `ICC_Profile` acceptance, LCMS glue, scan driving, over the kept IJG and lcms2 cores (R45–R51) | spec-java-imageio-jpeg | WP0, WP-L (upstream re-attribution of IJG/lcms) | XL | Metadata buffer-window quirks; the 4340-vector corpus plus targeted probes; long tail expected. |
| **WP16** | AWT geometry: `AffineTransform` width mapping, `Path2D` segment model (R52–R53) | spec-java-awt-geom | WP0 | S | Signed zero and NaN. |
| **WP17** | Sound: SMF reader and the `AudioSystem` reader chain (R54–R56) | spec-java-sound | WP0 | M | 80-bit extended float, heap-refusal threshold. |

### 8.1 Schedule and parallelism

- **Wave 0 (start):** WP0 and WP-L. WP0 is on the critical path; everything else needs the probe runner.
- **Wave 1 (fully parallel once WP0 lands):** WP1, WP2, WP3, WP4a, WP4b, WP5, WP13, WP14, WP16, WP17, plus WP15 as soon as WP-L has re-attributed the IJG/lcms cores. That is up to eleven independent streams.
- **Wave 2:**
  - after WP1: WP7, WP8, WP9, WP10;
  - after WP2: WP11;
  - after WP4a: WP6, WP12.
- **Wave 3:** after each package passes its gates, cut over (§5), delete the quarantined documentation sections, and run the interop suite once for the whole programme.
- **Critical path:** WP0 → WP1 → WP7 (regex, XL), or WP0 → WP15 (JPEG, XL). With adequate parallelism, expect roughly 10–12 weeks calendar time.
- **Total effort:** roughly 40–60 implementer-weeks.

### 8.2 Ordering rationale

- **WP1 and WP2 first.** These foundations are small and shared, so later packages build on one Unicode and number layer instead of re-deriving it.
- **Priority by user-visible risk.** The packages touching what froe *writes* come first:
  - WP3 (hash order in persisted structures);
  - WP6 (deflate in Lucene stored fields);
  - WP2 (`Double.toString` in the segment store is already independent, so low risk);
  - WP7 (regex in constraints and index rules).
- **Read-only text extraction can follow.** Tika-only areas (WP10, WP11, WP15, WP17) affect only extracted text in Lucene full-text fields. They can be scheduled later if the release needs a cut.
