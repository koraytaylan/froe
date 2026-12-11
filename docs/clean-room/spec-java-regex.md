# Clean-room specification: `java.util.regex` as froe's consumers observe it

Status: behavioural specification for a clean-room re-implementation of
`crates/froe/src/regex/`. It states **what** Java 21 (Temurin 21.0.10, the
pinned Sling image) answers, never how the JDK computes it. Where a fact was
learnt from the JDK source and has not yet been re-established by the
black-box probe plan below, it is marked **(verify by probe)**. Behaviour
that is already pinned by a black-box vector carries the vector id (corpus
ids such as `look-456` refer to `crates/froe/src/regex/corpus.tsv`, which is
a black-box vector file and stays available to implementers).

Implementers must not read `docs/analysis/java-regex.md` §2–§10 or the
current `crates/froe/src/regex/` sources (see "Quarantine" in the owner's
report). Design the engine freely: nothing here prescribes an internal
representation. The one constraint is the observable behaviour below,
including the quirks, which a textbook backtracking engine does **not**
reproduce by default — each quirk is listed explicitly so it can be
designed for.

---

## 1. Scope: who calls what

Every pattern is compiled with **flags 0** except where stated; any other
flag reaches the engine only as an inline group in the pattern text, so
**all** inline flags (`i d m s u x c U`, with `-`) must be supported.

| Consumer (froe path) | Java behaviour reproduced | API surface needed |
|---|---|---|
| JCR value constraints (`writer/content_edit/session/constraints.rs`) — Oak `StringConstraint` | `Pattern.compile(def)`; `matcher(value).matches()` | compile; fresh `matches()`; syntax-error outcome (Oak: pattern becomes null → `NullPointerException` at first use → commit fails); match-time `StringIndexOutOfBoundsException` (§6.9) |
| Property-index `valuePattern` (`index/value_pattern.rs`) — Oak `ValuePattern` | `compile`, `matches()` | compile (error fails the commit), fresh `matches()` |
| Lucene property-name `isRegexp` / `NamePattern` (`index/lucene/documents/name_pattern.rs`, `rules.rs`) | `compile`, `matches()` on a property name | compile, fresh `matches()` |
| Lucene `valueRegex` (`index/lucene/documents/rules.rs`) | `compile`, `matcher(text).find()` | compile, fresh `find()` |
| Lucene `PatternTokenizer`, `PatternCaptureGroupTokenFilter` (`index/lucene/analysis/custom/filters/pattern.rs`) | reused matcher: `reset(cs)`, repeated `find()`, `start(g)`, `end(g)`, `groupCount()` | reusable matcher over arbitrary UTF-16 (unpaired surrogates possible) |
| Lucene `PatternReplaceFilter` | `reset()`, `find()`, `replaceAll(r)` / `replaceFirst(r)` | replacement-string syntax and its exceptions (§8.4) |
| Lucene `PatternReplaceCharFilter` | fresh matcher, `find()`, `start()`, `end()`, `appendReplacement(sb, r)`, `appendTail(sb)` | same |
| Lucene `KeywordMarkerFilter` (`filters/java_pattern.rs`, `miscellaneous.rs`) | `Pattern.compile(p)` or `Pattern.compile(p, CASE_INSENSITIVE \| UNICODE_CASE)`; `reset(term).matches()` | compile with those two flags (froe spells them as an `(?iu)` prefix and shifts the error index back by 5 — an implementation that takes flags directly need not) |
| Lucene factory `getPattern` (`java_pattern.rs`) | a `PatternSyntaxException` is wrapped as `IllegalArgumentException("Configuration Error: '<name>' can not be parsed in <Factory>")` with the PSE as cause | PSE **description, index and `getMessage()` text** (§4.3) |
| Hunspell affix conditions (`index/lucene/analysis/language/hunspell/dictionary.rs`) | `Pattern.compile(".*" + cond)` or `cond + ".*"`; PSE surfaces with its message | compile, PSE message, `matches()` |
| Tika MIME globs (`tika/mime/patterns.rs`) | Tika's glob turned into a regex, `matches()` on a file name; a compile error is treated as a conflict | compile, `matches()` |
| Tika magic `regex` matchers (`tika/mime/magic.rs`) | `Pattern.compile(new String(bytes, UTF_8))`, `lookingAt()` on an ISO-8859-1 window | `lookingAt()` (froe emulates it as `matches()` of `(?:P)(?s:.*)`; implementing `lookingAt` directly is fine if verdicts agree) |

Not used anywhere: regions, transparent/non-anchoring bounds, `hitEnd`,
`requireEnd`, `split`, `Pattern.matches` with flags other than the two
above, `CANON_EQ` as a compile flag (only inline `(?c)`), `quoteReplacement`,
`results()`, `MatchResult` objects. Do not build them.

Hand-matched patterns (no engine involved; they implement one fixed
pattern each from public `java.util.regex` semantics and stay as they are):
`index/lucene/analysis/custom/char_filters/mapping_rules.rs`
(`"(.*)"\s*=>\s*"(.*)"\s*$`), `tika/htmlcharset/mod.rs`
(`<!--.*?(-->|$)`, `(?is)<\s*meta(?:/|\s+)([^<>]+)`,
`(?is)\bcharset\s*=\s*(?:['"]\s*)?([-_:\.a-z0-9]+)`), `tika/detect/regex.rs`
(fourteen `tika-mimetypes.xml` expressions under `lookingAt`). Their
behaviour must stay consistent with this spec (`.` excludes `\n \r U+0085
U+2028 U+2029`; `\s` is `[ \t\n\x0B\f\r]`; `\b` word characters ASCII by
default).

### 1.1 Outcomes the engine must distinguish

1. verdict true/false;
2. `PatternSyntaxException` at compile (description, original pattern,
   index; §4);
