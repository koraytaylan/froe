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

## Follow-up: `BufferedReader` rewrite (2026-12-10, fresh session)

No questions were asked. `BufferedReaderProbe.java` (a scripted `Reader`
logging every `read`/`ready()` call; `buffered-reader.tsv.gz` and
`buffered-reader-fuzz-seed-20261212.tsv.gz`) settled the points spec
§2.5 leaves open:

- **Refill.** One `read` of the reader below into the whole free part of
  the store, repeated while it answers 0. After the end (-1) every later
  call that needs units asks the reader again; nothing remembers the end.
  (Whether a read of exactly 8,192 units goes direct or through a refill
  is not observable: both ask the reader below for 8,192.)
- **Mark.** `mark(n)` keeps the marked units across a refill while fewer
  than `n` units were read past the mark; a refill at or beyond `n`
  invalidates it. A refill that keeps a marked stretch moves it to the
  store's front and reads only into the space left; when `n` exceeds the
  store's size the store grows to `n` at that refill. `reset()` keeps the
  mark (it can be reset to again). Messages: `Stream not marked`, `Mark
  invalid` (spec's "verify by probe" confirmed). A set mark disables the
  direct read.
- **`\r` then `\n`.** A line ended at `\r` makes the next `read()`,
  `read(cbuf…)`, `readLine()`, `skip()` and `ready()` drop a `\n` that
  comes next, even when it arrives with a later refill. `ready()` with the
  store empty in that state asks the reader below `ready()`, refills only
  if it says true, and then answers from the store or a second `ready()`
  call. `mark` records that state and `reset` restores it.
- **`skip(n)`** consumes across refills until `n` units or the end,
  without consulting `ready()`.
- **Exceptions** of the reader below propagate unchanged; units a bulk
  read had already gathered in that call are lost.

## Corrections (follow-up)

| Spec statement | Probe and case id | Observed behaviour | Spec amended |
|---|---|---|---|
| §2.5.3: "while fewer than `len` units were delivered and the underlying reader is `ready()`, it repeats" | `BufferedReaderProbe`, `buffered-reader-fuzz-seed-20261212.tsv.gz` `fuzz/0`, `fuzz/41`; `buffered-reader.tsv.gz` `pick/360` | A step that delivers 0 units (the reader below answering 0 to a direct read) ends the loop at once, without a `ready()` call; a first step of 0 returns 0. | Yes: §2.5.3 amended by the dirty-room analyst, 2026-12-10, with the other follow-up points in §2.5. |
