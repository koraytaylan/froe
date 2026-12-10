# Question log: WP5 — `StreamTokenizer` for the CND lexer

This is the question log for WP5 ([`process.md`](../process.md) §2.3),
covering [`spec-java-io-text.md`](../spec-java-io-text.md) §2.3.

No questions went to the dirty-room analyst. The points the spec left
open or implicit were settled by black-box probes in the pinned image
(`wp5-stream-tokenizer/StreamTokenizerProbe.java`). They are recorded
below so the analyst can fold them into the spec. The analyst
folded every row into the spec on 2026-12-10.

## Points settled by probe (spec silent or marked "verify by probe")

| Spec reference | What was open | Probe and case ids | Observed behaviour |
|---|---|---|---|
| §2.3 character classes | The classes marked "verify by probe" | `sweep`, `unit/*` (every unit U+0000–U+0120 in 11 contexts) | As the spec states. |
| §2.3 rule 3 | Numbers whose digit product or power of ten overflows | `hand/106`–`hand/110` | Same formula, no special case: `Infinity` when the digits overflow; `0.0` when only 10^*d* overflows; `NaN` when both do (`1.` + 330 zeros, `.` + 340 ones). |
| §2.3 rule 3 | The NaN's bits | `hand/109`, `hand/110` | The image (amd64) gives `0xfff8000000000000`, and an aarch64 host gives `0x7ff8000000000000` for the same `Infinity / Infinity`. The bits come from the CPU, not from Java, and the CND lexer only prints `String.valueOf` (`NaN`). So the probe now prints `nan` for any NaN. |
| §2.3 rule 4 | Backslash followed by a line terminator | `hand/47`, `hand/48` | The terminator is the escaped character and joins the string (`"\` LF `"` gives one LF). |
| §2.3 rule 4 | A string cut short by a line end | `hand/44`–`hand/46` | The terminator is left unread. A later quote on the next line opens a new string (`"ab` LF `c"` gives `"ab"`, word `c`, then an empty string at the end of the input). |
| §2.3 rule 5 | A lone `/` followed by CR LF | `hand/70` (`a /\r\nb\nc` gives `a`, `b`, `c`) | The CR is the dropped unit. The LF then ends the skipped line at once, so the next line is read. Compare `hand/68`, `a /\nb\nc`, which gives `a`, `c`. |
| §2.3 rule 5 | The block-comment quirk in general | `sweep`, `comment/*` (every string of length 1–5 over `/ * CR LF a space`); fuzz | Matched by one rule: after a line terminator (CR, LF, or CR LF), the next unit is consumed without being examined. It then counts as the "previous" unit, so it can be a `*` before the closing `/`. |

## Corrections (probe contradicts spec)

None: no probe contradicted a spec statement.
