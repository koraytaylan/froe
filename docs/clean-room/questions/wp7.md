# Question log: WP7 — Regex (`java.util.regex`, R1–R5)

This is the question log for WP7 ([`process.md`](../process.md) §2.3). The
package covers `Pattern`, `Matcher`, replacement strings and
`PatternSyntaxException` texts (spec-java-regex.md).

- **Implementer:** asks about behaviour only, never about how the JDK
  implements it.
- **Dirty-room analyst:** answers with observable behaviour, ideally as a
  probe the implementer can run through `run-probe.sh`. Answers never
  contain code, JDK-internal names, or internal structure.
- **Probe contradicts the spec:** the probe wins. Record the contradiction
  here as a correction, and the analyst amends the spec.

The log is kept as evidence. Never rewrite or delete an entry; add a
follow-up instead.

No questions were put to an analyst. Every open point was settled by a
black-box probe in `crates/froe/tests/fixtures/clean-room/wp7-regex/`
(`RegexProbe.java`; the vector files are listed in `vectors.manifest`).
The probes contradict or sharpen the spec in the places below.

## Corrections (probe contradicts spec)

Case ids name rows of the vector files: `cases.tsv.gz` (families such as
`err`, `look-c`, `bg`), `lookbehind.tsv.gz` (`lbw-*`), `followup.tsv`
(`fu-*`), `fuzz-seed-20261212.tsv.gz` (`fuzz/*`) and
`tests/fixtures/java-regex-matcher/java-regex-matcher.tsv`.

