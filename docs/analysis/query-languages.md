# Query languages: JCR-SQL2, SQL (JCR 1.0), XPath and the full-text grammar

Behaviour-exact specification of how Oak 1.90.0 turns a query string into a
query, what that query looks like after Oak has normalised it, which rows and
columns it returns, and what Oak throws when it refuses — written so that a
read-only `froe query REPO 'SELECT …'` / `froe query --xpath REPO '…'` can
answer, for an admin session, exactly what Oak answers inside the pinned
`apache/sling:14` image.

This document covers the *language* half of the query engine: tokenizers,
grammars, the XPath→SQL-2 rewrite, the full-text expression grammar, the
abstract syntax tree (AST) and its normalisation, OR→UNION rewriting, result
columns and rows, `EXPLAIN`/`MEASURE` output, limits, settings and exception
texts. How an index is *chosen* for a selector (`QueryImpl.getBestSelectorExecutionPlan`,
the cost model, each index's `getPlans`/`getPlanDescription`) and how an index
cursor *reads* its rows are the planning/index half; they are referenced here
where the language half hands over to them (§10.5, §12.6) and not specified.

Abbreviation used by other documents: **QL §n**.

## Sources and revisions

Oak Java is cited as `<module>` and a path below
`src/main/java/org/apache/jackrabbit/oak/`. The revision read is the one
[`README.md`](README.md) pins, commit `4984c4cf26a7ca58ae9ce12c63190b7f492bda78`.
The consumer build is Oak 1.90.0 (tag `jackrabbit-oak-1.90.0`); **every cited
file was read at the tag** (extracted with `git show jackrabbit-oak-1.90.0:<path>`),
and where trunk differs the 1.90.0 behaviour is the one specified.

| File | Differs between 1.90.0 and trunk in what this document specifies? |
| --- | --- |
| `oak-core` `query/QueryEngineSettings.java` | **yes** — 1.90.0 has the toggles `FT_OAK-10490` (prefetch), `FT_OAK-10532` (improved IS NULL cost), `FT_OAK-11214` (IN restrictions for functions), `FT_OAK-11949` (sort union by score, *off* unless toggled), `FT_OAK-12007` (optimise XPath union). Trunk renamed/inverted several (`FT_OAK-12051` legacy union mode, `FT_OAK-12170`, `FT_OAK-12057`). §2 specifies 1.90.0 |
| `oak-core` `query/QueryImpl.java`, `query/UnionQueryImpl.java` | **yes** — trunk sorts unions by score by default and ignores `LIMIT` in index selection; 1.90.0 concatenates unions (§12.4) and caps index entry counts by `offset+limit` (planning half) |
| `oak-query-spi` `spi/query/QueryLimits.java` | **yes** — trunk deprecates `getImprovedIsNullCost`/`getOptimizeInRestrictionsForFunctions` (always `true`); 1.90.0 still honours them (§2.2) |
| `oak-core` `query/SQL2Parser.java` | trunk only adds a diagnostic `LOG.warn` in `parseSelector`; grammar identical |
| `oak-core` `query/ast/ColumnImpl.java`, `FacetColumnImpl.java`, `LowerCaseImpl.java`, `UpperCaseImpl.java`, `NodeNameImpl.java`, `NodeLocalNameImpl.java`, `PathImpl.java` | trunk-only cosmetic or facet changes; nothing specified here differs |
| `oak-core` `query/xpath/*.java`, `query/ast/` (all other files), `query/ResultImpl.java`, `ResultRowImpl.java`, `FilterIterators.java`, `QueryEngineImpl.java`, `QueryOptions.java`, `QueryValidator.java`, `ValueConverter.java`, `SimpleExcerptProvider.java`, `NodeStateNodeTypeInfoProvider.java`; `oak-query-spi` `spi/query/fulltext/*.java`; `oak-jcr` `jcr/query/*.java`; `oak-store-spi` `plugins/memory/PropertyStateValue.java`, `PropertyValues.java`, `plugins/value/Conversions.java`; `oak-commons` `commons/collections/IteratorUtils.java` | identical |

Also read: `jackrabbit-jcr-commons` 2.22.3 (the jar in the image,
`artifacts/org/apache/jackrabbit/jackrabbit-jcr-commons/2.22.3/`; source at tag
`jackrabbit-2.22.3`) for `org/apache/jackrabbit/util/ISO9075.java`; the Sling
side from the pinned image (`org.apache.sling.starter-14-oak_tar.slingosgifeature`,
`…-oak_base…`, `…-boot…`, `…-docker…`, `bin/launch.sh`) and
`org.apache.sling.jcr.oak.server` 1.4.4
(`internal/OakSlingRepositoryManager.java`,
`internal/OakSlingRepositoryManagerConfiguration.java`).

Oak's own test vectors are the best cross-check of this document and are
cited by file: `oak-core/src/test/resources/org/apache/jackrabbit/oak/query/`
`xpath.txt` (203 `xpath2sql` conversions plus executed queries), `sql2.txt`,
`sql1.txt`, `sql2_explain.txt`, `sql2_measure.txt`, `sql2_index.txt`,
`sql2-fulltext.txt`, and `oak-core/src/test/java/…/query/SQL2OptimiseQueryTest.java`.
The `xpath2sql` expectations there are *formatted* by
`AbstractQueryTest.formatSQL` (newlines inserted before ` from `, ` where `,
` and `, ` or `, ` union select `, ` inner join `, ` on `, ` order by `, and
every `/* … */` comment shortened to `/* xpath ... */`); the converter itself
emits a single line (§7.9). Their `invalid:` lines replace `\n` with a space
(`AbstractQueryTest`, `e.getMessage().replace('\n', ' ')`).

Builds on, and does not repeat:

* [`node-layer.md`](node-layer.md) — node and property records, property
  types and their storage (**NL**);
* [`index-definitions.md`](index-definitions.md),
  [`index-property-storage.md`](index-property-storage.md),
  [`index-lucene-storage.md`](index-lucene-storage.md) — what the indexes
  hold;
* [`write-session-semantics.md`](write-session-semantics.md) — node types in
  `/jcr:system/jcr:nodeTypes`, name/path mapping;
* [`lucene-oak-analysis.md`](lucene-oak-analysis.md) §8.4 — Jackrabbit's
  `ISO8601` rules (date literals, date comparison).

---

## 1. Pipeline: from a string to rows

### 1.1 Languages

`oak-core` `query/QueryEngineImpl.java` (`SQL2`, `SQL`, `XPATH`, `JQOM`,
`NO_LITERALS`, `SUPPORTED_LANGUAGES`):

| Language string (case-sensitive) | Treatment |
| --- | --- |
| `JCR-SQL2` | `SQL2Parser.parse` |
| `JCR-JQOM` | identical to `JCR-SQL2` (the QOM is rendered to SQL-2 text by `oak-jcr` first) |
| `sql` | `SQL2Parser` with `setSupportSQL1(true)` — the JCR 1.0 dialect (§6) |
| `xpath` | `XPathToSQL2Converter.convert`, then `SQL2Parser` on the result with `setIncludeSelectorNameInWildcardColumns(false)` (§7) |
| any of the above + `-noLiterals` | suffix stripped; `setAllowNumberLiterals(false)` and `setAllowTextLiterals(false)` (§3.6) |

`oak-jcr` `jcr/query/QueryManagerImpl.createQuery` refuses any other string
with `InvalidQueryException("The specified language is not supported: " + language)`;
`QueryEngineImpl.parseQuery` would throw
`ParseException("Unsupported language: " + language, 0)`.

### 1.2 Steps

`QueryEngineImpl.parseQuery(statement, language, context, mappings)` then
`QueryEngineImpl.executeQuery`:

1. **Length limits** (`QueryEngineSettings.getQueryLengthErrorLimit`, system
   property `oak.query.length.error.limit`, default `100 * 1024 * 1024`): if
   `statement.length()` (UTF-16 units) exceeds it,
   `ParseException("Query length " + len + " is larger than max supported query length: " + limit, 0)`.
   Above `oak.query.length.warn.limit` (default `1024 * 1024`) only a warning
   is logged.
2. **Validator**: `settings.getQueryValidator().checkStatement(statement)` (§13.3).
3. **Parse** without initialising (`parser.parse(sql, false)`).
4. **Alternative**: if `settings.isSql2Optimisation()` (system property
   `oak.query.sql2optimisation`, default `true`) and the statement is not
   internal (does not contain `QueryEngine.INTERNAL_SQL2_QUERY`), build the
   OR→UNION alternative `q.buildAlternativeQuery()` (§10.4); keep it if it is
   a different object.
5. **Init** every query (`Query.init`, §10.1). Any exception `e` becomes
   `ParseException(query.getStatement() + ": " + e.getMessage(), 0)` with `e`
   as cause.
6. **Limit/offset** (`QueryEngineImpl.getValue`): if the caller gave none
   (the JCR API passes `Optional.empty()` unless `Query.setLimit`/`setOffset`
   were called), the first query whose own limit (offset) is present wins —
   that is the `OPTION(LIMIT …)`/`OPTION(OFFSET …)` of the statement —
   otherwise `Long.MAX_VALUE` (`0`). A negative caller value:
   `IllegalArgumentException("Value may not be negative, is: " + v)`. The
   result is set on **every** query (`q.setLimit`, `q.setOffset`), the bind
   values are bound (`q.bindValue`), `setTraversalEnabled(true)`.
7. **Prepare and select** (`prepareAndSelect`): one query → `prepare()` then
   `verifyNotPotentiallySlow()`. Two queries → both prepared; each one's
   `getEstimatedCost()`, replaced by `+∞` if
   `containsUnfilteredFullTextCondition()` (§10.4.4); the first query with
   the strictly lowest cost wins (`cost < bestCost`, so ties keep the
   original). `QuerySelectionMode` is `CHEAPEST` (no setter is reachable in
   the Sling wiring). `verifyNotPotentiallySlow()` is called on the winner
   only if **both** were potentially slow.
8. **Execute**: `query.executeQuery()` → `ResultImpl`; rows are produced
   lazily by `Query.getRows()` (§12).

### 1.3 The JCR layer

`oak-jcr` `jcr/query/QueryImpl.execute` → `QueryManagerImpl.executeQuery`,
which converts the bind map (`PropertyValues.create(PropertyStates.createProperty("", value))`)
and calls `QueryEngine.executeQuery(statement, language, limit, offset, bindMap, sessionLocalMappings)`.
Exceptions thrown **while executing** (steps 1–8) are mapped:

| Thrown by Oak | Reaches the JCR caller as |
| --- | --- |
| `java.text.ParseException e` | `InvalidQueryException(e)` — message `"java.text.ParseException: " + e.getMessage()` (`Throwable(Throwable)` uses `cause.toString()`) |
| `IllegalArgumentException e` (incl. `NumberFormatException`) | `InvalidQueryException(e)` — message `e.getClass().getName() + ": " + e.getMessage()` |
| anything else (`UnsupportedOperationException`, `IllegalStateException`, `StringIndexOutOfBoundsException`, …) | propagates unchanged |

Exceptions thrown **while iterating** (`QueryResult.getRows()` fetches the
first row eagerly, `QueryResultImpl.getRows`, and `RowIteratorAdapter`
prefetches more for the size, `PrefetchIterator`) propagate unchanged —
including `RuntimeNodeTraversalException` (§13.1). `Row.getValue`/`getPath`
wrap an `IllegalArgumentException` as `RepositoryException(e)` (message
`"java.lang.IllegalArgumentException: " + msg`).

`QueryImpl.bindValue(name, value)` for a name the statement does not use:
`IllegalArgumentException("Variable name " + varName + " is not a valid variable in this query")`.
`QueryImpl.setLimit`/`setOffset` negative:
`IllegalArgumentException("Limit may not be negative, is: " + n)` /
`("Offset may not be negative, is: " + n)`.

Which `IllegalArgumentException` subclasses reach this mapping is settled
against the image (task 1318, `crates/froe-cli/tests/interop/query/oracle.rs` `exception_texts`):
`IllegalArgumentException` itself and `NumberFormatException` are
thrown on the statement paths, and so is the `PatternSyntaxException` of a
property index's `valuePattern` while planning (task 1375,
`crates/froe/tests/fixtures/query-review-1375/`: `javax.jcr.query.InvalidQueryException:
java.util.regex.PatternSyntaxException: Unclosed character class near index 0`…);
the query validator's start-up `PatternSyntaxException` is thrown outside
`executeQuery` and is not wrapped. All of these are wrapped, with the cause chained, at
the **execute** stage — `CAST('x' AS LONG)` and `AS DOUBLE` give
`javax.jcr.query.InvalidQueryException: java.lang.NumberFormatException: For input string: "x"`,
`AS DECIMAL` the `BigDecimal` text
`Character x is neither a decimal digit number, decimal point, nor "e" notation exponential mark.`,
`AS DATE` `java.lang.IllegalArgumentException: Not a date string: x`, and
`OPTION(TRAVERSAL foo)` (SQL-2 and XPath alike)
`java.lang.IllegalArgumentException: No enum constant org.apache.jackrabbit.oak.query.QueryOptions.Traversal.FOO`.
Native Lucene query syntax errors never get here: the cursor swallows them
and answers no rows.

Also observed by the probe (task 1315): a statement's `ParseException`
surfaces from `execute()`, never from `createQuery` (which only records the
statement), so the probe's stage for every syntax error is **execute**.

For froe the JCR caller is the CLI; §14 fixes which of these texts froe
prints.

---

## 2. Settings under the pinned Sling wiring

### 2.1 Where the settings come from

`org.apache.sling.jcr.oak.server` `OakSlingRepositoryManager.acquireRepository`
builds `new Oak(nodeStore).withAsyncIndexing("async", 5)` and
`new Jcr(oak, false).with(whiteboard)…withFastQueryResultSize(configuration.oak_query_fastResultSize())`
(`OakSlingRepositoryManagerConfiguration.oak_query_fastResultSize() default true`).
It never calls `Oak.with(QueryLimits)`. `QueryEngineSettingsService` is
`configurationPolicy = REQUIRE` and the image ships no configuration for it
(no `QueryEngine*` PID in any `org.apache.sling.starter-14-*.slingosgifeature`),
so it never activates. No `oak.*` system property is set by
`bin/launch.sh`, the `docker` feature, or the `framework-properties` (which
only set `localIndexDir`). Therefore every setting is the
`QueryEngineSettings` field default, and `Oak.with(Whiteboard)` registers the
five feature toggles (`newFeature(name, whiteboard)`), each a fresh
`AtomicBoolean` that is **false** until someone flips it through the
`FeatureToggle` service (`oak-core-spi` `spi/toggle/Feature.java`).

### 2.2 Effective values

