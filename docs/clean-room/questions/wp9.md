# Question log: WP9 — `java.text.Collator`

This is the question log for WP9 ([`process.md`](../process.md) §8):
locale resolution, `RuleBasedCollator` rule parsing and merging,
pre-normalisation, tables, collation elements and `CollationKey` bytes,
replacing inventory R19–R23.

- **Implementer:** asks about behaviour only, never about how the JDK
  implements it.
- **Dirty-room analyst:** answers with observable behaviour, ideally as a
  probe the implementer can run through `run-probe.sh`. Answers never
  contain code, JDK-internal names, or internal structure.
- **Probe contradicts the spec:** the probe wins. Record the contradiction
  here as a correction, and the analyst amends the spec.

The log is kept as evidence. Never rewrite or delete an entry; add a
follow-up instead.

No questions were asked: the implementer settled every point with
black-box probes of the pinned image (public `Collator`,
`RuleBasedCollator`, `CollationElementIterator`, `CollationKey`, `Locale`
and `Normalizer` API only). The vectors are in
`crates/froe/tests/fixtures/clean-room/wp9-collator/`; case ids below
refer to them (`h`/`x`: `collator-hand`, `g`/`s`: `collator-faults`,
`q`/`u`: `collator-display`, `f`: `collator-fuzz-seed-20261213`).

## Corrections (probe contradicts spec)