3. a compile-time `ArrayIndexOutOfBoundsException` for a few malformed
   patterns whose parsing reads past the end (Lucene and Hunspell surface
   it with message `Index i out of bounds for length n`) **(verify by
   probe: find the patterns; candidates are truncated constructs at the very
   end of the pattern such as `\c`, `\x{`, `(?<`, `\k<`, `[\`, `(?`, `\N`,
   `\p`)**;
4. a match-time `IndexOutOfBoundsException` from the input's own `charAt`
   (§6.9);
5. matcher API exceptions (§8);
6. froe's own typed refusal where Java's outcome depends on its thread
   stack (§9).

## 2. Input model

* Pattern and input are Java `String`s: sequences of **UTF-16 code units**.
  Every index exposed (match start/end, group spans, `find(int)`, error
  positions inside the input) is a code-unit index.
* Inputs may contain unpaired surrogates (Lucene terms). Where a construct
  reads "a character", a high surrogate followed by a low surrogate is read
  as one supplementary code point, **even when the low half lies beyond a
  limit** the construct otherwise respects; whether a given construct reads
  a unit or a code point is observable only with surrogates and is
  specified per construct in §6.
* Pattern text is processed as code points (surrogate pairs combined; a
  lone surrogate stays one element). Escapes may produce lone surrogate
  values (`\uD83D`, `\x{DE00}`).
* Maximum input length: a Java `String` cannot exceed 2³¹−1 units; froe
  refuses longer inputs (`Limit::Length`).

## 3. Syntax accepted

The authoritative public description is the `java.util.regex.Pattern`
Javadoc of JDK 21. The points below are what the Javadoc leaves implicit or
where Java differs from other dialects; every one is pinned by the corpus or
belongs in the probe plan.

### 3.1 Quoting `\Q…\E`

*Amended after WP7 by probe: see §15.1.*

* Quoting is applied to the whole pattern **before** any other parsing,
  including inside character classes: `[\Q]\E]` is the class `[\]]`;
  `\Qa-c\E` inside a class is three literals, not a range
  (`quote-*` cases).
* Unterminated `\Q` quotes to the end. `\E` without an open `\Q` is an
  error ("Illegal/unsupported escape sequence").
* Quoted digits stay literal even directly after an escape that would
  otherwise absorb them (e.g. `\0\Q1\E` — verify the exact family by probe).
* Error indices (§4.2) are counted **in the text after quote removal**,
  in code points, so a pattern containing `\Q…\E` reports indices that do
  not line up with the original text **(verify by probe)**.

### 3.2 Literals and escapes

Outside and inside classes, `\` followed by:

| Escape | Meaning | In class |
|---|---|---|
| `\0n`, `\0nn`, `\0mnn` (m ≤ 3) | octal; the third digit is taken only when the first is 0–3 (`\0400` = `\040` + `0`); `\0` alone or `\08` → "Illegal octal escape sequence" | same |
| `\xhh` | exactly two hex digits | same |
| `\x{h…}` | ≥1 hex digit, value ≤ 0x10FFFF ("Hexadecimal codepoint is too big"), closing `}` ("Unclosed hexadecimal escape sequence"); `\x{}` / `\x4` → "Illegal hexadecimal escape sequence"; surrogate values allowed | same |
| `\uhhhh` | exactly four hex digits ("Illegal Unicode escape sequence"); `\uHIGH\uLOW` combines into one supplementary code point; any other neighbour (including `\x{…}` low) leaves a lone surrogate (`find-521`) | same |
| `\N{name}` | `Character.codePointOf(name)` (§7.5); missing `{` "Illegal character name escape sequence", missing `}` "Unclosed character name escape sequence", unknown "Unknown character name" | same |
| `\t \n \r \f \a \e` | U+0009 U+000A U+000D U+000C U+0007 U+001B | same |
| `\cX` | X XOR 0x40; at the end of the pattern "Illegal control escape sequence" | same |
| `\d \D \s \S \w \W` | ASCII `[0-9]`, `[\t\n\x0B\f\r ]`, `[A-Za-z0-9_]` (and complements); under `U` the Unicode definitions of §7.3 | same |
| `\h \H` | horizontal space: U+0009 U+0020 U+00A0 U+1680 U+180E U+2000–U+200A U+202F U+205F U+3000 | same |
| `\v \V` | vertical space: U+000A–U+000D U+0085 U+2028 U+2029 | same, except: `\v` immediately followed by `-`, or used as a range end, is the literal U+000B |
| `\R` | line ending (§6.2) | error |
| `\X` | one extended grapheme cluster (§7.4) | error |
| `\b`, `\B` | word boundary / non-boundary (§6.2) | error |
| `\b{g}` | grapheme boundary (§6.9); `\b{g` without `}` is an error; `\b{x}` is "Illegal repetition" | error |
| `\A \z \Z \G` | begin; end; end before final line terminator; previous match end | error |
| `\1`…`\9` and more digits | back-reference (§3.8) | error |
| `\k<name>` | named back-reference | error |
| `\p…`, `\P…` | property (§3.5) | same |
| any other ASCII letter (`C E F I J K L M O P Q T U Y g i j l m o p q y`) | "Illegal/unsupported escape sequence" | same |
| any other code point (punctuation, space, non-ASCII, U+0000, digits handled above) | that code point literally | same |

A literal U+0000 in the pattern is an ordinary literal. A trailing lone `\`
is "Unescaped trailing backslash".

A dangling `]` or `}` outside a class is a literal. `?`, `*`, `+` with
nothing to repeat → "Dangling meta character '<c>'". A counted closure with
nothing before it (`{1}`, `x{2}{3}`, `(?i){2}`) **compiles** and repeats the
empty string (`quant-376`, `quant-377`); `(?i)*` is a dangling `*`.

### 3.3 Character classes

*Amended after WP7 by probe: see §15.2.*

* `[…]`, `[^…]` (negation applies to the whole class after all unions and
  intersections and after case expansion: `[^a-c&&b]` matches `a`, not `b`;
  `(?i)[^a]` rejects `A`).
* `]` as the first member is literal (`[]a]`, `[^]a]`); `[]` and `[^]` are
  "Unclosed character class".
* Nested classes are unions: `[a[bc]]`.
* `&&` intersection: the right operand runs to the class's closing `]`
  (so `a&&b&&c` within one operand nests to the right; across nested-class
  operands it is left to right). An empty right operand intersects with the
  most recent operand: `[a[x]&&]` is `{x}`, while `[[x]a&&]` is an error
  ("Bad intersection syntax"); `[&&a]` style forms with no left operand use
  the right one; nothing on either side is "Bad class syntax"
  (`class-150`..`class-152`, verify the full matrix by probe). A single `&`
  is a literal. `^` after `&&` is literal.
* Ranges `a-z`; decreasing range → "Illegal character range". A shorthand
  (`\d`, `\s`, …) as a range **end** → "Illegal character range"; `\p` as a
  range end → "Illegal/unsupported escape sequence"; a shorthand as a range
  **start** makes `-` a literal (`[\d-z]`). `-` before `[` or `]` is a
  literal. A non-shorthand escape that yields a predicate where one is not
  allowed → "Unexpected character" **(verify by probe)**.
* No POSIX bracket syntax: `[[:alpha:]]` is the set `{:, a, l, p, h}`.
* Unclosed → "Unclosed character class".
* Under `(?x)` whitespace and `#` comments are skipped inside classes too.

### 3.4 Groups

| Syntax | Meaning |
|---|---|
| `(X)` | capturing; numbered by the position of its `(` |
| `(?<name>X)` | named capturing; name = ASCII letter then ASCII letters/digits (errors: "capturing group name does not start with a Latin letter", "named capturing group is missing trailing '>'", duplicate: "Named capturing group <n> is already defined") |
| `(?:X)`, `(?flags:X)`, `(?flags)` | non-capturing / scoped flags / flag change |
| `(?=X)` `(?!X)` `(?<=X)` `(?<!X)` | lookaround |
| `(?>X)` | atomic group |
| `(?$`, `(?@` | "Unknown group type" |
| anything else after `(?` (incl. `(?#…)`, `(?P<n>…)`) | "Unknown inline modifier" |
| missing `)` | "Unclosed group"; stray `)` → "Unmatched closing ')'" |

### 3.5 Inline flags

*Amended after WP7 by probe: see §15.3.*

`i` CASE_INSENSITIVE, `d` UNIX_LINES, `m` MULTILINE, `s` DOTALL, `u`
UNICODE_CASE, `x` COMMENTS, `c` CANON_EQ, `U` UNICODE_CHARACTER_CLASS **and**
UNICODE_CASE; after `-` the same letters clear (`-U` clears both). `(?)` and
`(?-)` are no-ops. Flags are **lexically scoped parse state**: a change
applies to everything written after it until the `)` of the enclosing
group, or to the end of the pattern at top level, and it **crosses `|`**
(`(?i)a|b` and `a(?i)|b` both match `B`). Each construct behaves according
to the flags in force where it is written.

`(?x)`: ASCII whitespace (`\t \n \x0B \f \r` space) and `#`-to-line-end
comments are ignored everywhere the parser reads ordinary syntax, **including
inside counted closures, escapes and group names** (`(?x)a{1, 2}` is
`a{1,2}`, `flags-344`), but **not** inside the braces of `\p{…}` / `\N{…}`.
A comment ends at `\n \r U+0085 U+2028 U+2029` (only `\n` under `d`).

`(?c)` inline affects only how classes and `\p` properties match (§6.8);
it never normalises the pattern text or the literals.

### 3.6 Quantifiers

`?`, `*`, `+`, `{n}`, `{n,}`, `{n,m}`, each optionally followed by `?`
(lazy) or `+` (possessive). Only one quantifier per atom: `x**`, `x*?+`
are dangling-metacharacter errors. `{` not followed by a digit (`a{,2}`,
`a{`) → "Illegal repetition"; overflowing numbers or `m < n` → "Illegal
repetition range"; missing `}` → "Unclosed counted closure". A quantifier
on a zero-width construct is legal (`^*a` matches `a`; `\b{1}` compiles).
Unbounded means 2³¹−1.