| Setting | Source | Value in the image | Effect specified in |
| --- | --- | --- | --- |
| `limitReads` | `DEFAULT_QUERY_LIMIT_READS = Long.getLong("oak.queryLimitReads", 100000)` | 100 000 | §13.1 |
| `limitInMemory` | `DEFAULT_QUERY_LIMIT_IN_MEMORY = Long.getLong("oak.queryLimitInMemory", 500000)` | 500 000 | §13.1 |
| `failTraversal` | `Boolean.getBoolean("oak.queryFailTraversal")` | false (WARN) | §13.2 |
| `fullTextComparisonWithoutIndex` | `Boolean.getBoolean("oak.queryFullTextComparisonWithoutIndex")` | false | §8.6 |
| `sql2Optimisation` | `oak.query.sql2optimisation`, default `"true"` | true | §10.4 |
| `SQL2_OPTIMIZATION_2` | `oak.query.sql2optimisation2`, default `"true"` | true | §10.4.2 |
| `prefetchCount` | `Integer.getInteger("oak.prefetchCount", -1)`; `getPrefetchCount()` maps `-1` to `20` if `FT_OAK-10490` is on, else `0` | 0 (no prefetch cursor) | `SelectorImpl.executeInternal` |
| `getImprovedIsNullCost()` | `improvedIsNullCostFeature == null \|\| isEnabled()`; the feature is registered and off | **false** | planning half (`FulltextIndexPlanner`) |
| `getOptimizeInRestrictionsForFunctions()` | same pattern, `FT_OAK-11214` registered and off | **false** | §10.5 (function `IN` restrictions are *not* pushed to the filter) |
| `isSortUnionQueryByScoreEnabled()` | `FT_OAK-11949` registered and off | false (unions concatenate) | §12.4 |
| `isOptimizeXPathUnionEnabled()` | `FT_OAK-12007` registered and off | false → XPath ORs **are** split into unions | §7.8 |
| `XPathToSQL2Converter.NODETYPE_OPTIMIZATION` | `oak.xpathNodeTypeOptimization`, default `"true"` | true | §7.8.1 |
| `XPathToSQL2Converter.NODETYPE_UNION` | `oak.xpathNodeTypeUnion`, default `"true"` | true | §7.8.2 |
| `Statement.MAX_UNION` / `QueryImpl.MAX_UNION` | `oak.xpathMaxUnion` / `oak.sql2MaxUnion`, default 1000 | 1000 | §7.8.3, §10.4 |
| `Statement.KEEP_UNION_ORDER` | `Boolean.getBoolean("oak.xpath.keepUnionOrder")` | false | §7.8.4 |
| `PropertyInexistenceImpl.USE_OLD_INEXISTENCE_CHECK` | `Boolean.getBoolean("oak.useOldInexistenceCheck")` | false | §11.4 |
| `SimpleExcerptProvider.CASE_SENSITIVE_HIGHLIGHT` | `Boolean.getBoolean("oak.query.caseSensitiveHighlight")` | false | §12.8 |
| `VectorQuery.INFERENCE_QUERY_CONFIG_PREFIX` | `org.apache.jackrabbit.oak.search.inference.query.prefix`, default `"?"` | `?` | §8.5 |
| `VectorQuery` compatibility mode | `Boolean.getBoolean("oak.inference.experimental.compatibility")` | false | §8.5 |
| `isInferenceEnabled` | `oak.query.InferenceEnabled` | false | not used by the language half |
| `strictPathRestriction` | field default `StrictPathRestriction.DISABLE` | DISABLE | planning half |
| `fastQuerySize` | `Jcr.withFastQueryResultSize(true)` | true | `getSize` only |
| automatic query options | `autoOptionsMappingJson = "{}"` | none | §4.10 |
| query validator patterns | `QueryValidator.init(store)` at repository start (§13.3) | from the store | §13.3 |
| query length warn/error | `oak.query.length.warn.limit` / `.error.limit` | 1 MiB / 100 MiB | §1.2 |

`Oak.with(Whiteboard)` replaces the settings object with a new
`QueryEngineSettings(statisticsProvider)` when the whiteboard offers a
`StatisticsProvider`; it copies `fullTextComparisonWithoutIndex`,
`failTraversal`, `fastQuerySize`, `limitInMemory`, `limitReads`, so the table
holds either way.

---

## 3. The SQL-2 tokenizer

`oak-core` `query/SQL2Parser.java` (`initialize`, `read`, `readString`,
`readDecimal`, `checkLiterals`, `checkRunOver`).

### 3.1 Character classes

`initialize` copies the statement into `char[] command` of length `len + 1`
with a trailing space and assigns each UTF-16 unit a type:

| Unit | Type |
| --- | --- |
| `-` `(` `)` `{` `}` `*` `,` `;` `+` `%` `?` `$` | `CHAR_SPECIAL_1` |
| `/` not followed by `*` | `CHAR_SPECIAL_1` |
| `/*` … `*/` | the whole comment is `CHAR_IGNORE` (0); an unterminated comment is a syntax error at the `/` (§5.1) |
| `!` `<` `>` `\|` `=` `:` | `CHAR_SPECIAL_2` |
| `.` | `CHAR_DECIMAL` |
| `[` … `]` | `CHAR_BRACKETED` at the `[` (and at the closing `]`); `]]` inside is an escaped `]`; unterminated → syntax error at the `[` |
| `'` … `'` | `CHAR_STRING`; unterminated → syntax error at the opening quote |
| `"` … `"` | `CHAR_QUOTED`; unterminated → syntax error at the opening quote |
| `_`, `a`–`z`, `A`–`Z` | `CHAR_NAME` |
| `0`–`9` | `CHAR_VALUE` |
| any other unit with `Character.isJavaIdentifierPart(c)` | `CHAR_NAME` |
| everything else (whitespace, `@`, `#`, `&`, `^`, `~`, `` ` ``, `\`, controls, …) | `CHAR_IGNORE` — **skipped like whitespace** |

The end position gets `CHAR_END`. Note that `isJavaIdentifierPart` is true for
letters and digits of every script, for currency symbols other than `$` (which
is matched first), for connector punctuation, and for the "ignorable" format
controls; `@` is false, so `@x` tokenizes as `x` (this is why XPath bind
variables fail, §7.6).

### 3.2 Tokens

`read()` skips `CHAR_IGNORE` units, then by the type of the first unit:

| First unit | Token | `currentTokenType` | `currentToken` |
| --- | --- | --- | --- |
| `CHAR_NAME` | the maximal run of `CHAR_NAME`/`CHAR_VALUE` units (in SQL-1 mode `:` also continues it, §6) | `IDENTIFIER` | the text |
| `CHAR_SPECIAL_2` | that unit plus the next if it is also `CHAR_SPECIAL_2` (so `<>`, `<=`, `>=`, but also `=>`, `!=`, `==`, `::`, `=<`) | `KEYWORD` | the 1–2 units |
| `CHAR_SPECIAL_1` | one unit | `PARAMETER` for `$`, `PLUS` for `+`, `MINUS` for `-`, `OPEN`/`CLOSE` for `(`/`)`, else `KEYWORD` | the unit |
| `CHAR_VALUE` | a number (§3.4) | `VALUE` | `"0"` |
| `CHAR_DECIMAL` | if the next unit is a digit, a decimal number starting at the `.`; else the keyword `.` | `VALUE` / `KEYWORD` | `.` for the keyword |
| `CHAR_BRACKETED` | `[…]`, content with `]]` → `]` | `IDENTIFIER`, `currentTokenQuoted = true` | the content |
| `CHAR_STRING` | `'…'`, content with `''` → `'` | `VALUE` (a `STRING` value), quoted | `"'"` |
| `CHAR_QUOTED` | `"…"`, content with `""` → `"` | SQL-2: `VALUE` (`STRING`), quoted; SQL-1: `IDENTIFIER` with the content as token | `"'"` / content |
| `CHAR_END` | end | `END` | `""` |

Keyword matching (`isToken`, `readIf`, `read(String)`) is
`token.equalsIgnoreCase(currentToken) && !currentTokenQuoted`: keywords and
function names are **case-insensitive**, and a bracketed or quoted token never
matches a keyword (`[SELECT]` is not `SELECT`; `sql2_measure.txt` line 28).
An identifier token (bracketed or not) followed by `(` is treated as a
function call wherever a function may appear (`[contains](*, 'x')` is
`CONTAINS`).

There is no `--` line comment: `-` is `MINUS`.

### 3.3 Strings and bracketed names

