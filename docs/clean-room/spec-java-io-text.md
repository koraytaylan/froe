# Clean-room spec: small `java.util` / `java.io` / `java.net` text APIs froe reproduces

Target: Temurin 21.0.10+7 in the pinned image
`docker.io/apache/sling@sha256:8722cd66ae0758e50784ac21df836c8f8d9e443d105e1a4292a4cb7f810a8cc9`.
Behaviour only; "(verify by probe)" marks facts to confirm in the image.
Character data is UTF-16 code units (Java `char`), and outputs may hold
unpaired surrogates where Java's can.

Charset decoding, `InputStreamReader` and `BufferedReader` (including
`readLine`) are in `spec-java-charsets.md`.

## 1. Scope

| API | froe consumers | Surface used |
|---|---|---|
| `java.util.Properties.load` | `java/properties.rs` <- `store/manifest.rs` (segment store `manifest`, key `store.version`), `index/lucene/layout.rs` (`index-details.txt`, `indexer-info.properties`, read by `writer/index/lucene_import/plan.rs`) | logical lines, comments, key/value split, escapes, duplicate keys |
| `java.util.Properties.store(OutputStream, comment)` | `index/lucene/layout.rs` `render_properties` <- `index/lucene/dump.rs` | entry escaping, order, header lines |
| `java.io.StreamTokenizer` as Jackrabbit's CND `Lexer` configures it | `writer/content_edit/system/stream_tokenizer.rs` <- `cnd.rs` | `nextToken`, `ttype`, `sval`, `nval` |
| `String.valueOf(double)` of a number token | `cnd.rs` via `content/property.rs::double_to_text` | separate spec (Java `Double.toString`), referenced only |
| `java.net.URLEncoder.encode(String, UTF_8)` | `java/url_encoder.rs` <- `index/property/key_encoding.rs` (property-index keys) | full |

## 2. Required behaviour

### 2.1 `Properties.load`

Input: a sequence of characters. (`load(InputStream)` decodes bytes as
ISO-8859-1, one byte per char; `load(Reader)` takes characters as
given. Which overload Oak uses for each file must be confirmed: froe
currently reads the files as UTF-8 text — see risk R1.)

1. **Natural lines** end at `\n`, `\r` or `\r\n`; the last line may be
   unterminated.
2. **Blank and comment lines**: leading white space (space, `\t`, `\f`
   only — not other Unicode spaces) is skipped. A natural line that is
   then empty, or whose first remaining char is `#` or `!`, is ignored —
   but only when it begins a *logical* line; a comment line is never
   continued even if it ends in backslashes.
3. **Continuation**: a natural line ending in an odd number of
   backslashes continues on the next natural line: the final backslash
   is dropped, the line terminator dropped, and the next line's leading
   white space (space/`\t`/`\f`) skipped. An even number of trailing
   backslashes does not continue. After a continuation, an empty next
   line ends the logical line (it is not skipped as blank).
   *Amended after R57 by probe (`questions/kept-audit-r57-r58-r29b.md`;
   `r57-properties/sweep-4.tsv.gz`):*
   - While the logical line has **no characters yet**, item 2 applies
     even after a continuation. A blank or comment line then ends the
     logical line and nothing is produced: `\` newline `#u` loads no
     entry. `\` newline at end of input still loads one empty entry
     (item 4).
   - `\r\n` after a continuation backslash is one terminator when the
     logical line already has characters. When the line is still empty,
     the `\n` reads as a blank line: `\`, `\r`, `\n` loads nothing, while
     `\`, `\r` loads one empty entry.
4. **End of input after a continuation**: the logical line ends there
   with the backslash removed. A file consisting of a single `\` yields
   one entry with empty key and empty value; `key=\` at end yields
   `key` -> empty (pinned in `store/manifest.rs` tests; verify by probe).
5. **Key / value split** of a logical line: the key runs to the first
   `=`, `:` or white-space char not preceded by an odd run of
   backslashes. Then white space is skipped; if the key ended at white
   space, one `=` or `:` may follow and is skipped too, then more white
   space. The rest is the value (trailing white space is kept). A line
   with no separator is a key with empty value.
6. **Escapes** in key and value: `\t` `\n` `\r` `\f` -> TAB, LF, CR, FF;
   `\uXXXX` with exactly four hex digits (either case) -> that code unit
   (may be a lone surrogate); fewer than four valid hex digits ->
   `IllegalArgumentException("Malformed \\uxxxx encoding.")` (verify the
   exact message by probe; froe maps it to its own `InvalidFormat`
   error); any other `\c` -> `c` (so `\b` is `b`, `\\` is `\`, `\=` is
   `=`, `\ ` is space).
7. **Duplicates**: the last occurrence of a key wins.

### 2.2 `Properties.store(OutputStream, comments)`

Probed in the image (`store` to a `ByteArrayOutputStream`, read as
ISO-8859-1):

1. Header: if `comments` is non-null, `#` + comments (with its own
   escaping; froe passes null — verify by probe what Oak passes); then
   `#` + the current date in `Date.toString()` form (e.g.
   `#Thu Dec 10 14:50:09 UTC 2026`), unless the system property
   `java.properties.date` is set, in which case its value is used.
   froe omits the date line deliberately.
