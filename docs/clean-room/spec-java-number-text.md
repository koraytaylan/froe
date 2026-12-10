# Clean-room spec: Java number ⇄ text conversions froe reproduces

Target: the JVM in the pinned image (Temurin 21.0.10, `apache/sling@sha256:8722cd66…`).
This document describes observable behaviour only. Statements marked *(verify by probe)*
come from the dirty room and must be re-established in the image before being relied on.
Statements marked *(probed)* were run in the image while writing this spec (probe programs
listed in §8).

Everything required here is specified by public Javadoc. No JDK algorithm needs to be
imitated: an implementation may use Rust's own shortest/exact float formatting and correctly
rounded float parsing, plus its own layout code.

## 1. Scope (who needs what)

| API surface | froe consumers (paths under `crates/froe/src/`) |
| --- | --- |
| `Double.toString(double)` | `content/property.rs` (`double_to_text`: the text written for every `DOUBLE` property into the segment store — byte compatibility with Oak depends on it); `writer/content_edit/{tree/write.rs, tree/child_order.rs, version.rs, node_types.rs, index_maintenance/node_text.rs, format/print.rs, session/conversion.rs}`; `index/lucene/documents/document_maker/similarity.rs` (`sim:` field text); `tika/flv/amf.rs` (AMF numbers); `tika/class/reader.rs` (double constants) |
| `Float.toString(float)` | `tika/afm`, `tika/ttf` (`DocVersion`), `tika/class/reader.rs`, `tika/audio` (sample rate), `tika/pdf/cos.rs` + `tika/pdf/extract/strings.rs` (`COSFloat` text) |
| `BigDecimal.valueOf(double)` = `new BigDecimal(Double.toString(d))` | `writer/content_edit/session/conversion.rs` (`DOUBLE`→`DECIMAL`) |
| `Double.parseDouble` / `Double.valueOf(String)` | `java/floating.rs` (Oak value conversions, `DOUBLE` constraints, CND defaults), `index/lucene/documents/config_util.rs`, `document_maker/conversions.rs`, `similarity.rs` |
| `Float.parseFloat` | `tika/javanum` (Type 1 font lexer, AFM/fontbox), `tika/pdf/parser/number.rs` (header version), `index/lucene/analysis/custom/java.rs` (factory arguments) |
| `Integer.parseInt` / `Long.parseLong` (radix 10, and radix 16/8 for fonts) | `java/numbers.rs` (gc.log, store.version, manifest, ISO8601 fields), `tika/jlang`, `tika/javanum`, `tika/odf/support.rs`, `tika/idml`, `tika/mp3/id3v2.rs`, `tika/dbf`, `tika/pdf/parser/number.rs`, `index/lucene/analysis/{custom/java.rs, language/args.rs}`, `index/lucene/documents/config_util.rs` |
| `new BigDecimal(String)`, `BigDecimal.toString()`, `longValue()`, `intValue()`, `compareTo` | `writer/content_edit/model.rs` (`canonical_decimal`), `session/conversion.rs`, `session/constraints.rs`, `java/numbers.rs` (`big_decimal_long_value`), `tika/pdf/cos.rs` (`COSFloat`), `tika/pdf/font/values.rs` |
| `NumberFormatException` messages | surfaced verbatim by the Oak-facing writer (`Node.setProperty` failures, index-definition errors in `config_util.rs`) and by Tika text (`tika/odf/body.rs`) |

Not needed: `DecimalFormat` formatting, `String.format` with `%f/%e/%g`, `Double.toHexString`,
`BigDecimal` arithmetic other than the listed methods. (`DecimalFormat` *parsing* of integers
inside `SimpleDateFormat` is covered by `spec-java-legacy-datetime.md` §5.)

## 2. `Double.toString(double)` and `Float.toString(float)` (JDK 19 and later)

The Javadoc of `Double.toString(double)` (and the identical text of `Float.toString(float)`)
specifies the output completely. Restated:

### 2.1 Special values
- NaN → `NaN` (no sign ever).
- ±infinity → `Infinity` / `-Infinity`.
- ±0 → `0.0` / `-0.0` (the sign of a negative zero is printed).
- Every other negative value: `-` followed by the rendering of its magnitude.

