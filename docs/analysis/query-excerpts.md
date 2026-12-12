# Simple excerpts: `SimpleExcerptProvider` in Oak 1.90.0

Behaviour-exact specification of the excerpt Oak builds itself, without an
index: what `Row.getValue("rep:excerpt…")` answers for an excerpt column
the statement did not select (OAK-318), and how an index's excerpt value is
wrapped. It settles QL open question 1 byte for byte and refines
[`query-languages.md`](query-languages.md) §12.8 (cited as **QL**).
Excerpts an index computes with its highlighter belong to
[`query-indexes.md`](query-indexes.md) §6.2.

froe implements it in `crates/froe/src/query/language/fulltext/excerpt.rs`;
its tests reproduce every example below.

## 1. Sources

* Oak 1.90.0 (tag `jackrabbit-oak-1.90.0`), `oak-core`
  `query/SimpleExcerptProvider.java`, `query/ResultRowImpl.java`
  (`getValue`, `getFallbackExcerpt`), `query/QueryImpl.java`
  (`getColumnIndex`, `getConstraint`), `query/ast/SelectorImpl.java`
  (`currentOakProperty`), `query/ast/NotFullTextSearchImpl.java`;
  `oak-commons` `commons/PathUtils.java`; `oak-store-spi`
  `plugins/memory/PropertyStateValue.java` (`toString`).
