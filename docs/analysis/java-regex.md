# `java.util.regex` as Oak's consumers run it

What `Pattern.compile` accepts and what `Matcher.matches()` / `find()` answer,
specified closely enough to implement a backtracking engine in Rust that
returns Java's verdict for every pattern and input Oak can hand it — and
with no need to consult the JDK while doing it.

froe currently refuses two families of definitions because it cannot evaluate
Java regular expressions: JCR value constraints on `STRING` and `URI`
properties, and the index patterns (`valuePattern`, `isRegexp` property names,
`valueRegex`). This document is the specification that removes those
refusals. A regular-expression engine that agrees with Java "for the usual
patterns" is the wrong goal: a constraint froe evaluates differently from Oak
is a commit Oak would refuse that froe writes, and an index pattern evaluated
differently is a silently wrong index.

## 0. Provenance and verification

### 0.1 Oak

Every Oak citation is to `https://github.com/apache/jackrabbit-oak.git` at
commit `4984c4cf26a7ca58ae9ce12c63190b7f492bda78`, the revision the other
analysis documents pin (`README.md`). Each cited file was diffed against the
`jackrabbit-oak-1.90.0` tag, the build the pinned Sling image ships:

| File | Differs from 1.90.0? |
|---|---|
| `oak-core/.../plugins/nodetype/constraint/StringConstraint.java` | no |
| `oak-core/.../plugins/nodetype/constraint/Constraints.java` | no |
| `oak-core/.../plugins/nodetype/TypeEditor.java` | no |
| `oak-core/.../plugins/nodetype/NodeTypeImpl.java` | no |
| `oak-core/.../plugins/index/property/ValuePattern.java` | no |
| `oak-core/.../plugins/index/property/ValuePatternUtil.java` | no |
| `oak-core/.../plugins/index/property/PropertyIndexEditor.java` | yes — cited **at the tag** |
| `oak-search/.../plugins/index/search/IndexDefinition.java` | yes — cited **at the tag** |
| `oak-search/.../plugins/index/search/spi/editor/FulltextDocumentMaker.java` | yes — cited **at the tag** |
| `oak-search/.../plugins/index/search/Aggregate.java` | no |
| `oak-segment-tar/.../segment/scheduler/LockBasedScheduler.java` | yes — cited **at the tag** |

Where a file differs, the line numbers below are the tag's
(`git show jackrabbit-oak-1.90.0:<path>`); the regex-relevant lines are the
same in both.

### 0.2 The JVM

The pinned image
(`docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9`,
`crates/froe-cli/tests/interop/environment.rs`) runs:

```
openjdk version "21.0.10" 2026-01-20 LTS
OpenJDK Runtime Environment Temurin-21.0.10+7 (build 21.0.10+7-LTS)
```

(`java -version` inside the image, run offline with `--network none`.) The
image carries no `lib/src.zip`, so the behaviour below was **read** from the
OpenJDK 21.0.2 sources (`java/util/regex/{Pattern,Matcher,CharPredicates,ASCII}.java`,
`jdk/internal/util/regex/Grapheme.java`, `java/lang/Character.java`, from a
local GraalVM CE 21.0.2 `lib/src.zip`) and **verified** against the image's
own 21.0.10 JVM with the corpus of §11, with zero disagreements. JDK 21 is a
single Unicode version for all its updates: **Unicode 15.0**
(`Character` class documentation, "based on the Unicode Standard, version
15.0"); 21.0.10 cannot differ from 21.0.2 in its tables.

The same corpus run on JDK 22.0.1 (Unicode 15.1) disagrees in exactly one case
(`pred-106`, an Indic conjunct that JDK 22's grapheme rule GB9c joins), which
is the evidence that the corpus is sensitive to the JVM version and that the
image's JDK, not "a JDK", is the reference. JDK 22's `java.util.regex` also
differs in group-array sizing for back-references (no observable verdict
change) — nothing else.

### 0.3 How this was written, and the licence boundary

The OpenJDK is GPLv2 with the Classpath Exception; froe is not. Nothing in
this document is JDK source text: every algorithm below is a paraphrase in
pseudo-code of what the named JDK node does, and froe's engine must be
written from this description, never transcribed from the JDK. Where the
paraphrase was uncertain, the behaviour was settled by running the JVM, not by
re-reading the source.

## 1. The call sites

Every regular expression froe needs to evaluate reaches `java.util.regex`
through one of five Oak call sites. None passes a flag: every pattern is
compiled with `Pattern.compile(String)`, i.e. flags `0`. Flags therefore only
ever come from **inline** groups `(?idmsuxUc-idmsuxUc)` inside the pattern —
the engine must support all of them, `(?c)` and `(?x)` included, because a
stored pattern may contain them.

| # | Oak site (1.90.0) | Compile | Match | Input string |
|---|---|---|---|---|
| A | `StringConstraint` (`nodetype/constraint/StringConstraint.java:38`, `:55-56`) | `Pattern.compile(definition)` | `matcher(value.getString()).matches()` | the value of a `STRING` or `URI` property (`Constraints.asPredicate`, `Constraints.java:35-36`, `:55-56`) |
| B | `ValuePattern` (`index/property/ValuePattern.java:57`, `:85`) | `Pattern.compile(pattern)` | `matcher(v).matches()` | each value of the indexed property converted to `Type.STRINGS` (`ValuePatternUtil.read`, `ValuePatternUtil.java:157`; `index-property-storage.md` §4.1, §5) |
| C | `IndexDefinition.NamePattern` (`IndexDefinition.java:1548-1575` at the tag) | `Pattern.compile(PathUtils.getName(pattern))`, or the whole text for `^[^\/]*$` | `matcher(propertyName).matches()` after the parent-path equality test | the property's own name, Oak form (`jcr:title`) |
| D | `Aggregate.PropertyInclude` (`Aggregate.java:379`, `:392`, `:407`) | `Pattern.compile(propertyName)` when `isRegexp` | `matcher(name).matches()` | a property name |
| E | `IndexDefinition` `valueRegex` (`IndexDefinition.java:447-451` at the tag) | `Pattern.compile(valueRegex)` | `matcher(nodeName).find()` (`FulltextDocumentMaker.java:214-215`) and `matcher(value).find()` (`:282`) at the tag | the node name, and each `STRINGS` value of a fulltext property |

`queryFilterRegex` (`IndexDefinition.java:452-456`) is compiled at definition
load too, but only consulted by the query planner (`find()`); froe needs its
**compile** verdict only (a syntax error fails the definition load exactly as
`valueRegex`'s does).

So the engine needs exactly two operations: **`matches()`** (whole-input,
sites A–D) and **`find()` from index 0** on a fresh matcher (site E). Never
`lookingAt()`, never a region, never a reused matcher: every call is
`pattern.matcher(s)` on a fresh `Matcher`, so the region is the whole input,
bounds are anchoring and opaque (`anchoringBounds = true`,
`transparentBounds = false`), every group is unset, `last = 0`, and the `\G`
position is 0. (Lucene's pattern analysis components, which an index
definition can also configure, reuse a matcher and read its groups: §12.)

### 1.1 The input is a Java `String`: UTF-16 code units

Every index the engine manipulates is a UTF-16 **code unit** index into the
input, because `Matcher` works on `CharSequence.charAt`. Some nodes read a
code point (`Character.codePointAt`, which combines a high surrogate at `i`
with a low surrogate at `i+1` regardless of the match bounds) and advance by
its length in units; others read one unit and advance by one. Which nodes do
which is part of the specification (§5) and is observable: see the
lookbehind cases `look-472` to `look-475` in §11, where the same lookbehind
matches or not depending on whether a **literal** supplementary character
appears later in the pattern.

froe's inputs come from Rust `&str` (valid UTF-8), so they are always
well-formed UTF-16 once encoded — no lone surrogates. The engine should still
work on a `&[u16]` (encode with `str::encode_utf16`) and implement the unit
and code-point rules literally; that is both the simplest correct design and
what makes the surrogate-sensitive corpus cases pass. Patterns can produce
lone surrogates through escapes (`\uD83D`, `\x{DE00}`), so pattern code points
are `u32` values that may be surrogates.

### 1.2 What each site does when the engine throws

The engine can end a call in four ways: a verdict, a `PatternSyntaxException`
at compile, a `StackOverflowError` (compile or match), or — one case only,
§5.9 — a `StringIndexOutOfBoundsException` at match. Oak's handling:

* **A, `StringConstraint`.** A `PatternSyntaxException` is caught in the
  constructor, logged as a warning, and the pattern field is left `null`
  (`StringConstraint.java:37-45`). Nothing validates value constraints when
  the node type is registered (no `jcr:valueConstraints` check exists in
  `oak-core` outside `TypeEditor`), so an invalid pattern is stored happily.
  The first `test` on that constraint then calls `null.matcher(...)` and
  throws a **`NullPointerException`** (`StringConstraint.java:55`); only
  `RepositoryException` is caught there. `TypeEditor.checkValueConstraints`
  (`TypeEditor.java:418-437`) iterates the constraints in stored order and,
  inside each, the values in order, returning as soon as **any** value
  satisfies **any** constraint; if none does, it raises constraint violation
  5. Therefore an invalid pattern is only reached — and only throws — if
  every earlier (constraint, value) pair failed; a valid constraint listed
  before it that accepts a value makes the invalid one unreachable. The
  `NullPointerException`, a `StackOverflowError` from a deep match, and the
  §5.9 index exception all propagate unchecked out of the commit hook:
  `LockBasedScheduler.execute` (`LockBasedScheduler.java:290-302` at the tag)
  runs `commit.apply(before)` (`:299`) and only then sets the head (`:302`), and
  `schedule` (`:254-288`) catches only `InterruptedException` and
  `SegmentOverflowException`. **The commit fails, with an unchecked
  exception rather than a `CommitFailedException(CONSTRAINT, 5)`.** froe must
  reproduce "commit refused"; the distinction between the two failure kinds
  is only visible in the message.
  `checkValueConstraints` is reached only when the definition declares a
  `jcr:requiredType` other than `UNDEFINED` and the property's type equals it
  (`TypeEditor.java:499-519`, `checkRequiredType`), and only for `STRING` and
  `URI` does the constraint go through `StringConstraint`.
  `NodeTypeImpl.meetsValueConstraints` (`NodeTypeImpl.java:659-666`) uses the
  same predicate on the JCR API side (`canSetProperty`, `:327`, `:347`); froe
  does not run it.
* **B, `ValuePattern`.** `Pattern.compile` in the constructor is not guarded
  (`ValuePattern.java:57`); `PropertyIndexEditor` builds one per definition
  (`PropertyIndexEditor.java:141` at the tag), so a syntax error escapes the
  index update as an unchecked `PatternSyntaxException` and fails the commit.
  A match-time `StackOverflowError` does the same.
* **C, D, E.** The compile happens while the `IndexDefinition` is built; a
  `PatternSyntaxException` fails the definition load and with it the index
  update (and, for the query side, the planning). Match-time errors propagate.

## 2. Compilation, part 1: the text the parser sees

1. **Code points.** The pattern `String` is converted to an array `temp` of
   code points (surrogate pairs combined; a lone surrogate stays a single
   element), followed by **two zero sentinels**. `patternLength` is the count
   of code points. `cursor` indexes `temp`. If the pattern is the empty string
   no parsing happens at all and the compiled pattern matches only the empty
   string under `matches()` and position 0 under `find()`.
2. **Pattern-level `hasSupplementary`** (decides `Start` vs `StartS`, §5.1)
   starts as "some element of `temp` is ≥ U+10000 or a surrogate". Later rules
   (§4.4) can set it.
3. **`\Q…\E` is removed lexically, before parsing**, over the whole pattern
   including inside character classes. Scan for the first `\` followed by
   `Q`, stepping over any other `\x` pair. If none, nothing changes.
   Otherwise everything before it is copied unchanged; from then on, state
   `inQuote = true, beginQuote = true`, and each remaining code point `c` is
   rewritten:
   * `c` non-ASCII or an ASCII letter: copied.
   * `c` an ASCII digit: if `beginQuote`, emit `\x3` before it (so `\Q1` becomes
     `\x31` and a preceding escape such as `\0` cannot swallow it); then the
     digit.
   * `c` other ASCII, not `\`: if `inQuote`, emit `\` first; then `c`.
   * `c == '\'` and `inQuote`: if the next code point is `E`, skip it and set
     `inQuote = false`; otherwise emit `\\` (an escaped backslash).
   * `c == '\'` and not `inQuote`: if the next code point is `Q`, skip it and
     set `inQuote = beginQuote = true` (and do **not** clear `beginQuote` this
     round); otherwise emit `\` and the next code point verbatim (when one
     exists).
   * After each rewritten code point (except a `\Q` reopening), `beginQuote = false`.

   An unterminated `\Q` quotes to the end of the pattern. `\E` with no
   preceding `\Q` is left alone and is later a syntax error. Because the
   rewrite is lexical, `[\Q]\E]` is `[\]]`, and `\Qa-c\E` inside a class is
   `a\-c` (three literals, no range).
4. **CANON_EQ normalisation of the pattern** happens only when the flag is
   passed to `compile`; Oak never passes it, so the pattern text is never
   normalised. An inline `(?c)` affects only how classes and properties match
   (§5.8).

### 2.1 The lexer

The parser reads `temp` through four primitives. In COMMENTS mode (`x`
flag currently on — flags are parse state, §3.7) the comment-aware ones skip
whitespace and comments first:

* `peek()` → the code point at `cursor`, after skipping (and advancing past)
  whitespace/comments.
* `read()` → as `peek()`, then advance past it.
* `next()` → advance by one, then `peek()`.
* `readEscaped()`, `nextEscaped()`, `skip()` → raw, never skip anything.
  `skip()` returns `temp[cursor+1]` and sets `cursor += 2`.
* `unread()` → `cursor -= 1`.

Skipping: while the current code point is ASCII whitespace (`\t \n \x0B \f \r`
and space — `ASCII.isSpace`) or `#`: skip whitespace; on `#`, skip to the next
line separator (`\n`, `\r`, U+0085, U+2028, U+2029; only `\n` under
`UNIX_LINES`) or to the end of the pattern, the separator itself being
consumed as whitespace on the next turn of the loop. Because escapes,
counted closures and group names are read with `read()`, **whitespace is
skipped inside them too** in COMMENTS mode (`(?x)a{1, 2}` is `a{1,2}`,
corpus `flags-344`); the names inside `\p{…}` and `\N{…}` are, however, taken
as the raw text between the braces.

`error(msg)` raises `PatternSyntaxException(msg, pattern, cursor - 1)`.
Oak never reads the message or index; an implementation needs only "this
pattern is invalid", but should keep a message for diagnostics.

## 3. Compilation, part 2: the grammar

```
expr      := sequence ('|' sequence)*
sequence  := ( group | class | '\p…' | '\P…' | '^' | '$' | '.' | atom ) closure?   (repeated)
```

### 3.1 `expr`

Parse sequences separated by `|` (read with `peek`/`next`). One sequence:
the sequence itself. Several: a `Branch` whose alternatives are the sequences
in order, each continuing into a shared join node; an **empty** sequence is a
`null` alternative meaning "continue with what follows the branch". `expr`
returns when `peek()` is not `|` — i.e. at `)` or the end.

### 3.2 `sequence`

Loop on `peek()`:

* `(` → `group0` (§3.6). If it returns nothing (a pure flag group `(?i)`),
  continue **without** applying a closure — so `(?i)*` is a dangling `*`.
  A group handles its own closure.
* `[` → a character class (§3.4), wrapped as `NFCCharProperty` if `CANON_EQ`
  is on, else as a char-property node (§4.4).
* `\` followed by `p` or `P` → a property (§3.5). Otherwise `atom`.
* `^` → `Caret` if MULTILINE (or `UnixCaret` if also UNIX_LINES), else `Begin`.
* `$` → `UnixDollar(multiline)` under UNIX_LINES, else `Dollar(multiline)`.
* `.` → char property over ALL (DOTALL), UNIXDOT (UNIX_LINES), or DOT. Note
  this node is built directly and does **not** set `hasSupplementary`.
* `|` or `)` → end the sequence (not consumed).
* `]` and `}` → `atom` (a dangling `]` or `}` is a literal).
* `?`, `*`, `+` → error "Dangling meta character".
* code point 0 with `cursor >= patternLength` → end. (A literal U+0000 inside
  the pattern is an ordinary literal.)
* anything else → `atom`.

Then the closure (§3.8) is applied to the node, and it is appended. An empty
sequence returns the continuation directly.

### 3.3 `atom`: literals, slices and escapes

`atom` accumulates consecutive literal code points into a buffer:

* On `*`, `+`, `?` or `{`: if more than one code point has been accumulated,
  give the last one back (`cursor` reset to before it) so the quantifier
  applies to a single code point. Stop.
* On `$ . ^ ( [ | )`: stop.
* On `\`: if the next code point is `p`/`P`: if something is accumulated,
  stop (the property is handled by the next `sequence` round); otherwise parse
  the property (§3.5) and return it. Otherwise parse the escape with
  `create = (nothing accumulated)`. If it yields a code point, append it and
  continue. If it yields a node (a class shorthand, an assertion, a
  back-reference) and nothing was accumulated, return that node; if something
  was accumulated, rewind to the `\` and stop.
* Code point 0 at the end: stop. Anything else: append, continue.

Result: one code point → a char-property node from `single(c)` (§6.1);
several (or **zero**, which happens when `atom` starts on `{`) → a slice node.
A zero-length slice matches the empty string, which is why `{1}` and
`x{2}{3}` compile (`quant-377`, `quant-376`).

#### The escape table

`\` then `skip()` (raw) gives the escape letter `ch`. "Node" means the escape
yields a node (outside a class) or a predicate (inside a class); "error"
means "Illegal/unsupported escape sequence" unless stated.

| `ch` | Outside a class | Inside a class |
|---|---|---|
| `0` | octal (below) | same |
| `1`–`9` | back-reference (§3.9) | error |
| `A` | `Begin` | error |
| `B` | `Bound(NONE)` | error |
| `b` | `\b{g}` → `GraphemeBound`; `\b{g` not followed by `}` → error; otherwise `Bound(BOTH)`, and a following `{…}` is parsed as a closure on it (`\b{x}` is "Illegal repetition") | error |
| `D` `S` `W` | negated `\d` `\s` `\w` | same, as predicate |
| `d` | `CharPredicates.DIGIT` under `UNICODE_CHARACTER_CLASS`, else ASCII `0-9` | same |
| `s` | WHITE_SPACE (§7.2) under U, else ASCII `[\t\n\x0B\f\r ]` | same |
| `w` | WORD (§7.2) under U, else ASCII `[A-Za-z0-9_]` | same |
| `G` | `LastMatch` | error |
| `H` / `h` | not / horizontal whitespace: U+0009, U+0020, U+00A0, U+1680, U+180E, U+2000–U+200A, U+202F, U+205F, U+3000 | same |
| `V` / `v` | not / vertical whitespace: U+000A–U+000D, U+0085, U+2028, U+2029 | same; but if the class code point right after the `v` is `-`, or `\v` is a range **end**, it is the literal U+000B |
| `R` | `LineEnding` | error |
| `X` | `XGrapheme` | error |
| `Z` | `Dollar(false)` (`UnixDollar(false)` under `d`) | error |
| `z` | `End` | error |
| `N` | `\N{name}` → code point (below) | same |
| `a` `e` `f` `n` `r` `t` | U+0007, U+001B, U+000C, U+000A, U+000D, U+0009 | same |
| `c` | next code point (via `read()`) XOR 0x40; error "Illegal control escape sequence" at the end of the pattern | same |
| `u` | `\uhhhh` (below) | same |
| `x` | `\xhh` / `\x{h…}` (below) | same |
| `k` | `\k<name>` back-reference (§3.9) | error |
| other ASCII letters: `C E F I J K L M O P Q T U Y g i j l m o p q y` | error | error |
| anything else (digits handled above; punctuation, space, any non-ASCII code point, U+0000) | that code point, literally | same |

Numeric escapes:

* **Octal `\0`**: read `n`; if not `0-7`, error "Illegal octal escape
  sequence". Read `m`; if not `0-7`, unread it, value `n`. Read `o`; if `o` is
  `0-7` **and** `n` is `0-3`, value `n·64+m·8+o`; otherwise unread `o`, value
  `n·8+m`. So `\0400` is `\040` then `0`, and `\0` and `\08` are errors.
* **`\xhh`**: exactly two hex digits (`0-9A-Fa-f`). **`\x{h…}`**: `{` followed
  by at least one hex digit, then hex digits accumulated with an error
  ("Hexadecimal codepoint is too big") as soon as the value exceeds
  0x10FFFF, then `}` ("Unclosed hexadecimal escape sequence" otherwise).
  Anything else is "Illegal hexadecimal escape sequence" (`\x{}`, `\x4`).
  The value may be a surrogate.
* **`\uhhhh`**: exactly four hex digits ("Illegal Unicode escape sequence").
  If the value is a high surrogate and is immediately followed by the six
  code points `\uhhhh` encoding a low surrogate, the pair is combined into one
  supplementary code point; otherwise the cursor is restored and the lone
  high surrogate stands. Only `\u`+`\u` pairs combine: `\uD83D\x{DE00}` is two
  lone surrogates (`find-521`).
* **`\N{name}`**: `{` required ("Illegal character name escape sequence");
  scan to `}` ("Unclosed character name escape sequence"); the raw text
  between is passed to `Character.codePointOf` (§7.4); failure is "Unknown
  character name".

### 3.4 Character classes

A class is parsed into a **predicate** over code points. Predicates are
built from: a Latin-1 bitset, single code points, ranges, the escape
predicates, properties, union, intersection and negation. Each predicate also
has a static flag **BMP-only** (§4.4) that decides whether its char-property
node reads a code unit or a code point; it never changes a verdict on
well-formed input but it does set `hasSupplementary`.

The class parser `parseClass(consumeClose)` (entered with the cursor on the
code point before the class body) keeps: `prev` (accumulated predicate, or
none), `curr` (the **most recent operand**, or none), a bitset `bits` and
`hasBits`.

```
ch = next()
negate = (ch == '^' and the raw code point just before it is '[')
if negate: ch = next()
loop:
  case ch == '[':
      curr = parseClass(true); prev = prev ∪ curr (or curr); ch = peek(); continue
  case ch == '&':
      ch = next()
      if ch == '&':
          ch = next(); right = none
          while ch != ']' and ch != '&':
              if ch == '[': r = parseClass(true)
              else: unread(); r = parseClass(false)
              right = right ∪ r (or r); ch = peek()
          if hasBits:
              if prev is none: prev = curr = bits else prev = prev ∪ bits
              hasBits = false
          if right is not none: curr = right
          if prev is none:
              if right is none: error "Bad class syntax"
              prev = right
          else:
              if curr is none: error "Bad intersection syntax"
              prev = prev ∩ curr
          continue                      # ch unchanged
      else: unread()                    # a lone '&' is a literal; fall through
  case ch == 0 and cursor >= patternLength: error "Unclosed character class"
  case ch == ']':
      if prev is not none or hasBits:
          if consumeClose: next()
          result = prev, or bits, or prev ∪ bits
          return negate ? ¬result : result
      # otherwise ']' is a literal (first position): fall through
  curr = parseElement(bits)             # none when the element went into bits
  if curr is none: hasBits = true
  else: prev = prev ∪ curr (or curr, or unchanged if prev is curr)
  ch = peek()
```

Consequences worth stating, all in the corpus: negation applies to the whole
class including intersections (`[^a-c&&b]` matches `a`, not `b`); `]` first
is a literal (`[]a]`, `[^]a]`) and `[]` is unclosed; a right operand runs to
the closing `]`, so `&&` chains associate as `a ∩ (b ∩ c)` within one operand
and left-to-right across nested-class operands; an empty right operand
intersects with the **most recent operand** (`[a[x]&&]` is `{x}`) or is an
error when that operand went into the bitset (`[[x]a&&]`); `^` after `&&` is
literal; POSIX bracket syntax does not exist (`[[:alpha:]]` is the set
`{:, a, l, p, h}`).

`parseElement(bits)`:

```
ch = peek()
if ch == '\':
    ch = nextEscaped()
    if ch is 'p' or 'P': return the property predicate (§3.5)
    isRange = (raw temp[cursor+1] == '-')       # the code point after the escape letter
    unread(); value = escape(inClass=true, create=true, isRange)
    if the escape produced a predicate: return it
    ch = value