`readString(i, end)`: scans to the next `end` unit, appends; if the following
unit is `end` again, continues (doubled quote/bracket is one literal unit).
`'it''s'` is `it's`; `[a]]b]` is `a]b`. No other escape exists (`\` is an
ordinary unit inside strings).

### 3.4 Numbers

`read()` for `CHAR_VALUE` accumulates decimal digits into a `long`:

* a following `.` or `E`/`e` → `readDecimal(start, i)`;
* if the accumulated value exceeds `Integer.MAX_VALUE` → `readDecimal` (so
  `2147483648` and larger integers are **`DECIMAL`**, not `LONG`);
* otherwise the value is `PropertyValues.newLong(number)` (`LONG`).

`readDecimal(start, i)`: consumes `CHAR_DECIMAL`/`CHAR_VALUE` units, then an
optional exponent `E`/`e`, optional `+`/`-`, at least one digit (else a syntax
error); the text is parsed by `new BigDecimal(sub)` — a `NumberFormatException`
(e.g. `1.2.3`) becomes
`ParseException("Data conversion error converting " + sub + " to BigDecimal: " + e, parseIndex)`
(with `e.toString()` e.g. `java.lang.NumberFormatException: Character array is missing "exponent" mark 'e' or 'E'.` — JDK text, see §15); the value is
`PropertyValues.newDecimal(bd)` (`DECIMAL`). A leading-dot number (`.5`)
is a `DECIMAL`. There is no `DOUBLE` literal; `DOUBLE` arises only from
`CAST(… AS DOUBLE)`.

### 3.5 Bind variables

`$` is a `PARAMETER` token; `parseStaticOperand` then reads a name
(`readName`, any token kind) and, if a `:` follows, `name + ':' + readName()`.
So `$x`, `$[x y]`, `$'x'`, `$1` (name `"1"`) and `$ns:local` are all valid
names. The same name used twice is the same variable
(`bindVariables` map). Names are collected by `QueryImpl.init` into
`bindVariableMap` (a `HashMap`, so `getBindVariableNames()` lists them in Java
`HashMap` iteration order of the names).

### 3.6 Literal checks

Every number, decimal and string literal calls `checkLiterals(false)`
(strings too — the `text` argument is always `false`). With a `-noLiterals`
language, both flags are false and any literal fails with
`getSyntaxError("bind variable (literals of this type not allowed)")`.
Bracketed names are not literals.

---

## 4. The SQL-2 grammar

`SQL2Parser.parse` and the methods it calls, as EBNF. Terminals in capitals
are case-insensitive keywords (§3.2); `name` is any token read by
`readName()` (§4.12).

```
statement      ::= [ EXPLAIN ] [ MEASURE ] select { UNION [ ALL ] select }
                   [ ORDER BY ordering { "," ordering } ]
                   [ OPTION "(" { option [ "," ] } ")" ] <end>
select         ::= SELECT [ DISTINCT ] columns FROM source [ WHERE constraint ]
columns        ::= "*" | column { "," column }
column         ::= "*"
                 | EXCERPT "(" [ "." | name ] ")" [ AS name ]           -- name: selector
                 | name "." "*"
                 | name "." name [ AS name ]
                 | name [ "(" ")" ] [ AS name ]   -- "(" ")" only after rep:spellcheck
                 | name [ AS name ]
source         ::= selector { joinType JOIN selector ON joinCondition }
selector       ::= name [ AS name ]                                    -- node type, selector
joinType       ::= INNER | LEFT OUTER | RIGHT OUTER
joinCondition  ::= ISSAMENODE "(" name "," name [ "," name ] ")"
                 | ISCHILDNODE "(" name "," name ")"
                 | ISDESCENDANTNODE "(" name "," name ")"
                 | name "." name "=" name "." name
constraint     ::= and { OR and }
and            ::= condition { AND condition }
condition      ::= NOT condition
                 | "(" constraint ")"
                 | functionConstraint
                 | dynamicOperand predicate
                 | staticOperand IN dynamicOperand                      -- SQL-1 only
predicate      ::= ( "=" | "<>" | "<" | ">" | "<=" | ">=" ) staticOperand
                 | LIKE staticOperand [ ESCAPE staticOperand ]         -- ESCAPE: SQL-1 only
                 | IN "(" staticOperand { "," staticOperand } ")"
                 | IS [ NOT ] NULL
                 | NOT IS NULL
                 | NOT LIKE staticOperand
functionConstraint ::=
                   CONTAINS "(" ( "*" | "." | name [ "." ( "*" | name ) ] ) "," staticOperand ")"
                 | ISSAMENODE "(" name [ "," name ] ")"
                 | ISCHILDNODE "(" name [ "," name ] ")"
                 | ISDESCENDANTNODE "(" name [ "," name ] ")"
                 | SIMILAR "(" ( "." | "*" | name [ "." ( "*" | name ) ] ) "," staticOperand ")"
                 | NATIVE "(" [ identifier "," ] string "," staticOperand ")"
                 | SPELLCHECK "(" [ identifier "," ] staticOperand ")"
                 | SUGGEST "(" [ identifier "," ] staticOperand ")"
dynamicOperand ::= function "(" … ")" | name [ "." name ]
function       ::= LENGTH "(" dynamicOperand ")"
                 | NAME "(" [ name ] ")" | LOCALNAME "(" [ name ] ")"
                 | PATH "(" [ name ] ")" | SCORE "(" [ name ] ")"
                 | COALESCE "(" dynamicOperand "," dynamicOperand ")"
                 | FIRST "(" dynamicOperand ")"
                 | LOWER "(" dynamicOperand ")" | UPPER "(" dynamicOperand ")"
                 | PROPERTY "(" name [ "." name ] "," string ")"
staticOperand  ::= [ "+" | "-" ] number | string | bindVariable
                 | TRUE | FALSE
                 | CAST "(" staticOperand AS typeName ")"
                 | TIMESTAMP staticOperand                              -- SQL-1 only
ordering       ::= dynamicOperand [ DESC | ASC ]
option         ::= TRAVERSAL name | INDEX NAME name | INDEX TAG label
                 | OFFSET number | LIMIT number | PREFETCHES number
                 | PREFETCH "(" string { "," string } ")"
```

The productions below give what the grammar leaves out.

### 4.1 Statement

`parse(query, initialise)`:

* `EXPLAIN` then `MEASURE` are read in that order (`MEASURE EXPLAIN` is a
  syntax error at `EXPLAIN`).
* `UNION [ALL]` builds left-deep `new UnionQueryImpl(unionAll, q, q2, settings)`.
* `ORDER BY` and `OPTION` apply to the **whole** statement (the union if any).
* After `OPTION`, if `currentToken` is not empty: `getSyntaxError("<end>")`.
  Since a number token's `currentToken` is `"0"` and a string's is `"'"`,
  any leftover token fails this way.
* Then `q.setOrderings`, `setExplain`, `setMeasure`,
  `setInternal(isInternal(query))` (`statement.indexOf(QueryEngine.INTERNAL_SQL2_QUERY) >= 0`),
  `setQueryOptions(options)`.

`selectors` (a `HashMap<String, SelectorImpl>`) is cleared once per `parse`,
**not per `select`**: in `A UNION B` the second `select` sees the selectors of
the first. Consequences, both reproducible:

* An unqualified property in the second `select` throws
  "Need to specify the selector name …" (§4.11) unless both selects use the
  same selector name.
* `SELECT *` in the second `select` adds wildcard columns of the first
  select's selectors too; `QueryImpl.init` then fails binding them
  (`IllegalArgumentException("Unknown selector: " + name)` →
  `ParseException(<union toString>: Unknown selector: a)`, §1.2 step 5 — for a
  union, `getStatement()` is `UnionQueryImpl.toString()`, §10.6).

### 4.2 Columns

`parseColumns` then `resolveColumns` (after `FROM`, because wildcards and
implicit selectors need the selectors):

| Written | `ColumnImpl(selectorName, propertyName, columnName)` |
| --- | --- |
| `*` (alone, or as a list element) | wildcard of every selector (§4.3) |
| `s.*` | wildcard of selector `s`; an unknown `s` → `getSyntaxError("Unknown selector: " + s)` |
| `p` | `(onlySelector, p, p)` |
| `p AS c` | `(onlySelector, p, c)` |
| `s.p` | `(s, p, "s.p")` — the column name is `selectorName + "." + propertyName` |
| `s.p AS c` | `(s, p, c)` |
| `EXCERPT()` / `EXCERPT(.)` | `(onlySelector, "rep:excerpt", "rep:excerpt")` |
| `EXCERPT(s)` | `(s, "rep:excerpt", "rep:excerpt")` |
| `[rep:spellcheck]()` (SQL-1: `rep:spellcheck()`) | property `":spellcheck"`, column `":spellcheck"` (a literal hidden-name property; the useful form is the bracketed `[rep:spellcheck()]`, which is an ordinary property name equal to `QueryConstants.REP_SPELLCHECK`) |
| a property name starting with `rep:facet` | `FacetColumnImpl` (`AstElementFactory.column`) |

`p` is any token read by `readName()`, so `[jcr:path]`, `[rep:excerpt(jcr:title)]`,
`[rep:facet(tags)]`, `[oak:scoreExplanation]`, `[rep:suggest()]` are ordinary
property columns whose meaning comes from `SelectorImpl.currentOakProperty`
(§12.2). `onlySelector` is `getOnlySelectorName()` (§4.11).

### 4.3 Wildcard columns

`addWildcardColumns(columns, selector)` iterates
`selector.getWildcardColumns()` = `NodeTypeInfo.getNamesSingleValuesProperties()`
= the `NAMES` property `rep:namedSingleValuedProperties` of
`/jcr:system/jcr:nodeTypes/<type>` in the **base state** of the query
(`NodeStateNodeTypeInfoProvider`), in stored order. Each Oak name goes through
`namePathMapper.getJcrName`; the column is
`(selectorName, propertyName, selectorName + "." + propertyName)` — or just
`propertyName` when `includeSelectorNameInWildcardColumns` is false (XPath).
If the accumulated column list is **still empty** after a selector's names
(OAK-1354), the column `(selectorName, selectorName, selectorName)` is added
— a property *named like the selector*, normally absent, so its values are
null.

`*` without a selector iterates `selectors.values()` — **Java `HashMap`
iteration order of the selector names** (spread `String.hashCode`, 16 buckets
at first). For two selectors `a`, `b` that is `a, b`; in general it is not
declaration order.

SQL-1 appends `jcr:path` and `jcr:score` columns (§6).

### 4.4 Selectors and node types

`parseSelector`: the node-type token is mapped with
`namePathMapper.getOakName`; a `RepositoryException` there →
`getSyntaxError("could not convert node type name " + name)` with the cause.
`nodeTypes.getNodeTypeInfo(oakName)` reads
`/jcr:system/jcr:nodeTypes/<oakName>`; if absent,
`getSyntaxError("unknown node type")`. The selector name defaults to the Oak
node-type name (`FROM [nt:base]` → selector `nt:base`).

`SelectorImpl(nodeTypeInfo, name)`: `matchesAllTypes = "nt:base".equals(typeName)`;
otherwise the selector accepts a row iff its `jcr:primaryType` is in
`primaryTypes` = `rep:primarySubtypes` ∪ {type if not mixin}, or one of its
`jcr:mixinTypes` is in `mixinTypes` = `rep:mixinSubtypes` ∪ {type if mixin}
(`evaluateTypeMatch`; `jcr:isMixin`). `nodeTypeName` is read from the type
node's `jcr:nodeTypeName`.

**Strict reads.** `NodeStateNodeTypeInfo` reads every registry property
with `NodeState.getNames` / `getName` / `getBoolean`, never with a
converting `getValue`. In a segment store
(`oak-segment-tar` `SegmentNodeState.getValuesAsStrings` /
`getValueAsString`, identical at the 1.90.0 tag) these look the property up
in the node's template and answer only when its type is exactly `NAMES`,
`NAME` or `BOOLEAN` (`getBoolean` = `"true".equals(getValueAsString(name,
BOOLEAN))`). Any other type reads as absent — an empty list, `null`,
`false` — **without throwing and without reading its values**. Only reading
the records of a correctly typed property can fail (a missing segment:
`SegmentNotFoundException`), and only when the query reads that property
of that type: `getNodeTypeInfo` and `exists()` read no property, the
`SelectorImpl` constructor reads `jcr:nodeTypeName`, the three subtype
lists and `jcr:isMixin`, and wildcard columns (§4.3) read
`rep:namedSingleValuedProperties`. A type node without a single-`NAME`
`jcr:nodeTypeName` gives `nodeTypeName = null`, which the constructor adds
to its sets. froe: `query/indexes/type_registry`.

### 4.5 Joins

`parseSource`: `RIGHT OUTER JOIN`, `LEFT OUTER JOIN`, `INNER JOIN` (plain
`JOIN` is not accepted: the loop ends and the statement then fails with
`expected: <end>` or at the next expected keyword). Each join builds
`JoinImpl(source, selector, type, on)` left-deep.

`parseJoinCondition`: if the first token is an **unquoted-or-bracketed
identifier** followed by `(`, it must be `ISSAMENODE`, `ISCHILDNODE` or
`ISDESCENDANTNODE` (else `getSyntaxError("ISSAMENODE, ISCHILDNODE, or ISDESCENDANTNODE")`):

* `ISSAMENODE(s1, s2 [, path])` → `SameNodeJoinConditionImpl(s1, s2, path)`,
  `path` defaulting to `"."`;
* `ISCHILDNODE(child, parent)`;
* `ISDESCENDANTNODE(descendant, ancestor)`.

Otherwise `s1.p1 = s2.p2` → `EquiJoinConditionImpl`.

`JoinImpl.applyJoinConditions` turns `RIGHT OUTER` into `LEFT OUTER` with the
sides swapped. Execution and join ordering (`QueryImpl.prepare`'s greedy
reordering of inner joins) are in §12.7.

### 4.6 Conditions

`parseConstraint`/`parseAnd` build **binary, left-deep** `OrImpl(a, b)` /
`AndImpl(a, b)`; flattening happens only in `simplify` (§10.2). `AND` binds
tighter than `OR`; `NOT` applies to the next `condition`.

`parseCondition()`:

* `NOT` → `NotImpl(parseCondition())`.
* `(` → nested constraint, `)`.
* an `IDENTIFIER` token (bare or bracketed) `n`:
  * `n (` → a function: first `parseConditionFunctionIf(n)` (§4.7); if that is
    not a constraint function, `parseExpressionFunction(n)` (§4.8) followed by
    a `predicate`;
  * `n . m` → `PropertyValueImpl(n, m)` followed by a predicate;
  * otherwise `PropertyValueImpl(onlySelector, n)`.
* SQL-1 only: a static operand then `IN` dynamic operand →
  `ComparisonImpl(dyn, EQUAL, static)`.
* otherwise `getSyntaxError()` (expected list).

Because `NOT` and `(` are tried first, a property literally named `not` must
be bracketed.

`parseCondition(left)` (the predicate):

| Predicate | AST |
| --- | --- |
| `=` `<>` `<` `>` `<=` `>=` | `ComparisonImpl(left, op, static)` |
| `LIKE x` | `ComparisonImpl(left, LIKE, x)`; SQL-1 `ESCAPE e` must be the literal `'\'`, else `getSyntaxError("only ESCAPE '\' is supported")`: in the Java literal `\'` is a quote, so the message reads `only ESCAPE '' is supported` |
| `IN (x, …)` | `InImpl(left, list)` |
| `IS NULL` | `PropertyInexistenceImpl(sel, prop)`; `left` must be a `PropertyValueImpl`, else `getSyntaxError("propertyName (NOT NULL is only supported for properties)")` |
| `IS NOT NULL` | `PropertyExistenceImpl(sel, prop)`; same check and message |
| `NOT IS NULL` | `PropertyExistenceImpl`; a non-property `left` → `new ParseException("Only property values can be tested for NOT IS NULL; got: " + left.getClass().getName(), parseIndex)` (no `Query:` prefix) |
| `NOT LIKE x` | `NotImpl(ComparisonImpl(left, LIKE, x))` |
| anything else | `getSyntaxError()` |

A `PROPERTY(…)`-typed operand is a `PropertyValueImpl`, so it may be tested
for `IS [NOT] NULL`; the existence node drops the type.

### 4.7 Constraint functions

`parseConditionFunctionIf(name)`, names compared case-insensitively:

| Written | AST (`AstElementFactory`) |
| --- | --- |
| `CONTAINS(*, x)` | `fullTextSearch(onlySelector, null, x)` |
| `CONTAINS(., x)` | SQL-1 only, same; in SQL-2 `getSyntaxError("selector name, property name, or *")` |
| `CONTAINS(s.*, x)` | `fullTextSearch(s, null, x)` |
| `CONTAINS(s.p, x)` | `fullTextSearch(s, p, x)` |
| `CONTAINS(p, x)` | `fullTextSearch(onlySelector, p, x)` |
| `ISSAMENODE(path)` / `ISSAMENODE(s, path)` | `SameNodeImpl`; the two-argument form requires an absolute path (`PathUtils.isAbsolute`), else `getSyntaxError("absolute path")` |
| `ISCHILDNODE(path)` / `(s, path)` | `ChildNodeImpl`, same rule |
| `ISDESCENDANTNODE(path)` / `(s, path)` | `DescendantNodeImpl`, same rule |
| `SIMILAR(., x)` / `SIMILAR(*, x)` | `similar(onlySelector, null, x)` → `SimilarImpl` |
| `SIMILAR(s.*, x)`, `SIMILAR(s.p, x)`, `SIMILAR(p, x)` | **`fullTextSearch(…)`** — not `SimilarImpl` (the branch calls `factory.fullTextSearch`); i.e. a `CONTAINS` with the path as the search text |
| `NATIVE([s,] 'lang', x)` | `NativeFunctionImpl(s or onlySelector, lang, x)`; the selector is taken only if the first token is an `IDENTIFIER`; `lang` must be a value token (`readString`, else `getSyntaxError("string value")`); logs `"Native queries are deprecated. Query:{}"` |
| `SPELLCHECK([s,] x)` | `SpellcheckImpl` |
| `SUGGEST([s,] x)` | `SuggestImpl` |

The one-argument `ISSAMENODE(x)` takes `x` as the **path** of the only
selector and does not check that it is absolute (relative paths fail later
in `QueryImpl.getOakPath`, §11.1).

`fullTextSearch(sel, prop, x)` splits `prop` at its **last** `/` into
`relativePath` and `propertyName`; a final `*` property name becomes
`null` (all properties). So `CONTAINS([jcr:content/*], 'x')` is relative path
`jcr:content`, any property.

### 4.8 Dynamic operands and functions

`parseDynamicOperand`: a function if the token is an `IDENTIFIER` followed by
`(`, else `parsePropertyValue(name)` (`name` or `name.name`).

`parseExpressionFunction(name)`:

| Function | AST | Notes |
| --- | --- | --- |
| `LENGTH(op)` | `LengthImpl` | |
| `NAME()` / `NAME(s)` | `NodeNameImpl` | `isToken(")")` decides the empty form |
| `LOCALNAME()` / `(s)` | `NodeLocalNameImpl` | |
| `PATH()` / `(s)` | `PathImpl` | |
| `SCORE()` / `(s)` | `FullTextSearchScoreImpl` | |
| `COALESCE(op1, op2)` | `CoalesceImpl` | exactly two |
| `FIRST(op)` | `FirstImpl` | |
| `LOWER(op)` | `LowerCaseImpl` | |
| `UPPER(op)` | `UpperCaseImpl` | |
| `PROPERTY(p, 'type')` / `PROPERTY(s.p, 'type')` | `PropertyValueImpl(s, p, type)` | `type` via `getPropertyTypeFromName` (case-insensitive JCR type name; unknown → `UNDEFINED`, i.e. an untyped property) |
| other | `getSyntaxError("LENGTH, FIRST, NAME, LOCALNAME, PATH, SCORE, COALESCE, LOWER, UPPER, or PROPERTY")` | |

### 4.9 Static operands, literals and CAST

`parseStaticOperand`:

1. A leading `PLUS` or `MINUS` must be followed by a `VALUE`, else
   `getSyntaxError("number")`. Then by the value's type:
   * `MINUS`: `LONG` → negated; `DOUBLE` → negated; `BOOLEAN` → negated (no
     token produces a boolean `VALUE`, so unreachable); `DECIMAL` → negated;
     other (a string) → `getSyntaxError("Illegal operation: -" + value)`.
   * `PLUS`: `LONG`, `DOUBLE` unchanged; **`DECIMAL` → negated** (the code
     calls `negate()`; `+1.5` is `-1.5`); other →
     `getSyntaxError("Illegal operation: + " + value)` (with a space; see
     `sql2.txt` line 485: `expected: Illegal operation: + Hello`).
2. `VALUE` → `LiteralImpl(value)`.
3. `PARAMETER` → bind variable (§3.5).
4. `TRUE` / `FALSE` → `LiteralImpl(BOOLEAN)`.
5. `CAST ( staticOperand AS type )`: the operand must be a literal, else
   `getSyntaxError("literal")`; `parseCastAs`: a quoted type token →
   `getSyntaxError("data type (STRING|BINARY|...)")`; the type is
   `getPropertyTypeFromName(currentToken)` matching
   `PropertyType.nameFromValue(t).equalsIgnoreCase(token)` for `STRING`,
   `BINARY`, `DATE`, `LONG`, `DOUBLE`, `DECIMAL`, `BOOLEAN`, `NAME`, `PATH`,
   `REFERENCE`, `WEAKREFERENCE`, `URI` (JCR names: `String`, `Binary`, `Date`,
   `Long`, `Double`, `Decimal`, `Boolean`, `Name`, `Path`, `Reference`,
   `WeakReference`, `URI`); then `ValueConverter.convert(value, type, null)`
   (§11.2). The `v == null` branch is unreachable: an unknown type name gives
   `UNDEFINED` and `convert` throws
   `IllegalArgumentException("Unsupported conversion from property type String to property type undefined")`;
   a failed conversion throws what `Conversions` throws
   (`NumberFormatException` for `CAST('x' AS LONG)`,
   `IllegalArgumentException("Not a date string: x")` for `DATE`). These are
   **not** `ParseException`s (§1.3 maps them to `InvalidQueryException`).
6. SQL-1 only: `TIMESTAMP literal` → `newDate(value.getValue(Type.DATE))`.
7. otherwise `getSyntaxError("static operand")`.

### 4.10 OPTION

`parse`, after `ORDER BY`. The options object starts as a copy of
`settings.getAutomaticQueryOptions().getDefaultValues(query)` (empty mapping
in the image → all defaults: `traversal = DEFAULT`, no index name/tag, empty
limit/offset/prefetch). The loop reads options until it meets a token that is
none of them, accepting an optional `,` after each; then `)`:

| Option | Effect |
| --- | --- |
| `TRAVERSAL x` | `Traversal.valueOf(readName().toUpperCase(Locale.ENGLISH))` — `OK`, `WARN`, `FAIL`, `DEFAULT`; anything else throws `IllegalArgumentException("No enum constant org.apache.jackrabbit.oak.query.QueryOptions.Traversal." + X)` (not a `ParseException`) |
| `INDEX NAME x` | `options.indexName = readName()` |
| `INDEX TAG x` | `readLabel()`: must match `[a-zA-Z0-9_]*`, be non-empty and ≤ 128 units, else `getSyntaxError("a-z, A-Z, 0-9, _")` (`xpath.txt` line 279) |
| `INDEX` followed by neither | nothing |
| `OFFSET n` | `q.setOffset(readNumber())` |
| `LIMIT n` | `q.setLimit(readNumber())` |
| `PREFETCHES n` | `options.prefetchCount = (int) n` |
| `PREFETCH ('a', …)` | `options.prefetch`; each element must be a value token |

`readNumber()` = `Long.parseLong(readName())`, else `getSyntaxError("0-9")`
(a decimal like `1.5` fails, a negative cannot be written).
`OPTION()` and a trailing `,` are accepted.

A defect that is dormant in the image: when an automatic-options mapping
supplies an offset, `parse` calls `q.setLimit(options.offset.get())`.

### 4.11 Implicit selectors

`getOnlySelectorName()`: if `selectors.size() > 1`,
`getSyntaxError("Need to specify the selector name because the query contains more than one selector.")`;
else the name of the only selector (with an empty map — e.g. a column list
read before any `FROM` — `NoSuchElementException`, unreachable from valid
token order). Remember §4.1: the map spans the whole union.

### 4.12 `readName`

`readName()`: at `END`, `getSyntaxError("a token")`; for a `VALUE` token the
value's `STRING` form (`'x'` → `x`, `10` → `10`, a decimal → its
`BigDecimal.toString()`); otherwise `currentToken` (bracketed content, a bare
identifier, or even a keyword/punctuation token). Names are therefore not
validated by the parser; they are validated when the AST normalises them
(§11.1).

---

## 5. SQL-2 error messages

### 5.1 The syntax-error format

`SQL2Parser.getSyntaxError(String expected)`:

```
index = max(0, min(parseIndex, statement.length() - 1))
query = statement.substring(0, index) + "(*)" + statement.substring(index).trim()
if (expected != null) query += "; expected: " + expected
return new ParseException("Query: " + query, index)
```

`parseIndex` is the position **after** the current token (the tokenizer has
already read it), so the marker follows the offending token:
`where name =>(*)'Hello'` (`sql2.txt` line 491). When the current token is
`END`, `parseIndex` is `statement.length()`, clamped to `length − 1`, so the
marker lands **before the last unit**: `select * fro` fails in
`read("FROM")` with `Query: select * fr(*)o; expected: FROM`.
`substring(index).trim()` strips whitespace on both ends of the remainder.
For a run-over (unterminated comment, string, quoted name, bracket)
`checkRunOver` sets `parseIndex` to the opening unit and calls
`getSyntaxError()`; this happens in `initialize`, before `parse` allocates
`expected`, so on a fresh parser (`QueryEngineImpl` creates one per
statement) no `; expected:` part is appended.

`getSyntaxError()` without argument joins the `expected` list with `", "`;
the list holds every token tested by `isToken`/`readIf` since the last
`read()` (`read()` clears it), in test order, duplicates kept. An explicit
`getSyntaxError(text)` (and `read(String)` failing → `getSyntaxError(expected)`)
replaces the list.

### 5.2 Catalogue

Every `ParseException` the SQL-2/SQL-1 parser raises (all prefixed
`Query: <marked statement>` unless stated):

| `; expected:` text | Raised by |
| --- | --- |
| *(the accumulated list)* | `getSyntaxError()` in `parseCondition`, `parseCondition(left)`, `read()` default, `checkRunOver` (no list) |
| the keyword itself (e.g. `SELECT`, `FROM`, `BY`, `OUTER`, `JOIN`, `ON`, `(`, `)`, `,`, `.`, `=`, `AS`, `NULL`, `LIKE`) | `read(String)` |
| `<end>` | leftover token after the statement |
| `a token` | `readName` at end |
| `unknown node type` | `parseSelector` |
| `could not convert node type name <n>` | `parseSelector` |
| `0-9` | `readNumber` |
| `a-z, A-Z, 0-9, _` | `readLabel` |
| `ISSAMENODE, ISCHILDNODE, or ISDESCENDANTNODE` | `parseJoinCondition` |
| `propertyName (NOT NULL is only supported for properties)` | `IS [NOT] NULL` on a non-property |
| `only ESCAPE '' is supported` | SQL-1 `ESCAPE` (Oak's source writes `'\'`, a Java quote escape) |
| `selector name, property name, or *` | SQL-2 `CONTAINS(.` |
| `absolute path` | `ISSAMENODE/ISCHILDNODE/ISDESCENDANTNODE(s, relative)` |
| `string value` | `readString` (NATIVE language, PREFETCH element, PROPERTY type) |
| `LENGTH, FIRST, NAME, LOCALNAME, PATH, SCORE, COALESCE, LOWER, UPPER, or PROPERTY` | unknown function |
| `number` | `+`/`-` not followed by a value |
| `Illegal operation: + <v>` / `Illegal operation: -<v>` | signed non-number |
| `literal` | `CAST`/`TIMESTAMP` of a non-literal |
| `data type (STRING\|BINARY\|...)` | quoted CAST type |
| `static operand` | no static operand |
| `Unknown selector: <s>` | `s.*` column |
| `Need to specify the selector name because the query contains more than one selector.` | implicit selector with 2+ selectors |
| `bind variable (literals of this type not allowed)` | `-noLiterals` |

Not prefixed with `Query:`:

* `"Data conversion error converting " + sub + " to BigDecimal: " + e` (§3.4);
* `"Only property values can be tested for NOT IS NULL; got: " + className`;
* `statement + ": " + e.getMessage()` from `parse(query, true)` and from
  `QueryEngineImpl` step 5 (§1.2), e.g. `sql2.txt` line 143:
  `… where p.[jcr:path] = '/': Two selectors with the same name: p`.

---

## 6. SQL (JCR 1.0)

Oak still supports it (`QueryEngineImpl.SQL = "sql"`): the same
`SQL2Parser` with `supportSQL1 = true`. Differences, all in
`SQL2Parser.java`:

| Construct | SQL-1 behaviour |
| --- | --- |
| identifiers | `read()` for `CHAR_NAME` continues over `:` — `nt:base`, `jcr:path`, `rep:spellcheck` are bare identifiers |
| `"…"` | an **identifier** (`currentTokenType = IDENTIFIER`, token = content), as in ANSI SQL; `'…'` stays a string |
| `SELECT` columns | after `parseColumns`, `addColumnIfNecessary(list, "jcr:path", "jcr:path")` and `("jcr:score", "jcr:score")` append those columns unless a column of that **column name** exists |
| `CONTAINS(., x)` | accepted, same as `CONTAINS(*, x)` |
| `'v' IN prop` | `ComparisonImpl(prop, EQUAL, 'v')` (multi-valued membership) |
| `LIKE x ESCAPE '\'` | accepted only with the literal `'\'` |
| `TIMESTAMP 'iso'` | a `DATE` literal (`ISO8601` parse; failure → `IllegalArgumentException("Not a date string: …")`) |

Everything else (joins, `UNION`, functions, `OPTION`) is accepted exactly as
in SQL-2. `sql1.txt` lists the shapes Oak's own tests run.

---

## 7. XPath → SQL-2

`oak-core` `query/xpath/XPathToSQL2Converter.java`, `Statement.java`,
`Selector.java`, `Expression.java`, `Order.java`. The converter is a
string-to-string translator: it builds a small model (`Statement`,
`Selector`s, `Expression`s), optimises it (§7.8) and renders SQL-2 text
(§7.9), which `SQL2Parser` then parses with `includeSelectorNameInWildcardColumns = false`
(§1.1). Oak's `xpath.txt` (203 `xpath2sql` vectors) is the reference table
for this section; the examples below are quoted from it, re-joined into one
line where the test formatter split them.

### 7.1 Tokenizer

`XPathToSQL2Converter.initialize`/`read` (a sibling of the SQL-2 tokenizer,
not shared):

| Unit | Class |
| --- | --- |
| `-` `(` `)` `{` `}` `*` `,` `;` `+` `%` `?` `$` `[` `]` `@` `\|` `/` | `CHAR_SPECIAL_1` (one-unit tokens) |
| `!` `<` `>` `=` | `CHAR_SPECIAL_2` (`!=`, `<=`, `>=`, `<>` combine) |
| `.` | `CHAR_DECIMAL` (a number if digits follow, else the token `.`; `..` is two tokens) |
| `'` and `"` | string delimiters, the delimiter doubled inside is one unit; the token is `VALUE_STRING` |
| `_`, `a`–`z`, `A`–`Z`, `:` and `Character.isJavaIdentifierPart` | `CHAR_NAME`; a name **also continues through `-` and `.`** (`fn:lower-case`, `jcr:content.x`) |
| digits | numbers (`VALUE_NUMBER`) |
| whitespace and anything else | skipped |

`readIf`/`isToken` compare **case-sensitively** (`token.equals(currentToken)`)
— unlike SQL-2: `/jcr:root` works, `/JCR:ROOT` is a name, `order by` must be
lowercase, `option(traversal ok)` reads `traversal` case-sensitively but its
value is upper-cased. Keywords: `jcr:root`, `element`, `text`, `rep:excerpt`,
`rep:spellcheck`, `rep:suggest`, `rep:facet`, `not`/`fn:not`, `and`, `or`,
`true`, `false`, `order`, `by`, `descending`, `ascending`, `option`, and the
option names of §4.10 in lowercase.

### 7.2 Prefixes

`convertToStatement(query)`: the query is `trim()`med; if it
`startsWith("explain ")` (lowercase, with the space) the prefix is dropped
and `explain` set; then if it `startsWith("measure")` (no space required:
`measureX` is "measure" + `X`) the prefix is dropped and `measure` set. An
empty remainder becomes `//jcr:root`. `setOriginalQuery(query)` keeps the
remainder for the trailing comment (§7.9).

### 7.3 The location path

The loop in `convertToStatement` reads steps; `currentSelector` starts as
selector `a` with an empty path. Per step:

| Step | Effect on the current selector |
| --- | --- |
| first token not `/` | path `/`, `isChild` (a relative query `foo` is `/foo`, i.e. a child of the root) |
| `/jcr:root/` | path `/`, `isChild`; `/jcr:root//` → `isDescendant` |
| `/jcr:root` not followed by `/` | path `/`, the root itself (shortcut) |
| `jcr:root` anywhere but at the start | `getSyntaxError("jcr:root needs to be at the beginning")` |
| `//` | `isDescendant`; a second `//` after a descendant step first closes the selector (`nextSelector(true)`) — a join |
| `/` after a descendant step | closes the selector, then `isChild` — a join |
| `*` | any name |
| `name` | `ISO9075.decode(name)`; `appendNodeName` — while still on the first selector and in child mode, the name extends the path (`/a/b/c` stays one selector with path `/a/b/c`); in descendant mode it sets `nodeName` |
| `element()` / `element(*)` | any name |
| `element(name)` | as `name` |
| `element(name|*, type)` | plus `nodeType = type` (the raw token, **not decoded**) |
| `text()` | name `jcr:xmltext` |
| `rep:excerpt()` / `rep:excerpt(.)` / `rep:excerpt(expr)` | not a step: re-opens the previous selector (`rewindSelector`) and adds the column `rep:excerpt` or `rep:excerpt(<alias>)` |
| `@prop` / `@*` | not a step: re-opens the previous selector, adds a column |
| `( … \| … )` with `@p`, `rep:excerpt(…)`, `rep:spellcheck()`, `rep:suggest()`, `rep:facet(@p)` items | a column list (re-opens the previous selector); if anything else is between the parentheses, the whole query is a **path union** (§7.7) |
| `.` | re-opens the previous selector (no new step) |
| `..` | in child mode a parent step (`isParent`); otherwise `nodeName = ".."` |
| anything else | `getSyntaxError()` |
| `[pred]…` after a step | each predicate is `parseConstraint()`, AND-ed into the selector's condition |

After each step, `nextSelector(false)` decides whether the step needs a
selector of its own (§7.4). After the loop, if no selector was emitted one is
forced; the **last** selector becomes the column selector (`onlySelector`
when there is just one).

### 7.4 Selectors and their conditions

`nextSelector(force)`:

1. A `nodeName` adds `name(<sel>) = '<ISO9075.encode(nodeName)>'` (the name is
   encoded again because the condition's `toString` decodes it, §7.6).
2. A descendant step: first selector → `isdescendantnode(<sel>, '<path>')`
   unless the path is empty — a query beginning with `//` never sets the
   path (the `/` branch leaves it `""`), so `//*` has no path condition,
   while `/jcr:root//*` has path `/` and gets `isdescendantnode(a, '/')`;
   later selectors → the join condition
   `isdescendantnode(<this>, <previous>)`.
3. A parent step: first selector → `getSyntaxError()`; later →
   `ischildnode(<previous>, <this>)`.
4. A child step: first selector → `ischildnode(<sel>, '<path>')` (unless the
   path is empty); later → `ischildnode(<this>, <previous>)`.
5. Neither: if not forced and there is no condition, the step is merged into
   the path (no new selector); otherwise `issamenode(<sel>, '<path>')` when
   the path is absolute.
6. If anything was emitted, the selector is closed and a new one is named by
   the next letter (`a`, `b`, …); a name after `x` →
   `getSyntaxError("too many joins")`.

Observed shapes (`xpath.txt`):

```
/jcr:root/content//*                 → … from [nt:base] as a where isdescendantnode(a, '/content')
/jcr:root//element(*, nt:base)[c]    → … where <c> and isdescendantnode(a, '/')
//*[@a='b']                          → … where [a] = 'b'                 (no path condition)
/jcr:root/content[@a=1]              → … where issamenode(a, '/content') and [a] = 1
//element(*, oak:QueryIndexDefinition)/*
  → select b.[jcr:path] as [jcr:path], b.[jcr:score] as [jcr:score], b.*
    from [oak:QueryIndexDefinition] as a inner join [nt:base] as b on ischildnode(b, a)
```

The `where` clause is the AND of every selector's condition in selector order,
each condition being the predicate first and the path/name conditions after
it (`Expression.and(condition, c)`).

### 7.5 Predicates (`parseConstraint`)

`or`, `and` build `OrCondition`/`AndCondition` (with `optimize()` after each
`and` chain and every 100 `or`s); `not(…)`/`fn:not(…)` wraps the inner
constraint in the function `not(…)`, except that `not(x is not null)` becomes
`x is null`; `( … )` nests. A bare expression that is not itself a condition
gets a comparison:

| XPath | SQL-2 |
| --- | --- |
| `a = b`, `a <> b`, `a != b` (→ `<>`), `<`, `>`, `<=`, `>=` | `a op b` |
| `a` alone | `a is not null` |
| `not(@a)` | `[a] is null` |
| `not(@a = 'x')` | `not([a] = 'x')` |
| `jcr:like(a, b)` | `a like b` |
| `jcr:contains(a, b)` | `contains(a, b)` |
| `rep:similar(a, b)` | `similar(a, b)` |
| `rep:native(lang, expr)` | `native(<sel>, lang, expr)` |
| `rep:spellcheck(t)` | `spellcheck(t)` |
| `rep:suggest(t)` | `suggest(t)` |

`eq`/`ne`/`lt` and the other XPath value comparisons are not supported (they
are names).

### 7.6 Operands, properties and functions

`parseExpression`:

| XPath | Model → SQL-2 text |
| --- | --- |
| `@p` | `Property(p)` → `[p]` (or `a.[p]` with several selectors); the name is `ISO9075.decode`d, **not** bracket-escaped (a `]` in a property name produces broken SQL-2) |
| `@*` | `*` |
| `rel/path/@p`, `*/@p` | `[rel/path/p]`, `[*/p]` |
| `rel/path` (no `@`), e.g. `jcr:contains(jcr:content, 'x')` | `Property(rel/path, thereWasNoAt = true)`; inside `contains(…)` rendered `[rel/path/*]` |
| `.` | `*` |
| `true`, `true()`, `false`, `false()` | `true` / `false` |
| `$v` | the text `@v` — **broken**: the SQL-2 tokenizer skips `@`, so the parser sees an identifier where a static operand is expected; XPath bind variables cannot be used (§14, case 34) |
| number | the token text (`String`) unchanged; `-n` → `-n`; `+n` → `n` |
| `'s'`, `"s"` | `SQL2Parser.escapeStringLiteral` → `'s'` with `'` doubled |
| `jcr:score()` | `score(<sel>)` |
| `xs:dateTime(x)` | `cast(x as date)` |
| `fn:coalesce(a, b)` | `coalesce(a, b)` |
| `jcr:first(a)` | `first(a)` |
| `fn:lower-case(a)` / `fn:upper-case(a)` | `lower(a)` / `upper(a)` |
| `fn:string-length(a)` | `length(a)` |
| `fn:name()`, `fn:name(.)` | `name(<sel>)` |
| `fn:local-name()`, `(.)` | `localname(<sel>)` |
| `fn:path()`, `(.)` | `path(<sel>)` |
| `jcr:deref(…)` | `getSyntaxError("jcr:deref is not supported")` |
| other `f(` | `getSyntaxError("jcr:like | jcr:contains | jcr:score | xs:dateTime | fn:lower-case | fn:upper-case | jcr:first | fn:name | fn:local-name | fn:path | rep:similar | rep:spellcheck | rep:suggest")` |

**Name comparisons** (`Expression.Condition.toString`): when the left side is
`fn:name()`/`fn:local-name()` (`isName()`) and the operator is not `like`, the
right side must be a `Literal`, else
`IllegalArgumentException("Can only compare a name against a string literal, not " + right)`
— thrown while *rendering*, so it escapes `convert` as an
`IllegalArgumentException`, not a `ParseException`. The literal's raw text
is `ISO9075.decode`d and re-encoded; if the re-encoding differs
case-insensitively from the raw text, the condition is rendered
`upper(<left>) = 'never matches'` (nothing can match); otherwise the decoded
text is emitted.

### 7.7 Path unions

A `( … | … )` step whose content is not a column list
(`XPathToSQL2Converter.convertToUnion`): the query is cut at the `(`, the
parenthesised text is split at top-level `|`, and for each part the string
`begin + part + end` is converted by a **fresh converter** as a complete
query (so each part gets its own `/* xpath: … */` comment). The statements are
combined left-deep with `UnionStatement`; the `order by` and `option(…)` of
the last part are moved to the union. An unterminated list:
`getSyntaxError("empty query or missing ')'")`.

```
/jcr:root/(content | dam)[@a=1 or @b=2] order by @foo
  → (select … where issamenode(a, '/content') and [a] = 1
     union select … where issamenode(a, '/content') and [b] = 2 /* xpath: … */)
    union (… '/dam' … [a] = 1 union … '/dam' … [b] = 2 /* xpath: … */)
    order by [foo]
```

### 7.8 Statement optimisation

`Statement.optimize(convertOrToUnion)` with `convertOrToUnion = true` in the
image (§2.2):

1. `ignoreOrderByScoreDesc`: an `order by` consisting of exactly
   `@jcr:score descending` is removed (it is what an unsorted full-text query
   returns anyway).
2. `where = where.optimize()`; `OrCondition.optimize` merges
   `x = 1 or x = 2` into `x in(1, 2)` when both sides share the same
   `getCommonLeftPart()` (only `=` conditions and `in` lists qualify) —
   **except** when that common left part ends with `[jcr:primaryType]`
   (`NODETYPE_UNION`), which is kept as an OR so that §7.8.1 can apply per
   union branch.
3. §7.8.1 `optimizeSelectorNodeTypes` (`NODETYPE_OPTIMIZATION`): a selector of
   type `nt:base` (or none) takes the node type of the first
   `@jcr:primaryType = 'T'` equality found in the AND-tree of the where
   clause (with several selectors, only conditions on that selector). `T` is
   the literal's raw text, whatever the literal: a string's unescaped value,
   a number's text, or a bind variable's name without `$`
   (`[jcr:primaryType] = $t` makes the selector `[t]`). The
   condition itself stays. Because `T` becomes the `FROM` type, a value that
   is not a registered node type makes SQL-2 parsing fail with
   `unknown node type` (§14, case 33).
4. §7.8.2 OR → UNION (`addToUnionList`): an `OrCondition` contributes its two
   sides; an `AndCondition` is first rearranged by `pullOrRight` (all AND
   terms flattened, the **first** OR term moved to the right, the others
   AND-ed in order on the left) and, if its right side is an OR, contributes
   `left and or.left`, then `left and or.right`, recursively; anything else
   is one union member.
5. §7.8.3 A member is refused (`TOO_MANY_UNION`) when the list already
   holds more than `MAX_UNION` (1000) members, so up to 1001 members split;
   at the 1002nd the statement is left un-split (keeping steps 1–3).
6. One member → unchanged. Otherwise each member becomes a copy of the
   statement (copied selectors, the same columns, no order, options, flags
   or comment) with that `where`, and they are combined left-deep:
   `union = new UnionStatement(union.optimize(), s.optimize())`, so every
   branch is optimised when added (which applies 3 per branch, from the
   selector types the whole statement already took in 3) and again each
   time a later branch is added. The final union carries the `order by`,
   options, `explain`/`measure` flags and the xpath comment.
7. §7.8.4 `UnionStatement.optimize` also drops `order by @jcr:score descending`
   unless `oak.xpath.keepUnionOrder`.

```
//*[@x = 1 or @x = 2 or @y = 3]
  → select [jcr:path], [jcr:score], * from [nt:base] as a where [x] in(1, 2)
    union select [jcr:path], [jcr:score], * from [nt:base] as a where [y] = 3 /* xpath: … */
//*[(@jcr:primaryType = 'a' or @jcr:primaryType = 'b')]
  → select … from [a] as a where [jcr:primaryType] = 'a'
    union select … from [b] as a where [jcr:primaryType] = 'b' …
```

### 7.9 Rendering

`Statement.toString()`:

```
[explain ][measure ]select <S>[jcr:path][ as [jcr:path]], <S>[jcr:score][ as [jcr:score]], <columns>
 from [<type or nt:base>] as a[ inner join [<type>] as b on <joinCondition>]…
[ where <where>][ order by <o1>, <o2>…][ option(<options>)][ /* xpath: <query> */]
```

* `<S>` is empty with one selector, else `<sel>.` (the column selector); the
  ` as […]` aliases appear only with several selectors.
* `<columns>` is `*` (or `b.*`) when no column was selected, else each column
  (with ` as [<alias>]` when there are several selectors). Excerpt columns
  render as `[rep:excerpt]`, `[rep:excerpt(<alias>)]`.
* Order items render as `<expr>` plus ` desc` when descending
  (`Order.toString`).
* `option(…)`: present only when the XPath had `option(…)`; items in the fixed
  order `traversal <T>`, `index name [<n>]`, `index tag [<t>]`,
  `offset <n>`, `limit <n>`, `prefetches <n>`, `prefetch ('a', 'b')`, joined by
  `, ` (`Statement.appendQueryOptions`). `option(index tag a, index name b)`
  renders `option(index name [b], index tag [a])`. XPath `index tag` is read
  with `readIdentifier` (no label check) but the SQL-2 re-parse applies
  `readLabel` to the bracketed value.
* The comment is the original query with every `*/` replaced by `* /`
  (`appendXPathAsComment`); for unions it is appended after the union's
  `order by`/`option`.
* `UnionStatement.toString` = `[explain ][measure ]<s1> union <s2>[ order by …][ option(…)][ /* xpath: … */]`.

### 7.10 XPath error texts

`XPathToSQL2Converter.getSyntaxError(expected)` uses the same marker
algorithm as §5.1 but the prefix `"Query:\n"` (with a newline):
`"Query:\n" + before + "(*)" + after.trim() + ["; expected: " + list]`. Texts
specific to XPath: `the query may not be empty` (reachable when the
statement holds only units the tokenizer skips, such as `#`:
`Query:\n(*)#; expected: the query may not be empty`),
`jcr:root needs to be at the beginning`,
`too many joins` (the 24th selector, `x`, is already refused: `/jcr:root`
followed by 24 `/*` steps), `identifier`, `string value`, `[0-9]`
(`readNumber`), `empty query or missing ')'` (marked at the outer
tokenizer's position, just after the token following the `(`),
`jcr:deref is not supported`, the function list of §7.6, `<end>`. The
marker index is clamped to the last unit, so an error at the end of the
statement shows `(*)` before its last unit (`/jcr:root/a/jcr:roo(*)t`), and
after a `readIf` miss the no-argument form lists every token tried since
the last `read()` (`/jcr:root/.(*).; expected: [` for a parent step on the
first selector). A `readDecimal` failure is not a syntax error but
`ParseException("Data conversion error converting " + text + " to BigDecimal: " + e)`.

Two `IllegalArgumentException`s also escape `convert` (and become
`InvalidQueryException` at the JCR layer): `Traversal.valueOf` for an
unknown `option(traversal x)` value (§4.10's text), and `PathUtils.concat`'s
`Cannot append absolute path /a` when a step name decodes to a path that
starts with `/` (`/jcr:root/_x002f_a`).

A `ParseException` raised by `SQL2Parser` on the converted text is re-thrown by
`QueryEngineImpl.parseQuery` as
`ParseException(statement + " converted to SQL-2 " + e.getMessage(), 0)`
(`xpath.txt`: `/jcr:root/testroot//*[0] converted to SQL-2 Query: select … where 0(*)is not null …; expected: NOT, (`).

---

## 8. Full-text expressions

`oak-query-spi` `spi/query/fulltext/FullTextParser.java`, `FullTextTerm.java`,
`FullTextAnd.java`, `FullTextOr.java`, `FullTextContains.java`,
`FullTextExpression.java`, `LikePattern.java`, `VectorQuery.java`.

### 8.1 Where it is parsed

The second argument of `CONTAINS` is any static operand; its **string** value
(bound or literal, `getValue(Type.STRING)`) is parsed when the filter is
built (`FullTextSearchImpl.getFullTextConstraint`) — so a syntax error in the
expression surfaces at prepare/execute time, wrapped as
`IllegalArgumentException("Invalid expression: " + text, e)` (§13.4), `text`
being the static operand as written (a literal in its quotes). The
property argument is prefixed into each term (`propertyName` or
`relativePath/propertyName`); `*` passes `null`.

### 8.2 Grammar

```
or    ::= and { "OR " and }          -- case-sensitive "OR" followed by a space
and   ::= term { " " term }
term  ::= [ "-" ] ( '"' chars '"' | "'" chars "'" | word ) [ "^" boost ]
```

`FullTextParser.parseOr`/`parseAnd`/`parseTerm`, on the text
`VectorQuery.getQueryText` leaves (§8.5: usually the trimmed text; the parser
itself skips no leading whitespace, so a text starting with a space fails
with `term`):

* `OR ` (exactly upper-case `O`,`R`, then a space) separates alternatives;
  `or`, `Or`, `OR` at the end are ordinary words.
* A `-` immediately followed by a non-space unit makes the term negated
  (`not = true`); `- x` is the word `-` then `x`.
* A quoted phrase runs to the matching quote; inside it `\` escapes the next
  unit (kept literally, and the term is marked `escaped`); a backslash at the
  end → syntax error `escaped char`. After the closing quote the next unit
  must be a space, `^`, or the end, else error `space`.
* An unquoted word runs to whitespace or `^`; `\` escapes as above.
* `^` followed by digits and `.` is the boost (kept as a string).
* An empty term → error `term`; unterminated quotes → `double quote` /
  `single quote`.

Error text: `ParseException("FullText expression: " + text.substring(0, i) + "(*)" + text.substring(i).trim() + "; expected: " + expected, i)`.

After parsing, `FullTextAnd`/`FullTextOr` with a single child collapse to
that child; their children are de-duplicated by `toString()` in first-seen
order (`LinkedHashSet`).

### 8.3 Terms and matching without an index

`FullTextTerm(propertyName, text, not, escaped, boost)`:

* `filteredText`: an escaped term keeps its text unchanged (**not**
  lower-cased) and never uses a pattern. Otherwise `*` → `%`, `?` → `_`,
  `_` → `\_` (each makes it a pattern); every other unit is kept if its
  `Character.getType` is a letter (`Lu Ll Lt Lm Lo`), number
  (`Nd Nl No`), symbol (`Sm Sc Sk So`), `UNASSIGNED`, `SURROGATE` or
  `PRIVATE_USE`, or it is one of ` +-:&/.`; others (controls, formats,
  marks, punctuation, separators) are **dropped**, not replaced; then
  `toLowerCase()` **in the JVM default locale** (`en_US` in the image,
  probed).
* For a pattern, matching uses `LikePattern("%" + filtered + "%")` on the
  lower-cased value and **ignores `-`**; otherwise a substring test on the
  lower-cased value, negated by `-`.
* `toString()`: `[-][<prop>:]"<text with \ and " escaped>"[^<boost>]`;
  `FullTextAnd` joins children with ` `, `FullTextOr` with ` OR `
  (children that are ORs inside an AND are parenthesised).

Only `FullTextSearchImpl.evaluate` uses these predicates, and only when
`fullTextComparisonWithoutIndex` is true (off in the image, §8.6).

### 8.4 `LikePattern`

`LikePattern(pattern)`, used by `LIKE` and §8.3:

* `\` escapes the next unit; a trailing `\` makes the pattern **invalid**
  (`invalidPattern`), and an invalid pattern matches nothing.
* `%` = any sequence (consecutive `%` collapse, and a `_` between them does
  not end the run: `%_%` is `%_`), `_` = exactly one unit.
* An `ANY` followed by a `ONE` has its *types* swapped (so `%_` is treated
  as `_%`; the stored units are not swapped).
* Matching is a recursive backtracking match over UTF-16 units, case
  sensitive.
* `lowerBound` = the literal prefix before the first wildcard;
  `upperBound` = the prefix with its last unit incremented (searching
  `+1 … +2000` for a value that is still a `char`), or `null` for an empty
  prefix. `ComparisonImpl.restrict` turns a `LIKE` with no wildcard into an
  `=` on the lower bound, and a prefix pattern into a range restriction.

### 8.5 Vector (inference) queries

`VectorQuery(text)`: a full-text text starting with the prefix `?`
(`INFERENCE_QUERY_CONFIG_PREFIX`) carries an inference configuration
(`?{json}?query`). Inference itself is off in the image
(`isInferenceEnabled = false`), but `FullTextSearchImpl.getFullTextConstraint`
**always** parses `new VectorQuery(rawText).getQueryText()`, not the raw
text (QI §4.1 step 3 gives the exact rules): the text is trimmed; after a
leading `?` and `{`, the configuration ends at the first later `?` before
which `JsonUtils.isValidJson` accepts it and the query follows it; a `?`
not followed by `{` leaves the untrimmed original; a text trimming to `?`
alone throws `StringIndexOutOfBoundsException: Index 0 out of bounds for
length 0` (probed in the image's JDK 21), which escapes unwrapped. The JSON
check recurses per nested object or array, so froe bounds it with
`R-query-stack-depth`. The `FullTextContains` keeps the raw text.

### 8.6 `CONTAINS` without a full-text index

`FullTextSearchImpl.evaluate`: if the selector's chosen index is a
`FulltextQueryIndex`, the row is accepted (the index decided), after
checking that the named property (or relative path) exists; otherwise it is
accepted only if `fullTextComparisonWithoutIndex`, else **rejected**. In the
image a `CONTAINS` answered by traversal or a property index returns **no
rows**. `containsUnfilteredFullTextCondition` makes such a plan infinitely
expensive in alternative selection (§1.2 step 7).

---

## 9. AST node texts

`QueryImpl.toString()` renders the AST as SQL-2 (`select <cols> from <source>[ where <c>][ order by …]`);
it is the `getStatement()` of internally built queries (the OR→UNION
alternative, §10.4), the text in `ParseException`s from step 5 (§1.2) for
unions, and `SelectorImpl.getPlan`'s prefix. The forms, all from the
`toString()` of the named `oak-core` `query/ast/` class:

| AST | Text |
| --- | --- |
| `ColumnImpl` | `[sel].[prop] as [col]` (`quote` doubles `]`) |
| `SelectorImpl` | `[nodeTypeName] as [sel]`, the type node's `jcr:nodeTypeName` (`NodeTypeInfo.getNodeTypeName()`), not the name as written |
| `JoinImpl` | `<left> <joinType> <right> on <cond>`; join types `inner join`, `left outer join`, `right outer join` |
| `EquiJoinConditionImpl` | `[s1].[p1] = [s2].[p2]` |
| `SameNodeJoinConditionImpl` | `issamenode([s1], [s2], [path])` — the parser always supplies a path (`.` by default), so the third argument is always printed |
| `ChildNodeJoinConditionImpl` | `ischildnode([child], [parent])` |
| `DescendantNodeJoinConditionImpl` | `isdescendantnode([desc], [anc])` |
| `AndImpl` / `OrImpl` | children joined by ` and ` / ` or `, each `protect`ed: wrapped in `( )` if its text contains a space; an `AndImpl` of one child prints that child unprotected (`OrImpl` has no such case) |
| `NotImpl` | `not <protect(c)>` |
| `ComparisonImpl` | `<op1> <operator> <op2>`; operators `=`, `<>`, `>`, `>=`, `<`, `<=`, `like` |
| `InImpl` | `<op1> in(<v1>, <v2>…)` |
| `PropertyExistenceImpl` / `PropertyInexistenceImpl` | `[sel].[prop] is not null` / `is null` |
| `FullTextSearchImpl` | `contains([sel].[relPath/prop or *], <expr>)` |
| `NotFullTextSearchImpl` | `not contains(…)` |
| `SameNodeImpl` / `ChildNodeImpl` / `DescendantNodeImpl` | `issamenode([sel], [path])` / `ischildnode(…)` / `isdescendantnode(…)` |
| `SimilarImpl`, `SpellcheckImpl`, `SuggestImpl`, `NativeFunctionImpl` | `similar([sel][.prop], <path>)` (the property name is not quoted; the parser never sets it), `spellcheck([sel], <e>)`, `suggest([sel], <e>)`, `native([sel], [lang], <e>)` |
| `PropertyValueImpl` | `[sel].[prop]`; typed: `property([sel].[prop], '<typename lower>')` |
| `LengthImpl` etc. | `length(<op>)`, `lower(<op>)`, `upper(<op>)`, `first(<op>)`, `coalesce(<a>, <b>)`, `name([sel])`, `localname([sel])`, `path([sel])`, `score([sel])` |
| `LiteralImpl` | `STRING` → `'…'` with `'` doubled; `LONG` → digits; any other type → `cast('<string form>' as <type name lower-case>)` (e.g. `cast('1.5' as decimal)`, `cast('true' as boolean)`) |
| `BindVariableValueImpl` | `$<name>` |
| `OrderingImpl` | `<op> ASCENDING` / `<op> DESCENDING` (`operand + " " + order.name()`) |
| `UnionQueryImpl` | `<left> union [all ]<right>[ order by …]` |

---

## 10. Normalisation

### 10.1 `QueryImpl.init`

1. `constraint = constraint.simplify()` (§10.2), and
   `constraint.restrictPushDown`-related bookkeeping later in `prepare`.
2. A visitor (`AstVisitorBase` order: source — left then right then join
   condition — constraint, orderings, columns) binds every AST node to the
   query, registers selectors in `selectors` (a list in visit order;
   `selectorIndexes` map) — a duplicate name →
   `IllegalArgumentException("Two selectors with the same name: " + name)` —
   resolves every selector reference (`bindSelector`; unknown →
   `IllegalArgumentException("Unknown selector: " + name)`), and collects bind
   variable names.
3. `distinctColumns`: every column except `jcr:score` and those whose
   property name starts with `rep:facet(`; used by `DISTINCT` and by `UNION`
   distinctness.
4. Name normalisation is **not** part of `init`: the tree keeps the names
   as written (so `toString()` prints them so), and each use maps them
   (`AstElement.normalizePropertyName`, `normalizePath` → `getOakPath`,
   §11.1) — `restrict` while preparing, `currentProperty` while reading a
   row, a column on every row. An invalid name throws its
   `IllegalArgumentException` there, not as step 5 of §1.2.
   `normalizePropertyName` maps a relative property's parent path as a
   whole (element by element, `*` kept, when it holds a `*`) and its last
   element alone; the split is at the last `/`, inside a `{uri}` too.

`init` runs once; `copyOf()` refuses an initialised query
(`IllegalStateException`).

### 10.2 `simplify`

`ConstraintImpl.simplify()` returns the node itself; overrides:

* **`AndImpl`**: simplify children, flatten nested ANDs, drop duplicates
  (`LinkedHashSet` on `equals` = `toString` equality); one child → that child.
  Flattening tests each child's **simplified** form (`simple instanceof
  AndImpl`), so an `OR` that collapses into one `AND` (`(b and c) or (b and
  c)`) is unwound too, and so is an `AND` collapsing into an `OR` under an
  `OR` (task 1375, image vectors in `sql2-normalise-vectors.txt`).
* **`OrImpl`**: flatten and de-duplicate likewise; then **every** `x = v`
  and `x in(…)` leaves the set, their values gathering per dynamic operand
  `x` (by `equals`) in a `LinkedHashMap` of `LinkedHashSet`s, and each
  operand is re-added **after** the remaining constraints, in the order
  operands were first seen — one value as `x = v`, more as
  `InImpl(x, values)` (not simplified again). So `x = 1 or y is null`
  becomes `[y] is null or x = 1`. One child → that child.
* **`NotImpl`**: the child simplified, then `not()` of it, simplified —
  `AndImpl.not()` = `new OrImpl(NOTs).simplify()`, `OrImpl.not()` =
  `new AndImpl(NOTs).simplify()` (De Morgan), `NotImpl.not()` = the child,
  `FullTextSearchImpl.not()` = `NotFullTextSearchImpl` and back (its
  evaluation turns each term into `-term`, `OR` kept). No other class
  overrides `not()` (`PropertyExistenceImpl` included): anything else stays
  `not(c)`.
* **`InImpl`**: a single value → `ComparisonImpl(=)`; otherwise the values
  go through a Java **`HashSet`** (`new HashSet<>(list)`): one left →
  `x = v` (the first added), fewer than the list → rebuilt in that set's
  iteration order, else unchanged — **so a list with a duplicate takes the
  `HashSet` iteration order of the `StaticOperandImpl`s**, whose
  `hashCode` is (§15):
  `LiteralImpl` → `PropertyValue.hashCode()` =
  `getType().tag() ^ <values joined with ",">.hashCode()`;
  `BindVariableValueImpl` → `name.hashCode()`. This order is visible in
  `QueryImpl.toString()`/`EXPLAIN` and in the order index lookups are made.

### 10.3 `prepare`

`QueryImpl.prepare()` (once): the selector plans are chosen (planning half);
for joins of more than one inner selector, a greedy order that repeatedly
picks the cheapest remaining selector whose join condition can use already
chosen ones, building a new left-deep `JoinImpl` tree; `isSortedByIndex =
canSortByIndex()` (one selector whose index plan's sort order covers all
orderings with the same property names and directions). The constraint is
pushed down per selector: `restrictPushDown(selector)` collects conjuncts
that reference only that selector into `selectorConstraints` (evaluated
again on each row, §12.1).

### 10.4 OR → UNION (`buildAlternativeQuery`)

`QueryImpl.buildAlternativeQuery()`, called on the **un-initialised,
un-simplified** parse result (§1.2 step 4):

1. `constraint.convertToUnion()`:
   * `OrImpl.convertToUnion`: each child's conversion, or the child itself
     where that is empty, collected into a **`HashSet<ConstraintImpl>`**
     (built anew at every level of a left-deep chain); never empty, and a
     set of one element is no union at the top (step 2).
   * `AndImpl.convertToUnion`: the children's non-empty conversions are
     added to a `LinkedHashSet` `union` — past `MAX_UNION` (1000) elements
     `TOO_MANY_UNION` is thrown, and `buildAlternativeQuery` returns the
     query itself — the other children to a `HashSet` `nonUnion`. With
     `union` not empty and `nonUnion` of exactly one element `r`, the result
     is `{ AndImpl(u, r) | u ∈ union }` (`u` first). Otherwise, with
     `SQL2_OPTIMIZATION_2`, the XPath-like expansion `addToUnionList`:
     `pullOrRight()` moves the first `OR` among all but the last of the
     flattened children (`getAllAndConditions`) last, unless the last child
     already is one; for each child `c` of that last `OR`, in list order,
     `AndImpl(<the others>, c).addToUnionList(…)`; an `AND` with no `OR` to
     pull adds **itself** (unflattened) to a `LinkedHashSet`. A result of
     one element is no union. This expansion has no bound of its own.
   * every other constraint: no union (empty set).
2. If the result has more than one member (no upper bound here): copies of
   the query (`copyOf()`: columns, source, `distinct`, `explain`,
   `measure`, `isInternal`, options — no orderings, limit or offset), one
   per member in set order `c1…cn`, folded right to left into
   `union(qn, union(qn-1, … union(q2, q1)))` — the **reverse** of the
   set's iteration order (two members `m1, m2` give `UNION(Q(m2), Q(m1))`).
   Each copy's statement is re-composed by `recomposeStatement`:
   `original.substring(0, upper.indexOf(" WHERE ") + 7)` + the member's
   text, then `original.substring(upper.indexOf(" ORDER BY "))` when the
   upper-case form holds one; `upper` is `toUpperCase(Locale.ENGLISH)`,
   whose indices apply to the original even where upper-casing changed
   its length (`ß` → `SS`) — a cut past its end throws the JDK 21
   `StringIndexOutOfBoundsException("Range [b, e) out of bounds for length
   n")` out of `parseQuery`. Without ` WHERE ` (e.g. a newline before
   `WHERE`) the prefix is the first six characters. The union is a
   `UNION`, not `UNION ALL` (rows are de-duplicated).
3. Each union gets the query's `orderings` (`setOrderings`, which gives
   every side its own copy), `explain`, `measure`, `isInternal` and
   options; limit and offset come later, from `QueryEngineImpl` (§1.2
   step 6).

froe builds at most 4000 members — the image answered the 4000-member
alternative of a 3999-operator `OR` chain (§13.5) — and refuses a larger
alternative by `R-query-stack-depth`; equal children of one `OR` are
expanded once (Oak repeats them to the same set, exponentially for
`(x OR x) AND (y OR y) …`).

Because the member order depends on Java `HashSet` iteration of
`ConstraintImpl.hashCode()` = `toString().hashCode()` for most constraints,
`AndImpl`/`OrImpl` = `List.hashCode()` of their children, `InImpl` = its
operand's hash, `PropertyExistenceImpl`/`PropertyInexistenceImpl` =
`selectorName.hashCode() * 31 + normalizePropertyName(propertyName)
.hashCode()` (the name itself before `init`; equal for `x is null` and
`x is not null`, which still differ), the union order —
and therefore the row order when no `ORDER BY` is given (§12.4) and the
`EXPLAIN` plan text — must be reproduced with Java hashing (§15, §16).
`SQL2OptimiseQueryTest.optimiseAndOrAnd` pins three cases, e.g.
`([a]=1 or [b]=2) and ([x]=3 or [y]=4)` →
`(y = 4) and (b = 2), (y = 4) and (a = 1), (x = 3) and (b = 2), (x = 3) and (a = 1)`.

The alternative replaces the original only if it is strictly cheaper (§1.2
step 7).

### 10.5 Restrictions handed to indexes

Each conjunct's `restrict(FilterImpl)` translates it into the selector's
`Filter` — property restrictions (`=`, ranges, `IN` lists, `LIKE` prefixes,
`IS [NOT] NULL`), path restrictions (`issamenode` → `EXACT`,
`ischildnode` → `DIRECT_CHILDREN`, `isdescendantnode` → `ALL_CHILDREN`,
`[jcr:path] = '…'` → `EXACT`), the full-text constraint, and function
restrictions keyed `function*lower*@prop`, `function*upper*@prop`,
`function*length*@prop`, `@:name`, `@:localname`, `@:path` — `IN` on
functions only with `getOptimizeInRestrictionsForFunctions()` (off). Which
index uses which restriction belongs to the planning half.

---

## 11. Names, values and comparison

### 11.1 Names and paths

`QueryImpl.getOakPath(jcrPath)`: `NamePathMapper.getOakPath`; `null` →
`IllegalArgumentException("Invalid path: " + jcrPath)`, a `RepositoryException`
→ `IllegalArgumentException("Invalid path or namespace prefix: " + jcrPath)`;
a non-absolute path is accepted for `ISSAMENODE(x)` but such a node never
exists. Property names go through `NamePathMapper.getOakName`; with an
admin session and no session-local namespace remappings, JCR and Oak names
are identical, except that `{uri}local` expanded names are mapped to
`prefix:local` (the registry in `/jcr:system/rep:namespaces`).

### 11.2 Conversions (`ValueConverter`)

`ValueConverter.convert(value, targetType, mapper)` delegates to
`oak-store-spi` `plugins/value/Conversions` (`canConvert` decides): same
type → unchanged; `NAME`/`PATH` targets validate through the mapper
(`"Not a valid JCR path: " + v` etc.); `URI` → `PATH` fails with
`"Failed to convert URI " + v + " to PATH"`; others
`IllegalArgumentException("Unsupported conversion from property type " + PropertyType.nameFromValue(src) + " to property type " + PropertyType.nameFromValue(dst))`.
String → `LONG` is `Long.parseLong` (`NumberFormatException: For input string: "x"`),
→ `DOUBLE` `Double.parseDouble`, → `DECIMAL` `new BigDecimal`,
→ `DATE` `ISO8601.parse` (failure `"Not a date string: " + v`),
→ `BOOLEAN` `Boolean.parseBoolean`.

### 11.3 Comparison

`ComparisonImpl.evaluate`: the row's value (`operand1.currentValue()`) and the
static value are compared after converting the static value to the property's
type (`convertValueToType`); if that conversion is impossible, both are
compared as `STRING` (or `BINARY` if one side is binary). A multi-valued
property matches if **any** value matches (`PropertyValues.match`/`notMatch`;
`<>` on a multi-valued property is true if any value differs).
`PropertyStateValue.compareTo`: different types order by
`Integer.signum(other.tag - this.tag)`; `DATE` values compare as strings when
neither starts with `+`/`-` and their zone suffixes (`substring(23)`) are
equal, otherwise as `Calendar` instants; `DECIMAL` by `BigDecimal.compareTo`;
`DOUBLE` by `Double.compare`; strings by `String.compareTo` (UTF-16).
`LIKE` uses §8.4 on the `STRING` form. `LENGTH` is `PropertyValue.size()`:
a binary's byte length; a stored (segment) value's record length, the
**UTF-8 byte count** of its stored string (`SegmentPropertyState.size` →
`Segment.readLength`); an in-memory value's `getValue(STRING).length()`, in
UTF-16 units (so `LENGTH([p])` of a stored `é` is 2, `LENGTH(LOWER([p]))`
is 1); on a multi-valued property
`LengthImpl.currentProperty` throws
`IllegalArgumentException("LENGTH(x) on multi-valued property is not supported")`.
`LengthImpl.restrict` with a non-numeric constant:
`IllegalArgumentException("Can not compare the length with a constant of type " + type + " and value " + value)`.
`NodeNameImpl`/`NodeLocalNameImpl` compare against names: the static
value is converted to `NAME`; if impossible →
`IllegalArgumentException("Not a valid JCR name: " + value)` (variants for an
absolute path and a path deeper than one segment).

### 11.4 Relative properties and `IS NULL`

A property name with `/` (`[jcr:content/title]`) reads the property of the
descendant node (`SelectorImpl.currentOakProperty(path)`); `*` segments
aggregate over every child (values of mixed types become `STRING`).
`PropertyInexistenceImpl.evaluate` (new check, `USE_OLD_INEXISTENCE_CHECK`
off): for a relative path, true when the node holding the property is
missing — a missing intermediate node returns `!USE_OLD_INEXISTENCE_CHECK`,
i.e. **true** — or exists and lacks the property; a selector without a
current row is true. Only the old check (`oak.useOldInexistenceCheck=true`)
requires the parent node to exist. (Corrected by task 1329 from the 1.90.0
source; this section previously stated the old check's rule.)

---

## 12. Execution and results

### 12.1 Row pipeline

`QueryImpl.getRows()` → `RowIterator`: drives `source.next()` (a selector's
cursor, or the nested-loop `JoinImpl`), and for each candidate evaluates the
full constraint (`constraint.evaluate()`) and the selector constraints, and
`evaluateStop()` (a negative full-text/path condition that guarantees no
more matches ends the iteration). Accepted rows become `ResultRowImpl`s with
the paths of all selectors and the column values (§12.2). Then
`FilterIterators.newCombinedFilter(it, distinct, limit, offset, orderBy, settings)`
applies, in this order: **distinct** (a `HashSet` of rows, each checked
against `limitInMemory`), **sort** (if `ORDER BY` and not sorted by index),
**offset**, **limit**.

### 12.2 Columns and values

`ResultRowImpl.getValue(columnName)`: the column's `PropertyValue` from the
selector's current row:

| Property name | Value (`SelectorImpl.currentOakProperty`) |
| --- | --- |
| `jcr:path` | `PATH` of the node's path (also answered for any column named `jcr:path` without a matching column, `getValue` fallback) |
| `jcr:score` | the index row's `jcr:score` value as `DOUBLE`, else **null** (traversal and property-index rows have no score) |
| `rep:excerpt` / `rep:excerpt(prop)` | the index row's value of that name, null if the index sets none; `SimpleExcerptProvider` only answers `Row.getValue` of an excerpt column the statement did not select (§12.8) |
| `rep:spellcheck()`, `rep:suggest()` | the index row's value |
| `rep:facet(p)` | the index row's facet JSON |
| `oak:scoreExplanation` | the index row's value |
| `a/b/c` | relative property (§11.4) |
| any other | the node's property, `null` if absent (for an outer-join null row: null) |

A missing column name: `IllegalArgumentException("Column not found: " + columnName)`.
`ResultImpl.getColumnNames()` = column names in order;
`getColumnSelectorNames()` = the distinct selector names of the columns, in
column order; `getSelectorNames()` = all selector names.

### 12.3 Ordering

`ResultRowImpl.getComparator(orderings)`: rows compare by each ordering's
value; a **null sorts first** (before any value) ascending, last
descending; values compare by `PropertyValue.compareTo` (§11.3). The sort in
`FilterIterators.SortIterator` is `Collections.sort`, the JDK's stable
TimSort, which, when `limit` is known, keeps at most `2 × (offset + limit)`
rows, trimming as it reads; ties keep the input order. A comparison that
throws ends the sort with its exception, so which pair fails depends on
TimSort's exact call sequence (QE §7.1).

### 12.4 Unions

`UnionQueryImpl.getRows()`: each side runs with limit `offset + limit` and
offset `0`. Without `ORDER BY` (and with `sortUnionByScore` off) the rows are
**left side first, then right side**; with `ORDER BY`,
`IteratorUtils.mergeSorted(left, right, comparator)` — a priority queue of
the two iterators. On equal heads the side that did **not** supply the
previous row goes next; at the start (nothing supplied yet) the left side
goes first. Observed in the image (task 1318, `crates/froe-cli/tests/interop/query/oracle.rs` `union_ties`), sides
`l` = a4 (k 0), a2, a3, a1 (k 1) and `r` = b2, b3, b1 (k 1), b4 (k 2), each in
its own order: `ORDER BY [k]` gives a4, b2, a2, b3, a3, b1, a1, b4; with
only the k = 1 rows, a2, b2, a3, b3, a1, b1; `ORDER BY [k] DESC` gives b4,
a2, b2, a3, b3, a1, b1, a4.
Unless `UNION ALL`, a `DistinctIterator` over the union removes rows whose
paths and distinct columns (§10.1) were already returned. Then offset and
limit. Facet columns are merged (`FacetMerger`). Cost:
`10 + left.cost + right.cost`.

### 12.5 `EXPLAIN` and `MEASURE`

`EXPLAIN …` returns one row with columns `plan` and `statement` (selector
name `explain`):

* `plan` = `QueryImpl.getPlan()` = `source.getPlan(rootState)`; for a selector
  `[nodeType] as [sel] /* <index plan description> */`, `no-index\n` inside
  the comment when no index; for a join `<left plan> <join type> <right plan> on <cond>`;
  for a union `<left plan> union [all ]<right plan>`. With `MEASURE` too,
  a single query appends ` cost: { <getIndexCostInfo()> }`
  (unions do not).
* `statement` = `getStatement().replaceFirst("(?i)\\bexplain\\s+", "")`; for
  a union the left query's statement. For XPath the statement is the
  converted SQL-2 text.

The traversal plan description (`oak-core` `query/index/TraversingIndex.getPlan`) is
`traverse\n    <r>\n    estimatedEntries: <getCost>\n`, where `<r>` is
`oneNode: <path>`, `parent: <path>`, `allNodes (warning: slow)`,
`allDescendents: <path>` or `onlyDirectChildren: <path>` by the filter's path
restriction; the cost and every index's own description belong to the
planning half. The interop probe reads the `plan` column.

`MEASURE …` (without `EXPLAIN`) runs the query to the end and returns rows with
columns `selector` and `scanCount`: first `query` with the total read count,
then one row per selector from a `HashMap<String, Long>` (so **Java HashMap
order** of selector names).

Observed in the image (task 1318, `crates/froe-cli/tests/interop/query/oracle.rs` `measure_counts`; and, for
`EXPLAIN`, task 1315's probe):

* JCR `getColumnNames()` of an `EXPLAIN` or `MEASURE` statement returns the
  **explained or measured query's** columns, not `plan`/`statement` or
  `selector`/`scanCount`; `Row.getValue("plan")`, `("statement")`,
  `("selector")` and `("scanCount")` still answer by name.
* `query` counts the rows that passed the constraint, and each selector's
  count is every `cursor.next()` of that selector (`SelectorImpl.nextInternal`,
  before the constraint is evaluated): children of `/content/o/u/l` give
  `query` 4, `s` 4; adding `[k] = 1` gives `query` 3, `s` 4.
* `EXPLAIN MEASURE` appends the index cost of each selector, e.g.
  ` cost: { "s": { perEntry: 1.0, perExecution: 1.0, count: 67 } }`.

### 12.6 What an index row contributes

An `IndexRow` supplies the path and optionally `jcr:score`, `rep:excerpt…`,
`rep:spellcheck()`, `rep:suggest()`, `rep:facet(…)`; how Lucene computes them
(scores, excerpts with the highlighter, facets) belongs to the planning/index
half. The language half's obligation is the column mapping of §12.2.

### 12.7 Joins

`JoinImpl.next()`: a nested loop — for each left row, the right selector is
re-executed with the join condition pushed down as a restriction
(`JoinConditionImpl.restrictPushDown`) and evaluated per pair; `LEFT OUTER`
emits a left row with a null right side when no right row matched.

### 12.8 `SimpleExcerptProvider`

When `Row.getValue` asks for a `rep:excerpt…` column the statement did not
select (`ResultRowImpl.getValue`, OAK-318), `SimpleExcerptProvider.getExcerpt(path, column, query, highlight=true)`
returns `<div><span>…</span></div>` built from the node's string properties
(or the named property), **whole** (its 150-unit `noHighlight` cut is
unreachable), escaped, with the query's full-text literals' tokens
highlighted as `<strong>term</strong>` (ASCII-only case folding unless
`oak.query.caseSensitiveHighlight`). [`query-excerpts.md`](query-excerpts.md)
specifies it byte for byte, with the fallbacks and the probe.

Observed in the image (task 1318, `crates/froe-cli/tests/interop/query/oracle.rs` `excerpts`), through
`Row.getValue` of a column the statement did not select, for a node with
`text` = `alpha`, `html` = `x <b>Alpha</b> & 'alphas' "q" alpha-beta ALPHA`
and `CONTAINS(s.*, 'alpha')`:

* `rep:excerpt(.)`: every `STRING` property in the node's property order,
  joined with `" "`, escaped `&lt;` `&gt;` `&amp;` `&apos;` `&quot;`, each
  whole-word occurrence wrapped case-insensitively: `alpha-beta` is marked
  (`<strong>alpha</strong>-beta`), `alphas` is not.
* `rep:excerpt(html)` matches the property name case-insensitively
  (`rep:excerpt(HTML)` answers the same).
* `rep:excerpt(<missing property>)` answers the row's path.
* Bare `rep:excerpt` throws
  `java.lang.StringIndexOutOfBoundsException: Range [0, -1) out of bounds for length 11`
  (`"rep:excerpt".length()` is 11: the column has no `(`).
* Selected in the statement and answered by a Lucene index whose properties
  are not `useInExcerpt`, `[rep:excerpt]` is the empty string and
  `[rep:excerpt(text)]` is null (QI §6.2).

### 12.9 JCR rows

`oak-jcr` `jcr/query/QueryResultImpl`/`RowImpl`:

* `getColumnNames()` = Oak's column names; `getSelectorNames()` = Oak's.
* `Row.getPath()` = `ResultRowImpl.getPath(pathSelector)`, where
  `pathSelector` is the single column selector when
  `getColumnSelectorNames()` has length 1, else `null`; with `null`,
  `ResultRowImpl.getTree(null)` throws `IllegalArgumentException("More than one selector")`
  or, for EXPLAIN/MEASURE rows, `("This query does not have a selector")`,
  wrapped as `RepositoryException(e)`.
* `Row.getScore()` and `getScore(selector)` **always return 0.01**
  (`RowImpl.getScore`, a `TODO`); the real score is only readable as the
  `jcr:score` column. `getValues()` = every column; multi-valued property
  values are joined with `" "` into one `STRING` value.
* `getNodes()` with more than one selector:
  `RepositoryException("Query contains more than one selector: " + list)`.
* Paths and names are returned in JCR form (`NamePathMapper.getJcrPath`).
* `jcr:path` reaches `Row.getValues()` as a `STRING` value (observed,
  task 1315), not a `PATH`.
* A fixture or probe posting through Sling must send `_charset_=UTF-8`, or
  Sling decodes non-ASCII parameter values as ISO-8859-1 (observed, 1315).

---

## 13. Limits, traversal and validation

### 13.1 Read and memory limits

* `FilterIterators.checkReadLimit(count, settings)`: if
  `count > settings.getLimitReads()` →
  `RuntimeNodeTraversalException("The query read or traversed more than " + limit + " nodes. To avoid affecting other tasks, processing was stopped.")`
  (`RuntimeNodeTraversalException extends UnsupportedOperationException`).
  It is called by `RowIterator` for every row it reads (rows read, not rows
  returned) and by cursors every 1000 (traversal, `TraversingCursor`) or
  10000 (`ContentMirrorStoreStrategy`, `LuceneIndex`, `FulltextIndex`:
  `oak.traversing.warn`/`oak.traversing.warning`) entries.
* `FilterIterators.checkMemoryLimit(count, settings)`: if
  `count > settings.getLimitInMemory()` →
  `UnsupportedOperationException("The query read more than " + limit + " nodes in memory. To avoid running out of memory, processing was stopped.")`
  — counted by the distinct set and the sort buffer.

Both escape the JCR API unwrapped from `RowIterator.next()`/`hasNext()` (§1.3).

### 13.2 Traversal

`QueryImpl.verifyNotPotentiallySlow()`: if a selector's plan is traversal
(`isPotentiallySlow`) and not explicitly allowed — `OPTION(TRAVERSAL OK)`
allows; `TRAVERSAL FAIL` or `DEFAULT` with `failTraversal` fails;
`WARN`/`DEFAULT` warns — the text
`"Traversal query (query without index): " + statement + "; called by " + caller + "; consider creating an index"`,
with `caller` `(<function not configured>)` in the image (§16), is thrown as `IllegalArgumentException` (FAIL) or logged (WARN). In the
image `failTraversal` is false, so `DEFAULT` only logs. Internal queries
(`isInternal`) are exempt. Traversal of hidden nodes (`:`-prefixed) never
returns them (`TraversingCursor` skips `NodeStateUtils.isHidden`, and
`QueryImpl.getTree` returns `null` for hidden paths).

### 13.3 Query validator

`QueryValidator`: patterns stored under `/oak:index/queryValidator/<name>`
(`pattern` — a Java regex string or an array of literal substrings —,
`comment`, `failQuery`), loaded once when the repository starts
(`QueryValidator.init`). `checkStatement(statement)`: for each matching
pattern, logs; with `failQuery`, throws
`ParseException("Query is blacklisted: statement=" + statement + " pattern=" + pattern, 0)`.
froe sees the patterns in the store; whether Oak's running instance has
loaded the same ones depends on when they were written (§16).

### 13.4 Other runtime texts

| Text | Thrower |
| --- | --- |
| `Bind variable value not set: <name>` | `QueryImpl.getBindVariableValue` (`IllegalArgumentException`) |
| `Invalid expression: <text>` (cause: the `FullText expression: …` `ParseException`) | `FullTextSearchImpl.getFullTextConstraint` |
| `Unsupported conversion from property type X to property type Y` | `ComparisonImpl.restrict` / `ValueConverter` |
| `Traversal query (query without index): …` | §13.2 |
| `The query read or traversed more than N nodes. …` / `The query read more than N nodes in memory. …` | §13.1 |
| `Query is blacklisted: statement=… pattern=…` | §13.3 |
| `Query length N is larger than max supported query length: L` | §1.2 |

### 13.5 Recursion depth in the image (`R-query-stack-depth`)

Oak has no nesting limit: past the request thread's stack it throws
`StackOverflowError` (an `Error`, not wrapped by §1.3). froe refuses
deeper statements by name instead, with bounds derived per construct
from cold and JIT-warmed probes of the pinned image (`task 1318` and
review finding F6 of `task 1375`, recorded in
`crates/froe/tests/fixtures/query-review-1375/depth/raw.tsv`). The image's
request threads have the JVM's default 1 MiB stack (`ThreadStackSize`
1024, no `-Xss`; QE §1.4). Both cold JVMs (first query interpreted) and
warmed JVMs (JIT-compiled frames, which are smaller for some shapes and
larger for others — `xpath-functions` answered 2125 cold vs 775 warm;
`xpath-list` 1150 cold vs 825 ascending) were measured:

| Shape | Cold answered / SOE | Warm answered / SOE | Chosen bound |
| --- | --- | --- | --- |
| SQL-2 parentheses `((…s.[x] = 1…))` | 2125 / — | 2225 / 2250 | 2000 (`sql2::PARENS`) |
| SQL-2 `NOT NOT …` | 8000 / 8500 | 8000 / 8000 | 8000 (`sql2::NOT_DEPTH_LIMIT`) |
| SQL-2 nested functions `LOWER(LOWER(…NAME(s)…))` | 1250 / — | 1275–1350 / 1300 | 1250 (`sql2::FUNCTION`) |
| SQL-1 parentheses | 8000 / — | 8000 / — | 8000 (`sql2::SQL1_PARENS`) |
| `XPath` parentheses | 1750, 2500 / 3100 | 1875 / 1900 | 1750 (`xpath::PARENS`) |
| `XPath` `not(not(…))` | 1700 / — | 1700 / 1725 | 1600 (`xpath::NOT`, matching SQL-2 `NOT (` share `1/2000 + 1/8000`) |
| `XPath` nested functions `fn:lower-case(…)` | 2125 / 2150 | 775 / 800 | 775 (`xpath::FUNCTION`) |
| full-text parentheses in `CONTAINS` | 4000 / — | 5300–5500 / 5400 | 4000 (`FULLTEXT_NESTING_LIMIT`) |
| full-text `OR` chain, implicit `AND` chain | 4000 / — | — | iterative / 4000 |
| native Lucene parentheses (with and without `+`) | 2000 / — | 2050–2100 / 2075 | 2000 (`NATIVE_NESTING_LIMIT`) |
| inference configuration JSON nesting `?{"a":[[…]]}?` | 8000 / — | — | 8000 (`INFERENCE_NESTING_LIMIT`, iterative in froe) |
| `XPath` `and` chain | 2000 / — | 2200 / 2500 | 2000 (`CONDITION_DEPTH_LIMIT` operators) |
| `XPath` `or` chain over distinct properties (`<= 1001` splits, `>= 1002` stays whole) | 1001 (3/3) / — | 826 / 851 (split); 2902 / — (whole) | 1001 split (`UNION_STATEMENTS_LIMIT` = 1024), 2000 whole (`CONDITION_DEPTH_LIMIT`) |
| `XPath` `or` chain over one property (folded into `in(…)`) | 32000 / — | — | unbounded (`in` list) |
| `XPath` path list `(a0\|a1\|…)` | 1150 / 1275 | 825, 1600 / 850 | 1024 (`PATH_STATEMENTS_LIMIT`) |
| `XPath` nested path unions `/(a\|b)` × k (`2^k` statements) | k = 10 (1024) / k = 11 (2048) | k = 10 / k = 11 | 1024 statements (`PATH_STATEMENTS_LIMIT` / `UNION_STATEMENTS_LIMIT`) |
| SQL-2 `UNION` chain | 1024 / 1500 | 1975–2000 / 2000 | 1023 unions = 1024 statements (`UNION_LIMIT`) |
| SQL-2 `OR` / `AND` / join chains | 4000 (285 s) / — | — | 3999 operators (`CHAIN_DEPTH_LIMIT`) |
| node-type index `NodeTypeIndexLookup.isIndexed` (`[nt:unstructured]`) | 4000 / 5000 | 8500 / — | 2000 (`IS_INDEXED_DEPTH_LIMIT`) |

**Counting rules (`Nesting<N>`):** Constructs that recurse together inside a
single parser (`sql2::NESTING` `[2000, 1250, 8000, 8000]` for parentheses,
functions/casts, SQL-1 parentheses, and leading `NOT`s; `xpath::NESTING`
`[1750, 1600, 775]` for parentheses, `not(…)`, and functions/`+n`/nested
path unions) share a linear stack budget: `n` levels of a construct with
bound `b` spend `n / b` of the stack, so a single construct reaches its
exact bound `b` and mixed constructs share proportionally. In `XPath`,
`and`/`or` tree depth counts operators along the deepest path
(`CONDITION_DEPTH_LIMIT` = 2000; folded `in(…)` lists are flat), while
path-union and OR-split unions count converted statements
(`PATH_STATEMENTS_LIMIT` = `UNION_STATEMENTS_LIMIT` = 1024, answering
both `/(a|b)^10` at 1024 statements and `or` splits up to `max_union + 1`
= 1001, and matching `sql2::UNION_LIMIT` = 1023). The image overflows
its stack at 2048 union statements (`/(a|b)^11`) before exhausting heap,
so `CONVERTED_UNITS_LIMIT` (`R-query-heap`) keeps Java's array limit
(`0x7FFF_FFF7`) and never binds under `UNION_STATEMENTS_LIMIT`. The
node-type index's `isIndexed` recursion is bounded by
`IS_INDEXED_DEPTH_LIMIT` = **2000** levels. `deep::` unit tests and
`query_image_probe_tests` verify these bounds end-to-end on froe's
128 MiB query thread (`STACK_SIZE`) in debug builds.

---

## 14. Interop test cases

Each case runs the statement through the Sling probe
(`crates/froe-cli/tests/interop/sling.rs`, `sling_install_query_probe`) and
through froe on a copy of the same store, comparing printed lines. The probe
today accepts only `JCR-SQL2` and prints `getPath()`, one column, or the
explain `plan`; cases marked **(L)** need a `language` parameter (`xpath`,
`sql`), **(C)** a multi-column mode printing `getColumnNames()` then each row's
values with null as an explicit token, **(E)** printing the exception class
and message instead of a 500 (catch `Exception` in the JSP and print
`e.getClass().getName() + ": " + e.getMessage()`, plus the cause chain).

Store setup S1 (created through Sling POST as `nt:unstructured` unless
stated): `/content/t` with children `a{p='a', n=1, d=DATE 2020-01-01T00:00:00.000Z}`,
`b{p='b', n=2, tags=['x','y']}`, `c{p='c', n=10, title='Hello World'}`,
`d{p=['a','c']}`, `e` (no properties), `a/jcr:content{title='inner'}`,
`/content/t2/a{p='a'}`; plus one `sling:Folder` `/content/f`.

1. `SELECT * FROM [nt:unstructured] AS s WHERE ISDESCENDANTNODE(s, '/content/t')` — paths, traversal or property index; with **(C)** the wildcard columns (`s.jcr:primaryType`, … from `rep:namedSingleValuedProperties`).
2. `SELECT [jcr:path], [p] FROM [nt:unstructured] WHERE [p] = 'a'` **(C)** — multi-valued `d` matches.
3. `SELECT * FROM [nt:unstructured] WHERE [p] IN('c', 'a', 'b', 'a') AND ISDESCENDANTNODE('/content')` — `EXPLAIN` shows the HashSet-ordered `in(…)`.
4. `EXPLAIN SELECT * FROM [nt:unstructured] AS s WHERE s.[p] = 'a' OR s.[n] = 2` — the alternative union and its order (§10.4).
5. `SELECT * FROM [nt:unstructured] WHERE [p] = 'a' OR [n] = 2` — row order of the union without `ORDER BY`.

   In the pinned image neither #4 nor #5 is a union: the `nodetype` index
   serves `[nt:unstructured]` for the original OR and each side alike, and
   with no index on either side (`[nt:base]`) the original OR runs as one
   traversal, because the union costs more (§1.2 step 7). Neither #3's
   `nodetype` plan nor the traversal plan over `[nt:base]` prints the
   `in(…)` list, so #3's `EXPLAIN` shows no HashSet order in the image;
   that order shows only in a plan whose index prints its restriction,
   such as a property index on `p` (task 1368).
6. `SELECT * FROM [nt:unstructured] WHERE ISCHILDNODE('/content/t') ORDER BY [n] DESC` — nulls last when descending.
7. Same with `ORDER BY [n]` — nulls first; `n` mixed with `p` string ordering by type tag.
8. `SELECT * FROM [nt:unstructured] WHERE [n] > 1.5` — DECIMAL literal against LONG.
9. `SELECT * FROM [nt:unstructured] WHERE [n] > +1.5` — the `+` negation quirk (matches all with `n > -1.5`).
10. `SELECT * FROM [nt:unstructured] WHERE [d] > CAST('2019-01-01T00:00:00.000Z' AS DATE)`.
11. `SELECT * FROM [nt:unstructured] WHERE [n] = CAST('x' AS LONG)` **(E)** — `javax.jcr.query.InvalidQueryException: java.lang.NumberFormatException: For input string: "x"`.
12. `SELECT * FROM [nt:unstructured] WHERE LOWER([title]) LIKE 'hello%'`.
13. `SELECT * FROM [nt:unstructured] WHERE NAME() = 'a' AND ISDESCENDANTNODE('/content')`.
14. `SELECT * FROM [nt:unstructured] WHERE LOCALNAME() LIKE 'jcr%'` / `NAME() = 'jcr:content'`.
15. `SELECT * FROM [nt:unstructured] WHERE LENGTH([p]) = 1` and on `d` **(E)** (multi-valued LENGTH error appears at iteration).
16. `SELECT * FROM [nt:unstructured] WHERE [jcr:content/title] = 'inner'` — relative property.
17. `SELECT * FROM [nt:unstructured] WHERE [jcr:content/title] IS NULL AND ISCHILDNODE('/content/t')` — new inexistence semantics.
18. `SELECT a.* FROM [nt:unstructured] AS a INNER JOIN [nt:unstructured] AS b ON ISCHILDNODE(b, a) WHERE ISDESCENDANTNODE(a, '/content')` **(C)**.
19. Same with `LEFT OUTER JOIN` and a `b.[p]` column **(C)** — null right side.
20. `SELECT * FROM [nt:unstructured] AS s WHERE CONTAINS(s.*, 'hello')` — without a full-text index: no rows; with the default Lucene index: rows and `[jcr:score]` **(C)**.
21. `SELECT [rep:excerpt] FROM [nt:unstructured] WHERE CONTAINS(*, 'hello')` **(C)**.
22. `SELECT * FROM [nt:unstructured] WHERE ISDESCENDANTNODE('/content') OPTION(LIMIT 2, OFFSET 1)`.
23. `SELECT * FROM [nt:unstructured] OPTION(TRAVERSAL FAIL)` **(E)** — `java.lang.IllegalArgumentException: Traversal query (query without index): …` text in full; the caller is `(<function not configured>)` (§16). In the pinned image the `nodetype` index serves `[nt:unstructured]`, so this statement answers rows; the traversal text needs a selector no index serves, such as `SELECT * FROM [nt:base] WHERE [x] = 1 OPTION(TRAVERSAL FAIL)` (task 1368).
24. Error texts **(E)**: `SELECT * FROM [nt:base] WHERE name =>'Hello'`, `select * fro`, `SELECT * FROM [nt:nope]`, `SELECT * FROM [nt:base] WHERE [x] = +'a'`, `SELECT * FROM [nt:base] OPTION(INDEX TAG [a-b])`, `SELECT * FROM [nt:base] OPTION(TRAVERSAL MAYBE)`, `SELECT * FROM [nt:base] WHERE CONTAINS(., 'x')`, an unterminated `'abc` and `[abc`.
25. `SELECT * FROM [nt:base] AS a UNION SELECT * FROM [nt:base] AS b` **(E)** — the shared selector map.
26. `SELECT [jcr:path] FROM [nt:unstructured] WHERE CONTAINS(*, '"abc')` **(E)** — a full-text syntax error at execution, `Invalid expression: '"abc'`: the text is the static operand as `toString` prints it, a literal in quotes (task 1368). `CONTAINS(*, 'a OR')` is **no** error: the text is trimmed and `OR` separates only when a space follows it (`FullTextParser.parseOr`), so the final `OR` is a word, and without a full-text index the query returns no rows.
27. `MEASURE SELECT * FROM [nt:unstructured] WHERE ISCHILDNODE('/content/t')` **(C)**.
28. **(L)** XPath `/jcr:root/content/t/*[@p = 'a']` and `/jcr:root/content/t//element(*, nt:unstructured)[jcr:like(@p, 'a%')] order by @n descending`.
29. **(L)** XPath `/jcr:root/content/(t | t2)/*[@p = 'a' or @n = 2]` — path union plus OR union.
30. **(L)** XPath `//*[fn:name() = 'a']`, `//*[fn:name() = 'a b']` (never matches), `//*[fn:name() = @p]` **(E)** (IAE from rendering).
31. **(L)** XPath `/jcr:root/content/t/*/(@p | @n)` **(C)** — column list.
32. **(L)** XPath `/jcr:root/content/t//*[jcr:contains(., 'hello')]/rep:excerpt(.)` **(C)**.
33. **(L)** XPath `//*[@jcr:primaryType = 'nope']` **(E)** — `… converted to SQL-2 Query: … from [nope](*) …; expected: unknown node type`.
34. **(L)** XPath `//*[@p = $v]` **(E)** — the bind-variable failure.
35. **(L)** `sql`: `SELECT * FROM nt:unstructured WHERE jcr:path LIKE '/content/t/%'` **(C)** — the added `jcr:path`, `jcr:score` columns.
36. **(L)** XPath `explain /jcr:root/content/t/*` — the `statement` column holds the converted SQL-2.
37. A query validator: create `/oak:index/queryValidator/v{pattern='.*forbidden.*', failQuery=true}`, restart, run `SELECT * FROM [nt:base] WHERE [forbidden] = 1` **(E)**.
38. Limits: a store with > 100 000 nodes under one parent, `SELECT * FROM [nt:base] WHERE [x] = 1 OPTION(TRAVERSAL OK)` **(E)** — read limit text, and only after the first rows were printed.

---

## 15. Implementation notes for froe

| Oak area | froe location (existing or new) |
| --- | --- |
| tokenizers, grammars, XPath model and rendering, AST, `toString` texts, error texts | new `crates/froe/src/query/` module: `sql2/lexer.rs`, `sql2/parser.rs`, `xpath/` (converter, statement, expression), `ast/`, `error.rs` |
| `FullTextParser`, `FullTextTerm`, `LikePattern` | `query/fulltext.rs`, `query/like.rs`; `LikePattern` bounds may also serve `index/property` range lookups |
| node types, `rep:namedSingleValuedProperties`, sub-type sets | `crates/froe/src/writer/content_edit/system/` and `node_types.rs` already read the registry; expose a read-only view for selectors |
| name/path mapping, ISO 9075 | `writer/content_edit/system/names.rs` (names); `ISO9075` is new (`_xHHHH_` encode of characters that are not XML name characters per `XMLChar`, plus `_x` followed by four hex digits; decode `_x[0-9A-Fa-f]{4}_`) |
| values, conversions, `compareTo`, dates | `content/value`, `java/numbers.rs`, `java/iso8601.rs`; `BigDecimal` parsing/`toString`/`negate` is needed for `DECIMAL` literals and their `cast('…' as decimal)` text |
| Java `String.hashCode`, `HashMap`/`HashSet` iteration | `hashing::utf16_string_hash`, `java_hash.rs` (`JavaHashMap` with String keys). The union and `IN` orders need a **generic** Java `HashSet` over arbitrary keys with caller-supplied `hashCode`/`equals` (constraints, static operands); extend `java_hash` rather than special-casing |
| `toLowerCase`/`toUpperCase` (LOWER/UPPER, full-text filtering) | the JVM default locale (§16); use `String.toLowerCase(Locale.ROOT)` semantics and document the assumption |
| regex (`QueryValidator` patterns, `explain` stripping) | `crates/froe/src/regex/` (`java_matcher`) |
| indexes, cursors, plans, costs | planning half; property index lookups from `index/property`, Lucene from `index/lucene/read.rs`, counters from `index/counter` |
| traversal cursor | `content/traversal.rs`, skipping hidden names |
| CLI | `crates/froe-cli/src/command_line.rs` new `query` command (`--language jcr-sql2|sql|xpath`, `--limit`, `--offset`, `--bind name=value`, `--columns`), output in `output.rs` style; exceptions printed as the JCR caller would see them (§1.3 table) |

Ordering of work: tokenizer and parser with the `sql2.txt`/`sql1.txt` error
vectors as unit tests; XPath converter against all 203 `xpath2sql` vectors
(compare after applying the `formatSQL` transformation); AST `toString`,
`simplify` and `buildAlternativeQuery` against `SQL2OptimiseQueryTest` and
the `EXPLAIN` vectors of `sql2_explain.txt`; then execution.

---

## 16. What froe cannot know

* **JVM default locale** — `toLowerCase()`/`toUpperCase()` in `LOWER`/`UPPER`
  evaluation and `FullTextTerm` filtering (Turkish dotless `i` is the classic
  divergence). The pinned image's JVM reports `en_US` (`LANG`/`LC_ALL=
  en_US.UTF-8`; probed as the `sling` user, task 1349 of plan 0013; also QE §1.4), whose
  case mappings are the locale-independent ones `Locale.ROOT` uses (the JDK
  documents locale-specific mappings only for Turkish, Azeri and
  Lithuanian); froe assumes it. The default time zone is `Etc/UTC`.
* **Runtime toggles** — the five `FT_OAK-*` features (§2.1) can be flipped at
  runtime through the `FeatureToggle` service, and `QueryEngineSettingsMBean`
  (JMX) can change `limitReads`, `limitInMemory`, `failTraversal`,
  `fastQuerySize` and the automatic option mapping; froe assumes the defaults.
* **System properties** — every `oak.*` property of §2.2; none is set in the
  image (its JVM arguments carry no `-Doak.*`; the only `oak.*` system
  property at run time is `oak.fastQuerySize=false`, QE §1.4), but a
  differently launched instance may.
* **Query validator state** — Oak loads `/oak:index/queryValidator` once at
  start (§13.3); froe reads the store's current patterns.
* **Session state** — session-local namespace remappings and non-admin access
  control filtering of rows; froe answers for an admin session without
  remappings.
* **Caller names (settled, not environment-specific in the image)** — the
  `; called by <caller>` part of the traversal message is
  `IndexUtils.getCaller(settings.getIgnoredClassNamesInCallTrace())`. It
  names a stack frame only when that list is non-empty; the list defaults
  to empty (`QueryEngineSettings.classNamesIgnoredInCallTrace`) and is set
  only by `QueryEngineSettingsService` (inactive in the image, QE §1.2) or
  the `QueryEngineSettings` MBean. An empty list answers
  `(<function not configured>)`, observed in the pinned image (task 1368),
  so froe prints `; called by (<function not configured>); consider
  creating an index` exactly.
* **Live index state** — asynchronous Lucene indexes lag the content; results
  of queries answered by an async index depend on the last indexing cycle.
* **JDK texts** — messages of `NumberFormatException`, `BigDecimal` and enum
  `valueOf` exceptions come from the image's JDK and can change between JDK
  versions; froe copies the image JDK's texts. The image runs Temurin
  `21.0.10+7-LTS` (QE §1.4); the texts observed there (task 1318):
  `Long.parseLong`, `Integer.parseInt`, `Double.parseDouble` →
  `For input string: "<s>"` (`Double.parseDouble("")` → `empty String`);
  `new BigDecimal(s)` → `Character <c> is neither a decimal digit number, decimal point, nor "e" notation exponential mark.`,
  `No digits found.` (`"-"`, `"."`),
  `Character array contains more than one decimal point.` (`"1.2.3"`), and a
  **null** message for `""` and `"1e"`; `String.substring` →
  `StringIndexOutOfBoundsException: Range [b, e) out of bounds for length n`
  (the one-argument form reports `e` = length, e.g. `Range [4, 3) …`);
  enum `valueOf` → `No enum constant <class>.<NAME>`.

---

## 17. Open questions

All five are settled against the pinned image (task 1318; the observations
are asserted by `crates/froe-cli/tests/interop/query/oracle.rs` `open_questions_settle_against_oak`):

1. **Settled.** `SimpleExcerptProvider`'s output for unselected excerpt
   columns is pinned by the cases of §12.8 (property order, escaping,
   whole-word case-insensitive highlighting, the path for a missing
   property, the `StringIndexOutOfBoundsException` of a bare
   `rep:excerpt`); no fragment is cut, and the rest is specified in
   [`query-excerpts.md`](query-excerpts.md) (task 1327). Index-answered
   excerpts belong to QI §6.2.
2. **Settled.** `mergeSorted` ties alternate sides, starting with the left
   (§12.4, `union_ties`).
3. **Settled.** The probe was extended by task 1315 (`query/mod.rs`,
   `probe/query_probe.jsp`) to every language **(L)**, every column with an
   explicit null **(C)** and the exception chain **(E)**; task 1318 adds the
   oracle probe (`probe/oracle_probe.jsp`) for what only Oak's own objects
   reach.
4. **Settled.** The image runs Temurin `21.0.10+7-LTS`; its texts are listed
   in §16 and asserted by `exception_texts`.
5. **Settled.** `MEASURE` counts every cursor `next()` per selector and the
   rows passing the constraint for `query` (§12.5, `measure_counts`); froe
   reproduces them only by reading in Oak's cursor order, as §12.5 says.
