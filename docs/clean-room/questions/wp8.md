# Question log: WP8 — break iteration and casing

This is the question log for WP8 ([`process.md`](../process.md) §8):
the base and `th` word `BreakIterator` and the final-sigma rule of
`String.toLowerCase`, replacing inventory R25–R27.

- **Implementer:** asks about behaviour only, never about how the JDK
  implements it.
- **Dirty-room analyst:** answers with observable behaviour, ideally as a
  probe the implementer can run through `run-probe.sh`. Answers never
  contain code, JDK-internal names, or internal structure.
- **Probe contradicts the spec:** the probe wins. Record the contradiction
  here as a correction, and the analyst amends the spec.

The log is kept as evidence. Never rewrite or delete an entry; add a
follow-up instead.

No questions were asked: the implementer settled every point by
black-box probes of the pinned image (public `BreakIterator` and
`String` API only). The probe findings that correct or sharpen the spec
follow.

## Corrections (probe contradicts spec)

| Spec statement | Probe and case id | Observed behaviour | Spec amended |
|---|---|---|---|
| spec-java-breakiterator.md §3.2: "The answer can depend on the instance's previous position … Differential tests must issue the queries in the exact order the casing algorithm uses" | Exploratory probe (scratch, `following` on fresh instances, `isBoundary` ascending and descending on one instance) over the 10,000 texts of `root-fuzz-seed-20261212.tsv.gz` | For the base iterator no order dependence was seen: ascending, descending and fresh-instance answers agree on every offset of all 10,000 texts. | Yes: amended by the dirty-room analyst, 2026-12-10 |
| §3.2: `isBoundary(o)` is "the first boundary after `o-1` equals `o`" (sharpening, not contradiction) | `wp8-break-casing/root-fuzz-seed-20261212.tsv.gz`, e.g. `isBoundary/root/392` | `following(x)` from the second unit of a surrogate pair answers the end of that pair, unless the pair starts the text or follows U+FFFF (then it answers the next boundary of the walk from the start). So `isBoundary` is true at the end of every such pair even where `next()` does not stop (`"。\U000110BD\U00013430"`: `next()` gives 1, 5; `isBoundary` is true at 0, 1, 3, 5). | Yes: amended by the dirty-room analyst, 2026-12-10 |
| §3.3: "Rules as §3, plus a dictionary pass" | `wp8-break-casing/th-fuzz-seed-20261212.tsv.gz`; `WordBreakProbe.java classes th` | The `th` rules classify some non-Thai code points differently from the base rules (for example `_` acts like `!`; U+309D, U+309E and U+30FC–U+30FE act as letters; U+30FB acts like `!`; some supplementary marks act as extenders). | Yes: amended by the dirty-room analyst, 2026-12-10 |
| §3.3 (not covered) | `wp8-break-casing/word-break-hand.tsv`, `next/th/40`, the text U+200D U+0E2F U+0E25 U+0E30 (`"\u200d\u0e2f\u0e25\u0e30"`) | The `th` iterator's `next()` can answer the same offset twice running (`[2, 2, 4]` there); `"ฯลฯ"` is one rule-level token; `ฯ`/`ล` take part in lookahead that decides where a dictionary run ends. | Yes: amended by the dirty-room analyst, 2026-12-10 |
| §3.3: Thai `isBoundary` (not needed beyond `DBBI_AVAILABLE`) | Exploratory probe over `th-fuzz-seed-20261212` texts | Besides the surrogate-pair effect above, the `th` iterator's `isBoundary` differs from the walk from the start at a few offsets inside `ฯลฯ` sequences (4 offsets in 20,000 texts). froe models only the walk from the start for `th` (it asks one `isBoundary` question, at 4 in `"ภาษาไทย"`); the committed `th` vectors therefore record `next()` only. | Yes: amended by the dirty-room analyst, 2026-12-10 |
| spec-java-string-character.md §3: "use the dumped `cased` ranges in `jvm-characters.tsv`" (that file is an R-entry dump and was deleted unread) | `wp8-break-casing/casing-context.tsv.gz` (every code point, 1,070 runs); exploratory probe of `"ªΣ"`, `"ΑΣª"`, `"ΑΣⁱ"`, `"ʰΣ"` | The final-sigma "cased" set is General_Category Lu/Ll/Lt plus exactly U+02B0–02B8, U+02C0–02C1, U+02E0–02E4, U+0345, U+037A, U+1D2C–1D61, U+2160–217F, U+24B6–24E9; narrower than `isLowerCase` or `isUpperCase` or `isTitleCase` (`"ªΣ"` → `"ªσ"`, `"ΑΣª"` → `"αςª"`, `"ΑΣⁱ"` → `"αςⁱ"`, `"ʰΣ"` → `"ʰς"`; U+1D78 is not cased). Code points that never share a word with a sigma are unobservable; the set above is the simplest one consistent with all 1,070 runs. | Yes: amended by the dirty-room analyst, 2026-12-10 |