2. Entries: one per line, `escapedKey=escapedValue`, line separator
   `\n` on Linux.
3. **Order**: entries are written sorted by key in `String` natural
   order (UTF-16 code-unit order) — JDK 18+ behaviour, probed
   (`b`, `cjk`, `ctl`, `umlaut`). Note: UTF-16 order differs from
   UTF-8 byte order for keys mixing U+E000–U+FFFF with supplementary
   characters.
4. **Escaping** (OutputStream variant): in keys and values, `\` -> `\\`;
   TAB `\t`, LF `\n`, CR `\r`, FF `\f`; `=`, `:`, `#`, `!` get a
   preceding backslash; a space is escaped as `\ ` everywhere in a key
   and only at index 0 in a value (probed: value `" x y"` -> `\ x y`);
   **every other char below U+0020 or above U+007E is written as
   `\uXXXX` with upper-case hex** — including U+007F–U+00FF (probed:
   `ä` -> `ä`, U+0001 U+007F -> `\u0001\u007F`, `中` -> `中`).
   Supplementary characters are two `\uXXXX` escapes (one per unit).
5. The Writer variant (`store(Writer, …)`) does not use `\uXXXX`
   escapes for non-ASCII or control chars (probed) — froe does not use
   it.

### 2.3 `StreamTokenizer` as the CND `Lexer` configures it

Configuration (Jackrabbit `Lexer`, Apache-2.0, public): default
constructor; `wordChars(':', ':')`, `wordChars('_', '_')`;
`slashSlashComments(true)`, `slashStarComments(true)`;
`ordinaryChar` for each of `[ ] > , - + ( ) = <`; `eolIsSignificant`
false and `lowerCaseMode` false (defaults). Resulting character
classes (probed, WP5: `sweep`, `unit/*`, every unit U+0000–U+0120 in 11
contexts):

- White space: U+0000–U+0020.
- Word: `a`–`z`, `A`–`Z`, U+00A0–U+00FF, `:`, `_`, and **every unit
  above U+00FF** (including surrogates).
- Numeric: `0`–`9` and `.` (`-` was made ordinary, so it never starts a
  number).
- Quote: `"` and `'`.
- Comment: `/`.
- Everything else (including U+007F–U+009F, `!`, `*`, `?`, `-`) is
  ordinary: a one-char token whose type is the char.

Token rules:

1. White space is skipped. End of input -> `TT_EOF`.
2. **Word**: a word char followed by any run of word or numeric chars
   (`my:type1.v2` is one word; `a-b` is word, `-`, word). `sval` is the
   text.
3. **Number**: a run of digits with at most one `.`; a second `.` ends
   it and starts a new number. Value: all digits are accumulated as an
   integer-valued double (multiply by 10, add digit, in double
   arithmetic), then, if *d* digits followed the dot, divided once by
   10^*d* where 10^*d* is computed by repeated multiplication by 10 in
   double arithmetic. A lone `.` is 0.0; `007` is 7.0. Probed: `0.1`
   -> 0.1; `123456789012345678901234567890` -> 1.2345678901234566E29;
   `1.0000000000000000000001` -> 1.0; `.5.` -> 0.5 then 0.0. The CND
   lexer renders the value with `String.valueOf(double)`. Overflow
   follows the same formula with no special case: `Infinity` when the
   digits overflow, `0.0` when only 10^*d* does, `NaN` when both do
   (`1.` + 330 zeros, `.` + 340 ones; probed, WP5: `hand/106`–`hand/110`).
   A NaN's bits come from the host CPU, not from Java; only
   `String.valueOf` (`NaN`) is observable through the lexer.