### 2.2 Choice of the decimal `d` for a finite positive magnitude `m`
Javadoc terms: a *decimal* is `s × 10^i` with `s > 0` not a multiple of 10; its *length* `n`
is the number of digits of `s`.
1. `R` = all decimals that round to `m` under IEEE round-to-nearest-even (for the type in
   question, `double` or `float`). Note that whether the interval's end points belong to `R`
   depends on whether `m`'s significand is even (ties-to-even rounding).
2. `p` = the minimal length in `R`.
3. If `p ≥ 2`, `T` = the members of `R` of length `p`. If `p = 1`, `T` = the members of `R`
   of length 1 **or 2**.
4. `d` = the member of `T` closest to `m`; of two equally close, the one with the even
   significand.

Consequences an implementer must honour:
- For `p ≥ 2` this is "the shortest round-tripping decimal, closest of the shortest". Rust's
  `{}`/`{:e}` formatting of `f64`/`f32` produces the shortest round-tripping digit string,
  and in all froe tests the same digits as Java; the differential corpus (§8) must confirm the
  tie-break (closest, then even) across ≥10⁷ random bit patterns, including every value whose
  shortest form has several equally short candidates.
- For `p = 1` the two-digit rule changes the result **only for the smallest subnormals**
  (above them the rounding interval is narrower than the spacing of 2-digit decimals, so it
  can hold only one of them). The complete list of affected inputs, by raw bit pattern of the
  magnitude *(probed)*:
  - `double` significands 1, 2, 10, 12, 14, 16, 18, 20 → `4.9E-324`, `9.9E-324`, `4.9E-323`,
    `5.9E-323`, `6.9E-323`, `7.9E-323`, `8.9E-323`, `9.9E-323` (shortest-closest would give
    5, 1, 5, 6, 7, 8, 9, 1 with one digit).
  - `float` significands 1, 2, 3, 4, 6, 7, 21, 29, 71 → `1.4E-45`, `2.8E-45`, `4.2E-45`,
    `5.6E-45`, `8.4E-45`, `9.8E-45`, `2.9E-44`, `4.1E-44`, `9.9E-44`.
  - Neighbouring values that are *not* affected, for regression: `double` 3 → `1.5E-323`,
    21 → `1.04E-322`, 22 → `1.1E-322`; `float` 5 → `7.0E-45`, 8 → `1.1E-44`, 72 → `1.01E-43`.
  A general way to satisfy the rule (permitted, because it is a direct reading of the
  Javadoc): when the shortest form has one digit, take the decimal of at most two significant
  digits nearest the exact value (exact, correctly rounded 2-significant-digit rounding — e.g.
  Rust `{:.1e}`) if it still rounds to `m`; otherwise keep the one-digit form.
  A fixed table of the values above is also acceptable (it is black-box data).