### 3.7 Properties `\p` / `\P`

`\pX` (one code point) or `\p{…}` (raw text to the next `}`; missing →
"Unclosed character family"; `\p{}` → "Empty character family"). Resolution
order — case sensitivity matters and is pinned by `unicode-*`, `posix-*`,
`javaprop-*` cases:

1. `key=value`: key lower-cased (English); `sc`/`script` → script by name
   (§7.2); `blk`/`block` → block by name; `gc`/`general_category` →
   case-sensitive category name; otherwise "Unknown Unicode property …".
2. `In<block>`.
3. `Is<name>` (the `Is` is case-sensitive: `\p{isLatin}` is an error):
   first the binary/POSIX names below (case-insensitive), then the
   case-sensitive category names, then a script name.
4. Otherwise: under `U` the POSIX names (case-insensitive, Unicode
   meaning) first, then the case-sensitive names: categories `Cn Lu Ll Lt Lm
   Lo Mn Me Mc Nd Nl No Zs Zl Zp Cc Cf Co Cs Pd Ps Pe Pc Po Sm Sc Sk So Pi
   Pf`, groups `L M N Z C P S`, `LC` (Lu|Ll|Lt), `LD` (L|Nd), `L1`
   (U+0000–U+00FF), `all`, `ASCII`; ASCII-only POSIX classes `Alnum Alpha
   Blank Cntrl Digit Graph Lower Print Punct Space Upper XDigit`
   (`Punct` = ``!"#$%&'()*+,-./:;<=>?@[\]^_`{|}~``); and the `java…`
   properties naming `java.lang.Character` predicates (`javaLowerCase`,
   `javaUpperCase`, `javaTitleCase`, `javaAlphabetic`, `javaIdeographic`,
   `javaDigit`, `javaDefined`, `javaLetter`, `javaLetterOrDigit`,
   `javaJavaIdentifierStart`, `javaJavaIdentifierPart`,
   `javaUnicodeIdentifierStart`, `javaUnicodeIdentifierPart`,
   `javaIdentifierIgnorable`, `javaSpaceChar`, `javaWhitespace`,
   `javaISOControl`, `javaMirrored`).
5. Unresolved → "Unknown character property name …". `\p{^L}` is not
   negation; it is an unknown name.

Binary/POSIX names accepted after `Is` (case-insensitive): `Alphabetic`,
`Assigned`, `Control`, `Emoji`, `Emoji_Presentation`, `Emoji_Modifier`,
`Emoji_Modifier_Base`, `Emoji_Component`, `Extended_Pictographic`,
`HexDigit`/`Hex_Digit`, `Ideographic`, `JoinControl`/`Join_Control`,
`Letter`, `Lowercase`, `NoncharacterCodePoint`/`Noncharacter_Code_Point`,
`Titlecase`, `Punctuation`, `Uppercase`, `WhiteSpace`/`White_Space`, `Word`,
and the POSIX names `Alpha Lower Upper Space Punct XDigit Alnum Cntrl Digit
Blank Graph Print` in their **Unicode** meaning even without `U`
(`\p{IsLower}` is Unicode lower case, `posix-209`). The exact accepted
spellings (underscore, space and case variants) must be enumerated by probe.

Under CASE_INSENSITIVE, `Lu`, `Ll`, `Lt`, `Lower`, `Upper`,
`javaLowerCase`, `javaUpperCase`, `javaTitleCase`, `IsLowercase`,
`IsUppercase`, `IsTitlecase`, `IsLower`, `IsUpper` each mean "lower ∪ upper
∪ title" of their family; every other property ignores case flags.

### 3.8 Back-references

`\n`: the first digit is a group number even if no such group exists
(`\8` compiles and never matches, `lit-039`); further digits are taken while
the number stays ≤ the number of capturing groups whose `(` appears
**before** the reference (`(a)\10` = group 1 then literal `0`). Forward
references inside a repeated group work (`(\2two|(one))+`). `\k<name>`:
`<` required ("\k is not followed by '<' for named capturing group"), name
must already be defined ("named capturing group <n> does not exist"). A
back-reference inside a lookbehind is a compile error (the lookbehind has
no obvious maximum length).

### 3.9 Legal although surprising

Out-of-range numeric back-reference, empty alternative, empty group,
quantified assertion, a counted closure on nothing, `(?)`.

## 4. `PatternSyntaxException`

*Amended after WP7 by probe: see §15.4.*

### 4.1 When

Exactly the error conditions named in §3, plus "Look-behind group does not
have an obvious maximum length" (§6.6) and "Stack overflow during pattern
compilation" (when compiling exhausts the Java stack: deep nesting; §9).
Other messages seen in froe's port but believed unreachable: "Unexpected
internal error", "Internal logic error".

### 4.2 Description and index

The description strings are those quoted in §3 (exact text; probe every
one). Variable parts: `Dangling meta character '<c>'`; `Named capturing
group <name> is already defined`; `named capturing group <name> does not
exist`; `Unknown character property name {<text>}`; `Unknown Unicode
property {…}` — exact rendering of the key/value form **(verify by probe)**.
`getPattern()` is the original pattern text. `getIndex()` is the parser's
position **in code points of the quote-removed text**, generally one past
the offending construct's last consumed code point minus one; `-1` when
unknown. Index values must be established per error by probe (generate a
vector per error class with several prefixes, including supplementary
characters and `\Q…\E` before the error).

### 4.3 `getMessage()` (surfaced by Lucene and Hunspell)

`description`, then ` near index <index>` if index ≥ 0, then the platform
line separator (`\n` in the image), then the pattern, then — only when
`0 ≤ index < pattern.length()` (UTF-16 length) — a line separator, `index`
spaces and `^`. (Public: `PatternSyntaxException.getMessage` Javadoc.)

## 5. Matching model

### 5.1 Operations

* `matches()`: the whole input from 0 to its end.
* `find()` on a fresh matcher: leftmost match start, trying start positions
  in increasing order; for each start, the **first** match in Java's
  attempt order (leftmost-first, not leftmost-longest).
* `lookingAt()` (Tika magic only): anchored at 0, need not reach the end.
* On a fresh matcher there is no region (whole input), anchoring and
  opaque bounds, all groups unset, `\G` position 0, "previous match end"
  (used by `\b{g}`, §6.9) 0.

### 5.2 Attempt order (the general rule)

Alternatives are tried left to right; greedy quantifiers try more
iterations first, lazy fewer first; possessive and atomic constructs never
give back; lookarounds are atomic (the body is never re-entered after it
first succeeds). The first successful path wins and determines group
captures. This is standard Perl-style backtracking **with the exceptions of
§6.3–§6.7**, which are observable and must be reproduced.

### 5.3 `find()` start positions

*Amended after WP7 by probe: see §15.11.*

Successive start positions advance by one UTF-16 unit, **except** when the
pattern contains a literal supplementary/surrogate code point, a `\P`
property, or a class/property/literal whose set is not confined to the BMP
(any negated class, any `\p` that tests `Character` data, a Unicode-case
literal, a range touching surrogates or above U+FFFF): then they advance by
one code point (a pair counts once). `.` alone does not trigger the
code-point stepping. A pattern starting with `^`/`\A` (non-multiline) is
tried only at its start. Observable only with surrogates; pin by probe
(`find-*`, `lone-*`).

## 6. Construct semantics

### 6.1 Single characters

* A literal, class, property, `.` and shorthand consume one character. A
  construct whose set is confined to the BMP (see §5.3) consumes **one code
  unit**; any other consumes **one code point**, and fails if the code
  point would extend past the end. `.` (no `s`) excludes `\n \r U+0085
  U+2028 U+2029` (with `d`: only `\n`); with `s` it is everything.
* A run of consecutive literals is compared unit by unit, or code point by
  code point when the run contains a supplementary or surrogate literal.

### 6.2 Anchors and zero-width escapes

* `^` (no `m`), `\A`: position 0. `\z`: end.
* `^` with `m`: never at the end of input (even after a final terminator);
  at 0; or after `\n`, `\r`, U+0085, U+2028, U+2029 but not between `\r`
  and `\n`. With `d`: after `\n` only.
* `$` (no `m`) and `\Z`: at the end; before a final `\n` (not between `\r`
  and `\n`); before a final lone `\r`, U+0085, U+2028, U+2029; before a final
  `\r\n`. With `m`: before any terminator (not between `\r\n`) and at the
  end. With `d`: only `\n` counts. Under `matches()` the rest must still
  reach the end: `a$` does not match `"a\n"`, `a$\n` does.
* `\G`: at the previous match end (0 on a fresh matcher; §8.2).
* `\R`: `\r\n`, or one of U+000A U+000B U+000C U+000D U+0085 U+2028 U+2029.
  Inside a plain sequence it can backtrack from `\r\n` to `\r` (`\R\R`
  matches `"\r\n"`, `pred-067`); but see §6.3.
* `\b`: exactly one side is a "word" side; `\B`: neither or both. Left side
  is a word side iff the code point before the position is a word character,
  or is a non-spacing mark (`Mn`) that has a "base": scanning backwards one
  **code unit** at a time over `Mn` code points, the first non-`Mn` is a
  letter or digit (`Character.isLetterOrDigit`). Right side likewise from
  the code point at the position. Word characters: ASCII `[A-Za-z0-9_]`, or
  the Unicode `\w` of §7.3 when `\b` is written under `U`. (JDK 19+
  behaviour; JDK ≤18 differed — the image is 21.) Pin by probe with
  combining marks on both sides.

### 6.3 Quantified single atoms try each iteration once

*Amended after WP7 by probe: see §15.5.*

When the quantified thing is **not a group** — a character, class, property,
escape, `\R`, `\X`, a back-reference — or is a group whose body has a
**single fixed path** (no alternation, no optional/variable quantifier, no
`\X`/`\R`-like variable construct, no lazy/greedy inner choices; probe to
delimit, see below), each iteration takes the atom's **first** way of
matching and backtracking only varies the **number** of iterations, never
re-enters an iteration to try its second way. Observable through `\R`:
`\R{2}`, `\R?\n`, `\R*\n`, `(\R){2}`, `(?:\R){2}` all fail on `"\r\n"`
(`pred-068`..`pred-073`), while `\R\R` and `(\R)\n` match it (`pred-067`,
`pred-074`). Note `\R` itself counts as "single fixed path" for groups
(`(\R){2}` fails).

Further rules for these repeated atoms:

* Greedy: after the mandatory minimum, iterate as far as possible; an
  iteration that matches the empty string stops the iteration. Backing off
  is by whole iterations.
* Lazy: try the continuation first; extend one iteration at a time; an
  empty iteration ends the attempt (fails).
* Possessive: take as many as possible, stop on an empty iteration, never
  back off.
* For single-character atoms under `*`, `+`, `{n,}`, back-off is one
  character at a time (a code point, or a unit for BMP-only sets).
* When the group body has a single fixed path but iterations can still
  differ in length (e.g. a back-reference inside), Java re-examines from the
  iteration whose length differed; this matters only for `\b{g}` (§6.9).
  **(verify by probe with `\b{g}` after such groups)**

### 6.4 Quantified groups with choices

*Amended after WP7 by probe: see §15.5.*

A quantified group whose body has internal choices (alternation, inner
variable quantifiers, …) backtracks fully into earlier iterations, with
these quirks:

* An iteration that consumes nothing ends the repetition **even below the
  minimum count**: `(a?){3}` matches `""` and `"a"` (`quant-403`,
  `quant-404`); verify the lazy form too.
* Java remembers, for each unbounded greedy repeated group not nested in
  another repeated group or lookbehind, the input positions from which a
  further iteration has already failed, and does not retry them during one
  match attempt — **only when the pattern contains no back-reference**. This
  never changes a verdict except via `\b{g}`, but it changes running time:
  `(a|aa)+b` on long runs of `a` must not be exponential. An implementation
  must keep at least polynomial behaviour on those shapes; replicating the
  exact effect on `\b{g}` is required only to the extent the probe corpus
  shows it.
* `X?` on a group is a full backtracking choice (`(X)|` greedy, `|(X)` lazy).
* Captures report the **last** iteration's span; a group that did not
  participate in the successful path is unset.

### 6.5 Lookahead, atomic groups

*Amended after WP7 by probe: see §15.6.*

`(?=X)` / `(?!X)` atomic; captures made inside a successful positive
lookahead persist. `(?>X)`: the first way X matches, never re-entered.

### 6.6 Lookbehind

*Amended after WP7 by probe: see §15.7.*

* Compile-time: the body must have a computable maximum length, else
  "Look-behind group does not have an obvious maximum length". Accepted:
  bodies made of characters, fixed or bounded counted repetitions,
  alternations, optional parts, `*`/`+` on a **single character** (max
  2³¹−1). Rejected: back-references, `*`/`+`/`{n,m}` on a group whose body
  has choices (`(?<=(?:a|b){1,2})c` is an error while `(?<=(a){1,2})c`
  compiles), and other shapes to be enumerated by probe.
* The minimum and maximum lengths are computed in **wrapping signed 32-bit**
  arithmetic, and the wrapped value is used: `(?<=a+)b` works; `(?<=ab+)c`
  and `(?<=a+b)c` still work; `(?<=a+b+)c` compiles and **never matches**
  (`look-456`, `look-457`, `look-459`). `(?<=\X)a` compiles and never
  matches (`look-466`). The rule: max adds 2³¹−1 per unbounded single-char
  repetition and wraps; minimum is the sum of minima. Probe a grid of
  combinations (`(?<=a{n}b+)`, `(?<=a+b{n})`, `(?<=(ab){2}c+)`, …) to pin it.
* Run-time: candidate start positions are tried from `i − min` down to
  `i − max` (bounded below by 0), the body must end exactly at `i`. The
  window is measured in **code units** unless a literal supplementary or
  surrogate code point appears **anywhere from the start of the lookbehind
  body to the end of the whole pattern** (escapes do not count), in which
  case it is measured in **code points**. Hence `(?<=^.)a` does not find
  `a` in `"😀a"`, but `(?<=^😀)a` and `(?<=^.)a😀?` do (`look-472`..`look-475`).
* The lookbehind body sees the whole input (it can look past `i` only
  through its own lookahead).

### 6.7 Back-references

*Amended after WP7 by probe: see §15.8.*

Unset group → fail. Otherwise compare the group's text unit by unit.
Case-insensitive (`i`): compare code point by code point; under `u`, equal
if `toUpperCase` agree or `toLowerCase(toUpperCase(·))` agree; without `u`,
ASCII-lower equality. The match always advances by the group's **unit
length** regardless of code-point pairing (verify supplementary cases by
probe).

### 6.8 `(?c)` — canonical equivalence for classes and properties

*Amended after WP7 by probe: see §15.8.*

Under inline `(?c)`, a class or `\p` property at position `i` matches as
follows: take the extended grapheme cluster starting at `i` (§7.4). If it is
one code point, test it. Otherwise, from the whole cluster down to shorter
prefixes (shrinking by one code point, never below two code points), NFC-
normalise the prefix; if the result is a single code point in the set and
the rest of the pattern matches after that prefix, succeed. `(?c)[é]`
matches decomposed `"é"`; a literal `(?c)é` does not (literals are not
normalised). NFC per UAX #15 with JDK 21 / Unicode 15.0 data; regex needs
only "NFC of a short sequence"; it must agree with `java.text.Normalizer`
`NFC` on the same input. (The full `Normalizer` is specified separately in
`spec-java-normalizer.md`; regex can reuse it.)

### 6.9 `\b{g}` — Java's defective grapheme boundary

*Amended after WP7 by probe: see §15.9.*

* At position 0: true. At the end: true. Between the halves of a surrogate
  pair: false.
* Otherwise Java does **not** test the boundary at the current position: it
  tests whether the grapheme cluster that starts at the **end of the most
  recent inner match** ("last" — the end recorded by the most recent
  completed sub-match: a quantified atom's iteration, a lookahead body, a
  previous `find()` match on a reused matcher, initially 0) ends at or
  before the current position. Consequences pinned by the corpus:
  `..\b{g}.` matches `"ab́"`; `(?:ab){1}\b{g}c` does not match `"abc"`;
  `a(?=b)\b{g}b` on `"ab"` **throws** (`pred-111`, `pred-113`, `pred-115`).
* The throw: when "last" equals the input length, Java reads the character
  at index = length and the input's own `charAt` throws: for `String` /
  `StringBuilder` / `StringBuffer`
  `java.lang.StringIndexOutOfBoundsException: Index n out of bounds for
  length n` (n = input length, observed for every case); for Lucene's
  `CharTermAttributeImpl` and `CharsRef` a bare
  `java.lang.IndexOutOfBoundsException` with no message. froe returns the
  index and length; the caller raises the exception of its own text type.
* To reproduce this exactly, the implementation must know, at every
  `\b{g}`, which sub-match completed most recently in Java's attempt order.
  The probe corpus must therefore include many `\b{g}` patterns after
  quantifiers, groups, lookaheads, alternations and on reused matchers.

## 7. Unicode and `java.lang.Character` data (Unicode 15.0)

### 7.1 Data kept (black-box dumps)

*Amended after WP7 (paths):* the files listed below are gone. The old engine's
`regex/unicode/*.rs` tables went with it, and `scripts/GenerateRegexTables.java` was deleted
after WP7. The data the rewrite uses now lives here:

* **`Character` predicates, `getType`, case mapping:** the WP1 module
  `crate::java::unicode::character`.
* **Regex-only data** under `crates/froe/src/regex/data/`, dumped through public API only by
  `crates/froe/tests/fixtures/clean-room/wp7-regex/RegexDataProbe.java` and built by
  `make-regex-tables.py` there:
  * `scripts.txt` and `blocks.txt` — the `forName` key sets;
  * `names.txt` and `name-ranges.txt` — `Character.getName` and the algorithmic-name ranges;
  * `casing.txt` — the full `String` upper-casings;
  * `graph.txt` — the grapheme classification of §7.4.
* **`CANON_EQ`** uses `java::unicode::normalizer` (WP1).
* **`toLowerCase(int)`** for Lucene stays in
  `crates/froe/src/index/lucene/analysis/unicode/lower_case.rs`.

The original text follows, kept for the record.

Generated by `scripts/GenerateRegexTables.java` from a running JDK 21 by
calling public `java.lang.Character` / `java.text.Normalizer` methods for
every code point (plus reflection for two key sets and combining classes —
see owner report risks). These files are **data, kept**:

* `crates/froe/src/regex/unicode/general_category.rs` — `Character.getType`;
* `.../properties.rs` — `isLowerCase isUpperCase isTitleCase isAlphabetic
  isIdeographic isLetter isDigit isLetterOrDigit isDefined isSpaceChar
  isWhitespace isISOControl isMirrored isJavaIdentifierStart/Part
  isUnicodeIdentifierStart/Part isIdentifierIgnorable isEmoji
  isEmojiPresentation isEmojiModifier isEmojiModifierBase isEmojiComponent
  isExtendedPictographic`;
* `.../case_mapping.rs` — `toUpperCase(int)` and the non-ASCII characters
  whose full `String` case mapping is ASCII (needed for case-insensitive
  name lookup);
* `.../script.rs` — `UnicodeScript.of`, constant names, alias map used by
  `forName`;
* `.../block.rs` — `UnicodeBlock.of`, names, `forName` key set;
* *(Amended after WP1.)* `decomposition.rs` and `composition.rs` are deleted: `CANON_EQ`
  (`regex/normalization.rs`) now uses `java::unicode::normalizer` (WP1), and
  `scripts/GenerateRegexTables.java` no longer writes them;
* `.../names.bin` — `Character.getName` for every code point with its own
  name.
* `crates/froe/src/index/lucene/analysis/unicode/lower_case.rs` (from
  `crates/froe/tests/fixtures/java-lower-case-table.tsv`) — `toLowerCase(int)`.

The clean-room implementation may consume these tables; their layout may
be changed freely by re-running a (rewritten, black-box) generator.

### 7.2 Script and block names

* Script lookup (`sc=`, `script=`, `Is<script>`): `UnicodeScript.forName`
  semantics — enum constant names and ISO 15924 aliases / full names,
  matched case-insensitively (English locale upper-casing).
* Block lookup (`In…`, `blk=`, `block=`): `UnicodeBlock.forName` — the
  canonical Unicode block name, the name with spaces removed, and the Java
  constant name, case-insensitive (US locale); e.g. `Greek`, `Greek and
  Coptic`, `GreekandCoptic`, but **not** `Greek_and_Coptic`. Public
  reference: `Character.UnicodeBlock.forName` Javadoc. The accepted key set
  is data (§7.1).

### 7.3 Derived predicates (JDK 21 definitions; verify each by probe)

* Unicode `\s` / `WhiteSpace`: `getType ∈ {Zs, Zl, Zp}` or U+0009–U+000D or U+0085.
* `Punctuation`: `getType ∈ {Pc Pd Ps Pe Po Pi Pf}`.
* `HexDigit`: `isDigit` or `0-9A-Fa-f` or U+FF10–U+FF19, U+FF21–U+FF26, U+FF41–U+FF46.
* `Assigned`: `getType ≠ Cn`. `Control`: `getType == Cc`.
* `NoncharacterCodePoint`: low 16 bits FFFE/FFFF, or U+FDD0–U+FDEF.
* `Alnum`: `isAlphabetic ∨ isDigit`. `Blank`: `Zs` or U+0009.
* `Graph`: `getType ∉ {Zs Zl Zp Cc Cs Cn}`. `Print`: `(Graph ∨ Blank) ∧ ¬Control`.
* `Join_Control`: U+200C, U+200D.
* Unicode `\w` / `Word`: `isAlphabetic` ∨ `getType ∈ {Mn Me Mc Nd Pc}` ∨ Join_Control.
* Unicode `\d`: `isDigit`. `Letter`: `isLetter`.
* `Lowercase`/`Uppercase`/`Titlecase` and POSIX `Lower`/`Upper` (Unicode
  meaning): `isLowerCase` / `isUpperCase` / `isTitleCase`.
* Unicode `Alpha`: `isAlphabetic`; `Digit`: `isDigit`; `Space`: Unicode
  whitespace; `XDigit`: HexDigit; `Cntrl`: Control; `Punct`: Punctuation
  (verify: the JDK may use a different Punct for POSIX under `U`).

These definitions are consistent with the `Pattern` Javadoc's table of
"Classes for Unicode scripts, blocks, categories and binary properties" and
UTS #18 Annex C; probe every code point for each (a dump, not a sample).

### 7.4 Extended grapheme clusters (`\X`, `\b{g}`, `(?c)`)

JDK 21 implements UAX #29 (Unicode 15.0) extended grapheme clusters
**without rule GB9c** (Indic conjuncts — JDK 22 added it; corpus `pred-106`
is the witness), with its own classification of code points derived from
`Character` data rather than `GraphemeBreakProperty.txt`, which differs from
the UCD in a number of code points (e.g. some Myanmar/Tai Tham spacing
marks are not SpacingMark, some Lo letters are Prepend or SpacingMark,
U+0378 is treated differently from other unassigned code points). Also,
GB11 (emoji ZWJ sequences) applies only when the **first** code point of the
cluster is Extended_Pictographic. **Do not transcribe the classification
from anywhere: dump it by probe** (§10, P-graph): for every code point `c`,
the boundaries of `\X` in `c`, `c + X` and `X + c` for a set of
representative partners `X` (one per UAX #29 class plus CR, LF, ZWJ, RI,
Extended_Pictographic, each Hangul class), which fixes the class of `c` in
Java's eyes; then pair-rule tables over class × class; then RI parity and
GB11 sequences.

`\X` matches from the current position to the next cluster boundary
(a cluster may straddle nothing: at the end `\X` fails).

### 7.5 Character names (`\N{…}`)

`Character.codePointOf(name)` semantics (public Javadoc): trim, upper-case
(root locale), look up the Unicode `Name`; otherwise accept
`<BLOCK NAME WITH SPACES> <HEX>` iff `Character.getName` of that code point
equals the name. In JDK 21, `getName` for code points without their own
name (e.g. CJK unified ideographs) is the block name with `_`→space, a
space, and upper-case hex; so `\N{CJK UNIFIED IDEOGRAPHS 4E00}` works and
`\N{CJK UNIFIED IDEOGRAPH-4E00}` is an error (`lit-028`, `lit-029`). The
name table is data (§7.1).

## 8. Case-insensitive matching

*Amended after WP7 by probe: see §15.10.*

* `i` alone: ASCII-only folding. `iu` / `iU`: simple one-to-one
  `Character.toUpperCase(int)` / `toLowerCase(int)`; no full case folding
  (`ß` never matches `SS`, `case-322`).
* Literal `c` under `iu`: matches `x` iff `x` equals `toLowerCase(toUpperCase(c))`
  or `toLowerCase(toUpperCase(x))` equals it. So `(?iu)k` matches U+212A,
  `(?iu)i` matches U+0130 and U+0131, `(?iu)s` matches U+017F; under `(?i)`
  alone none do.
* Classes: under `i`, ASCII letters add both cases; non-ASCII Latin-1
  members add their simple case partners only under `u`. The members
  U+00FF, U+00B5, `I i S s K k`, U+00C5, U+00E5 under `iu` match all their
  Unicode partners (e.g. `[k]` matches U+212A).
* Ranges under `i`: `x ∈ [lo,hi]`, or `x` ASCII and its other ASCII case in
  the range (so `(?i)[à-þ]` does **not** match `À`). Under `iu`: `x`,
  `toUpperCase(x)` or `toLowerCase(toUpperCase(x))` in the range.
* Literal sequences under `iu`: both sides mapped by
  `toLowerCase(toUpperCase(·))` per code point; under `i`: ASCII lower.
* Properties: see §3.7 (only the case families change).
* Each construct uses the flags in force where it is written.

## 9. Stack depth (`StackOverflowError`)

Java's matcher and compiler are recursive. When the thread stack is
exhausted: at compile time the error becomes a `PatternSyntaxException`
("Stack overflow during pattern compilation"); at match time the
`StackOverflowError` propagates. The threshold depends on `-Xss`, the
caller's stack and JIT state (measured: `(a|b)*` overflowed `matches()` at
~1 664 chars in the image, ~3 088 on another JDK 21; `(?:a|b)*` ~9 073;
`(?:a*b)*c?` ~2 810; `[ab]*`, `(ab)*` never up to 4 Mi; ~1 871 nested `(`
at compile). It is not reproducible, so froe refuses
(`RegexError::TooComplex`) instead of answering, when:

* nesting of groups/classes in the pattern exceeds **100**; or
* the matcher's active recursion — counted in units comparable to Java's:
  one per pattern element entered on the current backtracking path, where
  repeated single atoms and fixed-path repeated groups do **not** recurse
  per iteration but choice-bearing repeated groups and alternations do —
  exceeds **1 000**.

The clean-room engine may use any internal design but must (a) never return
a verdict where Java may overflow, (b) return verdicts for the shapes Java
handles iteratively at any input length (`.*`, `[a-z]+`, `\d{4}`, `(ab)*`,
`[ab]*` on megabyte inputs), and (c) never refuse on **work**: Java always
terminates, and froe must compute the answer however long it takes (no step
or time bound; `.*a.*a.*a.*b` on 600 `a`s is `false`).

## 10. Matcher API (reused matcher, Lucene)

Public reference: `java.util.regex.Matcher` Javadoc (JDK 21). Behaviour
below verified by `crates/froe/tests/fixtures/java-regex-matcher/`.

### 10.1 State and search

*Amended after WP7 by probe: see §15.11.*

* `reset()` / `reset(cs)` / `pattern.matcher(cs)`: no current match; next
  `find()` starts at 0; `\G` position "unset"; append position 0; "previous
  match end" for `\b{g}` is 0.