4. **Quoted string**: from the quote to the matching quote; ends early
   (without consuming it) at `\n`, `\r` or end of input. Escapes:
   `\a` U+0007, `\b` U+0008, `\f`, `\n`, `\r`, `\t`, `\v` U+000B;
   `\` + octal digit: up to three octal digits, a third only when the
   first is `0`–`3` (`\101` -> `A`; in `\7777` the first digit 7 is
   above 3, so only `\77` = `?` is taken, then `7`, `7`: probed
   `"\7777"` -> `? 7 7`);
   `\` + any other char -> that char (`\q` -> `q`, `\"` -> `"`);
   `\` at end of input -> U+FFFF. `\` followed by a line terminator
   escapes it: the terminator joins the string (`"\` LF `"` gives one
   LF; probed, WP5: `hand/47`, `hand/48`). A string cut short by a line
   end leaves the terminator unread, so a quote on the next line opens a
   new string (`"ab` LF `c"` gives `"ab"`, word `c`, then an empty
   string at the end of the input; `hand/44`–`hand/46`). `ttype` is the
   quote char; `sval` the text.
5. **Comments**:
   - `//` to end of line (the terminator is then white space).
   - `/* … */`: skipped; unterminated -> `TT_EOF`. Quirk: inside a
     block comment, the char immediately after a line terminator (`\n`,
     `\r`, or `\r\n`) cannot be the `/` that closes the comment, but it
     can be the `*` before a closing `/` (probed: `a /* x *\r/ y */ b`
     -> `a`, `b`; `a /* x \n*/ b */ c` -> `a`, `b`, `*`). One rule
     covers every case: after a line terminator (CR, LF or CR LF) the
     next unit is consumed without being examined, and it then counts
     as the previous unit, so it can be the `*` before the closing `/`
     (probed, WP5: `sweep` `comment/*`, every string of length 1–5
     over `/ * CR LF a space`, and the seeded corpus).
   - `/` followed by any other char: that char is discarded unexamined
     (even a line terminator) and the rest of the line is skipped
     (probed `a/b\nc` -> `a`, `c`; froe test: `a /\nb\nc` -> `a`, `c`).
     Before CR LF the CR is the dropped unit, so the LF ends the skipped
     line at once and the next line is read (`a /\r\nb\nc` -> `a`, `b`,
     `c`; probed, WP5: `hand/70`).
6. Other chars: ordinary single-char tokens.

### 2.4 `URLEncoder.encode(s, UTF_8)` (public Javadoc rules)

- `a`–`z`, `A`–`Z`, `0`–`9`, `.`, `-`, `*`, `_` unchanged.
- Space -> `+`.
- Every other char: its UTF-8 bytes as `%XY`, upper-case hex
  (`~`, `!`, `+`, `:`, `/` are all encoded).
- A high surrogate immediately followed by a low surrogate is one
  code point (4 bytes). Any unpaired surrogate encodes as the
  UTF-8 encoder's replacement byte `?` -> `%3F` (`String.getBytes`
  Javadoc: malformed input replaced with the charset's default
  replacement).
- froe applies it after truncating to 100 UTF-16 units, so a cut pair
  yields `%3F` (`index/property/key_encoding.rs`; Oak logic,
  Apache-2.0).

## 3. Public references

- Javadoc (SE 21): `java.util.Properties` (`load(Reader)` grammar —
  natural/logical lines, comment lines, separators, escapes — and
  `store(OutputStream,String)` escaping, ISO-8859-1, `\uxxxx` for chars
  outside U+0020–U+007E, sorted output and `java.properties.date`
  documented since JDK 18), `java.io.StreamTokenizer` (character
  types, `parseNumbers`, `quoteChar`, `slashStarComments`,
  `slashSlashComments`, `ordinaryChar`, `wordChars`), `java.net.URLEncoder`,
  `String.getBytes(Charset)`, `Double.toString(double)`.
