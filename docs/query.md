# Querying a store: `froe query`

`froe query` answers a JCR-SQL2, SQL (JCR 1.0) or XPath statement over a
segment store as Oak 1.90.0 answers it for an administrative session of the
pinned `apache/sling:14` image. The goal is the same answer in every detail:
the same rows in the same order, the same columns and values (`jcr:score`,
excerpts, facets, spellcheck and suggest rows), the same `EXPLAIN` and
`MEASURE` text, and, when Oak fails, the same exception class and message.
The answer comes from the store's own indexes, chosen as Oak's planner
chooses them, and from traversal where Oak traverses.

The command is **read-only**. It takes no repository lock and creates no
repository file, so it is safe against a running instance, under the same
never-modify-in-place file protocol as the rest of froe's read path.

> **Status: proven against Oak.** `froe query` matches Oak 1.90.0 in the
> pinned `apache/sling:14` image across all five query interop phases
> (`languages` 78/78, `query_engine` 193/193, `query_lucene` 138/138,
> `query_scoring` 48/48, `auxiliary_features_match_oak` 41/41) and all 27
> phases of the full interop chain, with zero reachable `not-built` paths.

The behaviour follows three specifications under `docs/analysis/`:
[`query-languages.md`](analysis/query-languages.md) (QL: the tokenizers,
grammars, the XPath conversion, the full-text grammar, error texts),
[`query-engine.md`](analysis/query-engine.md) (QE: index selection,
traversal, ordering, joins, unions, `EXPLAIN` and `MEASURE`) and
[`query-indexes.md`](analysis/query-indexes.md) (QI: the property family,
the Lucene indexes and the Lucene 4.7.2 search and scoring beneath them).

## Usage

```console
$ froe query /path/to/segmentstore "SELECT [jcr:path] FROM [nt:unstructured] WHERE [sling:resourceType] = 'x'"
$ froe query --language xpath /path/to/segmentstore "/jcr:root/content//element(*, nt:unstructured)[@title = 'Home']"
$ froe query --language sql /path/to/segmentstore "SELECT * FROM nt:base WHERE jcr:path LIKE '/content/%'"
$ froe query --bind title=Home /path/to/segmentstore "SELECT [jcr:path] FROM [nt:base] WHERE [title] = \$title"
$ froe query --bind n=Long:5 --format json /path/to/segmentstore "SELECT [jcr:path] FROM [nt:base] WHERE [count] > \$n"
$ froe query --limit 10 --offset 20 /path/to/segmentstore "SELECT [jcr:path], [jcr:score] FROM [nt:base] WHERE CONTAINS(*, 'oak')"
$ froe query /path/to/segmentstore "EXPLAIN SELECT * FROM [nt:base] WHERE [jcr:uuid] = 'x'"
$ froe query -- /path/to/segmentstore "-statement starting with a dash"
```

```text
froe query [--language sql2|sql|xpath] [--no-literals] [--limit N] [--offset N]
           [--bind NAME=VALUE | --bind NAME=TYPE:VALUE]… [--format text|json]
           [--max-row-bytes N] [--data-store DIR] REPOSITORY STATEMENT
```

The statement is answered against the store's head.

## Languages

| `--language` | Oak's language string | What it is |
| --- | --- | --- |
| `sql2` (default) | `JCR-SQL2` | JCR 2.0 SQL (QL §3–§5) |
| `sql` | `sql` | the JCR 1.0 SQL dialect, parsed by Oak's SQL-2 parser in its SQL-1 mode (QL §6) |
| `xpath` | `xpath` | JCR XPath, converted to SQL-2 as Oak converts it, with the image's statement optimisation (QL §7) |

`--no-literals` selects the language's `-noLiterals` variant: number and
text literals are refused, as Oak refuses them, so values must come from
bind variables (QL §3.6).