* `find()`: starts at the previous match's end, plus **one code unit** if
  that match was empty (it may land between surrogate halves). If that is
  past the input end, returns false without searching (groups cleared).
  After a failed `find()`, a further `find()` searches again from the
  previous end. `\G` matches at the previous match's end (at the search
  start on the first search after reset). `\b{g}` sees the end of the
  previous match / the last inner sub-match (§6.9).
* `find(k)`: `k` outside `0..=length` →
  `IndexOutOfBoundsException("Illegal start index")`, matcher unchanged;
  otherwise reset then search from `k`.
* `matches()`: whole-input match without reset.
* A failed search leaves no current match.

### 10.2 Reading the match

`start(g)`, `end(g)`, `group(g)`: no current match →
`IllegalStateException("No match found")`; `g` outside `0..=groupCount()` →
`IndexOutOfBoundsException("No group " + g)`; unset group → −1 / null.
Named forms: undefined name →
`IllegalArgumentException("No group with name <" + name + ">")`.
`groupCount()` excludes group 0. Pattern needs "group number for name".

### 10.3 Replacement strings (`appendReplacement`, `replaceAll`, `replaceFirst`)

Read the replacement left to right in UTF-16 units:

* `\x` → `x` literally; trailing `\` →
  `IllegalArgumentException("character to be escaped is missing")`.
* trailing `$` → `IllegalArgumentException("Illegal group reference: group index is missing")`.
* `${name}`: longest run of ASCII letters/digits; empty →
  `"named capturing group has 0 length name"`; not followed by `}` →
  `"named capturing group is missing trailing '}'"`; starts with a digit →
  `"capturing group name {" + name + "} starts with digit character"`;
  undefined → `"No group with name {" + name + "}"` (all
  `IllegalArgumentException`).
* `$` + other: must be an ASCII digit, else
  `IllegalArgumentException("Illegal group reference")`; first digit always
  taken (if > groupCount the read throws `IndexOutOfBoundsException("No
  group n")`); further digits appended while the number stays ≤ groupCount
  (`$11` with ten groups = group 1 + `1`; `$01` = group 0 + `1`).
* A group that did not participate inserts nothing.
* No current match → `IllegalStateException("No match found")`.
* The replacement is fully expanded before anything is appended; on an
  exception the output buffer and append position are untouched. Then the
  input from the append position to the match start, then the expansion,
  are appended; append position := match end. `appendTail` appends the
  rest.
* `replaceAll(r)`: reset; no match → input unchanged (so an invalid `r`
  throws only if there is a match); else replace every successive match.
  `replaceFirst(r)`: reset; at most one replacement.

### 10.4 State after an exception

After a search throws (§6.9) Java's matcher is half-updated; froe models it
as "no current match". No consumer reads it (every Lucene component resets
or recreates the matcher). Keep that simplification.

## 11. Public references

* JDK 21 Javadoc: `java.util.regex.Pattern` (syntax table, flags,
  "Comparison to Perl 5", Unicode support section),
  `java.util.regex.Matcher`, `java.util.regex.PatternSyntaxException`
  (`getMessage`, `getIndex`), `java.lang.Character` (all predicates,
  `getType`, `toUpperCase(int)`, `toLowerCase(int)`, `getName`,
  `codePointOf`, `UnicodeBlock.forName`, `UnicodeScript.forName`),
  `java.text.Normalizer`, `java.lang.String.charAt` exceptions.
* Unicode 15.0: UAX #29 (grapheme clusters; GB9c **excluded**), UAX #15
  (NFC), UTS #18 (regex; Annex C compatibility properties), UAX #44
  (property names), `PropertyValueAliases.txt`, `Scripts.txt`,
  `Blocks.txt`, `NamesList`/`UnicodeData.txt` (`Name`).
* JLS §3.1/§3.10 (UTF-16 `String`).

## 12. Black-box probe plan

All probes run in the pinned image, offline:
`timeout 300 podman run --rm --pull=never --network none --entrypoint sh <image> -c 'java Probe.java …'`.
Each probe writes a TSV of (pattern, input, op, result) with results
`true|false|error:<description>|<index>|exception:<class>:<message>`; the
TSV becomes a fixture replayed by a Rust test. No probe reads JDK source.

* **P-corpus**: replay `crates/froe/src/regex/corpus.tsv` (524 cases) — must
  stay 0 mismatches.
* **P-matcher**: `crates/froe/tests/fixtures/java-regex-matcher/run.sh
  MatcherVectors` (41 886 comparisons).
* **P-errors**: one pattern per error class of §3/§4, each with prefixes
  `""`, `"ab"`, `"😀"`, `"\Qx\E"`, and inside/outside `(?x)`: record
  `getDescription`, `getIndex`, `getMessage`. Also the truncated-construct
  list of §1.1 item 3 to find compile-time `ArrayIndexOutOfBoundsException`.
* **P-props**: for every name candidate (all categories, scripts and blocks
  from the data tables, binary names, POSIX names, `java…` names, each in
  original/upper/lower/underscore/space variants, with `Is`, `In`, `sc=`,
  `script=`, `blk=`, `block=`, `gc=`, `general_category=` prefixes): compile
  result; and for accepted names, membership of every code point 0…0x10FFFF
  (as a range-compressed dump), with and without `(?i)`, `(?U)`.
* **P-case**: for every code point `c` and the patterns `(?i)c`, `(?iu)c`,
  `(?i)[c]`, `(?iu)[c]`: the set of code points matched (dump via
  `Pattern.matcher(String.valueOf(Character.toChars(x))).matches()` over all
  `x` in the candidate partner set: `c`, `toUpperCase`, `toLowerCase`,
  `toTitleCase` and their images). Plus ranges across Latin-1/Greek/Cyrillic.
* **P-graph**: grapheme classification dump (§7.4): for every code point
  `c` and representative partners, the `\X` lengths of `c+X`, `X+c`,
  `X+c+X`; RI runs of length 1–5; emoji ZWJ sequences with the
  Extended_Pictographic first and not first; Hangul L/V/T/LV/LVT
  combinations; Indic conjuncts (GB9c absence).
* **P-bg**: `\b{g}` after every construct kind (quantified atom, quantified
  group of fixed/variable length, alternation, lookahead, lookbehind,
  back-reference), on fresh and reused matchers, including the throwing
  cases on `String`, `StringBuilder` and a custom `CharSequence`.
* **P-look**: the lookbehind compile/match grid of §6.6, with BMP and
  supplementary inputs, literal supplementary characters before, inside and
  after the lookbehind.
* **P-surrogate**: `find()` start stepping (§5.3) and unit-vs-code-point
  consumption (§6.1) for each construct kind over inputs with pairs and lone
  halves, via the reused-matcher successive `find()` spans.
* **P-names**: `\N{…}` for every `Character.getName(c)` (assigned code
  points), plus lower-case, extra spaces, Unicode-style `-XXXX` names.
* **P-canon**: `(?c)` classes/properties over every decomposable code point
  in decomposed form, and with following marks in both orders.
* **P-diff**: a random differential generator (grammar-based, seeded,
  ≥100 000 cases mixing all constructs and flags over short inputs drawn
  from an alphabet with ASCII, Latin-1 case-specials, combining marks,
  `\r\n`, pairs and lone surrogates); results recorded in the image and
  replayed. Cases whose Java outcome is `StackOverflowError` are excluded
  (froe refuses).
* **P-stack**: confirm the refusal bounds stay below the image's overflow
  thresholds for the shapes in §9.

## 13. Existing tests and fixtures that must keep passing

* `crates/froe/src/regex/corpus.tsv` + `crates/froe/src/regex/tests/corpus.rs`
  (524 black-box cases; the tests under `regex/tests/` also check the §9 bounds — keep the
  vectors, the test body is froe's and may be rewritten against the new API).
  *(Paths amended after WP7: the old `regex/tests.rs` became `regex/tests/`.)*
* `crates/froe/tests/fixtures/java-regex-matcher/{java-regex-matcher.tsv,MatcherVectors.java,run.sh,README.md}`
  + `crates/froe/src/regex/tests/matcher_vectors.rs` (black-box; formerly
  `regex/matcher_tests.rs`).
* `crates/froe-cli/tests/interop/judge/RegularExpressionVectors.java` and
  interop `content_edit_indexes.rs`, `content_edit_lucene_documents.rs`.
* `crates/froe/tests/lucene_name_pattern_tests.rs`,
  `lucene_rules_tests.rs`, `index_reindex_guard_tests.rs`,
  `lucene_reindex_guard_tests.rs`, `lucene_documents/oak_probed.rs`.
* `crates/froe/tests/fixtures/lucene-custom-analysis/` pattern families
  (`families_pattern.py`, `families_pattern_bounds.py`,
  `pattern-components.inputs.txt`, `pattern-bounds.inputs.txt`,
  `misc-filters.*`, `residual-cases.expected.txt`, `term-buffer.*`).
* Unit tests in `index/value_pattern.rs`,
  `writer/content_edit/session/constraints.rs`, Hunspell and Tika MIME
  modules that compile patterns.

## 14. Acceptance criteria

1. All vectors of §13 pass with zero mismatches; the corpus SHA-256
   recorded in `tests.rs` is unchanged.
2. Every probe of §12 is committed as a fixture with its generator and
   replays with zero mismatches (P-diff ≥100 000 cases).
3. Every `PatternSyntaxException` description and index surfaced by
   Lucene/Hunspell matches the image byte for byte (P-errors).
4. No verdict where Java may overflow its stack; no refusal on work alone;
   the iterative shapes of §9 answer on ≥1 MiB inputs.
5. The public API needed by §1 (compile with flags 0 and
   CASE_INSENSITIVE|UNICODE_CASE, `matches`, `find`, `lookingAt`, reusable
   matcher with `find`, `find(int)`, `matches`, `start/end/group` by number
   and name, `groupCount`, `appendReplacement`, `appendTail`, `replaceAll`,
   `replaceFirst`, typed errors carrying Java's exception class and message)
   exists and every consumer compiles unchanged in behaviour.
6. The implementation was written without reference to the quarantined
   documents and code, from this spec, the public references and probe
   output.

## 15. Probe findings folded in after WP7

The WP7 sessions' probes contradicted or refined the sections above; the
rules below win where they differ (`questions/wp7.md`, "Corrections",
amended by the dirty-room analyst, 2026-12-11). Case ids name rows of
`cases.tsv.gz`, `lookbehind.tsv.gz`, `followup.tsv`, `grids.tsv.gz`, the
seeded fuzz file and `java-regex-matcher.tsv`. Two full local fuzz runs
(seeds 1 and 2, about 1,036,000 rows each) agree on every row.

### 15.1 Quoting (§3.1)

Error indices count a rewritten pattern. In it a quoted ASCII letter or
digit, or any non-ASCII code point, is one position; any other quoted
ASCII character is `\` and itself, two positions. A digit that opens a
quote is the four positions `\x3N`, so `\0\Q12\E` is "Illegal octal escape
sequence" at 2 (`quote`, `quote-err`, `fu-quote/*`).

### 15.2 Character classes (§3.3)

- A third `&` leaves the right operand empty (`[a&&&b]` is a, `&`, b).
- An empty right operand intersects with the last member read, when that
  member is a nested class or anything other than a lone code point below
  U+0100 (`[a[x]&&]` is x; `[aſ&&]` is ſ; `[ſa-c&&]` is a-c). Otherwise it
  leaves the class unchanged, unless such a member was read earlier: then
  it is "Bad intersection syntax" (`[ſa&&]`, `[[x]a&&]`, `[\da&&&[^c]]`).
  Under `(?iu)` every lone code point counts as such a member
  (`(?iU)[^Kx-zs&&&]` compiles). The `cls` grid pins the operand rules,
  including `[a&&[b]&]`, `[ab&&[a]&]` and `[ab&&[a]c&&[c]]`.
- `\v` before `-` is U+000B (`[\v-]`, `[\v-[b]]`). A range ending in
  `\1`–`\9` is "Illegal/unsupported escape sequence". `[&&` at the end of
  the pattern is "Unclosed character class".

### 15.3 `(?x)` and flag groups (§3.5)

- The character after `\` is read as itself (`(?x)\ x41` is a space, then
  `x41`). Whitespace and comments are skipped before the digits of `\x`,
  octal and `\c`, and inside `\x{ 41 }`. `\p{ L}` is accepted and `\p{L }`
  is unknown. A counted `{` reads its first character as itself, then
  skips whitespace after each number. A comment ends before `\n`, `\r`,
  U+0085, U+2028 or U+2029 (with `d`, before `\n` only).
- A quantifier after a flag group repeats an empty group: `(?ms){1,}` is
  `(?:){1,}`, so `a(?ms){1,}\b{g}` finds nothing in `ab`.

### 15.4 Syntax errors (§4)

- No escape reads past the end of the pattern with an error of its own; a
  read past the end sees U+0000. `\x4` is reported at 3, and `\x`, `\x{`,
  `\x{}` and `\x{g}` at 2. A trailing `\` at top level is "Unescaped
  trailing backslash" at the length; inside a group it is "Unclosed group".
- Under `(?x)` a dangling `?`, `*` or `+` with no atom before it is
  reported after the whitespace that follows it.
- "Unclosed counted closure" is reported before "Illegal repetition range".
- A lookbehind cut off by the end of the pattern is measured first: with
  no obvious maximum the error is that, at the last index, ahead of
  "Unclosed group". A closed lookbehind with no obvious maximum is reported
  only after the quantifier that follows it parses.

### 15.5 Repetitions (§6.3, §6.4)

- When what follows a possessive repetition fails, the captures it made
  stay set for the next alternative (`()*+X|` reports group 1 at `0-0`).
- A possessive repetition keeps the captures of its final empty iteration
  (`()*+` gives group 1 `0-0`); a greedy one does not (`()*`). A lazy
  optional group retries the rest after an empty iteration (`()??\1`
  matches), but a lazy `*?` on a fixed-path group does not (`()*?\1`
  fails).
- Below the minimum, an empty iteration of an atomic group counts and the
  next iteration is tried: `(?>\b{g}|A){2,}` matches the empty string at 0
  in `xxx`. Any other group goes on to the rest: `(||a){1,3}` matches.
- `??` and `{0,1}?` on a lookaround or an anchor try the rest first, then
  come back for one iteration, which records where it ended: `(?=(a))??\1`
  matches `a`, `a?\b??a\b{g}` finds `a` in `ab`. `*?` and `{0,2}?` on a
  lookaround never come back: `(?=(a))*?\1` does not match.

### 15.6 Lookarounds and captures (§6.5)

Captures that a lookaround body makes persist even when a negative
lookaround fails because of them (`(?!(a))\w`).

### 15.7 Lookbehind (§6.6)

- **Maximum arithmetic** depends on the construct (`lookbehind.tsv.gz`,
  133,342 rows). Greedy `*`, `+` and `{n,}` on one character add 2³¹−1
  with wrap-around. `?` and `??` add their body's maximum with
  wrap-around. Every other repetition multiplies and adds in wrapping
  `int`s. There is no obvious maximum when the total since the last
  alternation or optional group comes out below the total before it:
  `aa*?` and `a*a{1}` fail, but `(?:a|bc)a*?` compiles.
- A group with choices (an alternation, `\X`, a `(?c)` class, or a range
  repetition) repeated greedily or lazily by `*`, `+` or any `{…}`, even
  `{0}`, has no obvious maximum; possessively, or when the body is a single
  atom rather than a group, it is measured like the others. A
  back-reference anywhere, even under `{0}`, has no obvious maximum.
  Atomic groups, `?+` and `{0,1}+` measure their body in line; an
  alternation inside them does not reset the total outside
  (`(?<=(?:(?>b+a)B){0,1}+)` compiles).
- **Alternation maxima.** The widest branch is found from −1, not 0:
  branches that all wrapped below 0 leave −1. Repeated, such a body has no
  obvious maximum unless something else in the body adds to its maximum:
  `(?<=(?:(?>b+a|xy+)){1}+)` fails, `(?<=(?:(?>b+a|xy+)B){1}+)` and
  `(?<=(?:(?>b+a|xy+)(?>b+a|xy+))++)` compile. `(?<=a*?}|A*b)` never
  matches, though `(?<=a*?})` matches after `}`.
- **`\X` and `(?c)` classes** count at least 1 and at most 0 in a
  lookbehind, so a body holding one tries no start at all and never
  matches: `(?<!a()*+\X)` never sets group 1, and `(?c)[^b]{1,3}(?<=[A-Z])`
  finds nothing in `A1K`.
- **Windows.** In a pattern with a raw supplementary literal, each window
  bound is turned into units by walking its negation in code points from
  the lookbehind's position: back when negative, forward to the end of the
  input when a wrapped maximum makes it positive, and not at all for
  `i32::MIN`. So `(?<=b{2,3}😀*)` matches in `bbbbcc` at 4 but not in
  `bbbbc`, and `(?<=b{1,1}😀*)` never matches.

### 15.8 `(?c)` reach (§6.7, §6.8)

`(?c)` reaches `[…]`, `\p` and `\P`, but not `\d`, `\s`, `\w`, `\h`, `\v`
or their negations: `(?c)\W` finds `\r` alone in `\r\n`.

### 15.9 `\b{g}` (§6.9)

- The previous boundary is the end of the last completed sub-match: the end
  of each fixed-path iteration (except greedy unbounded repetitions of one
  atom such as `a*`), of a lookahead body, of an atomic group, or the
  previous match. When that position is at or past the end of the input,
  Java throws `StringIndexOutOfBoundsException`.
- A `(?c)` class repeated by `*`, `+` or a range records each iteration's
  end, as `\X*` does: `(?c)[^\d]*\b{g}s` reads past the end of `ss`.

### 15.10 Case-insensitive matching (§8)

Under `iu` a pattern character whose simple upper and lower mappings are
itself matches only itself: `ß` does not match U+1E9E, but U+1E9E matches
`ß`.

### 15.11 `find()` (§5.3, §10.1)

- After a failed `find()`, the next one starts where the last completed
  sub-match of the failed search ended: `a{2}` on `aab`, after `find(1)`
  fails, does not find `0-2`. A `find()` that cannot start because the
  previous match was empty at the end leaves that match readable:
  `appendReplacement` still succeeds. Groups are cleared once per search,
  not per start position, so a failed attempt's inner captures can still be
  reported.
- The minimum length that skips starts too close to the end counts code
  points: a supplementary character counts 1, written raw or escaped. A
  group with choices repeated greedily or lazily (`*`, `+`, any `{…}` but
  `?`, `??` and `{0,1}`; even `{0}`) counts 0, and nothing after it in the
  same branch counts either: `zz(?:x?y){1,}zz` counts 2,
  `(?:q|(?:x?y){1,})zz` counts 2, `(?>(?:x?y){1,}zz)zz` counts 2.