- Jackrabbit `org.apache.jackrabbit.commons.cnd.Lexer` (Apache-2.0) for
  the tokenizer configuration.
- JLS §3.10.7 (escape sequences — for comparison; StreamTokenizer's set
  differs: it has `\a`, `\v`, lacks `\s`).

## 4. Black-box probe plan

1. **Properties.load**: generated corpus of logical-line shapes (odd/even
   trailing backslashes, CR/LF/CRLF mixes, comment lines with trailing
   backslashes, continuation followed by blank line / EOF, all three
   separators with surrounding white space, `\u` with 0–4 valid hex
   digits, every `\c`, duplicates, non-ASCII bytes through both
   `load(InputStream)` and `load(Reader)`). Print entries in insertion
   order of last value (use `stringPropertyNames` + values as hex units)
   and exception class + message.
2. **Properties.store**: keys/values covering every char class
   (U+0000–U+00FF exhaustively, surrogates, leading/inner spaces,
   specials); dump the bytes; set `-Djava.properties.date=X` to make the
   header deterministic. Also confirm sort order with mixed BMP/astral
   keys.
3. **StreamTokenizer**: the configuration above over a generated corpus
   (all units U+0000–U+0120 in context, number shapes with 1–40 digits
   and dot positions, quote/escape shapes incl. end-of-input, comment
   shapes with CR/LF/CRLF placements); print `ttype`, `sval` as hex
   units, `nval` as `Double.doubleToRawLongBits` hex and
   `String.valueOf`.
4. **URLEncoder**: extend `tests/fixtures/java-url-encoder-vectors.tsv`
   with all units U+0000–U+00FF, lone/paired surrogates in every
   adjacency, and random strings.

## 5. Existing tests that must keep passing

- `crates/froe/src/store/manifest.rs` tests (7), `crates/froe/src/index/lucene/layout.rs`
  tests (14), `crates/froe/tests/lucene_dump_tests.rs`.
- `crates/froe/src/writer/content_edit/system/stream_tokenizer/tests.rs`
  (the WP5 probe corpus, `tests/fixtures/clean-room/wp5-stream-tokenizer/`;
  it replaces the deleted R18 port's tests), `cnd.rs` tests.
- `crates/froe/src/java/url_encoder.rs` tests with
  `crates/froe/tests/fixtures/java-url-encoder-vectors.tsv` (98 lines),
  `crates/froe/src/index/property/key_encoding.rs` tests.
- Note: `layout.rs` test `a_character_above_latin1_is_written_as_an_escape`
  used to assert `umlaut=ä` written raw, against the probed JDK. Fixed in
  WP-L: it is now `a_character_outside_printable_ascii_is_written_as_an_escape`,
  with 12 vectors from the image's `Properties.store(OutputStream, null)`.

## 6. Acceptance criteria

1. `load` reproduces every probe-1 vector (entries and exceptions).
2. `store` reproduces probe-2 bytes exactly (minus the date line if
   froe keeps omitting it, which must then be documented).
3. The tokenizer reproduces probe-3 token streams, numbers bit-exact.
4. `URLEncoder` reproduces all probe-4 vectors.
5. No implementation file is derived from JDK source.

## 7. Risks

- **R1** froe reads `manifest`, `index-details.txt` and
  `indexer-info.properties` with `read_to_string` (UTF-8); if Oak uses
  `load(InputStream)` the JDK reads ISO-8859-1, so a non-UTF-8 byte
  fails in froe and a UTF-8 multi-byte char decodes differently.
  Java-written files are pure ASCII (escapes), so only hand-edited files
  are affected.
- **R2** *(fixed in WP-L)* `render_properties` wrote U+007F–U+00FF raw (as UTF-8 in a
  Rust `String`), where `Properties.store(OutputStream)` writes
  `\u007F`…`ÿ` escapes; a file froe writes with such a char reads
  back differently in Java (`ä` as UTF-8 bytes C3 A4 loads as `Ã¤`).
