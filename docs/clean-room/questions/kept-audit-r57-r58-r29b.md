# Question log: kept-file audit rows R57, R58, R29b

The question log for the three small regions the kept-file audit sent back
for a clean-room rewrite ([`process.md`](../process.md) §2.3).

No questions were asked. The `Properties.load(Reader)` Javadoc and
spec-java-random.md were enough for R57's key/value split and for R58.
R29b calls the WP2 module `crate::java_number`. Two points were settled by
probe; they are recorded below.

## Corrections (probe contradicts the code or the docs)

| Statement | Probe and case id | Observed behaviour | Spec amended |
|---|---|---|---|
| Kept `java_property_logical_lines` (not an R-entry): blank and comment lines are recognised only at the start of a logical line that is not being continued | `r57-properties/sweep-4.tsv.gz`, e.g. `sweep/\\\n#u`, `sweep/\\\n\n`, `sweep/\\\n  ` | If the logical line has no characters yet, a blank or comment line ends it even after a continuation, and nothing is produced. `\` then a newline, then `#u`, loads no entry. `\` then a newline at EOF still loads one empty entry. | No spec covers it; the kept code was adjusted and the vectors pin it. Yes: spec-java-io-text §2.1 item 3 amended by the dirty-room analyst, 2026-12-11 |
| Same function: `\r\n` after a continuation backslash is one terminator | `sweep/\\\r\n` (no entry), compare `sweep/\\\r` (one empty entry) and `a\\\r\n  b`-style cases in the fuzz corpus | `\r\n` is one terminator when the logical line already has characters. When the line is still empty, the `\n` reads as a blank line, so `\`, `\r`, `\n` loads nothing. | Yes: spec-java-io-text §2.1 item 3 amended by the dirty-room analyst, 2026-12-11 |