| Spec statement | Probe and case id | Observed behaviour | Spec amended |
|---|---|---|---|
| §3.1: `\Q…\E` quotes its text | `quote`, `quote-err`, `fu-quote/1`–`34` | Error indices count a rewritten pattern. In it a quoted ASCII letter or digit, or any non-ASCII code point, is one position. Any other quoted ASCII character is `\` and itself, two positions. A digit that opens a quote is the four positions `\x3N`, so `\0\Q12\E` is "Illegal octal escape sequence" at 2. | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §4: malformed escapes report an error | `err` family | No escape reads past the end of the pattern with an error of its own; a read past the end sees U+0000. `\x4` is reported at 3, and `\x`, `\x{`, `\x{}` and `\x{g}` at 2. A trailing `\` at top level is "Unescaped trailing backslash" at the length; inside a group it is "Unclosed group". | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §3.5: `(?x)` skips whitespace and comments | `err-x`, `flags`, `err/250` | The character after `\` is read as itself (`(?x)\ x41` is a space, then `x41`). Whitespace and comments are skipped before the digits of `\x`, octal and `\c`, and inside `\x{ 41 }`. `\p{ L}` is accepted and `\p{L }` is unknown. A counted `{` reads its first character as itself, then skips whitespace after each number. A comment ends before `\n`, `\r`, U+0085, U+2028 or U+2029 (with `d`, before `\n` only). | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §3.3: `&&` intersects | `class`, `fu-class/*`, `fu-class2/*` | A third `&` leaves the right operand empty (`[a&&&b]` is a, `&`, b). An empty right operand intersects with the last member read, when that member is a nested class or anything other than a lone code point below U+0100 (`[a[x]&&]` is x; `[aſ&&]` is ſ; `[ſa-c&&]` is a-c). Otherwise it leaves the class unchanged, unless such a member was read earlier: then it is "Bad intersection syntax" (`[ſa&&]`, `[[x]a&&]`, `[\da&&&[^c]]`). | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §6.6: lookbehind max adds 2³¹−1 per unbounded single-character repetition and wraps | `lookbehind.tsv.gz` (133,342 rows), `fu-look/1`–`50`, `look-c` | The arithmetic depends on the construct. Greedy `*`, `+` and `{n,}` on one character add with wrap-around. `?` and `??` add their body's maximum with wrap-around. Every other repetition multiplies and adds in wrapping `int`s. It has no obvious maximum when the total since the last alternation or optional group comes out below the total before it: `aa*?` and `a*a{1}` fail, but `(?:a\|bc)a*?` compiles. A group with choices (an alternation, `\X`, a `(?c)` class, or a range repetition) repeated greedily or lazily by `*`, `+` or any `{…}`, even `{0}`, has no obvious maximum; possessively, or when the body is a single atom rather than a group, it is measured like the others (full fuzz, local). A back-reference anywhere, even under `{0}`, has no obvious maximum. Atomic groups and `?+` measure their body in line; an alternation inside them does not reset the total outside. | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §6.6 / §6.8: `(?c)` classes | `fu-canon/*`, `fu-run/16`–`18`, `fu-run/29` | Under `(?c)` a class or property measures zero length in a lookbehind, as `\X` does. Inside a lookbehind it therefore never matches: `(?c)[^b]{1,3}(?<=[A-Z])` finds nothing in `A1K`. | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §8: case-insensitive matching | `back/14`, `prop` dumps | Under `iu` a pattern character whose simple upper and lower mappings are itself matches only itself. `ß` therefore does not match U+1E9E, but U+1E9E matches `ß`. | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §6.9: `\b{g}` measures from the previous boundary | `bg` family, matcher `I` rows | The previous boundary is the end of the last completed sub-match. That is the end of each fixed-path iteration (except greedy unbounded repetitions of one atom such as `a*`), of a lookahead body, of an atomic group, or the previous match. When that position is at or past the end of the input, Java throws `StringIndexOutOfBoundsException`. | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §10.1: `find()` continues after the previous match | `java-regex-matcher.tsv` `I` and `S` rows | After a failed `find()`, the next one starts where the last completed sub-match of the failed search ended. That is why `a{2}` on `aab`, after `find(1)` fails, does not find `0-2`. A `find()` that cannot start because the previous match was empty at the end leaves that match readable: `appendReplacement` still succeeds. Groups are cleared once per search, not per start position, so a failed attempt's inner captures can still be reported. | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §6.5: negative lookahead leaves no captures | matcher `I` rows for `(?!(a))\w` | Captures that a lookaround body makes persist even when a negative lookaround fails because of them. | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §6.7: `(?c)` applies to classes and properties | full fuzz (local), `fu-canon/*` | `(?c)` reaches `[…]`, `\p` and `\P`, but not `\d`, `\s`, `\w`, `\h`, `\v` or their negations: `(?c)\W` finds `\r` alone in `\r\n`. | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §3.3: `&&` with lone code points | full fuzz (local) | Under `(?iu)` every lone code point counts as a member that an empty right operand intersects with: `(?iU)[^Kx-zs&&&]` compiles. | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §4: "Dangling meta character" index | full fuzz (local) | Under `(?x)` a dangling `?`, `*` or `+` with no atom before it is reported after the whitespace that follows it. | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §6.3: a possessive repetition gives nothing back | full fuzz (local) | When what follows a possessive repetition fails, the captures it made stay set for the next alternative (`()*+X\|` reports group 1 at `0-0`). | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §6.3/§6.4: an empty iteration ends the repetition | `fu-run/1`–`15` | A possessive repetition keeps the captures of its final empty iteration (`()*+` gives group 1 `0-0`); a greedy one does not (`()*`). A lazy optional group retries the rest after an empty iteration (`()??\1` matches), but a lazy `*?` on a fixed-path group does not (`()*?\1` fails). | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §10.1: `find()` skips starts too close to the end | `grids.tsv.gz` `mlx` | The minimum length counts code points: a supplementary character counts 1, written raw or escaped. A group with choices repeated greedily or lazily (`*`, `+`, any `{…}` but `?`, `??` and `{0,1}`; even `{0}`) counts 0, and nothing after it in the same branch counts either: `zz(?:x?y){1,}zz` counts 2, `(?:q\|(?:x?y){1,})zz` counts 2, `(?>(?:x?y){1,}zz)zz` counts 2 (`\b{g}a{0,9}+` before each, subjects of `a`s). | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §6.6: lookbehind windows | `grids.tsv.gz` `lbx`, `lbs` | In a pattern with a raw supplementary literal, each window bound is turned into units by walking its negation in code points from the lookbehind's position: back when negative, forward to the end of the input when a wrapped maximum makes it positive, and not at all for `i32::MIN`. So `(?<=b{2,3}😀*)` matches in `bbbbcc` at 4 but not in `bbbbc`, and `(?<=b{1,1}😀*)` never matches. | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §6.6: alternation maxima | `grids.tsv.gz` `lbw3`, `lbm` | The widest branch is found from −1, not 0: branches that all wrapped below 0 leave −1. Repeated, such a body has no obvious maximum unless something else in the body adds to its maximum: `(?<=(?:(?>b+a\|xy+)){1}+)` fails, `(?<=(?:(?>b+a\|xy+)B){1}+)` and `(?<=(?:(?>b+a\|xy+)(?>b+a\|xy+))++)` compile. `(?<=a*?}\|A*b)` never matches, though `(?<=a*?})` matches after `}`. | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §6.6: `{0,1}` measures as `?` | `grids.tsv.gz` `lbw3` | `{0,1}+` measures its body in line, as `?+` does: `(?<=(?:(?>b+a)B){0,1}+)` compiles. | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §6.6: `\X` and `(?c)` classes in a lookbehind | `grids.tsv.gz` `lbg` | They count at least 1 and at most 0, so a body holding one tries no start at all: `(?<!a()*+\X)` never sets group 1. | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §6.9: `\b{g}` after a repeated `(?c)` class | `grids.tsv.gz` `cbg` | A `(?c)` class repeated by `*`, `+` or a range records each iteration's end, as `\X*` does: `(?c)[^\d]*\b{g}s` reads past the end of `ss`. | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §6.4/§6.5: lazy optional lookarounds and anchors | `grids.tsv.gz` `lzq`, `lzb` | `??` and `{0,1}?` on a lookaround or an anchor try the rest first, then come back for one iteration, which records where it ended: `(?=(a))??\1` matches `a`, `a?\b??a\b{g}` finds `a` in `ab`. `*?` and `{0,2}?` on a lookaround never come back: `(?=(a))*?\1` does not match. | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §3.5: a quantifier after a flag group | `grids.tsv.gz` `bge` | `(?ms){1,}` repeats an empty group, as `(?:){1,}` does: `a(?ms){1,}\b{g}` finds nothing in `ab`. | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §6.4: an empty iteration of a repeated group | `grids.tsv.gz` `bgl`, full fuzz (local) | Below the minimum, an empty iteration of an atomic group counts and the next iteration is tried: `(?>\b{g}\|A){2,}` matches the empty string at 0 in `xxx`. Any other group goes on to the rest: `(\|\|a){1,3}` matches. | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §6.6: an unclosed lookbehind | full fuzz (local) | The body of a lookbehind cut off by the end of the pattern is measured first: with no obvious maximum the error is that, at the last index, ahead of "Unclosed group". A closed lookbehind with no obvious maximum is reported only after the quantifier that follows it parses. | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §3.3: classes | full fuzz (local), `grids.tsv.gz` `cls`, `esc`, `cde` | `\v` before `-` is U+000B (`[\v-]`, `[\v-[b]]`). A range ending in `\1`–`\9` is "Illegal/unsupported escape sequence". `[&&` at the end of the pattern is "Unclosed character class". The four `&&` cases left over from the second session (`fu-class/16`, `fu-class2/44`, `fu-class2/56`, `fu-class2/58`) follow the operand rules the `cls` grid pins down. | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |
| §4: counted closures | full fuzz (local) | "Unclosed counted closure" is reported before "Illegal repetition range". | Yes: amended by the dirty-room analyst, 2026-12-11 (§15) |

## Residual divergences

These are known; the tests list them explicitly
(`RESIDUAL_FOLLOWUPS` in `crates/froe/src/regex/tests/probe.rs`).

- `fu-class/16`, `fu-class2/44`, `fu-class2/56` and `fu-class2/58`. These are
  classes whose `&&` right operand is a nested class followed by `&` or by
  another `&&`: `[a&&[b]&]` (Java: a and `&`), `[ab&&[a]&]` (Java: a, b and
  `&`), and `[ab&&[a]c&&[c]]` (Java: a). The probes found no rule that
  explains all three. froe gives the plain set algebra: nothing, a, and
  nothing.

- Full fuzz, run locally and not committed: 182 of 1,035,980 rows (92
  distinct patterns) diverge. 53 patterns involve `\b{g}`. They depend on
  which sub-match end Java takes as the previous boundary, and 32 rows are
  Java's `StringIndexOutOfBoundsException` on one side only. 14 patterns
  use `(?c)` classes over decomposed or multi-unit input. 21 patterns are
  syntax-level. Most are lookbehinds that Java rejects for having no
  obvious maximum and froe accepts, inside nested quantified lookarounds.
  One is an off-by-one in a "Dangling meta character" index under `(?x)`
  inside a group. In one more, Java reports "Bad intersection syntax"
  where froe reports a dangling `?`. The remaining 15 patterns are capture
  bookkeeping in nested possessive or lazy repetitions. None of the
  committed families (`cases`, the `fuzz` subset, `lookbehind`, `followup`,
  matcher vectors, corpus) diverges.

## Follow-up (third session, 2026-12-11): residual divergences closed

The residual divergences above are closed. The rows added to the
corrections table give the rules; `grids.tsv.gz` (56,819 rows) now pins
each of them. The `&&` cases are replayed with no exception list
(`RESIDUAL_FOLLOWUPS` is gone).

- Full fuzz, run locally and not committed: seed 1 (1,035,980 rows) and
  a new seed 2 (`RegexProbe.java fuzz 2 95000`, 1,036,095 rows) both
  agree on every row.