else:
    next()                                       # consume ch
if peek() == '-':
    end = raw temp[cursor+1]
    if end == '[': return bitsOrSingle(ch)        # '-' is read as a literal next round
    if end != ']':
        next()                                   # consume '-'
        m = peek()
        if m == '\': m = escape(inClass=true, create=false, isRange=true)
        else: next()
        if m < ch: error "Illegal character range"
        return CI ? (UNICODE_CASE ? CIRangeU(ch, m) : CIRange(ch, m)) : Range(ch, m)
return bitsOrSingle(ch)
```

With `create = false` a predicate escape yields −1, so a shorthand as a range
end (`[a-\d]`, `[a-\s]`) is "Illegal character range"; `\p` as a range end is
"Illegal/unsupported escape sequence". A shorthand as a range **start** is a
predicate and the `-` that follows is a literal (`[\d-z]`, `[\s-a]`).

`bitsOrSingle(c)`: if `c < 256`, and not (CASE_INSENSITIVE ∧ UNICODE_CASE ∧
`c ∈ {U+00FF, U+00B5, I, i, S, s, K, k, U+00C5, U+00E5}`), add `c` to `bits`
(with case partners, §6.2) and return none; otherwise return `single(c)`
(§6.1).

### 3.5 Properties: `\p` and `\P`

`\pX` takes exactly one code point as the name; `\p{…}` takes the raw text up
to the next `}` ("Unclosed character family" if none; "Empty character family"
for `\p{}`). `\P` complements, and **sets `hasSupplementary`**. Name
resolution (case sensitivity matters):

1. **`name=value`** (first `=`): the key is lower-cased (English locale).
   `sc`/`script` → `UnicodeScript.forName(value)`; `blk`/`block` →
   `UnicodeBlock.forName(value)`; `gc`/`general_category` →
   `forProperty(value)` (case-sensitive, so `\p{gc=lu}` is an error); any
   other key, or an unknown value → error "Unknown Unicode property".
2. **`In…`** → `UnicodeBlock.forName(rest)`.
3. **`Is…`** → first `forUnicodeProperty(rest)` (upper-cased with the root
   locale: the binary properties of §7.2 and the POSIX names in their
   **Unicode** meaning), then `forProperty(rest)` (case-sensitive), then
   `UnicodeScript.forName(rest)`. The `Is` itself is case-sensitive
   (`\p{isLatin}` is an error).
4. **Otherwise**: under UNICODE_CHARACTER_CLASS first `forPOSIXName(name)`
   (case-insensitive POSIX names, Unicode meaning), then `forProperty(name)`.

Anything unresolved → "Unknown character property name". `\p{^L}` is not
negation syntax; it is an unknown name.

`forProperty(name)` — exact, case-sensitive names:

* General categories `Cn Lu Ll Lt Lm Lo Mn Me Mc Nd Nl No Zs Zl Zp Cc Cf Co Cs
  Pd Ps Pe Pc Po Sm Sc Sk So Pi Pf`, the groups `L M N Z C P S`, `LC`
  (Lu|Ll|Lt), `LD` (L|Nd), all tested through `Character.getType`. Under
  CASE_INSENSITIVE, each of `Lu`, `Ll`, `Lt` means Lu|Ll|Lt.
* `L1` = U+0000–U+00FF; `all` = everything; `ASCII` = U+0000–U+007F.
* ASCII POSIX classes (code point < 128 only): `Alnum`, `Alpha`, `Blank`
  (space, tab), `Cntrl` (U+0000–U+001F, U+007F), `Digit`, `Graph`
  (Punct ∪ Alnum), `Lower` (`a-z`; under CI: all ASCII letters), `Print`
  (U+0020–U+007E), `Punct` (``!"#$%&'()*+,-./:;<=>?@[\]^_`{|}~``), `Space`
  (`\t \n \x0B \f \r` and space), `Upper` (`A-Z`; under CI: all ASCII
  letters), `XDigit`.
* `java…` → the `java.lang.Character` method of the same name:
  `javaLowerCase`, `javaUpperCase`, `javaTitleCase` (each, under CI, the union
  of the three case predicates), `javaAlphabetic`, `javaIdeographic`,
  `javaDigit`, `javaDefined`, `javaLetter`, `javaLetterOrDigit`,
  `javaJavaIdentifierStart`, `javaJavaIdentifierPart`,
  `javaUnicodeIdentifierStart`, `javaUnicodeIdentifierPart`,
  `javaIdentifierIgnorable`, `javaSpaceChar`, `javaWhitespace`,
  `javaISOControl`, `javaMirrored`.