- Normal-range examples where Java 19+ differs from older JDKs and from naive printing:
  `1e23` → `1.0E23`; `2e23` → `2.0E23`; `9.999999999999999e-4` → `9.999999999999998E-4`
  *(probed — the literal's nearest double prints that way)*.

### 2.3 Layout of `d = s × 10^i`, length `n`, with `e = n + i − 1`
- `-3 ≤ e < 0`: `0.` then `−(n+i)` zeros then the digits (`123×10^-4` → `0.0123`).
- `0 ≤ e < 7`: if `i ≥ 0`, the digits, `i` zeros, then `.0` (`12300.0`); if `i < 0`, the
  digits with a decimal point `−i` places from the right (`12.3`).
- `e < −3` or `e ≥ 7`: `s1.s2…snE<e>`; when `n = 1`, `s1.0E<e>`. The exponent is printed as
  `Integer.toString` (a `-` for negative, no `+`, no padding).
- The thresholds apply to the **selected decimal**, not to `m`: a value just below 10⁷ whose
  selected decimal is `1×10^7` prints `1.0E7`; `9999999.999999999` prints `9999999.999999998`
  *(probed)*; `1e-3` prints `0.001`, `1e-4` prints `1.0E-4`.
- Extremes: `Double.MAX_VALUE` → `1.7976931348623157E308`; `Float.MAX_VALUE` → `3.4028235E38`
  *(probed)*; `0.1f` → `0.1`; `1.0e-5f` → `1.0E-5`.

### 2.4 Uses with extra wrapping
- `BigDecimal.valueOf(double)`: the `BigDecimal` of the `Double.toString` text, so its
  `toString()` follows §5: `1e-7` → `1.0E-7`, `1e23` → `1.0E+23`, `100.0` → `100.0`
  *(probed)*. NaN/±Infinity: `NumberFormatException` with message
  `Character N is neither a decimal digit number, decimal point, nor "e" notation exponential mark.`
  *(verify by probe — read the exact message and class from the image)*.
- `COSFloat` (PDFBox, Apache-2.0) builds its `BigDecimal` from `Float.toString`; the PDF
  layer's `COSFloat.toString` and int/long values depend on §2 for `float`.
- `String.valueOf(double|float)` and string concatenation are the same as `toString`.

## 3. `Double.parseDouble` / `Double.valueOf(String)` / `Float.parseFloat`

Grammar: the `FloatValue` grammar in the Javadoc of `Double.valueOf(String)` (with JLS §3.10.2
for `FloatingPointLiteral`/`HexFloatingPointLiteral`). Restated as observable rules:
- Leading and trailing characters `≤ U+0020` are removed first (as `String.trim`).
- Optional single `+` or `-`, then one of: `NaN`; `Infinity`; a decimal literal; a hexadecimal
  literal. Case-sensitive: `nan`, `infinity`, `INFINITY` are rejected.
- `-NaN`/`+NaN` → NaN; `+Infinity` → +∞ *(probed)*. No suffix after `NaN`/`Infinity`
  (`Infinityd` rejected *(probed)*).
- Decimal: digits with an optional `.`, at least one digit on either side (`1.`, `.5` accepted;
  `.` rejected), optional exponent `e|E` + optional sign + ≥1 digit (`1e`, `1e+` rejected),
  optional final type suffix `f|F|d|D` that never changes the result. ASCII digits only
  (`١` rejected). No underscores (`1_0` rejected), no internal whitespace.
- Hexadecimal: `0x|0X`, hex digits with an optional `.` (at least one hex digit overall), then a
  **mandatory** binary exponent `p|P` + optional sign + decimal digits, then an optional
  suffix. `0x1` and `0x1.0` rejected; `0x.8p1f` → 1.0 *(probed)*.
- Value: the exact value correctly rounded to the target type, round-to-nearest-even,
  overflow to ±∞ (`1e99999999999` → Infinity *(probed)*), underflow to ±0, sign of zero kept.
  Exponents of any length are accepted.
- `Float.parseFloat` rounds the exact decimal **directly** to `float` (no double rounding):
  `"1.000000059604644775390625000001"` → `1.0000001`, `"1.000000059604644775390625"` → `1.0`
  *(probed)*. Rust's `str::parse::<f32>` satisfies this.
- Failures: `NumberFormatException`.
  - message `empty String` when the trimmed text is empty;
  - otherwise `For input string: "<trimmed text>"` — the text **after trimming**
    (`"  x "` → `For input string: "x"` *(probed)*);
  - `null` input → `NullPointerException` (message in 21.0.10:
    `Cannot invoke "String.trim()" because "in" is null` *(probed)*; froe surfaces only the class).

## 4. `Integer.parseInt` / `Long.parseLong`

Public reference: Javadoc of `Integer.parseInt(String,int)`, `Long.parseLong(String,int)` and
`Character.digit(char,int)`.
- No trimming. Optional single leading `+` or `-`; then ≥1 digit. A sign alone, empty text,
  leading/trailing spaces → failure *(probed)*.
- A digit is any UTF-16 code unit for which `Character.digit(unit, radix)` is non-negative:
  for radix 10, every code unit of Unicode general category `Nd` in the BMP (37 blocks of ten
  in Unicode 15.0, e.g. `U+0663` → 3 *(probed)*, fullwidth `U+FF10…FF19`); supplementary
  digits arrive as surrogate pairs and are rejected. For radix > 10, ASCII letters `a–z`/`A–Z`
  and their fullwidth forms count as 10…35 (only ASCII text reaches froe's radix-16 callers;
  *verify by probe* if a non-ASCII input becomes possible).
- Range: exact `int`/`long` range; `-2147483648` accepted, `2147483648` rejected; leading zeros
  allowed (`00123` → 123).
- Messages (`NumberFormatException`) *(probed)*:
  - radix 10: `For input string: "<text>"` (untrimmed, as given), including the empty string
    (`For input string: ""`) and the sign-only strings;
  - other radices: `For input string: "<text>" under radix <r>`;
  - `null`: `Cannot parse null string` (JDK 21 `parseInt`; *verify by probe* for `parseLong`).
- Unicode digit table: may be taken from `UnicodeData.txt` 15.0 (category `Nd`, BMP) — the
  existing table `JAVA_BMP_DECIMAL_ZEROES` (`java/numbers.rs`) and its duplicates in
  `tika/jlang/mod.rs`, `tika/odf/support.rs` are Unicode data, not JDK-derived.

## 5. `java.math.BigDecimal` (only what froe uses)

Public reference: class Javadoc of `BigDecimal`, `BigDecimal(String)`, `toString()`,
`longValue()`, `intValue()`, `compareTo`, `valueOf(double)`.
- `new BigDecimal(String)`: optional sign, digits with optional `.` (≥1 digit), optional
  exponent `e|E` + optional sign + digits. No whitespace, no suffix, no `NaN`/`Infinity`.
  Digits are any `Character.digit(c,10)` digit (non-ASCII accepted: `١٢.٥` → `12.5`,
  `１E３` → `1E+3`). Scale = number of fraction digits − exponent; a scale outside `int` range
  → `NumberFormatException`. Failure message for `"1e"`: `null` *(probed: message is null)*;
  other failure messages *verify by probe* if they are ever surfaced (froe currently surfaces
  only the class).
- `toString()` (Javadoc algorithm): with unscaled digits `u`, scale `s`, adjusted exponent
  `a = −s + (len(u) − 1)`: if `s ≥ 0` and `a ≥ −6`, plain notation (`1.50`, `0.000001`);
  otherwise `d[.ddd]E±a` with an explicit `+` for positive exponents and no `E` part when
  `a = 0`. Negative zero does not exist (`-0.00` → `0.00`). Examples *(probed)*: `1E+3`→`1E+3`,
  `1E3`→`1E+3`, `0.0000001`→`1E-7`, `123E-10`→`1.23E-8`.
- `longValue()`: integer part truncated toward zero, then the low 64 bits in two's complement
  (`2E+63` → 0, `3E+63` → `-9223372036854775808`; a negative scale ≤ −64 gives 0);
  `intValue()` the low 32 bits likewise.
- `compareTo`: numeric order ignoring scale.

## 6. Public references
- Javadoc (Java SE 21): `java.lang.Double#toString(double)`, `Double#valueOf(String)`,
  `Double#parseDouble`, `Float#toString(float)`, `Float#parseFloat`, `Integer#parseInt(String,int)`,
  `Long#parseLong(String,int)`, `Character#digit(char,int)`, `String#trim()`,
  `java.math.BigDecimal` (class doc, `toString`, `BigDecimal(String)`, `valueOf(double)`).
- JLS 21 §3.10.2 (floating-point literals).
- IEEE 754-2019 §4.3 (round to nearest, ties to even).
- R. Giulietti, "The Schubfach way to render doubles" (the published algorithm behind the JDK 19+
  `toString`; not required — any implementation meeting §2 is acceptable).
- JDK-4511638 (the bug whose fix introduced the current `toString` output).
- Unicode 15.0 `UnicodeData.txt` (category `Nd`).

## 7. Permissive crates
- Rust `core::fmt` (`{}`, `{:e}`, `{:.Ne}`) gives the shortest round-trip digits and exact
  correctly-rounded fixed-precision digits; the *layout* differs from Java (`1e23`, `5e-324`,
  `10000000`, no `.0`). Digits from it + §2.3 layout + §2.2 `p = 1` rule = Java's output.
- `ryu` (Apache-2.0/BSL-1.0): same shortest digits, different layout (`1e23`, `5e-324`,
  plain up to 1e16) → usable only as a digit source.
- `ryu-js`: JavaScript `Number.prototype.toString` layout (`1e+21`, no `.0`) → not Java.
- `str::parse::<f64|f32>` is correctly rounded (usable after a grammar check per §3).
- No crate known to reproduce Java's layout or `BigDecimal.toString` exactly.

## 8. Black-box probe plan
The *(probed)* facts above came from two throw-away single-file programs (`java X.java` in the
image) printing the listed expressions; they were not retained — re-create them from the
examples in §§2–5 as the first step of the corpus below.
1. `toString` corpus: for `double`, every bit pattern with significand 0…4096 (all exponents
   0 and 1), ±; 10⁷ uniformly random 64-bit patterns; every power of ten 1e-325…1e309 and its
   neighbours ±1…3 ulp; values around 1e-3 and 1e7 (±5 ulp). For `float`: **all 2³² bit
   patterns** (feasible: emit a digest per 2²⁴ block plus mismatching samples). Output
   `hex(bits) TAB Double.toString`. Compare with the Rust implementation byte for byte.
2. Parse corpus: the grammar edge list of §3 (each accepted/rejected form with/without sign,
   suffix, whitespace, controls ≤ U+0020, NBSP U+00A0 (not trimmed)), plus 10⁶ random decimal
   strings with 1–40 digits and random exponents, and the exact halfway cases for `float` and
   `double` ± one unit in the 40th digit. Output `bits` or `NFE:<message>`.
3. Integer parse corpus: sign/empty/space cases, boundaries ±(2³¹, 2⁶³) ±1, every BMP `Nd`
   zero…nine, a non-`Nd` digit-like char (U+00B2, U+2460), radix 16 with letters and failures.
   Output value or exception class + message.
4. `BigDecimal`: constructor accept/reject corpus (as 2), `toString` for scales −20…20 and
   lengths 1…25, `longValue`/`intValue` around 2⁶³/2⁶⁴ multiples, `valueOf(double)` over the
   corpus of 1 (first 10⁵ values).

## 9. Existing froe tests/fixtures that pin this behaviour
- `crates/froe/src/content/property.rs` tests (`double_to_text` vectors, round trip,
  `a_one_digit_shortest_form_takes_the_closest_two_digit_decimal`).
- `crates/froe/src/tika/jlang/mod.rs` tests (`doubles_print_as_java_prints_them`,
  `parse_int_follows_java`); `crates/froe/src/tika/pdf/extract/strings.rs`
  (`float_to_string_matches_java`); `crates/froe/src/java/floating.rs`
  (`parses_what_java_parses_and_refuses_the_rest`).
- `crates/froe/src/index/lucene/analysis/custom/java.rs` tests; `writer/content_edit/model.rs`,
  `session/conversion.rs`, `session/constraints.rs` tests; `tests/fixtures/lucene-numeric-vectors.tsv`.
- Tika fixture corpora whose expected text contains numbers (`tests/fixtures/tika/{afm,ttf,flv,class,audio,pdf-*}`).
- Workspace interoperability suite (Oak round trip of `DOUBLE` properties).
All are black-box vectors (expected strings from the image's JVM), fine to keep.

## 10. Acceptance criteria
1. The §8.1 corpora produce byte-identical strings for every `double` tested and every `float`
   bit pattern, including all values listed in §2.2.
2. §8.2/§8.3/§8.4 corpora: identical value (bit-exact) or identical exception class and, where
   froe surfaces it, identical message.
3. One implementation of each conversion serves all consumers in §1 (the current tree has three
   `Double.toString`s and three `Float.toString`s; two of the latter were wrong for some of
   the §2.2 `float` subnormals; WP-L made them delegate to `tika/jlang`, which is right).
4. All tests in §9 pass unchanged.