| Spec statement | Probe and case id | Observed behaviour | Spec amended |
|---|---|---|---|
| §2: the rules are "the 39 locale tailorings" | `CollatorProbe.java data` (`data/jdk/collation-rules.tsv`) | The 166 available locales use 30 distinct tailorings (and the root rules, 850 units). Resolution matches all 8,680 `collation-locales.txt` triples by `toString()` keys of the available locales, with `ja_JP_JP` → `ja_JP_JP_#u-ca-japanese` and `th_TH_TH` → `th_TH_TH_#u-nu-thai`. | No (analyst) |
| §5: unquoted characters in the listed ASCII ranges are errors "except the relation chars, `'`, `/`, and whitespace" | `collator-display.tsv.gz`, `u0040`, `u0010` | `@` (and U+0010) is not an error either. Only ASCII is checked: U+00A0, U+2000 etc. are ordinary characters. | No (analyst) |
| §5: message display "quoted when its first char is special" | `collator-display.tsv.gz`, `q0000`–`qffff` | The quoted set is the parser's whitespace, U+0010, the space characters (U+0020, U+00A0, U+1680, U+2000–U+200A, U+2028, U+2029, U+202F, U+205F, U+3000) and U+0022–U+002F, U+003A–U+0040, U+005B–U+0060, U+007B–U+007E; the extension is shown after `/`, quoted by the same test. | No (analyst) |
| §5: `couldn't find last entry: …` "believed unreachable" | `x` rules `< a & a < a/b` (hand); c10 exploration | Reachable: `< a & a < a/b` → `ParseException: couldn't find last entry: <a`. It fires when an entry with the same characters as the entry before it (not a reset) replaces it. | No (analyst) |
| §5: "Same text twice in adjacent entries …" | hand `h82`; `x` rules `& a < a`, `< a < b/x & b < b`, `< a & a/b < a/b` | The comparison is of characters **and** extension, against the reset itself when one comes between: `& a < a` fails with `The entries &a and <a …` even though `a` is not defined (no `couldn't find`). A reset that names the last entry (same characters and extension) is no entry of its own: `< a < b & b < b` reports `<b and <b`. | No (analyst) |
| §5: reset lookup (implicit: by its text) | `x` rules `< a & a/b < a`, `< a < b & a / b < x`, `< a < b/x & b < b/x` | A reset's own extension is ignored for placement (`& a / b < x` puts `x` after `a` with no expansion). The earlier entry with the new entry's characters is removed **before** the reset is looked up, so `< a & a/b < a` and `< a < b/x & b < b/x` fail with `couldn't find: &a/b` / `couldn't find: &b`. | No (analyst) |
| §5: "`&ab < x` behaves as `&a < x/b`" | `x` rule `< t , T & TH , þ & TH , Þ < u & Þ < ţ , Ţ < v`; locale `ro` (`l/ro|||/3`); full fuzz `f167034`, `f205106`, `f118505` (seeds 3001–3003), c12–c17 explorations | True for the expansion, but placement differs: when an entry that took such a remainder does not land at the end of the list, the list's **former last entry** (as it stood before that entry was merged, found again by its characters) stands for the entry before the next one (unless a reset comes between): the next entry goes after it, is checked for adjacency against it (`< e < c & e a , d = c` leaves `c` alone; `; x ; y & xq = a < y` fails on `;y and <y`), and `couldn't find last entry` names it (`; x ; y & xq = a < y/q` → `;y`). In `; x ; y = a & xq = a < z` the former last entry is the old `a`, so `z` follows the new `a`; in `; x ; y < w & y < v & xq = a < b` it is `w`, not `v`. When the entry does land at the end it is the entry before as usual (`< a & ab ; c = c/q` fails with `couldn't find last entry: ;c/b`). The anchor is not the longest prefix either: it is the **last entry in the list** whose characters begin the reset's, even when another entry matches the reset exactly (`< ab < a & ab < q` puts `q` after `a` with extension `b`; full fuzz `f71955`, seed 3003; c13–c15 explorations). This is how the root rules put `u` after `Þ`, and Romanian `ţ` right after `Þ`. | No (analyst) |
| §5: `@` and `!` are modifiers "on the rules string" | hand `h*` with `@`/`!`; fuzz | A trailing `@` (else `!`) on a non-reset entry of two or more characters is the modifier and is removed from the characters after merging; the merge still compares the characters with it. A one-character `@` or `!` entry is a plain character. | No (analyst) |
| §5 (not covered) | `x` rule `""` | The empty rule string fails with `ParseException: Build rules empty.`; a blank one builds. | No (analyst) |
| §5.1: the triggering condition was to be re-derived | `collator-faults.tsv.gz` (7,588 builds), fuzz | Fitted exactly (see `filters/collation/prenormalize.rs`): a unit below U+00C0 is copied and the scan advances by the width of the last decomposed code point (so after a supplementary one, the next unit is copied unexamined and a step past the end raises `ArrayIndexOutOfBoundsException: Index n+1 out of bounds for length n`); the output buffer is 3 units per input unit and grows only on a decomposition when `position + 3·length ≥ capacity` (raising `arraycopy: last source index …` when plain copies have already overrun it); output past an ungrown buffer raises `StringIndexOutOfBoundsException: Range [0, 0 + len) out of bounds for length cap`. Decompositions are quoted only when their first unit is ASCII rule syntax (U+2000 → U+2002 is not quoted); a supplementary code point whose decomposition has fewer than 3 code points is copied as a block. | No (analyst) |
| §6.1 (not covered) | faults `s1342`, `s3036`; `x` rules with unpaired surrogates; fuzz `f1724`, `f6305`, `f1826` | Unpaired surrogates in rules: in an entry of two or more units, a high surrogate is read together with the next unit, whatever it is; one at the very end raises `StringIndexOutOfBoundsException: Index n out of bounds for length n` (n = the entry's length). An entry that reads as one such code point is a single mapping, not a contraction. An extension stops at an unpaired high surrogate (it and the rest are dropped). | No (analyst) |
| §6.1: composed characters "get the elements of their decomposition" | `collator-points.tsv.gz`; c5 exploration; WP1; full fuzz `f183117`, `f202653` (seed 3001) | Only when the NFD is itself an entry (then the character shares that entry, its expansion number included, and adds none) or every unit of the NFD has an entry (then the raw table value of each, an expansion showing as `0x7e000000 | index`); otherwise the character is unmapped. U+11938 is excluded although decomposable. | No (analyst) |
| §6.1: "Expansions (`/`) yield the anchor's elements followed by the extension's elements" | full fuzz `f56241` (seed 3001) | An extension character's value is the one it had when the entry was built when it already had an entry then; only characters without one are looked up when the text is collated. | No (analyst) |
| §6.1: planes above 3 alias planes 0–3 | hand `x1`–`x3` (`< a < 𭐀 < b`) | Supplementary code points share table slots modulo `0x40000`: U+6D400 is not U+1D400. | No (analyst) |
| §6.1 (not covered) | c6/c7 exploration; fuzz | After a contraction that starts with a supplementary character matches, the code point following the match is skipped. | No (analyst) |
| §6.1: Thai/Lao swap | hand; fuzz | With `!`, a prevowel (U+0E40–U+0E44 / U+0EC0–U+0EC4) that is mapped is swapped with a following consonant of its own script only (U+0E01–U+0E2E / U+0E81–U+0EAE); an unmapped consonant then yields the end marker -1. | No (analyst) |
| §6.2: zero weights per level "must be fitted" | `collator-hand.tsv.gz` (23,940 key rows) | Ignorable secondaries are `s + (number of secondary entries before the first primary) + 1`, tertiaries likewise; at TERTIARY and IDENTICAL the end marker -1 ends the key, below it is masked into an ordinary element. Counters above 255 carry into the next field (`s300`, `t300`). | No (analyst) |
