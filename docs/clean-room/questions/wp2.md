# Question log: WP2 — number text

This is the question log for WP2 ([`process.md`](../process.md) §2.3):
`Double`/`Float.toString`, `parseDouble`/`parseFloat`, `Integer`/`Long.parse*`
and the `BigDecimal` subset, specified by
[`spec-java-number-text.md`](../spec-java-number-text.md).

No question needed the dirty-room analyst: every fact the spec left open
was settled by probing the pinned image through the harness. The probe is
`crates/froe/tests/fixtures/clean-room/wp2-number-text/NumberTextProbe.java`;
case ids below refer to its vector files in that directory.

## Corrections (probe contradicts spec)

| Spec statement | Probe and case id | Observed behaviour | Spec amended |
|---|---|---|---|
| §2.2: Rust's `{}`/`{:e}` shortest digits are "in all froe tests the same digits as Java"; the corpus must confirm the tie-break. | `double-fuzz-seed-20261210.tsv.gz` `dtoa/fuzz/257` (`43157a64a4d2830d`); `float-fuzz-seed-20261210.tsv.gz` `ftoa/fuzz/1205` (`4a094fed`); `double-sweep.tsv.gz` `dtoa/430c6bf526340002` | When the value lies exactly halfway between two shortest candidates, Java takes the one with the even last digit (`1.5113867978753952E15`, `2249723.2`, `1.0000000000000002E15`); Rust's shortest formatting takes the upper one (`…953E15`, `2249723.3`, `…003E15`). The new module corrects the tie. About 3 in 10^4 random doubles and 1.5 in 10^3 random floats are ties. | No |
| §3: every other failure says `For input string: "<trimmed text>"`. | `hand.tsv` `parse-double/hand/190` onwards; `parse-fuzz-seed-20261210.tsv.gz` `parse-double/fuzz/746` (`..`) | A second `.` inside the run of ASCII digits and points that opens a decimal literal (after an optional sign, not after `0x`) gives the message `multiple points`: `..`, `1.2.3e4`, `-.1.`, `0..`. A point after any other character quotes the text as usual: `1.e.`, `1e1.`, `x..`, `.x.`, `NaN..`, `0x..p1`. | No |
| §4: for radix > 10 "only ASCII text reaches froe's radix-16 callers; verify by probe". | `hand.tsv` `digit-table/16/int`, `parse-int/hand/61` | Every radix accepts all 37 BMP `Nd` digit runs, not only ASCII digits (`parseInt("٣", 16)` is 3); letters are ASCII `A–Z`/`a–z` and fullwidth `U+FF21–FF3A`/`U+FF41–FF5A`, from 10. | No (confirms the spec's description for radix 10, extends it to other radices) |
| §4: `null` → `Cannot parse null string` (*verify by probe* for `parseLong`). | `hand.tsv` `parse-long/hand/0` | Confirmed for `parseLong` too; `null` is checked before the radix (`parseInt(null, 1)` gives the same message). An out-of-range radix gives `radix R less than Character.MIN_RADIX` / `radix R greater than Character.MAX_RADIX`, checked before the text. | No |
| §5: "other failure messages verify by probe if they are ever surfaced". | `hand.tsv` `bigdecimal/hand/*`; `bigdecimal-fuzz-seed-20261210.tsv.gz` | Recorded and reproduced: empty text and an exponent with no digits → `null`; a stray character → `Character <c> is neither a decimal digit number, decimal point, nor "e" notation exponential mark.` when the text after the sign has at most 18 units, `Character array is missing "e" notation exponential mark.` when longer; a second point → `Character array contains more than one decimal point.`; no mantissa digit → `No digits found.`; more than 10 exponent digits after leading zeros → `Too many nonzero exponent digits.`; a non-digit in the exponent → `Not a digit.`; a scale outside `int` → `Exponent overflow.`. The exponent is read (and refused) before the mantissa digit count is checked: `.e` → `null`, `e1` → `No digits found.`. | No |
| §2.4: `BigDecimal.valueOf(NaN)` message *(verify by probe)*. | `hand.tsv` `valueof/7ff8000000000000` | Confirmed: `NumberFormatException`, `Character N is neither a decimal digit number, decimal point, nor "e" notation exponential mark.` (`Character I …` for the infinities). | No |