`forUnicodeProperty(NAME)` (after upper-casing): `ALPHABETIC`, `ASSIGNED`,
`CONTROL`, `EMOJI`, `EMOJI_PRESENTATION`, `EMOJI_MODIFIER`,
`EMOJI_MODIFIER_BASE`, `EMOJI_COMPONENT`, `EXTENDED_PICTOGRAPHIC`,
`HEXDIGIT`/`HEX_DIGIT`, `IDEOGRAPHIC`, `JOINCONTROL`/`JOIN_CONTROL`, `LETTER`,
`LOWERCASE`, `NONCHARACTERCODEPOINT`/`NONCHARACTER_CODE_POINT`, `TITLECASE`,
`PUNCTUATION`, `UPPERCASE`, `WHITESPACE`/`WHITE_SPACE`, `WORD`; then the POSIX
names `ALPHA LOWER UPPER SPACE PUNCT XDIGIT ALNUM CNTRL DIGIT BLANK GRAPH
PRINT` in their Unicode meaning (§7.2). Under CI, `LOWERCASE`/`UPPERCASE`/
`TITLECASE` and POSIX `LOWER`/`UPPER` are the union of the three case
predicates. So `\p{IsLower}` is the Unicode lower-case predicate even without
the `U` flag (`posix-209`).

### 3.6 Groups: `group0`

Save the parse flags; `next()` past `(`. If the next code point is `?`,
`skip()` the construct letter:

| Text | Node |
|---|---|
| `(?:X)` | non-capturing group |
| `(?=X)` / `(?!X)` | `Pos` / `Neg` around the group |
| `(?>X)` | independent group: `Ques(group, INDEPENDENT)` |
| `(?<=X)` / `(?<!X)` | lookbehind (below) |
| `(?<name>X)` | named capturing group; name rules below; "Named capturing group <n> is already defined" on a duplicate |
| `(?$` / `(?@` | error "Unknown group type" |
| `(?flags)` | flag change, no node (§3.7) |
| `(?flags:X)` | flag change scoped to a non-capturing group |
| anything else after `(?` | parsed as flags; then `)` or `:` must follow, else "Unknown inline modifier" (so `(?#…)` and `(?P<n>…)` are errors) |
| `(X)` | capturing group, numbered in order of its `(` |

Then `accept(')')` ("Unclosed group" otherwise), **restore the parse flags
saved at the group's start**, and apply the closure (§3.8). A capturing
group's number is allocated when its `(` is parsed, before its body.

