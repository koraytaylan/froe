# Question log: WP4a — charsets part A

This is the question log for WP4a ([`process.md`](../process.md) §2.3,
§8): single-byte charsets, the Unicode family, REPLACE/REPORT, name
resolution, and the shared `InputStreamReader`/`BufferedReader` model.
Spec: [`spec-java-charsets.md`](../spec-java-charsets.md), part A.

The implementer asked no questions of an analyst. Everything the spec left
open was settled by black-box probes through the WP0 harness, listed
below with the vectors that pin each answer. Where a probe contradicted
the spec, the probe won (process.md §2.3), recorded under Corrections.

## Behaviour settled by probe (no question needed)

- **Which charsets are single-byte.** The spec lists the families but not
  which of the 173 are single-byte and stateless. `CharsetTablesProbe
  single-byte` decides each from its decoding of every single byte, every
  two-byte pair and random sequences: 104 are (Appendix A's single-byte
  list plus `US-ASCII` and `ISO-8859-1`). Data: `src/java_charset/data/single-byte.tsv`.
- **Where a full output stops a decode** (seen only through reporting
  reads, which surface whether a malformed or unmappable sequence was
  looked at before the output filled). Pinned by `reader.tsv.gz`, the
  `*-report` readers:
  - single-byte charsets stop before the next byte, even an erroneous
    one;
  - UTF-8 stops before a two-byte form whose bytes are all present, even
    a malformed one. Three-byte forms check their bytes first. A
    four-byte form checks its second and third bytes, then the room for a
    surrogate pair, then its fourth byte;
  - UTF-16 and UTF-32 report malformed input before checking room.
- **Reader read sizes.** When the reader reads its stream, and how many
  characters each read returns: pinned by `reader.tsv.gz` (logged
  `read` and `available` calls on the stream). The model is in
  `src/java_charset/reader.rs` and `buffered.rs`.

## Corrections (probe contradicts spec)

| Spec statement | Probe and case id | Observed behaviour | Spec amended |
|---|---|---|---|
| §2.1.2: "`utf_8` [resolves] because `UTF_8` is one [an alias]" | `CharsetTablesProbe names`, `for-name/1932` and `reader-name/6` in `src/java_charset/data/names.tsv` | `Charset.forName("utf_8")` throws `java.nio.charset.UnsupportedCharsetException: utf_8`; `new InputStreamReader(in, "utf_8")` throws `java.io.UnsupportedEncodingException: utf_8`. `UTF_8` is not among the image's aliases of `UTF-8`. | Yes: §2.1.2 amended by the dirty-room analyst, 2026-12-10. The implementation follows the probe. |