`OPTION(…)` clauses (`TRAVERSAL`, `INDEX NAME`, `INDEX TAG`, `LIMIT`,
`OFFSET`, `PREFETCHES`, `PREFETCH`), `EXPLAIN`, `EXPLAIN MEASURE` and `MEASURE` are part
of the statement and are handled as Oak handles them. Full-text
constraints (`CONTAINS`, `jcr:contains`, `rep:similar`, `rep:spellcheck`,
`rep:suggest`, `rep:excerpt`, `rep:facet`, `native('lucene', …)`) are
answered from the store's Lucene indexes, or evaluated without an index
where Oak evaluates them so.

## Options

| Option | What it does |
| --- | --- |
| `--language sql2\|sql\|xpath` | The statement's language. Default `sql2`. |
| `--no-literals` | The language's `-noLiterals` variant. |
| `--limit N` | `Query.setLimit(N)`: at most `N` rows. A negative value fails as the JCR API fails it: `java.lang.IllegalArgumentException: Limit may not be negative, is: N`. Without it, the statement's own `OPTION(LIMIT …)` applies, if any. |
| `--offset N` | `Query.setOffset(N)`: skip `N` rows. A negative value: `java.lang.IllegalArgumentException: Offset may not be negative, is: N`. Without it, the statement's own `OPTION(OFFSET …)` applies, if any. |
| `--bind NAME=VALUE` | Bind `$NAME` to a `String` value. Repeatable. |
| `--bind NAME=TYPE:VALUE` | Bind `$NAME` to a value of the JCR type `TYPE`, as `ValueFactory.createValue(VALUE, TYPE)` makes it. See [Bind variables](#bind-variables). |
| `--format text\|json` | The output format. Default `text`. See [Output](#output). |
| `--max-row-bytes N` | Stop with exit code 1 before printing a result row larger than `N` encoded bytes. The header and trailing newline do not count. By default there is no size limit. |
| `--data-store DIR` | The FileDataStore directory holding binaries the store references by identifier: index files a Lucene index keeps there, and binary values of a result column. |

The global `-s`/`--silent` and `--progress` flags are accepted, but there is
nothing for them to change: `froe query` reports no progress (see
[Standard error](#standard-error)).

Traversal reads child names in storage order as the cursor advances. A
simple `--limit 1` over direct children reads the first visible child and
looks ahead to the next visible child, skipping hidden entries along the
way. Filters, offsets and sorting can require more reads. Hidden entries
and lookahead count toward the traversal read limit.

### Bind variables

`froe query` plays the JCR caller: it calls `setLimit`, then `setOffset`,
then `ValueFactory.createValue` for every `--bind`, in order, then
`bindValue` for each, in the same order, and only then `execute`. A
failure in any of these is reported exactly as a Java caller would see it.
Every value is created before the first is bound, as a caller that
gathers its values first does (the image probes bind this way), so a
`--bind` whose value is malformed fails before a later `bindValue` could
reject a name.

`TYPE` is a JCR `PropertyType` name, matched exactly: `String`, `Binary`,
`Long`, `Double`, `Date`, `Boolean`, `Name`, `Path`, `Reference`,
`WeakReference`, `URI`, `Decimal`. Text before the first `:` that is not one
of these names is part of a `String` value, so `--bind t=10:30` binds the
string `10:30`; `String:` makes any text a `String`, so `--bind
t=String:Long:5` binds the string `Long:5`.

| Type | How the text becomes a value | Failure |
| --- | --- | --- |
| `Long` | `Long.parseLong` | `javax.jcr.ValueFormatException: Invalid value TEXT for type Long` |
| `Double` | `Double.parseDouble` | `… Invalid value TEXT for type Double` |
| `Decimal` | `new BigDecimal(TEXT)` | `… Invalid value TEXT for type Decimal` |
| `Boolean` | `Boolean.parseBoolean`: `true` in any case is true, anything else false | none |
| `Date` | checked with Jackrabbit's `ISO8601.parse`, kept as written | `javax.jcr.ValueFormatException: Invalid date TEXT` |
| `Binary` | a `StringBasedBlob` over the text (its UTF-8 bytes; a native query reads the text itself) | none |
| `String` | as written | none |
| `Name` | an expanded `{uri}local` name mapped to its prefix through the store's namespace registry, then checked as a JCR name | `… Invalid name: TEXT` |
| `Path` | `[identifier]` kept as written; anything else mapped as a name is, `.`, `..` and `[1]` normalised, then checked as a JCR path | `… Invalid path: TEXT` |
| `Reference` | checked as `UUID.fromString` accepts it, kept as written | `… Invalid reference value TEXT` |
| `WeakReference` | the same | `… Invalid weak reference value TEXT` |
| `URI` | checked as `new java.net.URI(TEXT)` parses it, kept as written | `… Invalid value TEXT for type URI` |

A bind name the statement does not use fails as `bindValue` fails it
(`java.lang.IllegalArgumentException: Variable name … is not a valid variable in this query`).
A variable the statement uses but no `--bind` sets fails as Oak fails it:
with no `--bind` at all, `javax.jcr.query.InvalidQueryException:
java.lang.IllegalArgumentException: Bind variable value not set: …`; once
any `--bind` is given, the first `bindValue` has registered every
variable with no value, and `execute` throws
`java.lang.NullPointerException: Cannot invoke "javax.jcr.Value.getType()" because "value" is null`.

A `--bind` argument without `=` or without a name is a command-line error
(exit code 2), not a Java exception.

## Output

Standard output carries the result and nothing else: one line of column
names, then one line per row. What a row holds is what a JCR caller printing
`QueryResult.getColumnNames()` and then each row's `Row.getValues()` sees
(QL §12.9):

* every column, in Oak's column order, including `jcr:path`, `jcr:score`
  and any `rep:excerpt(…)`, `rep:facet(…)`, `rep:spellcheck()` and
  `rep:suggest()` column the statement selects;
* a multi-valued property joined with a single space into one `String`, as
  `Row.getValues()` joins it;
* every other value with its own type;
* a missing value as a null.

For `EXPLAIN`, Oak's `getColumnNames()` names the *explained* query's
columns, while each row's values are the plan and the statement. froe prints
exactly that, so the header and the values do not pair up, as they do not
for a Java caller either.

Rows are streamed as the engine produces them. A statement Oak fails while
iterating (the read limit of 100,000 nodes, the in-memory limit of 500,000)
has its earlier rows printed, followed by the exception on standard error,
because Oak returns those rows before raising it.

The CLI reads binary values in chunks and stages one row at a time. If a
value cannot be read, stdout contains only the header and earlier rows.
Rows over 64 KiB spill to an anonymous file in the system temporary
directory. It holds the entire encoded row and closes after that row.
Allow enough temporary space for the largest row, including escaping or
base64 expansion. On systems with a memory-backed temporary directory,
choose a disk-backed directory with `TMPDIR` on Unix or set
`--max-row-bytes` to bound the space each row can use.

These bounds apply to output. The engine can still materialize binary
values used in comparisons and conversions while evaluating the query.

### Text (`--format text`)

Tab-separated. Each value is printed as `Value.getString()` returns it:
`Long` in decimal, `Double` as `Double.toString` prints it (`1.0E-4`, `NaN`,
`Infinity`), `Decimal` as `BigDecimal.toString`, `Boolean` as `true` or
`false`, `Date` as stored, names and paths in their JCR form, and a `Binary`
decoded as UTF-8 with U+FFFD for invalid bytes. An external binary raises
Oak's `IllegalStateException` when read as text, even with `--data-store`.
This also applies to binary arrays in either format, since JCR joins
their elements as strings.

Each field, the column names included, is escaped so that it never spans a
separator or a line and never drives a terminal:

| Character | Printed as |
| --- | --- |
| `\` | `\\` |
| tab | `\t` |
| line feed | `\n` |
| carriage return | `\r` |
| any other control character, and the Unicode bidirectional formatting characters U+061C, U+200E, U+200F, U+202A–U+202E, U+2066–U+2069 | `\uXXXX` (four upper-case hex digits) |

A null is printed as `\N`. A string whose text is `\N` is printed as `\\N`,
so the two stay distinct. An empty multi-valued property is an empty field.

```text
jcr:path	jcr:score	title
/content/a	0.7071067690849304	Home
/content/b	0.5	\N
```

### JSON (`--format json`)

One JSON object per line: first `{"columns":[…]}`, then one
`{"values":[…]}` per row. Each value is `null` or
`{"type":<JCR type name>,"value":…}`:

| Type | `value` |
| --- | --- |
| `Long` | a JSON number |
| `Double` | a JSON number in `Double.toString` form (`1.0E-4`); `NaN`, `Infinity` and `-Infinity` as strings |
| `Boolean` | `true` or `false` |
| `Binary` | `{"base64":"…"}`, the content in RFC 4648 base64 with padding |
| `String`, `Date`, `Name`, `Path`, `Reference`, `WeakReference`, `URI`, `Decimal` | a JSON string, the value's `getString()` text (a `Decimal` keeps its scale: `"1.50"`) |
| a multi-valued property | `{"type":"String","value":"a b"}`, the joined string `Row.getValues()` returns |

Strings escape `"`, `\`, line feed, carriage return and tab as JSON does,
and every other control or bidirectional formatting character as
`\uxxxx`.

```json
{"columns":["jcr:path","count","title"]}
{"values":[{"type":"String","value":"/content/a"},{"type":"Long","value":3},null]}
```

## Standard error

Standard error carries failures and one possible warning. If the reader
skips newer journal entries, it warns which [older head](cli-output.md#older-journal-heads)
the query uses before reporting any query exception. A successful query
at the newest journal entry leaves standard error empty.

**No progress is reported.** This departs from the
[output contract](cli-output.md), under which every command reports the
archive scan behind it. Standard error is where the JCR caller's exception
goes, and a comparison against Oak reads it as one exception line, so
`froe query` keeps it free of progress messages.

An Oak exception is printed as the JCR caller would print it,
`<class>: <message>` (QL §1.3), with the mapping the JCR layer applies: a
`ParseException` or `IllegalArgumentException` raised before the rows reaches
the caller wrapped in `javax.jcr.query.InvalidQueryException`, whose message
is the wrapped exception's own `toString()`. For example:

```console
$ froe query /path/to/segmentstore "select * fro"
javax.jcr.query.InvalidQueryException: java.text.ParseException: Query: select * fr(*)o; expected: FROM
```

Exceptions raised while iterating, such as the read limit's
`RuntimeNodeTraversalException`, are printed unwrapped, under the class Oak
throws.

A refusal is printed as `<rule>: <message>`, for example
`R-query-stack-depth: …`. froe's own failures (a store that cannot be
opened, an output that cannot be written) are printed as `froe: <message>`.

The exception text is printed as the caller's `toString()`, so its line
breaks and tabs are kept (a statement quoted in a message keeps its own). Every other
control character, and every Unicode bidirectional formatting character, is
escaped as `\uXXXX`, because a statement echoed back in an error message
could otherwise drive the terminal.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Answered: every row was printed. A reader that closes standard output early (`froe query … \| head`) ends the command quietly, as for every froe command. |
| 1 | froe could not read the store, stage or print a row, or fit it within `--max-row-bytes`. |
| 2 | The command line is wrong: an unknown option or language, a malformed `--bind`. |
| 3 | Oak, or the JCR caller, raised an exception. It is on standard error, after any rows already printed. |
| 4 | froe refuses to answer: `R-query-stack-depth`, `R-query-external-blob`, `R-query-file-persistence`, or `R-query-store-unreadable`. |

## What is assumed about the JVM

Oak's answer is a function of the store and of the JDK, not of the running
JVM, with the exceptions below. froe answers as the image's JVM answers when
it is **restarted on the store** with its defaults (QE §13, QI §7, QL §16):

* **Administrative session, no namespace remappings.** Every row is
  visible; names and paths are in their stored JCR form. No option selects
  another principal.
* **Indexes as persisted.** No near-real-time or hybrid in-memory Lucene
  documents, no bad-index marks, no searcher swapped mid-query. An
  asynchronous index answers with what its last indexing cycle persisted,
  so on a store whose async lane has not caught up, Oak's running instance
  and froe can differ, as they would after a restart.
* **Settings at their defaults.** Every `FT_OAK-*` feature toggle off,
  every `oak.*` system property at its default: a read limit of 100,000 and
  an in-memory limit of 500,000 nodes, traversal warned about rather than
  failed, a `BooleanQuery` clause limit of 1024. Changes made through JMX,
  the `FeatureToggle` service or `-D` flags are invisible in the store and
  are not assumed.
* **The query validator's patterns as the store holds them now.** Oak loads
  `/oak:index/queryValidator` once, when the repository starts.
* **The image's default locale and time zone.** They affect lower-casing
  (`LOWER`, `UPPER`, wildcard, fuzzy and range terms) and the parsing of
  dates in native queries. froe assumes what the pinned image's JVM
  reports: locale **`en_US`** (`user.language=en`, `user.country=US`, from
  the image's `LANG`/`LC_ALL=en_US.UTF-8`) and time zone **`Etc/UTC`**
  (offset 0, no daylight saving, from `/etc/timezone`; `TZ` is unset).
  Neither the launch script nor any feature file overrides them. A JVM
  started with another locale, a Turkish one above all, or another zone
  can answer differently.
* **The JDK's arithmetic and texts.** Java hash orders, `float` and `double`
  scoring, `Math.log` and `Math.pow`, and the JDK's exception texts are
  reproduced as the image's JDK produces them.

## Deviations

One place where froe's answer deliberately differs from Oak's, because
Oak's depends on its running JVM rather than the store:

* **No three-minute stop.** Oak abandons a Lucene search that has run for
  three minutes (`oak.lucene.loadDocsStop`). froe never abandons one
  (QE §13.5).

## Refusals

Every input is answered, except these, refused by name with exit code 4,
because Oak's own outcome would depend on its JVM, or on data the store
does not hold, rather than on the store:

* **`R-query-stack-depth`**: a statement, full-text expression or Lucene
  query nested past a fixed depth below the image JVM's observed overflow.
  Oak's answer there is a `StackOverflowError` at a depth set by the thread
  stack's size.
* **`R-query-external-blob`**: index files or values held in an S3 or Azure
  blob store. A FileDataStore is read through `--data-store`; a record that
  is not in the named directory, or no `--data-store` at all, is refused,
  because an S3 or Azure identifier looks the same.
* **`R-query-file-persistence`**: a Lucene definition without `:data` whose
  `persistence = file` names a `path`. Oak opens that path from its own file
  system, which the store does not hold.
* **`R-query-store-unreadable`**: a store record froe cannot decode, which
  no store Oak wrote holds, or a node-record cycle below an index node,
  where Oak loops. A record in a segment no archive holds is not refused:
  it fails as Oak's own read fails, with
  `org.apache.jackrabbit.oak.segment.SegmentNotFoundException: Segment <id> not found`
  (exit code 3).

A query never writes, so nothing is ever left half-done by a refusal: rows
before it, if any, are on standard output, and the refusal is on standard
error.

An index file missing from the `--data-store` directory is not refused:
Oak's read fails while planning, the index is marked bad for the query,
and the next index or traversal answers, as froe does.

## Out of scope

* Writing anything. `froe query` takes no lock and creates no file.
* Non-administrative sessions and session-local namespace mappings.
* `QueryResult.getSize()` (the JCR count) and the JCR-JQOM object model.
* Elasticsearch indexes (the image has none).
* Oak instances configured differently from the pinned image.