* Jackrabbit 2.22.3 (the image's `jackrabbit-jcr-commons`),
  `util/Text.java` (`encodeIllegalXMLCharacters`).
* JDK behaviour: the Java SE 21 Javadoc of `String.equalsIgnoreCase`,
  `String.codePointAt`, `Character.isLetterOrDigit`, `Pattern.quote` and
  `Pattern.CASE_INSENSITIVE`, and the probe of §6.
* Observed in the image: task 1318's `excerpts` oracle case
  (`crates/froe-cli/tests/interop/query/oracle.rs`), §7.

Strings are Java `String`s: every length, index and comparison below is in
UTF-16 units unless it says code points.

## 2. When the provider runs

`ResultRowImpl.getValue(columnName)`:

1. If the statement has a column of exactly that name
   (`QueryImpl.getColumnIndex`, case-sensitive `equals`), its value is
   returned as computed for the row. For a selected `rep:excerpt` or
   `rep:excerpt(…)` column that value is the **index row's** value of the
   same name (`SelectorImpl.currentOakProperty`), null when the index sets
   none: a selected excerpt column never reaches the provider. (Task 1318
   observed `""` for a selected `[rep:excerpt]` and null for
   `[rep:excerpt(text)]` from a Lucene index whose properties are not
   `useInExcerpt`.)
2. `jcr:path` answers the row's path.
3. A name starting with `rep:excerpt` (case-sensitive `startsWith`):
   * `indexExcerptValue` is the row's value of a selected `rep:excerpt`
     column, or null when there is no such column or its value is null;
   * if it is not null and the name is exactly `rep:excerpt` or exactly
     `rep:excerpt(.)`, the answer is `getExcerpt(indexExcerptValue)` (§5);
   * otherwise the answer is `getFallbackExcerpt(name, indexExcerptValue)`:
     `ex = getExcerpt(path, name, query, true)` (§3); if `ex` is not null
     and longer than 24 units, `ex`; else, if `indexExcerptValue` is not
     null, `getExcerpt(indexExcerptValue)`; else the row's path.
     24 units is `<div><span></span></div>`, so an empty text falls back.
4. Anything else: `IllegalArgumentException("Column not found: " + name)`.

## 3. `getExcerpt(path, column, query, highlight)`

`highlight` is always `true` (its only caller is `getFallbackExcerpt`).

1. A null path, or a tree (`query.getTree(path)`, the session's view) that
   is null or does not exist: **null**, before the column name is read.
2. The property: `extractExcerptProperty(column)`:
   * `rep:excerpt(.)` compared with `equalsIgnoreCase`: null (every
     property);
   * otherwise `column.substring(column.indexOf("(") + 1,
     column.indexOf(")"))`, with `-1` for an absent character. A reversed
     range throws `StringIndexOutOfBoundsException` with the JDK 21 text
     `Range [<begin>, <end>) out of bounds for length <length>`. So the
     bare `rep:excerpt` throws `Range [0, -1) out of bounds for length 11`;
     `rep:excerptX(a)b)` gives `a`; `rep:excerpt(a(b))` gives `a(b`;
     `rep:excerpt()` gives `""`; `rep:excerpt( . )` gives ` . `.
3. A property containing `/` is a relative path: for each element of
   `PathUtils.elements(PathUtils.getParentPath(p))` the tree moves to that
   child if `hasChild`, else the answer is **null**; the property becomes
   `PathUtils.getName(p)`. With assertions off (the image), `getParentPath`
   is the text before the last `/` (`/` when that is the first character,
   the path itself for `""` and `/`), `getName` the text after it (`""` for
   `""` and `/`), and `elements` splits at every `/` after a leading one,
   keeping empty elements between two slashes and none after a final slash:
   `c//t` reads `t` of `c`; `c//d/t` looks for a child named `""` and
   answers null; `/t` reads `t` of the node itself; `c/` reads a property
   named `""`, which never matches.
4. The text: for each property of the tree in its property order
   (`Tree.getProperties()`; hidden properties are not visible) whose type
   tag is STRING (single or multi-valued) and, when a property was named,
   whose name `equalsIgnoreCase` it: a `" "` before every property but the
   first taken, then **all its values concatenated with no separator**.
   NAME, PATH, DATE and other types are skipped. `String.equalsIgnoreCase`
   compares code points: equal, equal after `Character.toUpperCase`, or
   equal after `toLowerCase(toUpperCase(…))` (Deseret `𐐀`/`𐐨`, `K`/`k`,
   `İ`/`i`, `ſ`/`S` all fold, §6).
5. The search texts (§4), then `highlight(text, tokens)` (§5). The
   `noHighlight` branch, which cuts the text at the last space before
   unit 150 and appends ` ...`, is unreachable: `highlight` is always true
   and the token set is never null. **No fragment is selected: the whole
   text is returned** (this corrects QL §12.8's "cut to fragments of 150
   units").

## 4. Search texts and tokens

`extractFulltext(query)`: for a `QueryImpl`, from its constraint after
`init` (simplified; none without `WHERE`); any other `Query`, the empty
set. Recursively:

* a `FullTextSearchImpl` (also `NotFullTextSearchImpl`, its subclass)
  whose expression is a `LiteralImpl` adds the literal's
  `getValue(Type.STRING)`; a bind variable adds nothing;
* `AndImpl` and `OrImpl` recurse into their children;
* nothing else, `NotImpl` included, contributes.

`tokenize`: each text is read by code point. A space outside quotes ends
the current token; inside quotes it is kept. `"` or `'` opens a quote, and
either closes it (ending the token). Every other code point, `*` and `-`
included, is appended. Non-empty tokens are kept, as a set (order and
repeats are irrelevant: §5 marks a union). `"hello world" foo` gives
`hello world` and `foo`; `'hello world` gives `hello world`; `fox *` gives
`fox` and `*`; tabs do not split.

## 5. Highlighting

`highlight(text, tokens)`:

1. `escaped = Text.encodeIllegalXMLCharacters(text)`: `<` `>` `&` `"` `'`
   become `&lt;` `&gt;` `&amp;` `&quot;` `&apos;`, unit by unit.
2. Every token marks units of `escaped` in one bit set:
   * a token `*` alone marks nothing; a token ending in `*` is a prefix
     token: the `*` is dropped and `like` is set;
   * from `index = 0`, while `index < escaped.length()`: find the token
     from `index`; none ends the token. By default the search is
     `Pattern.compile(Pattern.quote(token), CASE_INSENSITIVE)` and
     `find(index)`; without `UNICODE_CASE` **only ASCII letters fold**
     (`Ä` does not find `ä`, `k` does not find `K` U+212A, `ß` does not
     find `ss`, Deseret does not fold; §6). With
     `-Doak.query.caseSensitiveHighlight=true` (unset in the image) it is
     `escaped.indexOf(token, index)`;
   * `end = start + token.length()`; for a prefix token, `end` advances one
     unit at a time while `codePointAt(end)` is a letter or digit;
   * the match counts if it starts at 0 or after a delimiter
     (`!Character.isLetterOrDigit(codePointAt(start - 1))`) and ends at the
     end or before one (`codePointAt(end)`); then `[start, end)` is marked.
     Either way the search resumes at `end`.
3. The output is `<div><span>`, then each unit of `escaped`, with
   `<strong>` before the first unit of each marked run and `</strong>`
   after its last, then `</span></div>`.

Consequences, all observed (§6):

* The search runs over the **escaped** text: `amp` marks the middle of
  `&amp;` (`&<strong>amp</strong>;`), and `<` matches nothing.
* `alpha` marks `alpha-beta`'s `alpha` but not `alphas`; `a` marks `a` in
  `a_b` (`_` is not a letter or digit) but not in `a1`; `caf` does not mark
  `café`; `x` marks `x` before a combining accent (U+0301 is not a letter).
* `codePointAt` at a low surrogate returns the surrogate itself, a
  delimiter: `fox` after `𝐀` (U+1D400, a letter) is marked, and a prefix
  token stops inside a pair, so `a*` on `ab𝐀` marks `ab` and the high
  surrogate: `<strong>ab\uD835</strong>\uDC00`. froe keeps both unpaired
  halves in the value (`JavaText`), and `froe query` prints each as `?`,
  as the image's UTF-8 encoder writes it
  (`tests/fixtures/clean-room/q13-utf8-lone-surrogates/`).
* A token is a literal: `a.b` does not match `axb`; `\E` inside a token is
  quoted correctly.

## 6. The probe

Oak's own methods, called by reflection in the pinned image's JVM
(`java -cp <oak-core, oak-api, oak-commons, oak-core-spi, oak-query-spi,
oak-store-spi, oak-shaded-guava, oak-jackrabbit-api, jackrabbit-jcr-commons,
jcr-wrapper> ExcerptProbe.java`, the jars taken from the image's
`artifacts/` tree): `highlight(StringBuilder, Set<String>)` (`hl`),
`extractExcerptProperty(String)` (`prop`), `getExcerpt(PropertyValue)` over
`PropertyValues.newString` (`idx`), and `String.equalsIgnoreCase` (`eic`).
Its 82 rows are committed verbatim as `PROBE` in the tests of
`excerpt.rs` and all pass. A selection:

| Call | Input | Oak's answer |
| --- | --- | --- |
| `hl` | `fox is jumping and dancing foxtrot`, {`Fox`} | `<div><span><strong>fox</strong> is jumping and dancing foxtrot</span></div>` |
| `hl` | `fox is jumping`, {`jUmP*`} | `<div><span>fox is <strong>jumping</strong></span></div>` |
| `hl` | `10 * 10`, {`fox *`} | `<div><span>10 * 10</span></div>` |
| `hl` | `To be, or not to be. That is the question!`, {`quest*`, `b*`} | `<div><span>To <strong>be</strong>, or not to <strong>be</strong>. That is the <strong>question</strong>!</span></div>` |
| `hl` | `a & b`, {`amp`} | `<div><span>a &<strong>amp</strong>; b</span></div>` |
| `hl` | `a < b`, {`<`} | `<div><span>a &lt; b</span></div>` |
| `hl` | `ab𝐀 cd`, {`a*`} | `<div><span><strong>ab\uD835</strong>\uDC00 cd</span></div>` |
| `hl` | `𝐀fox`, {`fox`} | `<div><span>𝐀<strong>fox</strong></span></div>` |
| `hl` | `äb ÄB`, {`Äb`} | `<div><span>äb <strong>ÄB</strong></span></div>` |
| `hl` | `K k K` (U+212A first), {`k`} | `<div><span>K <strong>k</strong> <strong>K</strong></span></div>` |
| `hl` | `aaa`, {`aa`} | `<div><span>aaa</span></div>` |
| `hl` | `roof of off`, {`of*`} | `<div><span>roof <strong>of</strong> <strong>off</strong></span></div>` |
| `hl` | `hello world foo`, {`"hello world" foo`} | `<div><span><strong>hello world</strong> <strong>foo</strong></span></div>` |
| `hl` | `a**b a*`, {`a**`} | `<div><span><strong>a*</strong>*b <strong>a*</strong></span></div>` |
| `hl` | `a_b a`, {`a`} | `<div><span><strong>a</strong>_b <strong>a</strong></span></div>` |
| `hl` | `ab `, {`b*`} | `<div><span>ab </span></div>` |
| `hl` | `@ `` ` ``, {`@`} | `<div><span><strong>@</strong> `` ` ``</span></div>` |
| `prop` | `rep:excerpt` | `StringIndexOutOfBoundsException: Range [0, -1) out of bounds for length 11` |
| `prop` | `rep:excerpt)x(a` | `StringIndexOutOfBoundsException: Range [14, 11) out of bounds for length 15` |
| `prop` | `REP:EXCERPT(.)` | null |
| `idx` | `  one  ,  two  ,  three` | `<div><span>onetwothree</span></div>` |
| `idx` | `a ,b` | `<div><span>a b</span></div>` (U+00A0 is not trimmed) |
| `idx` | `<b>x</b>` | `<div><span><b>x</b></span></div>` (not escaped) |
| `eic` | `𐐀`, `𐐨` | true |

## 7. Observed through `Row.getValue`

Task 1318's node `e1` has, in property order, `html` =
`x <b>Alpha</b> & 'alphas' "q" alpha-beta ALPHA`, `kind` = `x`, `text` =
`alpha`, `html2` = `second alpha` (and its NAME `jcr:primaryType`); the
statement selects `[jcr:path]` with `CONTAINS(s.*, 'alpha')`. With
`E` = `x &lt;b&gt;<strong>Alpha</strong>&lt;/b&gt; &amp; &apos;alphas&apos; &quot;q&quot; <strong>alpha</strong>-beta <strong>ALPHA</strong>`:

| Column | Answer |
| --- | --- |
| `rep:excerpt` | throws `StringIndexOutOfBoundsException: Range [0, -1) out of bounds for length 11` |
| `rep:excerpt(.)` | `<div><span>E x <strong>alpha</strong> second <strong>alpha</strong></span></div>` |
| `rep:excerpt(text)` | `<div><span><strong>alpha</strong></span></div>` |
| `rep:excerpt(HTML)` | `<div><span>E</span></div>` |
| `rep:excerpt(nothing)` | the row's path |

Further rules of §2–§3, from the source (froe's tests
`the_fallbacks_follow_result_row_impl`): with no tree the answer is the
selected excerpt's `getExcerpt` or the path, and the bare `rep:excerpt`
does not throw; a selected `rep:excerpt` valued ` a , b ` answers
`rep:excerpt(.)` with `<div><span>ab</span></div>` but `REP:EXCERPT(.)`
with the node's text; an empty text (`rep:excerpt()`, an unknown
property) answers the selected excerpt's `getExcerpt`, else the path.

## 8. The index value's wrapping

`getExcerpt(PropertyValue value)`: `value.toString()` (its values'
string forms joined with `,`), `split(",")`, each piece `trim()`med (units
up to U+0020), the empty ones dropped, the rest concatenated **without
escaping** between `<div><span>` and `</span></div>`.
