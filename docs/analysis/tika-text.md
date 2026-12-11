# Oak's extracted text for plain-text binaries

The `String` Oak 1.90.0 indexes as `:fulltext` for a binary whose
`jcr:mimeType` is `text/plain`, `text/csv` or `text/tsv`, reproduced in
`crates/froe/src/tika_text/` (decoding by
[`spec-java-charsets.md`](../clean-room/spec-java-charsets.md)).

## Provenance

- Oak 1.90.0, `oak-search`
  `plugins/index/search/spi/binary/FulltextBinaryTextExtractor.java`
  (`newBinary`, `parseStringValue`, `determineMaxExtractLength`) and
  `ExtractedTextCache.java`, as embedded in the image's `oak-lucene`
  bundle.
- Tika 1.28.5 (embedded): `AutoDetectParser`, `CompositeParser`,
  `DefaultParser`, `TextAndCSVParser`, `AutoDetectReader`,
  `CompositeEncodingDetector`, `html.HtmlEncodingDetector`,
  `utils.CharsetUtils`, `csv.CSVSniffer`, `mime.MediaType`,
  `sax.XHTMLContentHandler`, `sax.SafeContentHandler`,
  `sax.WriteOutContentHandler`, `sax.SecureContentHandler`.
- Image classpath facts: no commons-csv, no `juniversalchardet`, no ICU4J,
  no POI — so `UniversalEncodingDetector` and `Icu4jEncodingDetector`
  never answer and a sniffed table fails with `NoClassDefFoundError`.

## The chain

1. `newBinary` creates one `Metadata` for all values of the property:
   `Content-Type` = `jcr:mimeType` (after `tika/mimeTypes`),
   `Content-Encoding` = `jcr:encoding` only for `jcr:data`. Types other
   than exactly `text/plain|csv|tsv` (case-insensitive, whitespace
   trimmed, no parameters) do not reach this parser; no `jcr:mimeType`
   means no extraction.
2. Per value, `AutoDetectParser` rewrites `Content-Type` as parsed; an
   empty value throws `ZeroByteFileException`; any other adds four
   `X-Parsed-By`, even if the parse then fails.
3. `AutoDetectReader`: only `HtmlEncodingDetector` can answer — a `meta`
   `charset` in the first 8192 bytes (comments stripped, IANA-unsupported
   and unknown labels refused, `CharsetUtils.forName` cleanup) — or else
   the `charset` parameter of `Content-Type`, which only an earlier value
   can have set. With neither, `TikaException` → `TextExtractionError`.
4. Decoding by the JDK decoder through `InputStreamReader` +
   `BufferedReader`; one leading U+FEFF skipped.
5. `CSVSniffer` (marks 20 000 chars, `,` then `\t`, confidence via
   `Math.pow`, threshold 0.5): a table sets `Content-Type` to
   `text/csv|tsv; charset=…; delimiter=…` and fails (no commons-csv).
6. Otherwise: 4096-char reads through XHTML's invalid-character filter
   (controls, U+FFFE/FFFF, lone surrogates, 0x7F–0x9F → U+FFFD); the
   document's text is `"\n"` × (4 + metadata value count) + text + `"\n"`.
7. `WriteOutContentHandler(limit)` keeps the first `limit` chars and
   stops; reaching it keeps the text, other throwables give
   `TextExtractionError`. `maxExtractLength` < 0 means `-n × 10 000`.

`Math.pow` is a HotSpot intrinsic that no portable formula matches bit for
bit (24 of 40 000 needed values are not correctly rounded); the port
computes a portable `pow` and applies the image's per-value ULP offsets
(`src/tika_text/data/pow-deltas.bin`, n ≤ 20 000, all a sniff can need).

## API

`tika_text::extract_text(bytes, mime, encoding, resource_name)` for a
single value with default limit; `TextExtractor::new(mime, encoding,
write_limit)` + `extract(bytes, Availability)` per value for
multi-valued properties and explicit limits. Results are UTF-16 units
(`ExtractedText`), `TEXT_EXTRACTION_ERROR` on failure.

## Verification

2574 cases / 2638 values (`tests/fixtures/tika_text/`) run through
`newBinary` itself inside the image (`extract.jsp`); the Rust test
regenerates the inputs and compares every value: all match. Mutations
(sniffer threshold 0.55, chunk 4000) fail 15 and 7 cases. A separate
vector checks the 40 000 `Math.pow` values.

Inside `crate::tika`'s parse chain, `TextAndCSVParser` reads through the
same reader (`tika_text::text_and_csv`) and writes into the modelled
handler chain (`tika/registry/text_and_csv.rs`), at the top level and for
embedded documents, where only a base type of `text/plain`, `text/csv` or
`text/tsv` is sniffed. Every single-valued case above gives the same
value through `tika::parse_blob`.

## Limits (not reproducible here, integrator concerns)

- `ExtractedTextCache`: values > 16 KiB go through an executor with a
  60 s timeout (wall-clock dependent) and results are cached by blob id
  (a cached value skips the parse and leaves the metadata untouched).
  Integrated in `index/lucene/documents/extraction.rs`, which skips
  `TextExtractor` for a cached value and assumes the timeout is not
  reached.
- `SecureContentHandler`'s zip-bomb check (ratio 100, threshold 1 M) is
  unreachable: decoding never yields more than 2 chars per byte.
- `resource_name` is ignored: Oak never sets `RESOURCE_NAME`.
- Other MIME types (HTML, PDF, Office, …) are out of scope.