**Group names**: first code point an ASCII letter ("capturing group name does
not start with a Latin letter"), then ASCII letters or digits, then `>`
("named capturing group is missing trailing '>'"); read with `read()`.

**Lookbehind**: the body is parsed with a terminal that succeeds only at the
lookbehind's own position (§5.6). The body is studied (§4.3); if `maxValid`
is false, error "Look-behind group does not have an obvious maximum length".
`rmin`/`rmax` are the study's `minLength`/`maxLength` — 32-bit, possibly
wrapped. The `S` (code-point) variant is chosen iff any element of `temp`
from the start of the lookbehind body **to the end of the whole pattern** is
supplementary or a surrogate (a literal one; escapes do not count).

### 3.7 Inline flags

Letters: `i` CASE_INSENSITIVE, `m` MULTILINE, `s` DOTALL, `d` UNIX_LINES, `u`
UNICODE_CASE, `c` CANON_EQ, `x` COMMENTS, `U` UNICODE_CHARACTER_CLASS **and**
UNICODE_CASE. After `-`, the same letters clear (`-U` clears both U and u).
Parsing stops at the first other code point; that code point must be `)` or
`:`. `(?)` and `(?-)` are valid no-ops.

Flags are **parse-time state**: a change applies to everything parsed after
it up to the end of the enclosing group (restored at its `)`), across `|`
(`(?i)a|b` and `a(?i)|b` both match `B`), and to the end of the pattern at
top level. Every node captures the flags in force when it was built.

### 3.8 Closures (quantifiers)

After a node `X`, `peek()`:

* `?` → `Ques(X, q)`; `*` → `curly(X, 0)`; `+` → `curly(X, 1)`.
* `{`: `skip()`; the code point must be an ASCII digit ("Illegal repetition"
  otherwise — `a{,2}`, `a{`, `\b{x}`). Read digits into `cmin` with
  overflow checking ("Illegal repetition range"). If `,` follows: if `}`
  follows that, it is `curly(X, cmin)` (unbounded); else read digits into
  `cmax` (zero digits is allowed only if `}` follows directly — `{2,}` —
  otherwise the next code point must be `}`). Without `,`, `cmax = cmin`.
  Then `}` is required ("Unclosed counted closure"), `cmax < cmin` is
  "Illegal repetition range". `{0,1}` becomes `Ques(X, q)`; anything else
  `Curly(X, cmin, cmax, q)`.
* The mode `q` comes from the code point after the quantifier: `?` LAZY, `+`
  POSSESSIVE, else GREEDY. Only one closure is ever applied, so `x**` and
  `x*?+` are dangling-metacharacter errors.

`curly(X, cmin)`: if the mode is GREEDY and `X` is a char-property node,
`CharPropertyGreedy(X.predicate, cmin)` (BMP-reading variant if `X` is
BMP-only); otherwise `Curly(X, cmin, MAX_REPS = 2^31−1, q)`.

A closure on a zero-width node is legal: `^*a` matches `a`.

**Groups** reinterpret the closure (inside `group0`):

* No closure → the group as is.
* The group is a single zero-width node (`Pos`, `Neg`, lookbehind,
  independent group) → the closure node as built (`Curly(Pos…)` etc.).
* `Ques` POSSESSIVE, `Curly` POSSESSIVE → kept; the atom is the whole group
  (capture included), terminated by the plain accept node.
* `Ques` GREEDY → `Branch(group, empty)`; LAZY → `Branch(empty, group)` — full
  backtracking into the group.
* `Curly` GREEDY/LAZY → study the group body alone (§4.3); if
  **deterministic**, `GroupCurly(body, cmin, cmax, q, capture?)`; otherwise
  `Prolog` + `Loop` (GREEDY) or `LazyLoop` (LAZY) with the group as body.

### 3.9 Back-references

`\d…` outside a class: the first digit is the group number (1–9) **even if
that group does not exist** (`\8` compiles and never matches, `lit-039`).
Then, while the next code point is a digit and appending it gives a number
not greater than *the number of capturing groups opened so far in the parse*,
append it (`(a)\10` is group 1 then `0`). Groups opened later in the pattern
count only if their `(` precedes the reference (forward references inside a
loop work: `(\2two|(one))+`). `\k<name>`: `<` required ("\k is not followed
by '<' for named capturing group"), then a group name; the name must already
be defined ("named capturing group <n> does not exist"). Under
CASE_INSENSITIVE a back-reference is case-insensitive (§6.3). Any
back-reference anywhere in the pattern disables the loop memo (§5.4).

### 3.10 After parsing

If parsing stopped before the end: `)` → "Unmatched closing ')'"; the cursor
past the end with a trailing `\` → "Unescaped trailing backslash"; otherwise
"Unexpected internal error" (not reachable by any pattern found). A
`StackOverflowError` anywhere in compilation is converted to a
`PatternSyntaxException` ("Stack overflow during pattern compilation"; §9).

The matching roots are then fixed:

* `matchRoot` = the parsed expression followed by **`LastNode`** — used by
  `matches()`.
* `root` (used by `find()`): the Boyer–Moore node if the whole pattern is one
  case-sensitive literal slice; the expression itself if it starts with
  `Begin`; otherwise `StartS` if `hasSupplementary` else `Start`, in front
  of the expression. Boyer–Moore is a pure optimisation with the same verdict
  as `Start`.
* If the pattern has no back-reference, every **greedy `Loop` with
  `cmax = MAX_REPS`** that is not nested inside a quantified group or inside a
  lookbehind is given a memo slot (§5.4).

## 4. Compilation, part 3: properties of the node graph

### 4.1 Nodes

Each node has `match(i) → bool` and a `next` pointer. Two terminal nodes:

* **accept** — the default `next` of every node built standalone (the atom of
  a `Curly`, `Ques`, lookahead body, independent group, …): sets
  `matcher.last = i` (and group 0) and succeeds.
* **`LastNode`** — the end of `matchRoot`: under `matches()` succeeds only if
  `i == to` (the input length); then as accept.

### 4.2 Group bookkeeping

`groups[2n], groups[2n+1]` hold group *n*'s span (−1 = unset). `locals[]` hold
per-group start positions and per-loop counters (−1 initially). Both are
mutated and restored by the nodes exactly as §5 says; only back-references
read `groups`, so for a pattern with no back-reference the verdict does not
depend on them — but implement them anyway: `(\2two|(one))+` does.

### 4.3 `study`: minimum length, maximum length, determinism

`study` walks a node chain accumulating `minLength`, `maxLength` (both
**signed 32-bit with wrap-around**), `maxValid` and `deterministic`, starting
from `0, 0, true, true`. Per node:

| Node | Effect |
|---|---|
| char property (any) | min += 1, max += 1 |
| slice of *n* code points | min += n, max += n |
| `LineEnding` (`\R`) | min += 1, max += 2 |
| `XGrapheme`, `NFCCharProperty` | min += 1 (max unchanged), deterministic = false |
| `CharPropertyGreedy` | min += cmin; if maxValid, max += MAX_REPS; deterministic = false |
| `Curly`, `GroupCurly` | study the atom from a fresh state → (a, A, v, d). min = a·cmin + min (if the result is less than the old min, it becomes 0x0FFFFFFF); if both the old maxValid and v: max = A·cmax + max, and maxValid = !(new max < old max); else maxValid = false. deterministic = (d ∧ cmin = cmax) ? old deterministic : false |
| `Ques` (not independent) | study the atom (adds to max), then restore min; deterministic = false |
| `Ques` INDEPENDENT | study the atom normally |
| `Branch` | each alternative from a fresh state (empty = 0/0): take the minimum of mins, the maximum of maxes, AND of maxValid; then study what follows the join from a fresh state and add the old min/max plus those; maxValid &= the AND; deterministic = false; **returns false** |
| `Prolog`/`Loop`/`LazyLoop` | maxValid = false, deterministic = false, **stop** (what follows is not studied) |
| `BackRef`, `CIBackRef` | maxValid = false |
| `Start`/`StartS` | maxValid = false, deterministic = false |
| everything else (`Pos`, `Neg`, lookbehinds, `Bound`, `Begin`, `End`, `Caret`, `Dollar`, `LastMatch`, `GraphemeBound`, group heads/tails, join) | nothing (lookaround bodies are not studied) |

The quirks that follow are observable and in the corpus:

* `(?<=a+)b` compiles (`max = MAX_REPS`, still "valid") and works.
* `(?<=ab+)c` gives `max = 1 + MAX_REPS`, which wraps to −2³¹; it still works,
  because §5.6's window arithmetic wraps back. `(?<=a+b+)c` gives
  `max = 2·MAX_REPS` = −2, and that lookbehind **never matches**
  (`look-456`, `look-457`).
* `(?<=\X)a` compiles with max 0, min 1, and never matches (`look-466`).
* `(?<=(?:a|b){1,2})c` is an error (a non-deterministic group becomes a
  `Loop`), while `(?<=(a){1,2})c` compiles (`GroupCurly`).
* A back-reference inside a lookbehind is an error.
* `\R` is the one node with an internal choice that study calls
  deterministic; §5.3 shows the consequence.

### 4.4 BMP-only predicates and `hasSupplementary`

A predicate is **BMP-only** iff it is one of: a single non-surrogate BMP code
point (exact, or ASCII-case pair), the Latin-1 bitset, a range not touching
U+D800–U+DFFF with upper bound < U+10000, `\h`, `\v`, ASCII `\d \s \w`, the
ASCII POSIX classes, `L1`, `ASCII`, or a union/intersection of BMP-only
predicates. Everything else — any negation, any `java.lang.Character`-based
property, any Unicode-case single, any range touching surrogates or above the
BMP — is not. No BMP-only predicate accepts a surrogate or a supplementary
code point, which is why reading one unit or one code point gives the same
verdict on well-formed input.

`hasSupplementary` becomes true (beyond §2 step 2) when: a char-property node
is created for a non-BMP-only predicate through a class, a `\p`/`\P`, a
shorthand escape outside a class, or a single literal code point; or any
`\P` is parsed. (The `.` node does not set it.)

## 5. Matching semantics

Matcher state: input `seq` (UTF-16), `from = 0`, `to = len`, `groups`,
`locals`, memo sets, `last` (0 at start), `oldLast` (the `\G` position: 0 at
the first call), `first`, and the accept mode (`matches()`: end-anchored;
`find()`: not).

* **`matches()`**: clear groups and memo sets; run `matchRoot.match(0)`.
* **`find()`** (fresh matcher): clear groups and memo sets; run
  `root.match(0)`.

Every node below that "continues" calls `next.match(...)` and returns its
result; failure returns `false` to the caller, which is the backtracking. The
**order of attempts** is part of the specification, not only the set of
successes, because `\b{g}` (§5.9) reads `matcher.last`, which every inner
accept overwrites.

### 5.1 Scanning (`find()` only)

* **`Start`**: let `m = minLength` of the whole expression (§4.3). For
  `i` from the start while `i ≤ to − m`: if the expression matches at `i`,
  succeed. Advance `i` by **one code unit**.
* **`StartS`**: the same, but advance by one code point (a high surrogate
  followed by a low surrogate counts as one).
* A pattern beginning with `Begin` is tried at its start position only.

### 5.2 Single positions and literals

* **char property, BMP-only** at `i`: fail if `i ≥ to`; test the unit
  `seq[i]`; continue at `i+1`.
* **char property, general**: fail if `i ≥ to`; read the code point `c` at
  `i` (combining with `seq[i+1]` even if that is beyond `to`); if `i + len(c)
  > to` fail; test `c`; continue after it.
* **Slice** (no supplementary/surrogate in its buffer): compare unit by unit,
  failing if the input ends; continue after it. **SliceS**: compare code point
  by code point. Case-insensitive slices: §6.4.
* **`Begin`** (`^` non-multiline, `\A`): `i == from` (0). **`End`** (`\z`):
  `i == to`.
* **`LastMatch`** (`\G`): `i == oldLast` (0 for every Oak call).
* **`Caret`** (multiline `^`): fail at `i == to` (even after a final line
  terminator); at `i > from`, the unit before `i` must be `\n`, `\r`, U+0085,
  U+2028 or U+2029, and not `\r` immediately followed by `\n` at `i`.
  **`UnixCaret`**: fail at `to`; at `i > from`, the unit before must be `\n`.
* **`Dollar(multiline)`** (`$`, and `\Z` with multiline false): if not
  multiline: fail if `i < to−2`; if `i == to−2`, the two remaining units must
  be `\r\n`. Then, if `i < to`: let `c = seq[i]`; if `c == '\n'`: fail if `i >
  0` and `seq[i−1] == '\r'`; if multiline, continue at `i`. Else if `c` is
  `\r`, U+0085, U+2028 or U+2029: if multiline, continue at `i`. Else fail.
  Finally (at the end, or non-multiline before a terminator) continue at
  `i`. So a non-multiline `$` matches at the end, before a final `\n` (not
  between `\r` and `\n`), before a final lone `\r`/U+0085/U+2028/U+2029, and
  before a final `\r\n`. Under `matches()` the continuation must still reach
  the end: `a$` does not match `"a\n"`, `a$\n` does.
* **`UnixDollar(multiline)`**: if `i < to`: `seq[i]` must be `\n`; if not
  multiline it must also be the last unit; if multiline continue. Otherwise
  (at the end, or non-multiline before the final `\n`) continue at `i`.
* **`LineEnding`** (`\R`): fail at `to`. If `seq[i]` is U+000A, U+000B,
  U+000C, U+0085, U+2028 or U+2029, continue at `i+1`. If it is `\r`: if
  `i+1 < to` and `seq[i+1] == '\n'` and the continuation succeeds at `i+2`,
  succeed; otherwise continue at `i+1`. Otherwise fail. (`\R` is *not*
  atomic on its own: `\R\R` matches `"\r\n"`.)
* **`Bound`** (`\b` BOTH, `\B` NONE): left = (`i > from` and the code point
  before `i` (`codePointBefore`) is a word character, or is a non-spacing mark
  (`getType == Mn`) with a base searched from `i−1`); right = (`i < to` and the
  code point at `i` is a word character, or a non-spacing mark with a base
  searched from `i`). "Word character" is ASCII
  `[A-Za-z0-9_]`, or WORD (§7.2) when `\b` was parsed under
  UNICODE_CHARACTER_CLASS. "Has a base": for `x` from the search start down to `from`, one **code
  unit** at a time, reading the code point at `x`: a letter or digit
  (`Character.isLetterOrDigit`) → yes; an `Mn` → keep going; anything else →
  no; running out → no. `\b` succeeds iff exactly
  one of left/right holds; `\B` iff neither or both. Then continue at `i`.
* **`XGrapheme`** (`\X`): fail at `to`; continue at
  `Grapheme.nextBoundary(seq, i, to)` (§7.3).

### 5.3 `Ques`, `Curly`, `CharPropertyGreedy` — atoms are matched once

A quantified **non-group** atom (and a quantified deterministic group,
§5.4) is matched with its own accept terminal: each call to `atom(i)`
returns the atom's **first** way of matching at `i`, sets `last`, and is
never re-entered for a second way. Backtracking happens only over the
iteration count. This is the most important difference from a textbook
backtracker, and it is observable only through `\R` (the one atom with an
internal choice that reaches these nodes): `\R{2}`, `\R?\n`, `\R*\n`,
`(\R){2}`, `(?:\R){2}` all fail on `"\r\n"` (`pred-068` to `pred-073`),
while `\R\R` and `(\R)\n` match it (`pred-067`, `pred-074`).

* **`Ques`**, GREEDY: (`atom(i)` and continue at `last`) or continue at `i`.
  LAZY: continue at `i`, or (`atom(i)` and continue at `last`). POSSESSIVE:
  if `atom(i)` then `i = last`; continue at `i`. INDEPENDENT: `atom(i)` and
  continue at `last`.
* **`Curly(atom, cmin, cmax, q)`**: run `atom` `cmin` times, each from the
  previous `last` (fail if any fails; zero-length iterations are fine here).
  Then with `j = cmin`:
  * GREEDY `match0(i, j)`: if `j ≥ cmax`, continue at `i`. Otherwise
    `backLimit = j`; if `atom(i)` fails, continue at `i`. Let `k = last − i`;
    if `k == 0`, continue at `i`. Else `i = last, j += 1`; while `j < cmax`:
    if `atom(i)` fails, stop; if it matched with a length other than `k`, then
    return `match0(last, j+1)` if that succeeds, else stop; otherwise
    `i += k, j += 1`. Then, while `j ≥ backLimit`: if continuing at `i`
    succeeds, succeed; `i −= k, j −= 1`. Fail.
  * LAZY: loop { if continuing at `i` succeeds, succeed; if `j ≥ cmax`, fail;
    if `atom(i)` fails, fail; if it matched empty, fail; `i = last, j += 1` }.
  * POSSESSIVE: for `j < cmax`: stop if `atom(i)` fails or matched empty;
    `i = last`. Continue at `i`.
* **`CharPropertyGreedy(pred, cmin)`** (`*`, `+`, `{n,}` on a single
  character): consume as many code points satisfying `pred` as possible
  (a code point that would straddle `to` is tested as its single unit); if
  fewer than `cmin`, fail; then try the continuation at the end, giving back
  one code point at a time (never before the start), down to `cmin`
  iterations. The BMP variant consumes and gives back units.

### 5.4 Groups, alternation and loops

* **Group head** (start of any group body): save `locals[g]`, set it to `i`,
  continue at `i`, restore `locals[g]`, return the result.
* **Group tail**: if `locals[g] ≥ 0`: save the group's span, set it to
  `(locals[g], i)`, continue; on failure restore the span. If `locals[g] < 0`
  (inside a `GroupCurly` iteration): set `last = i` and succeed **without**
  continuing.
* **`Branch`**: for each alternative in order: an empty alternative continues
  directly with what follows the branch; otherwise run the alternative (which
  continues through the join into what follows); succeed on the first
  success. Fail if none.
* **`GroupCurly(body, cmin, cmax, q, capture)`** (a quantified group whose
  body is deterministic): as `Curly` with the body as the atom (terminated by
  the group tail in "`locals < 0`" mode), plus capture bookkeeping: on entry
  save `locals[g]` and the span and set `locals[g] = −1`; each completed
  iteration sets the span to that iteration; on a backed-off retry the span
  is set to the iteration that is now last; when backing off to `cmin`
  iterations the span is restored to its value at the end of the mandatory
  iterations; on overall failure `locals[g]` and the span are restored. Its
  GREEDY form differs from `Curly`'s in one detail that matters only for
  `\b{g}`: on an iteration of a different length it recurses as
  `match0(i, j)` (re-matching from the iteration's start, with the minimum set
  to `j`), and after that recursion fails it re-tries the continuation at
  that same `i` while backing off; and its back-off loop stops when `j`
  reaches the count `match0` was entered with, before a final "restore span,
  continue at `i`".
* **`Prolog`/`Loop`** (greedy quantified non-deterministic group; `Prolog`
  is the entry):
  * Entry at `i`: save the loop counter. If `cmin > 0`: counter = 1, run the
    body at `i`. Else if `cmax > 0`: counter = 1, run the body; if that fails,
    continue after the loop at `i`. Else continue after the loop. Restore the
    counter; return.
  * `Loop` at `i` (reached from the body's end): if `i > locals[g]` (the
    iteration consumed something): with `count` = counter: if `count < cmin`,
    counter = count+1, run the body at `i`, on failure reset the counter,
    return that. Else if `count < cmax`: **memo** — if this loop has a memo
    slot and `i` is in its failed set, continue after the loop at `i`
    instead; otherwise counter = count+1, run the body; on success succeed;
    on failure reset the counter and add `i` to the failed set. In every
    other case (including a **zero-length iteration**, whatever the count),
    continue after the loop at `i`.
  * Consequence: the minimum count is **not** enforced for zero-length
    iterations, so `(a?){3}` matches `""` and `"a"` (`quant-403`,
    `quant-404`).
* **`LazyLoop`**: entry: if `cmin > 0`, counter = 1 and run the body; else
  continue after the loop at `i`, and if that fails and `cmax > 0`, counter
  = 1 and run the body. At the loop node, if `i > locals[g]`: below `cmin`
  run the body (as greedy); else continue after the loop, and if that fails
  and `count < cmax`, counter+1 and run the body (reset on failure). A
  zero-length iteration continues after the loop.
* **The memo** (§3.10's slots): a set of positions per eligible loop,
  cleared at the start of every `matches()`/`find()` call. It never changes a
  verdict except through `\b{g}`'s dependence on `last`, and it is what keeps
  `(a|aa)+b` on a long run of `a` from being exponential; implement it
  exactly as described so that both the verdicts and the running time track
  Java's.

### 5.5 Lookahead and independent groups

* **`Pos`** (`(?=X)`): run `X` at `i` with its accept terminal; if it matched,
  continue at `i`. **`Neg`** (`(?!X)`): if `X` does not match at `i`,
  continue at `i`. Both are atomic: `X` is never re-entered.
* **Independent group** `(?>X)`: `Ques` INDEPENDENT (§5.3).

### 5.6 Lookbehind

`(?<=X)` at `i`, with `rmin`, `rmax` from §3.6 (wrapping `i32`):

* **`Behind`**: `start = from` (0); `lo = max(i − rmax, start)` computed in
  wrapping `i32`; for `j` from `i − rmin` down to `lo`: run `X` at `j` with a
  terminal that succeeds only if it ends exactly at `i`; stop at the first
  success. If found, continue at `i`.
* **`BehindS`**: `rmaxChars = countBack(i, rmax)`, `rminChars =
  countBack(i, rmin)`, where `countBack(i, n)` is: if `n` (negated, in
  wrapping arithmetic) is non-negative it counts **forward** `−n` code points
  from `i`, otherwise backward `|n|` code points (stopping at 0), and returns
  the number of units covered; `lo = max(i − rmaxChars, start)`; then `j` runs
  from `i − rminChars` down to `lo`, stepping back by one code point (by one
  unit at `lo`).
* `(?<!X)`: the same scan; continue iff nothing was found.

The lookbehind body sees the same `to`; it is not limited to `i` except by its
terminal. Because the window is counted in units in `Behind` and code points
in `BehindS`, `(?<=^.)a` does not find `a` in `"😀a"` but `(?<=^😀)a` (literal)
does, and `(?<=^.)a😀?` does too (`look-472` to `look-475`).

### 5.7 Back-references

* **`BackRef(n)`**: if group *n* is unset, fail. Let `len` be its length in
  units; if `i + len > to`, fail; compare unit by unit with the group's text;
  continue at `i + len`.
* **`CIBackRef(n)`**: unset → fail; length check as above. Then, with `x =
  i`, `y` = group start and a counter `n = len` (units): for `t` from 0 while
  `t < n`: `c1` = code point at `x`, `c2` = code point at `y`; if they differ:
  under UNICODE_CASE fail unless `toUpperCase(c1) == toUpperCase(c2)` or
  `toLowerCase(toUpperCase(c1)) == toLowerCase(toUpperCase(c2))`; otherwise
  fail unless their ASCII lower cases are equal. Advance `x` and `y` by their
  own code points' lengths; if `c1` is supplementary, decrement `n`. Finally
  continue at `i + len` (the original unit length, regardless of where `x`
  ended).

### 5.8 `NFCCharProperty` (classes and `\p` under `(?c)`)

At `i < to`: read code point `c0`; let `j = Grapheme.nextBoundary(seq, i,
to)`. If the grapheme is that single code point, test `c0` and continue at
`j`. Otherwise, while `i + len(c0) < j`: NFC-normalise `seq[i..j)`; if the
result is one code point that satisfies the predicate and the continuation
succeeds at `j`, succeed; then move `j` back by one code point. After the
loop, fail. (`(?c)[é]` matches `"é"`; a literal `(?c)é` does not.)

### 5.9 `GraphemeBound` (`\b{g}`) — the one node that reads `last`

At `i`: if `i == from`, continue. Else if `i < to`: fail if `seq[i−1],
seq[i]` form a surrogate pair; fail if `Grapheme.nextBoundary(seq, last,
to) > i`; continue. Else (at `to`) continue.

It tests the boundary **after `matcher.last`**, not around `i`. On a fresh
matcher `last = 0`, so `..\b{g}.` matches `"ab́"` though position 2 is
not a grapheme boundary; after a quantified group or a lookahead has moved
`last`, it can reject a real boundary (`(?:ab){1}\b{g}c` does not match
`"abc"`), and when `last == to` the boundary search reads past the end and
throws **`StringIndexOutOfBoundsException`** (`a(?=b)\b{g}b` on `"ab"`). For
Oak that exception fails the commit exactly as §1.2 describes. This is a JDK
defect (`pred-111`, `pred-113`, `pred-115`), but it is deterministic: an exact engine reproduces it by tracking
`last` precisely (every accept terminal and every group-tail in "−1" mode
sets it).

The exception is the input's own: the failing read is `charAt(n)` on the
matched `CharSequence`, with `n` its length (observed on the image's JVM
for every case: index and length are always equal, whatever the region
start, `find(from)` offset or surrogates before the end). `String`,
`StringBuilder` and `StringBuffer` throw
`java.lang.StringIndexOutOfBoundsException: Index n out of bounds for
length n`; another `CharSequence` throws what its `charAt` does (Lucene's
`CharTermAttributeImpl` and `CharsRef` throw a bare
`IndexOutOfBoundsException` without a message). froe reports the read as
`RegexError::IndexOutOfBounds(OutOfBounds)` (`index()`, `length()`,
`string_message()`) and the caller raises the exception of the text it
matched.

### 5.10 What does not matter

`hitEnd`, `requireEnd`, group 0's span, `first`, and `PatternSyntaxException`
messages and indices are never read by Oak. Region, transparent-bounds and
anchoring-bounds settings are the defaults for every call.

## 6. Case-insensitive matching

CASE_INSENSITIVE alone is **ASCII-only**; with UNICODE_CASE (`(?iu)`, or
`(?iU)`) it uses `Character.toUpperCase(int)` / `toLowerCase(int)` (simple,
one-to-one mappings — `ß` never matches `SS`, corpus `case-322`). The flag in
force when the node was parsed applies.

### 6.1 `single(c)` — one literal code point

* CI ∧ UNICODE_CASE: `u = toUpperCase(c)`, `l = toLowerCase(u)`; if `u ≠ l`,
  the predicate is "`x == l` or `toLowerCase(toUpperCase(x)) == l`".
* CI only, `c` ASCII with distinct cases: `x` is either ASCII case of `c`.
* Otherwise: exact equality.

So `(?iu)k` matches U+212A KELVIN SIGN, `(?iu)i` matches U+0130 and U+0131,
`(?iu)s` matches U+017F, and none of those match under `(?i)` alone.

### 6.2 Classes

* Bitset members (`c < 256`): under CI, an ASCII letter adds both cases; a
  non-ASCII `c` adds `toLowerCase(c)` and `toUpperCase(c)` only with
  UNICODE_CASE. The ten code points listed in §3.4 bypass the bitset under
  `(?iu)` and use `single`, because their partners lie outside Latin-1 or are
  ASCII.
* Ranges: CI → `x ∈ [lo,hi]` or (x ASCII and its ASCII upper or lower case
  ∈ [lo,hi]) — so `(?i)[à-þ]` does not match `À`; CI+UNICODE_CASE → `x`,
  `toUpperCase(x)` or `toLowerCase(toUpperCase(x))` ∈ [lo,hi].
* Negation is applied after case expansion: `(?i)[^a]` rejects `A`.
* Properties: only `Lu Ll Lt`, `Lower Upper`, `javaLowerCase javaUpperCase
  javaTitleCase`, and the Unicode `LOWERCASE UPPERCASE TITLECASE` / POSIX
  `LOWER UPPER` change under CI (§3.5). Scripts, blocks and every other
  property are unaffected.

### 6.3 Back-references

§5.7.

### 6.4 Slices

With CI (no UNICODE_CASE) the buffer is ASCII-lower-cased; an input code unit
`c` matches buffer element `b` iff `b == c` or `b == asciiLower(c)`. With
UNICODE_CASE the buffer holds `toLowerCase(toUpperCase(c))` and the input is
mapped the same way. The `S` variants compare code points, the others units.

## 7. The Unicode and `java.lang.Character` data the engine needs

### 7.1 Version

**Unicode 15.0, as JDK 21 implements it.** Several predicates are not plain
UCD properties but `java.lang.Character` methods with Java-specific
definitions, so the tables must be the JVM's own answers, not derived from
UCD files. The froe precedent applies: `docs/analysis/lucene-oak-analysis.md`
§3 already sources `Character.toLowerCase(int)` from the pinned image through
the judge (`crates/froe/src/index/lucene/analysis/unicode/lower_case.rs`,
generated by `crates/froe/examples/generate_unicode_tables.rs` from
`crates/froe/tests/fixtures/java-lower-case-table.tsv`).

### 7.2 Tables, by construct

| Data (per code point 0…0x10FFFF unless stated) | Used by |
|---|---|
| `Character.getType(int)` (Java's general-category numbering) | `\p{gc}` and groups; `PUNCTUATION`, `CONTROL`, `GRAPH`, `BLANK`, `WHITE_SPACE`, `WORD`, `ASSIGNED`; `\b` (Mn test); the grapheme classifier |
| `isLowerCase`, `isUpperCase`, `isTitleCase` (include Other_Lowercase/Other_Uppercase) | `\p{javaLowerCase}` etc., `IsLowercase`…, POSIX `LOWER`/`UPPER` under U |
| `isAlphabetic`, `isIdeographic`, `isLetter`, `isDigit`, `isLetterOrDigit`, `isDefined`, `isSpaceChar`, `isWhitespace`, `isISOControl`, `isMirrored`, `isJavaIdentifierStart/Part`, `isUnicodeIdentifierStart/Part`, `isIdentifierIgnorable` | the `java…` and Unicode binary properties; `isLetterOrDigit` also in `\b` |
| `isEmoji`, `isEmojiPresentation`, `isEmojiModifier`, `isEmojiModifierBase`, `isEmojiComponent`, `isExtendedPictographic` | `\p{IsEmoji…}`, `\p{IsExtended_Pictographic}`, the grapheme classifier |
| `toUpperCase(int)`, `toLowerCase(int)` | everything under UNICODE_CASE |
| `UnicodeScript.of(int)`; `UnicodeScript.forName` (enum names and the alias table, upper-cased with the English locale) | `\p{IsLatin}`, `sc=`, `script=` |
| `UnicodeBlock.of(int)`; `UnicodeBlock.forName` key set (canonical name, name without spaces, Java constant name, all upper-cased with the US locale; e.g. `GREEK`, `GREEK AND COPTIC`, `GREEKANDCOPTIC`, but not `GREEK_AND_COPTIC`) | `\p{InGreek}`, `blk=`, `block=` |
| `Character.codePointOf` (§7.4) | `\N{…}` |
| NFC composition (`java.text.Normalizer`) | `(?c)` only |

Derived predicates, exactly as JDK 21 defines them:

* `WHITE_SPACE(c)` = `getType(c) ∈ {Zs, Zl, Zp}` or U+0009–U+000D or U+0085.
* `PUNCTUATION(c)` = `getType(c) ∈ {Pc, Pd, Ps, Pe, Po, Pi, Pf}`.
* `HEX_DIGIT(c)` = `isDigit(c)` or `0-9A-Fa-f` or U+FF10–U+FF19, U+FF21–U+FF26,
  U+FF41–U+FF46.
* `ASSIGNED(c)` = `getType(c) ≠ Cn`.
* `NONCHARACTER_CODE_POINT(c)` = `(c & 0xFFFE) == 0xFFFE` or U+FDD0–U+FDEF.
* `ALNUM` = `isAlphabetic ∨ isDigit`.
* `BLANK(c)` = `getType(c) == Zs` or U+0009.
* `GRAPH(c)` = `getType(c) ∉ {Zs, Zl, Zp, Cc, Cs, Cn}`.
* `PRINT` = `(GRAPH ∨ BLANK) ∧ ¬CONTROL`; `CONTROL` = `getType == Cc`.
* `JOIN_CONTROL` = U+200C, U+200D.
* `WORD` = `isAlphabetic` ∨ `getType ∈ {Mn, Me, Mc, Nd, Pc}` ∨ `JOIN_CONTROL`.
* `LETTER` = `isLetter`; `DIGIT` = `isDigit`.

### 7.3 The grapheme classifier (`\X`, `\b{g}`, `(?c)`)

JDK 21's `Grapheme.nextBoundary` does not read `GraphemeBreakProperty.txt`;
it classifies code points from `Character` data and applies UAX #29
(Unicode 15.0, **without** GB9c). Implement it as stated here, not from the
UCD.

`type(cp)`: below U+007F: `\r` → CR, `\n` → LF, other below U+0020 →
CONTROL, else OTHER. Else `isExtendedPictographic` → EXT_PICT. Else by
`getType`: Cn → OTHER if cp = U+0378, otherwise CONTROL; Cc, Zl, Zp, Cs →
CONTROL; Cf → EXTEND for U+200C and U+E0020–U+E007F, ZWJ for U+200D, PREPEND
for U+0600–U+0605, U+06DD, U+070F, U+0890, U+0891, U+08E2, U+110BD, U+110CD,
else CONTROL; Mn, Me → EXTEND; Mc → OTHER for U+102B, U+102C, U+1038,
U+1062–U+1064, U+1067–U+106D, U+1083, U+1087–U+108C, U+108F, U+109A–U+109C,
U+1A61, U+1A63, U+1A64, U+AA7B, U+AA7D, else SPACINGMARK; So → RI for
U+1F1E6–U+1F1FF, else OTHER; Lm, Sk → EXTEND for U+FF9E, U+FF9F,
U+1F3FB–U+1F3FF, else OTHER; Lo → SPACINGMARK for U+0E33, U+0EB3; L for
U+1100–U+115F and U+A960–U+A97C; V for U+1160–U+11A7 and U+D7B0–U+D7C6; T for
U+11A8–U+11FF and U+D7CB–U+D7FB; LV / LVT for Hangul syllables U+AC00–U+D7A3
(LV when `(cp − 0xAC00) % 28 == 0`); PREPEND for U+0D4E, U+111C2, U+111C3,
U+1193F, U+11941, U+11A3A, U+11A84–U+11A89, U+11D46, U+11F02; else OTHER.
Every other category → OTHER.

`breakBetween(a, b)` is true except: L×{L,V,LV,LVT}, LV×{V,T}, V×{V,T},
LVT×T, T×T; any×{EXTEND, ZWJ, SPACINGMARK}; PREPEND×any — but any pair
involving CR, LF or CONTROL on either side **does** break, except CR×LF; and
EXT_PICT×{EXTEND, ZWJ} does not break.

`nextBoundary(seq, off, limit)`: read the code point at `off` (this is the
read that throws when `off == len`), `ret` = after it, `t0` = its type,
`ri = (t0 == RI) ? 1 : 0`, `gb11 = (t0 == EXT_PICT)`. While `ret < limit`:
`t1` = type of the code point at `ret`; if `gb11 ∧ t0 == ZWJ ∧ t1 == EXT_PICT`
→ no break; else if `ri` is odd ∧ `t0 == RI ∧ t1 == RI` → no break; else if
`breakBetween(t0, t1)` → if `ret > off` stop (always true here); `ri += (t1 ==
RI)`; `t0 = t1`; advance `ret`. Return `ret`. (The `gb11` flag is set only
from the first code point, which is the JDK's behaviour.)

### 7.4 Character names (`\N{…}`)

`Character.codePointOf(name)`: trim, upper-case (root locale), look the
name up in the JVM's name table (Unicode 15.0 `Name` property, plus what the
JDK's name data contains); if absent, take the hex digits after the last space
and accept them only if `Character.getName` of that code point equals the
whole upper-cased name. `getName` returns the Unicode name, or for an
assigned code point without one, the block's name with `_` replaced by a
space, a space, and the upper-case hex code point. Hence `\N{CJK UNIFIED
IDEOGRAPHS 4E00}` works and `\N{CJK UNIFIED IDEOGRAPH-4E00}` (the Unicode
name) is an error in JDK 21 (`lit-028`, `lit-029`). The table is best
generated from the JVM as (code point, `getName`) pairs plus a check of
`codePointOf` on every name.

### 7.5 What froe already has

Under `crates/froe/src/index/lucene/analysis/unicode/`:

| File | Content | Usable here? |
|---|---|---|
| `lower_case.rs` | `Character.toLowerCase(int)` from the pinned image's JVM (Unicode 15.0) | **yes**, as is |
| `character_class.rs` | the word-delimiter classes (LOWER/UPPER/ALPHA/DIGIT/…) derived from `Character.getType` by the image's JVM | no — a projection of `getType`, not `getType` |
| `general_category.rs` | `\p{Nd}` of **Unicode 6.3.0** | no (wrong version, one category) |
| `script.rs`, `block.rs`, `word_break.rs`, `line_break.rs` | three scripts, one block, Word_Break, Line_Break of **Unicode 6.3.0** | no |

The 6.3.0 tables are deliberately the Lucene scanner's own and must not be
reused for the regex engine. Everything in §7.2 except `toLowerCase` is new
work; the same pipeline (a judge class printing a TSV inside the pinned image,
`generate_unicode_tables` turning it into a checked, checksummed Rust table)
fits it. Range-compressed, the per-code-point tables are small:
`getType` is a few thousand ranges; the boolean properties a few hundred each.

## 8. Error classes, collected

A `PatternSyntaxException` is raised for exactly: dangling `? * +`; an
unsupported escape letter (§3.3 table); malformed octal, hex, `\u`, `\c`,
`\N`, unknown character name; `\k` without `<`, an undefined or malformed
group name, a duplicate group name; an unclosed or malformed class (`[`,
`[]`, `[a`, "Bad class syntax", "Bad intersection syntax", a decreasing or
shorthand-ended range); an unclosed, empty or unknown property; `(?$`, `(?@`,
an unknown inline modifier (including `(?#`); an unclosed group; an unmatched
`)`; a trailing `\`; a malformed or overflowing counted closure; a
lookbehind without an obvious maximum length; and a compile-time stack
overflow (§9). Nothing else: an out-of-range back-reference number, an empty
alternative, an empty group, a quantified assertion (`\b{1}`, `^*`), and `{n}` with
nothing before it (`{1}`, `(?i){2}`) are all legal; `\E` without a preceding
`\Q` is not.

## 9. Stack overflow: the one behaviour that cannot be made exact

The JDK engine is recursive: matching recurses roughly once per node visited
along the current path, so the depth grows with the input for loops over
groups and alternations, and compilation recurses with nesting depth (and
`study` with the length of the node chain). When the Java stack is exhausted:

* at compile time, the `StackOverflowError` becomes a
  `PatternSyntaxException` — so Oak treats the pattern as **invalid**;
* at match time, the `StackOverflowError` propagates and fails the commit
  (§1.2).

Where that happens depends on the thread's stack size (`-Xss`, 1024 KiB by
default in the image: `ThreadStackSize = 1024`), on how much stack the caller
already used, and on whether the JIT has compiled the frames. Measured with
the same probe (binary search over input length for `matches()` on
`"abab…"`):

| Pattern | Image JVM (Temurin 21.0.10, amd64 under emulation) | Local GraalVM 21.0.2 (arm64) |
|---|---|---|
| `(a|b)*` | overflows from length ≈ 1 664 | ≈ 3 088 |
| `(?:a|b)*` | ≈ 9 073 | ≈ 10 240 |
| `(?:a*b)*c?` | ≈ 2 810 | ≈ 16 470 |
| `[ab]*`, `(ab)*` | none up to 4 Mi | none up to 4 Mi |

and for compilation (local 21.0.2): ≈ 1 871 nested `(`, ≈ 16 385 nested `[`,
≈ 40 960 consecutive `.` nodes. The thresholds differ between two JVMs of the
same version by a factor of up to six, and in the image they also depend on
the commit's call stack. No implementation can predict them.

Hence the only refusal this document endorses: froe's engine counts its depth
in **JDK recursion terms** (one unit per node `match` call on the active
path, one per nested parse level and study step at compile time) and, beyond a
conservative bound comfortably below the smallest observed overflow (for
example 1 000 active node calls, and 256 levels of group/class nesting), stops
with a typed refusal ("Java's outcome depends on its stack size") rather than
returning a verdict Oak might not reach. Everything below the bound is exact.
Because `CharPropertyGreedy`, and `Curly`/`GroupCurly` over iterations of one
length, do not recurse per iteration, the common shapes (`.*`, `[a-z]+`, `\d{4}`, `(ab)*`)
never approach it.

*Correction (plan 0012):* froe no longer bounds the **work** of a match.
It used to refuse past a count of node calls and scanned input positions
(`Limit::MAX_STEPS`: 50 million, later 10 000 million), but that refused a
finite computation the JDK finishes, on cost, which is not a decided
refusal: nothing in the outcome depends on the JVM or the deployment. The
JDK's matcher always terminates (every loop is bounded by the input, and
`Loop`'s zero-length rule, §5.4, stops empty iterations), and froe's matcher
does the same work in the same order, so froe now computes the JDK's
answer however long it takes. Measured in the pinned image (Temurin
21.0.10, amd64 under emulation), `.*a.*a.*a.*b` against `n` `a`s:

| `n` | 100 | 200 | 300 | 400 | 500 | 600 |
|---|---|---|---|---|---|---|
| image JDK | 0.33 s | 1.6 s | 8.5 s | 25.6 s | 65.2 s | 129.4 s |

all `false`. At 600 `a`s (about 10 000 million steps) the old bound
refused where the image answers `false`; froe now answers `false` too (the
ignored test `work_past_the_former_bound_is_computed`). froe's release
build runs about 190 million steps a second, a local native JDK 21.0.2 the
same work about 3.4 times faster, and the emulated image JDK about
75 million a second.

Some inputs keep the JDK matching for longer than any deployment runs:
`.*a.*a.*a.*a.*a.*a.*a.*a.*b` (eight `.*a`) took the image 0.23 s, 1.1 s,
18.6 s and 144.8 s against 20, 30, 40 and 50 `a`s (all `false`); its work
grows about as the number of ways to choose eight of the positions, so
200 `a`s would take it two to six months and 1 000 `a`s tens of thousands
of years. That is still a finite
computation and still Oak's outcome (the commit never completes: the
segment store's `LockBasedScheduler` acquires the commit lock without a
time-out), so froe does not refuse it either: it runs for as long,
proportionally, as the JDK would. No bound on work, wall clock or steps
would be a decided refusal.

The depth (1 000) and nesting (100) bounds are unchanged: past them Java's
outcome depends on its thread stack.

## 10. Recommendation

**Implement the exact engine, as a structural port of the JDK's node graph,
not as a generic backtracking engine with Java-flavoured syntax.** The
reasons are all in §3–§6: the per-iteration atomicity of `Curly`,
`GroupCurly` and `Ques` (§5.3), the zero-length rule of `Loop` (§5.4), the
wrap-around `study` arithmetic that decides which lookbehinds compile and
which ever match (§4.3, §5.6), the unit-versus-code-point split decided at
compile time (§4.4, §5.6), and `\b{g}`'s dependence on the order of attempts
(§5.9). Each of these is invisible to a declarative "leftmost, greedy,
backtracking" semantics and each is in the corpus. A port that keeps Java's
node kinds, their `study`, and their attempt order gets all of them by
construction; a fresh design would have to rediscover each one.

Concretely:

1. Parser: §2–§3, producing the node kinds of §4–§5 with the flags captured
   per node. All of §3.3–§3.9 and the full error set of §8.
2. Matcher: operations `matches()` and `find()` only, over `&[u16]`, with the
   state of §5 and `last` tracked exactly. Recursion depth guarded per §9.
3. Tables: §7.2–§7.4 generated from the pinned image's JVM through the judge,
   with `lower_case.rs` reused.
4. Oak semantics around the engine (§1.2): `StringConstraint`'s
   `null`-pattern-then-throw behaviour reached only after earlier constraints
   failed, the any-value-any-constraint loop, and "commit refused" for every
   unchecked exception.
5. Verification: the §11 corpus as a unit test; and a judge class in the
   pinned image (the `JavaRegexCorpus` program below, or the same logic folded
   into `crates/froe-cli/tests/interop/judge/RegularExpressionVectors.java`)
   so the canary's floating image re-proves it.

**Refusals.** None for any construct. A pattern Java rejects is a
`PatternSyntaxException` with Oak's consequences (§1.2), not a refusal. The
single non-exact area is §9 (stack depth), where froe must refuse rather
than guess. Constructs that look tempting to refuse but are deterministic
and therefore exact-able: `\b{g}` (including its exception), `(?c)` (needs the
NFC table), `\N{…}` (needs the name table), `\X` (needs §7.3).

If staging is wanted, a sound first stage is the engine without `(?c)`
and `\N{…}` (the two that need the largest new tables), refusing those two by
name until their tables land; every other construct shares the same
`getType`/case tables.

## 11. Conformance corpus

### 11.1 Format and how it was verified

Tab-separated: `id`, `op` (`m` = `Pattern.compile(p).matcher(s).matches()`,
`f` = `….find()` on a fresh matcher), `pattern`, `input`, `expected`. In the
pattern and input columns `«HEX»` denotes U+HEX; a surrogate value denotes a
lone code unit (only the three `lone-` cases use that, and froe's `&str`
inputs can never produce them — they document the unit model). Every other
character is literal UTF-8; patterns are the Java `String` **value**, not a
source literal (one backslash is one backslash). `expected` is `true`,
`false`, `error` (`PatternSyntaxException` from `compile`) or `exception`
(an unchecked exception from the match — §5.9).

The 524 cases cover every construct in §3–§7: literals and escapes (`lit`,
41), `\Q…\E` (`quote`, 15), predefined classes, `\R`, `\X`, `\b{g}` (`pred`,
61), classes and intersections (`class`, 70), ASCII POSIX classes (`posix`,
22), `java…` properties (`javaprop`, 21), Unicode categories, scripts, blocks
and binary properties (`unicode`, 69), case-insensitivity (`case`, 32), inline
flags including `x` and `c` (`flags`, 27), quantifiers (`quant`, 56), groups
and back-references (`group`, 29), lookaround (`look`, 32), anchors (`anchor`,
37), `find()` and surrogates (`find`, 9; `lone`, 3). Expected values: 317 `true`, 128 `false`, 77 `error`, 2 `exception`.

The expectations were first written by hand from §2–§7, then checked by
running the program of §11.3 offline in the pinned image:

```console
$ podman run --rm --network none --user 0 --entrypoint /bin/sh \
    -v <dir>:/work:z \
    docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9 \
    -c 'mkdir -p /tmp/c && cd /work && javac -d /tmp/c JavaRegexCorpus.java && java -cp /tmp/c JavaRegexCorpus corpus.tsv'
# java.version=21.0.10 vendor=Eclipse Adoptium
# cases=524 mismatches=0
```

The first hand-written draft disagreed with the JVM in four places, each
corrected and kept as a case: a slip (`\D\W` on `a!`, `pred-086`), the two wrapped
lookbehind maxima that still work (`look-456`, `look-459`: `(?<=ab+)c`, `(?<=a+b)c` — §4.3), and the
stale-operand intersection (`[[x]a&&]` is an error; `[a[x]&&]` is `{x}` —
§3.4; `class-150` to `class-152`). The same corpus also passes on GraalVM CE 21.0.2 and fails only
`pred-106` on GraalVM CE 22.0.1 (§0.2). The corpus file, without the
`MISMATCH` column, has SHA-256
`d7c6e1fcf3e5009a61355457d33ea519f325e69db97c354b58c56c940911a89e`
(over the block of §11.2 as a file with a trailing newline).

### 11.2 The cases

```tsv
# id	op	pattern	input	expected  («HEX» = U+HEX)
lit-001	m	abc	abc	true
lit-002	m	abc	abcd	false
lit-003	f	abc	xabcx	true
lit-004	m			true
lit-005	m		a	false
lit-006	f		abc	true
lit-007	m	\t\n\r\f\a\e	«9»«A»«D»«C»«7»«1B»	true
lit-008	m	\cA\c[	«1»«1B»	true
lit-009	m	\c		error
lit-010	m	\0101	A	true
lit-011	m	\0377	«FF»	true
lit-012	m	\0400	 0	true
lit-013	m	\012	«A»	true
lit-014	m	\08		error
lit-015	m	\0		error
lit-016	m	\x41\x{42}\x{1F600}	AB«1F600»	true
lit-017	m	\x4		error
lit-018	m	\x{110000}		error
lit-019	m	\x{}		error
lit-020	m	\x{10FFFF}	«10FFFF»	true
lit-021	m	Aé	A«E9»	true
lit-022	m	😀	«1F600»	true
lit-023	m	\u004		error
lit-024	m	\N{LATIN SMALL LETTER A}	a	true
lit-025	m	\N{latin small letter a}	a	true
lit-026	m	\N{ SPACE }	 	true
lit-027	m	\N{NO SUCH NAME}		error
lit-028	m	\N{CJK UNIFIED IDEOGRAPH-4E00}	«4E00»	error
lit-029	m	\N{CJK UNIFIED IDEOGRAPHS 4E00}	«4E00»	true
lit-030	m	\N{LATIN SMALL LETTER A	a	error
lit-031	m	\NA		error
lit-032	m	\@\#\-\ 	@#- 	true
lit-033	m	\«E9»	«E9»	true
lit-034	m	a\\	a\	true
lit-035	m	a\	a	error
lit-036	m	\y	y	error
lit-037	m	\g	g	error
lit-038	m	\E	E	error
lit-039	m	\8	8	false
lit-040	m	a«0»b	a«0»b	true
lit-041	m	«1F600»	«1F600»	true
quote-042	m	\Q.*\E	.*	true
quote-043	m	\Q.*\E	ab	false
quote-044	m	\Qa.b	a.b	true
quote-045	m	\Qa.b	axb	false
quote-046	m	[\Q]\E]	]	true
quote-047	m	[\Qa-c\E]	b	false
quote-048	m	[\Qa-c\E]	-	true
quote-049	m	\Q1\E{2}	11	true
quote-050	m	a\Q\E{2}	aa	true
quote-051	m	\Q\E*		error
quote-052	m	\Q\E		true
quote-053	m	\\Q	\Q	true
quote-054	m	\Qa\\E	a\\	false
quote-055	m	\Qa\b\E	a\b	true
quote-056	m	(?x)\Q a \E	 a 	true
pred-057	m	\v	«B»	true
pred-058	m	\v	«2028»	true
pred-059	m	\V	a	true
pred-060	m	[\v-\x{0D}]	«C»	true
pred-061	m	\h+	«9» «A0»«3000»«180E»	true
pred-062	m	\h	«A»	false
pred-063	m	\H	a	true
pred-064	m	\R	«D»«A»	true
pred-065	m	\R	«2028»	true
pred-066	m	\R	«B»	true
pred-067	m	\R\R	«D»«A»	true
pred-068	m	\R{2}	«D»«A»	false
pred-069	m	(?:\R){2}	«D»«A»	false
pred-070	m	(\R){2}	«D»«A»	false
pred-071	m	\R?\n	«D»«A»	false
pred-072	m	\R*\n	«D»«A»	false
pred-073	m	\R??\n	«D»«A»	false
pred-074	m	(\R)\n	«D»«A»	true
pred-075	m	[\R]	«A»	error
pred-076	m	\d	«663»	false
pred-077	m	(?U)\d	«663»	true
pred-078	m	\w	«E9»	false
pred-079	m	(?U)\w	«E9»	true
pred-080	m	\w	_	true
pred-081	m	\s	«B»	true
pred-082	m	\s	«A0»	false
pred-083	m	(?U)\s	«A0»	true
pred-084	m	(?U)\s	«85»	true
pred-085	m	\S	«85»	true
pred-086	m	\D\W	a!	true
pred-087	m	\D\W	1!	false
pred-088	m	\D\W	!!	true
pred-089	m	.	«A»	false
pred-090	m	.	«D»	false
pred-091	m	.	«85»	false
pred-092	m	.	«2028»	false
pred-093	m	.	«2029»	false
pred-094	m	.	«B»	true
pred-095	m	(?s).	«A»	true
pred-096	m	(?d).	«D»	true
pred-097	m	(?d).	«A»	false
pred-098	m	.	«1F600»	true
pred-099	m	..	«1F600»	false
pred-100	m	\X	e«301»	true
pred-101	m	\X	«1F1FA»«1F1F8»	true
pred-102	m	\X\X	«1F1FA»«1F1F8»	false
pred-103	m	\X	«D»«A»	true
pred-104	m	\X{2}	a«1F600»	true
pred-105	m	\X	«1F468»«200D»«1F469»	true
pred-106	m	\X	«915»«94D»«937»	false
pred-107	m	\X	«AC00»«11A8»	true
pred-108	m	[\X]	a	error
pred-109	m	.\b{g}.	ab	true
pred-110	m	.\b{g}.	e«301»	false
pred-111	m	..\b{g}.	ab«301»	true
pred-112	m	\b{x}		error
pred-113	m	a(?=b)\b{g}b	ab	exception
pred-114	m	.(?=.*)\b{g}.	ab	exception
pred-115	m	(?:ab){1}\b{g}c	abc	false
pred-116	m	ab\b{g}c	abc	true
pred-117	m	[\b{g}]	a	error
class-118	m	[abc]	b	true
class-119	m	[^abc]	d	true
class-120	m	[^abc]	a	false
class-121	m	[a-z]+	hello	true
class-122	m	[z-a]	a	error
class-123	m	[]a]	]	true
class-124	m	[^]a]	b	true
class-125	m	[]		error
class-126	m	[		error
class-127	m	[a	a	error
class-128	m	[a-]	-	true
class-129	m	[-a]	-	true
class-130	m	[a-[bc]]	-	true
class-131	m	[a-[bc]]	c	true
class-132	m	[a[bc]]	c	true
class-133	m	[[a][b]]	b	true
class-134	m	[a-c&&b-d]	b	true
class-135	m	[a-c&&b-d]	d	false
class-136	m	[a-c&&b-d]	a	false
class-137	m	[a-z&&[^aeiou]]+	xyz	true
class-138	m	[a-z&&[^aeiou]]+	xyza	false
class-139	m	[^a-c&&b]	a	true
class-140	m	[^a-c&&b]	b	false
class-141	m	[&&a]	a	true
class-142	m	[a&&]	a	true
class-143	m	[a&b]	&	true
class-144	m	[abc&&b]	b	true
class-145	m	[abc&&b]	a	false
class-146	m	[a-c[x-z]&&[b-y]]	x	true
class-147	m	[a-c[x-z]&&[b-y]]	a	false
class-148	m	[a-c[x-z]&&[b-y]]	z	false
class-149	m	[[a]&&[b]]	a	false
class-150	m	[[x]a&&]	a	error
class-151	m	[a[x]&&]	a	false
class-152	m	[a[x]&&]	x	true
class-153	m	[\d&&]	5	true
class-154	m	[a&&b&&c]	a	false
class-155	m	[a&&b&c]	&	false
class-156	m	[\^a&&^]	^	true
class-157	m	(?x)[a -z]	q	true
class-158	m	[\d\s]	 	true
class-159	m	[\w&&\D]	5	false
class-160	m	[\w&&\D]	_	true
class-161	m	[\p{L}&&[^\p{Lu}]]	a	true
class-162	m	[\p{L}&&[^\p{Lu}]]	A	false
class-163	m	[\x{1F600}-\x{1F64F}]	«1F610»	true
class-164	m	[a-\x{1F600}]	«1F000»	true
class-165	m	[A-Z]	Q	true
class-166	m	[a-\d]	a	error
class-167	m	[\d-z]	-	true
class-168	m	[\s-a]	-	true
class-169	m	[a-\s]	a	error
class-170	m	[^\x00-\x{10FFFF}]	a	false
class-171	m	[^a]	«1F600»	true
class-172	m	[^a]{2}	«1F600»	false
class-173	m	[\[]	[	true
class-174	m	[\8]	8	error
class-175	m	[\b]	«8»	error
class-176	m	[\A]	A	error
class-177	m	[\Z]	Z	error
class-178	m	[\k]	k	error
class-179	m	[\N{LATIN SMALL LETTER A}]	a	true
class-180	m	[\cA\0101\e]	A	true
class-181	m	[[:alpha:]]	:	true
class-182	m	[[:alpha:]]	x	false
class-183	m	a]	a]	true
class-184	m	a}	a}	true
class-185	m	[«1F600»]	«1F600»	true
class-186	m	[«1F600»-«1F64F»]	«1F610»	true
class-187	m	[😀]	«1F600»	true
posix-188	m	\p{Lower}	a	true
posix-189	m	\p{Lower}	«E9»	false
posix-190	m	(?U)\p{Lower}	«E9»	true
posix-191	m	(?i)\p{Lower}	A	true
posix-192	m	\p{Upper}	Z	true
posix-193	m	\p{Alpha}\p{Digit}\p{Alnum}	a1b	true
posix-194	m	\p{Punct}	_	true
posix-195	m	\p{Punct}	«A7»	false
posix-196	m	(?U)\p{Punct}	«A7»	true
posix-197	m	\p{Graph}	~	true
posix-198	m	\p{Print}	 	true
posix-199	m	\p{Blank}	«9»	true
posix-200	m	\p{Cntrl}	«7F»	true
posix-201	m	\p{XDigit}	F	true
posix-202	m	\p{XDigit}	g	false
posix-203	m	\p{Space}	«B»	true
posix-204	m	\p{ASCII}	«7F»	true
posix-205	m	\p{ASCII}	«80»	false
posix-206	m	\p{lower}	a	error
posix-207	m	(?U)\p{lower}	a	true
posix-208	m	(?U)\p{Alpha}	«E9»	true
posix-209	m	\p{IsLower}	«E9»	true
javaprop-210	m	\p{javaLowerCase}	«E9»	true
javaprop-211	m	\p{javaUpperCase}	«C9»	true
javaprop-212	m	(?i)\p{javaUpperCase}	a	true
javaprop-213	m	\p{javaWhitespace}	«1C»	true
javaprop-214	m	\p{javaWhitespace}	«A0»	false
javaprop-215	m	\p{javaSpaceChar}	«A0»	true
javaprop-216	m	\p{javaDigit}	«663»	true
javaprop-217	m	\p{javaJavaIdentifierStart}	$	true
javaprop-218	m	\p{javaJavaIdentifierPart}	«0»	true
javaprop-219	m	\p{javaIdentifierIgnorable}	«0»	true
javaprop-220	m	\p{javaMirrored}	(	true
javaprop-221	m	\p{javaDefined}	«378»	false
javaprop-222	m	\p{javaISOControl}	«85»	true
javaprop-223	m	\p{javaTitleCase}	«1C5»	true
javaprop-224	m	\p{javaAlphabetic}	«2160»	true
javaprop-225	m	\p{javaLetter}	«2160»	false
javaprop-226	m	\p{javaIdeographic}	«4E00»	true
javaprop-227	m	\p{javaLetterOrDigit}	5	true
javaprop-228	m	\p{javaUnicodeIdentifierStart}	_	false
javaprop-229	m	\p{javaUnicodeIdentifierPart}	_	true
javaprop-230	m	\p{javalowercase}	a	error
unicode-231	m	\p{L}	«E9»	true
unicode-232	m	\pL	a	true
unicode-233	m	\pLu	au	true
unicode-234	m	\p{IsL}	«E9»	true
unicode-235	m	\p{Lu}	«C9»	true
unicode-236	m	\p{Lu}	«1C5»	false
unicode-237	m	\p{IsLu}	«C9»	true
unicode-238	m	\p{gc=Lu}	«C9»	true
unicode-239	m	\p{general_category=Lu}	«C9»	true
unicode-240	m	\p{GC=Lu}	«C9»	true
unicode-241	m	\p{gc=lu}	«C9»	error
unicode-242	m	(?i)\p{Lu}	a	true
unicode-243	m	\p{LC}	«1C5»	true
unicode-244	m	\p{LD}	5	true
unicode-245	m	\p{L1}	«FF»	true
unicode-246	m	\p{all}	«A»	true
unicode-247	m	\p{Cn}	«378»	true
unicode-248	m	\p{C}	«378»	true
unicode-249	m	\p{Nd}	«663»	true
unicode-250	m	\p{Sc}	$	true
unicode-251	m	\P{L}	1	true
unicode-252	m	[^\P{L}]	a	true
unicode-253	m	\p{^L}	1	error
unicode-254	m	\p{}		error
unicode-255	m	\p{L	a	error
unicode-256	m	\p		error
unicode-257	m	\p{IsLatin}	a	true
unicode-258	m	\p{IsLATIN}	a	true
unicode-259	m	\p{IsGreek}	«3B1»	true
unicode-260	m	\p{script=Greek}	«3B1»	true
unicode-261	m	\p{sc=Grek}	«3B1»	true
unicode-262	m	\p{IsGrek}	«3B1»	true
unicode-263	m	\p{IsHan}	«4E00»	true
unicode-264	m	\p{sc=hani}	«4E00»	true
unicode-265	m	\p{IsCommon}	1	true
unicode-266	m	\p{Latin}	a	error
unicode-267	m	\p{InGreek}	«3B1»	true
unicode-268	m	\p{InGreek}	a	false
unicode-269	m	\p{InGreekandCoptic}	«3B1»	true
unicode-270	m	\p{InGreek and Coptic}	«3B1»	true
unicode-271	m	\p{InGreek_and_Coptic}	«3B1»	error
unicode-272	m	\p{InBasic Latin}	a	true
unicode-273	m	\p{blk=BasicLatin}	a	true
unicode-274	m	\p{block=Basic_Latin}	a	true
unicode-275	m	\p{InNoSuchBlock}	a	error
unicode-276	m	\p{IsNoSuch}	a	error
unicode-277	m	\p{IsAlphabetic}	«2160»	true
unicode-278	m	\p{IsIdeographic}	«4E00»	true
unicode-279	m	\p{IsLetter}	«2160»	false
unicode-280	m	\p{IsLowercase}	«AA»	true
unicode-281	m	\p{Ll}	«AA»	false
unicode-282	m	\p{IsUppercase}	«2160»	true
unicode-283	m	\p{IsTitlecase}	«1C5»	true
unicode-284	m	\p{IsPunctuation}	_	true
unicode-285	m	\p{IsControl}	«85»	true
unicode-286	m	\p{IsWhite_Space}	«85»	true
unicode-287	m	\p{IsWhiteSpace}	«2028»	true
unicode-288	m	\p{IsDigit}	«663»	true
unicode-289	m	\p{IsHex_Digit}	«FF21»	true
unicode-290	m	\p{IsJoin_Control}	«200D»	true
unicode-291	m	\p{IsNoncharacter_Code_Point}	«FFFE»	true
unicode-292	m	\p{IsAssigned}	«378»	false
unicode-293	m	\p{IsEmoji}	«1F600»	true
unicode-294	m	\p{IsEmoji}	#	true
unicode-295	m	\p{IsEmoji_Presentation}	#	false
unicode-296	m	\p{IsExtended_Pictographic}	«A9»	true
unicode-297	m	\p{IsWord}	«200C»	true
unicode-298	m	\p{IsAlnum}	«663»	true
unicode-299	m	\p{isLatin}	a	error
case-300	m	(?i)abc	ABC	true
case-301	m	(?i)«E9»	«C9»	false
case-302	m	(?iu)«E9»	«C9»	true
case-303	m	(?iU)«E9»	«C9»	true
case-304	m	(?u)a	A	false
case-305	m	(?i)[«E9»]	«C9»	false
case-306	m	(?iu)[«E9»]	«C9»	true
case-307	m	(?i)[a-z]	Q	true
case-308	m	(?i)[A-C]	b	true
case-309	m	(?i)[^a]	A	false
case-310	m	(?i)[à-þ]	«C0»	false
case-311	m	(?iu)[à-þ]	«C0»	true
case-312	m	(?i)k	«212A»	false
case-313	m	(?iu)k	«212A»	true
case-314	m	(?i)[k]	«212A»	false
case-315	m	(?iu)[k]	«212A»	true
case-316	m	(?iu)[a-z]	«212A»	true
case-317	m	(?iu)s	«17F»	true
case-318	m	(?iu)[s]	«17F»	true
case-319	m	(?iu)[«FF»]	«178»	true
case-320	m	(?iu)i	«130»	true
case-321	m	(?iu)i	«131»	true
case-322	m	(?iu)«DF»	SS	false
case-323	m	(?iu)ss	«DF»	false
case-324	m	(?iu)\x{10400}	«10428»	true
case-325	m	(?i)\x{10400}	«10428»	false
case-326	m	(?i)(a)\1	aA	true
case-327	m	(?iu)(«E9»)\1	«E9»«C9»	true
case-328	m	(?i)(«E9»)\1	«E9»«C9»	false
case-329	m	(?i)\p{IsUppercase}	a	true
case-330	m	(?i)\p{Upper}	a	true
case-331	m	(?i)\p{IsLatin}	A	true
flags-332	m	a(?i)b	aB	true
flags-333	m	(?i)a(?-i)b	AB	false
flags-334	m	(?i:a)b	Ab	true
flags-335	m	(?i:a)b	AB	false
flags-336	m	((?i)a)b	AB	false
flags-337	m	((?i)a)b	Ab	true
flags-338	m	(?i)a|b	B	true
flags-339	m	a(?i)|b	B	true
flags-340	m	(?x) a b # comment	ab	true
flags-341	m	(?x)a\ b	a b	true
flags-342	m	(?x)[a b]	 	false
flags-343	m	(?x)a#c«A»b	ab	true
flags-344	m	(?x)a{1, 2}	aa	true
flags-345	m	(?x)[#]	#	error
flags-346	m	(?x)a#	a	true
flags-347	m	(?q)		error
flags-348	m	(?i		error
flags-349	m	(?)a	a	true
flags-350	m	(?-)a	a	true
flags-351	m	(?i-i)a	A	false
flags-352	m	(?#comment)a	a	error
flags-353	m	(?c)[é]	e«301»	true
flags-354	m	(?c)é	e«301»	false
flags-355	m	(?c)\p{L}	e«301»	true
flags-356	m	(?c)[e]	e«301»	false
flags-357	m	(?U)\bé	xé	false
flags-358	m	(?s:.)(?-s:.)	«A»«A»	false
quant-359	m	a*		true
quant-360	m	a*	aaa	true
quant-361	m	a+		false
quant-362	m	a?	a	true
quant-363	m	a{2}	aa	true
quant-364	m	a{2}	aaa	false
quant-365	m	a{2,}	aaaa	true
quant-366	m	a{2,3}	aaaa	false
quant-367	m	a{0}		true
quant-368	m	a{3,2}		error
quant-369	m	a{,2}		error
quant-370	m	a{		error
quant-371	m	a{1	a	error
quant-372	m	a{1,2,3}	a	error
quant-373	m	a{2147483648}	a	error
quant-374	m	a{2147483647}	a	false
quant-375	m	a{0,2147483647}	aa	true
quant-376	m	x{2}{3}	xx	true
quant-377	m	{1}		true
quant-378	m	{		error
quant-379	m	ab{2}	abb	true
quant-380	m	ab{2}	abab	false
quant-381	m	x**		error
quant-382	m	*a	a	error
quant-383	m	+		error
quant-384	m	?		error
quant-385	m	a|*		error
quant-386	m	x*?	xxx	true
quant-387	m	x*+	xxx	true
quant-388	m	x*+x	xxx	false
quant-389	m	x++x	xx	false
quant-390	m	x?+x	x	false
quant-391	m	x{1,3}+x	xxx	false
quant-392	m	x*?+	x	error
quant-393	m	x{2}?	xx	true
quant-394	m	^*a	a	true
quant-395	m	(a|ab)(c|bcd)(d*)	abcd	true
quant-396	m	(a|ab)c	abc	true
quant-397	m	(?>a|ab)c	abc	false
quant-398	m	(a|ab){1}c	abc	true
quant-399	m	(?:a|ab){2}c	aabc	true
quant-400	m	(a|)*b	aab	true
quant-401	m	(a*)*b	b	true
quant-402	m	(a*)+		true
quant-403	m	(a?){3}		true
quant-404	m	(a?){3}	a	true
quant-405	m	(a|b)*?b	aab	true
quant-406	m	(?:ab)*?	abab	true
quant-407	m	(?>a*)a	aaa	false
quant-408	m	(a|aa)+b	aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa	false
quant-409	m	(x+x+)+y	xxxxxxxxxxxxxxxxxxxxxxxxxxxxxx	false
quant-410	m	.*«1F600»	ab«1F600»	true
quant-411	m	\x{1F600}+	«1F600»«1F600»	true
quant-412	m	«1F600»+	«1F600»«1F600»	true
quant-413	m	a«1F600»+	a«1F600»«1F600»	true
quant-414	m	a«1F600»+	a«1F600»a«1F600»	false
group-415	m	(a)\1	aa	true
group-416	m	(a)\2	aa	false
group-417	m	(a)\10	aa0	true
group-418	m	(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)\10	abcdefghijj	true
group-419	m	(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)\11	abcdefghija1	true
group-420	m	\1(a)	aa	false
group-421	m	(a\1)	aa	false
group-422	m	(\2two|(one))+	oneonetwo	true
group-423	m	(?<n>a)\k<n>	aa	true
group-424	m	\k<n>		error
group-425	m	\k<n>(?<n>a)	aa	error
group-426	m	(?<n>a)(?<n>b)	ab	error
group-427	m	(?<1a>x)	x	error
group-428	m	(?<a_b>x)	x	error
group-429	m	(?<ab9>x)\k<ab9>	xx	true
group-430	m	(?<n>a)\k	a	error
group-431	m	(?<n>a)\k<n	a	error
group-432	m	(?P<n>a)	a	error
group-433	m	(?:a)	a	true
group-434	m	(a	a	error
group-435	m	a)	a	error
group-436	m	()		true
group-437	m	(|a)		true
group-438	m	a|		true
group-439	m	|		true
group-440	m	a||b		true
group-441	m	(?$)		error
group-442	m	(?@)		error
group-443	m	(?<x		error
look-444	m	(?=a)a	a	true
look-445	m	(?!a)b	b	true
look-446	m	a(?=b)	a	false
look-447	m	a(?=b)b	ab	true
look-448	m	(?=.*a).*	ba	true
look-449	m	(?<=a)b	ab	false
look-450	f	(?<=a)b	ab	true
look-451	m	a(?<=a)b	ab	true
look-452	m	a(?<!a)b	ab	false
look-453	m	a(?<=a|bc)	a	true
look-454	f	(?<=a+)b	aab	true
look-455	f	(?<=b+)c	bc	true
look-456	f	(?<=ab+)c	abc	true
look-457	f	(?<=a+b+)c	abc	false
look-458	f	(?<=a+b*)c	ac	false
look-459	f	(?<=a+b)c	abc	true
look-460	f	(?<=x*)y	y	true
look-461	m	(?<=(?:a|b){1,2})c	c	error
look-462	f	(?<=(a){1,2})c	aac	true
look-463	m	(a)(?<=\1)	a	error
look-464	f	(?<=a{1,3})b	aab	true
look-465	f	(?<=\R)a	«D»«A»a	true
look-466	f	(?<=\X)a	ba	false
look-467	f	(?<=^)a	a	true
look-468	f	(?<!^)a	a	false
look-469	f	(?<=«1F600»)a	«1F600»a	true
look-470	f	(?<=.)a	«1F600»a	true
look-471	m	(?<=a		error
look-472	f	(?<=^.)a	«1F600»a	false
look-473	f	(?<=^\x{1F600})a	«1F600»a	false
look-474	f	(?<=^«1F600»)a	«1F600»a	true
look-475	f	(?<=^.)a«1F600»?	«1F600»a	true
anchor-476	m	^a$	a	true
anchor-477	m	a$	a«A»	false
anchor-478	f	a$	a«A»	true
anchor-479	f	a$	a«D»«A»	true
anchor-480	f	a$	a«A»«A»	false
anchor-481	f	a$	a«D»	true
anchor-482	f	a$	a«2028»	true
anchor-483	f	a\Z	a«A»	true
anchor-484	f	a\z	a«A»	false
anchor-485	f	(?m)a$	a«A»b	true
anchor-486	f	(?m)a$	a«85»b	true
anchor-487	f	(?md)a$	a«85»b	false
anchor-488	f	(?d)a$	a«D»	false
anchor-489	f	(?m)^b	a«A»b	true
anchor-490	f	(?m)^b	a«D»«A»b	true
anchor-491	f	(?m)^$	a«A»	false
anchor-492	f	(?m)$		true
anchor-493	f	(?m)^		false
anchor-494	f	^		true
anchor-495	f	(?m)\r^\n	«D»«A»	false
anchor-496	f	(?m)\r$\n	«D»«A»	false
anchor-497	f	\Aa	a	true
anchor-498	f	\Ab	ab	false
anchor-499	m	\Ga	a	true
anchor-500	f	\Gb	ab	false
anchor-501	m	a\b	a	true
anchor-502	f	\bb	ab	false
anchor-503	f	\b«E9»	x«E9»	true
anchor-504	f	(?U)\b«E9»	x«E9»	false
anchor-505	m	a\B\x{301}	a«301»	true
anchor-506	m	a\b\x{301}	a«301»	false
anchor-507	m	\B		true
anchor-508	m	\b		false
anchor-509	m	a$$	a	true
anchor-510	m	a$\n	a«A»	true
anchor-511	m	a$\r\n	a«D»«A»	true
anchor-512	m	a$\n	a«D»«A»	false
find-513	m	a*	b	false
find-514	f	a*	b	true
find-515	f	x		false
find-516	f	foo	xfoox	true
find-517	f	^foo	xfoo	false
find-518	f	o+	foo	true
find-519	f	\uD83D	«1F600»	false
find-520	f	\x{DE00}	«1F600»	false
find-521	m	\uD83D\x{DE00}	«1F600»	false
lone-522	m	.	«D83D»	true
lone-523	m	\x{D83D}	«D83D»	true
lone-524	m	[^a]	«DE00»	true
```

### 11.3 The verifying program

```java
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Paths;
import java.util.List;
import java.util.regex.Pattern;
import java.util.regex.PatternSyntaxException;

/**
 * Reads a corpus of tab-separated lines: id, op (m = Matcher.matches,
 * f = Matcher.find), pattern, input, expected (true/false/error), and prints
 * each line with Java's actual verdict appended, plus MISMATCH markers.
 * In pattern and input, «HEX» denotes the UTF-16 encoding of U+HEX
 * (a lone surrogate value yields a lone surrogate unit).
 */
public final class JavaRegexCorpus {
    static String decode(String s) {
        StringBuilder sb = new StringBuilder();
        for (int i = 0; i < s.length(); ) {
            char c = s.charAt(i);
            if (c == '«') {
                int end = s.indexOf('»', i);
                int cp = Integer.parseInt(s.substring(i + 1, end), 16);
                if (cp >= 0xD800 && cp <= 0xDFFF) sb.append((char) cp); else sb.appendCodePoint(cp);
                i = end + 1;
            } else { sb.append(c); i++; }
        }
        return sb.toString();
    }
    public static void main(String[] a) throws Exception {
        List<String> lines = Files.readAllLines(Paths.get(a[0]), StandardCharsets.UTF_8);
        int n = 0, bad = 0;
        System.out.println("# java.version=" + System.getProperty("java.version") + " vendor=" + System.getProperty("java.vendor"));
        for (String line : lines) {
            if (line.isEmpty() || line.startsWith("#")) continue;
            String[] f = line.split("\t", -1);
            String op = f[1], pat = decode(f[2]), in = decode(f[3]), exp = f[4];
            String act;
            try {
                Pattern p = Pattern.compile(pat);
                act = String.valueOf(op.equals("m") ? p.matcher(in).matches() : p.matcher(in).find());
            } catch (PatternSyntaxException e) {
                act = "error";
            } catch (RuntimeException e) {
                act = "exception";
            } catch (StackOverflowError e) {
                act = "stackoverflow";
            }
            n++;
            if (!act.equals(exp)) bad++;
            System.out.println(line + "\t" + act + (act.equals(exp) ? "" : "\tMISMATCH"));
        }
        System.out.println("# cases=" + n + " mismatches=" + bad);
    }
}
```

## 12. The reused `Matcher`: Lucene's pattern components

Oak's own call sites (§1) only ever ask a fresh matcher for one verdict.
Lucene's `analysis/pattern/` components, which an Oak index definition can
configure (`lucene-custom-analysis.md`), drive a **reused** `Matcher`
instead: successive `find()` calls, group spans, `replaceAll` /
`replaceFirst` and `appendReplacement` / `appendTail`. This section
specifies that surface as the pinned image's JVM behaves; like the rest of
this document it describes observed behaviour, checked against the JVM by
the corpus of §12.6, and is not JDK source text. froe's
`crate::regex::Matcher` implements it.

### 12.1 What the Lucene components use

| Component (Lucene 4.7.2) | Input `CharSequence` | Calls |
|---|---|---|
| `PatternTokenizer` | the whole reader, in a `StringBuilder` | `reset(sb)`, `find()` until false, `start(g)`, `end(g)`, `groupCount()` |
| `PatternReplaceFilter` | the term attribute | `reset()`, `find()`, then `replaceAll(r)` or `replaceFirst(r)` |
| `PatternCaptureGroupTokenFilter` | a copy of the term | `reset(cs)`, `find()`, `start(g)`, `end(g)`, `groupCount()` |
| `PatternReplaceCharFilter` | the whole reader | a fresh `matcher(cs)`, `find()`, `start()`, `end()`, `appendReplacement(sb, r)`, `appendTail(sb)` |
| `PatternKeywordMarkerFilter` | the term attribute | `reset(cs)`, `matches()` |

None sets a region or changes the bounds, so the region is always the whole
input with anchoring, opaque bounds: `Begin`, `Caret` and lookbehind
windows see position 0 as the start, exactly as in §5. The inputs are
arbitrary UTF-16 (a term can hold an unpaired surrogate), so the matcher
takes code units, never a Rust `str`.

### 12.2 State and the two searches

A matcher holds: the input; `first` (start of the current match, −1 when
there is none); `last` (end of the current match); `oldLast` (the `\G`
position); the group array (§4.2); and `appendPosition`.

* **`reset()`** (also what `matcher(cs)` and `reset(cs)` end with):
  `first = −1`, `last = 0`, `oldLast = −1`, every group −1,
  `appendPosition = 0`.
* **A search from `s`** (`find`), and **a whole-input match**
  (`matches()`, `s = 0`): `first = s`; if `oldLast < 0` then `oldLast = s`;
  every group −1; then `root` (search) or `matchRoot` (whole input) runs at
  `s` with `last` **as the previous call left it** — so on a reused matcher
  `\b{g}` (§5.9) tests the boundary after the previous match's end, and
  `\G` matches at the previous match's end. On success, `first` is the
  position the match started at (`Start` records it; without a `Start`
  node, `s`), and group 0 is `(first, last)`. On failure `first = −1`
  (`last` keeps whatever an inner accept wrote). Either way
  `oldLast = last` afterwards.
* **`find()`**: the search starts at `last`, plus one **code unit** if the
  previous match was empty (`last == first`) — it may land between the
  halves of a surrogate pair, from where `StartS` scans on. If that is
  past the end of the input, `find()` answers false without searching and
  sets every group to −1 (leaving `first` and `last` as they were). After
  a `reset()`, `find()` starts at 0. After a failed `find()`, a further
  `find()` searches again from `last` (`first` is −1, so no increment).
* **`find(k)`**: `k` outside `0..=length` throws
  `IndexOutOfBoundsException("Illegal start index")` without changing the
  matcher; otherwise `reset()`, then a search from `k`.
* **`matches()`**: a whole-input match from 0, without a reset.

### 12.3 Reading the match

`start(g)`, `end(g)`, `group(g)`: with no current match (`first < 0`)
`IllegalStateException("No match found")`; `g` outside `0..=groupCount()`
`IndexOutOfBoundsException("No group " + g)`; otherwise the span from the
group array — −1 / `null` for a group that did not take part (a group's
span is its **last** capture; captures made inside a lookahead that
succeeded persist, §5). `groupCount()` counts capturing groups, group 0
excluded. The named forms `start(name)`, `end(name)`, `group(name)`: no
current match `IllegalStateException("No match found")`; an undefined name
`IllegalArgumentException("No group with name <" + name + ">")`.

### 12.4 The replacement string

`appendReplacement(sb, r)`: with no current match
`IllegalStateException("No match found")`. Otherwise `r` is expanded
first, into a separate buffer, reading UTF-16 units left to right:

* `\` — the next unit is copied literally; `\` as the last unit throws
  `IllegalArgumentException("character to be escaped is missing")`.
* `$` as the last unit — `IllegalArgumentException("Illegal group
  reference: group index is missing")`.
* `${` — the longest run of ASCII letters and digits is the name. An empty
  run: `IllegalArgumentException("named capturing group has 0 length
  name")`; the run not followed by `}`: `"named capturing group is missing
  trailing '}'"`; a name starting with a digit: `"capturing group name {"
  + name + "} starts with digit character"`; an undefined name: `"No
  group with name {" + name + "}"` (all `IllegalArgumentException`).
* `$` followed by anything else — that unit must be an ASCII digit
  (`IllegalArgumentException("Illegal group reference")` otherwise: `$-1`,
  `$x`, `$ `). The digit is the group number; further digits are appended
  while the longer number is still `≤ groupCount()` (`$11` with ten groups
  is group 1 then `1`; `$01` is group 0 then `1`). The first digit is
  taken even when it exceeds `groupCount()`, and reading its span then
  throws `IndexOutOfBoundsException("No group " + n)`.
* Any other unit is copied.

A reference to a group that did not take part inserts nothing. Only when
the whole replacement has expanded does `sb` receive the input from
`appendPosition` to `first`, then the expansion; `appendPosition = last`.
An exception therefore leaves `sb` and `appendPosition` untouched.
`appendTail(sb)` appends the input from `appendPosition` to the end.

`replaceAll(r)`: `reset()`; if `find()` fails, the input unchanged;
otherwise `appendReplacement` for that match and each further successful
`find()`, then `appendTail`. `replaceFirst(r)`: `reset()`; the input
unchanged without a match, else one `appendReplacement` and `appendTail`.
An invalid replacement therefore throws only when the input has a match.

### 12.5 Failures in froe

A refusal (§9) or the §5.9 index exception during any search is reported
as for Oak's call sites; the exceptions of §12.2–§12.4 are
`RegexError::Exception`, carrying Java's class and message, which the
Lucene components surface as that Java exception. The §5.9 read is
`RegexError::IndexOutOfBounds(OutOfBounds)`; each Lucene component raises
the exception of the `CharSequence` it matched (§5.9): the pattern
tokenizer and char filter match a `StringBuilder`, the replace filter and
`keywordmarker` the term attribute, the capture-group filter a `CharsRef`.

A search that throws leaves Java's matcher in a half-updated state: on the
image's JVM `start()` then answers the search's start, `end()` the input's
length, `group()` the attempt's partial span, the group accessors the
attempt's partial captures, `appendReplacement` succeeds, and
`toMatchResult()` says no match. froe does not model that state; its
matcher answers as if no match were available. No caller reads it: Oak's
call sites use a fresh matcher per value, and every Lucene component
resets its matcher (or makes a new one) before the next value.

### 12.6 Corpus

`crates/froe/tests/fixtures/java-regex-matcher/java-regex-matcher.tsv` is
written by `MatcherVectors.java` (same directory; `run.sh` compiles and
runs it on the pinned image's JVM, offline) and replayed by
`crate::regex::matcher_tests`. It holds 117 patterns (groups in loops,
alternations and lookarounds, optional and named groups, eleven groups for
multi-digit references, `\G`, `\b{g}`, empty matches, escaped lone
surrogates) over 24 inputs (supplementary characters, unpaired surrogates,
line terminators). Per pattern and input it records the successive
`find()` spans of every group up to the second false, `matches()`,
`find(k)` followed by `find()`, the named-group accessors, and
`replaceAll` / `replaceFirst` — with all 43 replacement strings (every
exception above) on two inputs and two strings on the others. Per pattern
it also records the accessors' exceptions before a match and `find(k)` out
of range. Eight further patterns make `\b{g}` read past the end (§5.9),
so every search kind above records the `StringIndexOutOfBoundsException`;
a per-pattern row ends at a search that throws (the state after it is not
modelled, §12.5). 41 886 comparisons, all equal.
