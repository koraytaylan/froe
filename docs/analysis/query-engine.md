# Query engine: how Oak 1.90.0 executes a parsed query

Behaviour-exact specification of what Oak's query engine does with a statement
**after** it has been parsed: which prepared alternatives it costs and which one
it runs, how each selector's filter is built, which query indexes are offered
and how one is chosen, how each index answers and in which order, how rows not
fully handled by the index are filtered, sorted, de-duplicated and paged, how
joins and unions are executed, and the exact `EXPLAIN` and `MEASURE` output. It
is written so that a read-only `froe query REPO 'SELECT …'` (and `--xpath`)
returns exactly the rows, row order, columns and plan Oak 1.90.0 returns to an
administrative session in the pinned Sling image.

Out of scope, and assumed from their own specifications: the SQL-2 and XPath
grammars and the AST each produces (`SQL2Parser`, `XPathToSQL2Converter`), each
constraint's `evaluate()` semantics (value conversion, `LIKE`, `CONTAINS`
evaluation without an index), and the full translation of a filter into a
Lucene query (`LucenePropertyIndex.getLuceneRequest`, §6.5.6 outlines it). Where
this document needs a constraint's contribution to the filter it states it.

Builds on (does not repeat):

- [`index-definitions.md`](index-definitions.md) — what a definition node is,
  the path filter (`includedPaths`/`excludedPaths`), `:index-definition`.
- [`index-property-storage.md`](index-property-storage.md) — the `:index`
  structures the property, unique, node-type and reference indexes store
  (cited as **IPS §n**), and the counter index and `NodeCounter` estimate
  (IPS §9–§11).
- [`lucene-oak-documents.md`](lucene-oak-documents.md) — the fields a Lucene
  document carries (cited as **LOD §n**), including `:dv<name>` sort fields
  (LOD §3.5) and the format-version rule (LOD §1).
- [`lucene-4-7-codec.md`](lucene-4-7-codec.md) — reading the index files.
- [`write-session-semantics.md`](write-session-semantics.md) §4.2 — the
  persisted child order of a segment node (cited as **WSS §4.2**).

## Sources and revisions

Oak Java is cited as `<module>` and a path below
`src/main/java/org/apache/jackrabbit/oak/`. The revision read is the
**consumer build, tag `jackrabbit-oak-1.90.0`** (the pinned checkout is
`4984c4cf26`; every file below was read at the tag). Files that differ between
the tag and `4984c4cf26`, and how:

| File | Trunk change (not in 1.90.0) |
| --- | --- |
| `oak-core` `query/QueryImpl.java` | `isIgnoreLimitInIndexSelection` setting (limit no longer always caps the entry count, §5.2); traversal warning message gains the plan |
| `oak-core` `query/UnionQueryImpl.java`, `QueryEngineSettings.java` | union-by-score legacy switch inverted (§7.6) |
| `oak-search` `spi/query/FulltextIndexPlanner.java` | `FT_OAK-12171`/`FT_OAK-12221` null-check weights (§6.5.3) |
| `oak-search` `spi/query/FulltextIndex.java`, `IndexDefinition.java` | new properties; no change to anything specified |
| `oak-query-spi` `Filter.java`, `QueryIndex.java`, `QueryLimits.java`; `oak-core` `query/index/FilterImpl.java`, the five function operands | new limit methods only |

**The 1.90.0 behaviour is the one specified.**

Sling code read: `org.apache.sling.jcr.oak.server` **1.4.4** at its release tag
(`internal/OakSlingRepositoryManager.java`,
`internal/index/LuceneIndexRepositoryInitializer.java`), every jar's
`OSGI-INF/*.xml` in the image, and the feature files
`org.apache.sling.starter-14-{oak_base,oak_tar}.slingosgifeature`. A scan of
every jar's class files for the string
`org/apache/jackrabbit/oak/spi/query/QueryIndexProvider` finds it only in
`oak-query-spi`, `oak-core`, `oak-jcr`, `oak-lucene` and
`org.apache.sling.jcr.oak.server` (§1.1). The JVM is JDK 21.0.10
(`write-session-semantics.md`, Sources).

---

## 0. The pipeline in one page

1. **Parse** (`QueryEngineImpl.parseQuery`): the statement becomes a `Query`
   (a `QueryImpl`, or a `UnionQueryImpl` for an explicit `UNION`). For a
   non-internal statement whose constraint contains a convertible `OR`, an
   **alternative** union query is built (§2.2). Every query is `init()`ed.
2. **Prepare and select** (`prepareAndSelect`): every candidate is prepared
   (each selector gets the cheapest index, §5) and the cheapest candidate runs;
   ties keep the original (§2.3).
3. **Execute** (`QueryImpl.getRows`): the source is executed; each selector
   reads its index cursor and drops rows that do not exist for the session, do
   not match the selector's node type, fail a pushed-down selector constraint
   or the join condition (§4.5); the **whole** `WHERE` constraint is then
   re-evaluated on every surviving row (§3.3); then `DISTINCT`, sort (unless the
   index already sorted, §3.4), `OFFSET`, `LIMIT` (§7.1).
4. **Explain / measure** replace the rows by one plan row, or by scan counts
   (§10).

---

## 1. The configuration in the image

### 1.1 The query indexes offered

`OakSlingRepositoryManager.activate` builds `new Jcr(oak, false)` and passes a
`WhiteboardIndexProvider` (`jcr.with(indexProvider)`) — the only query index
provider Oak is given (`Jcr.setUpOak` → `Oak.with(QueryIndexProvider)`;
`Oak.createNewContentRepository` composes the list with
`CompositeQueryIndexProvider.compose`). Because the `Jcr` is built with
`initialize == false`, none of `OakDefaultComponents`' providers are added. The
whiteboard provider answers, on every call, the concatenation of
`getQueryIndexes(root)` over every `QueryIndexProvider` service
(`oak-query-spi` `spi/query/WhiteboardIndexProvider.java`). Those services in
the image:

| Service | Registered by | Indexes it returns | `getMinimumCost()` |
| --- | --- | --- | --- |
| `PropertyIndexProvider` | `oak-core` DS component | one `PropertyIndex` (`getIndexName()` = `property`) | `PropertyIndexPlan.COST_OVERHEAD` = **2** |
| `NodeTypeIndexProvider` | `oak-core` DS component | one `NodeTypeIndex` (`nodeType`) | `NodeTypeIndexLookup.MINIMUM_COST` = **2.05** |
| `ReferenceIndexProvider` | `oak-core` DS component | one `ReferenceIndex` (`reference`) | `ReferenceIndex.COST` = **1** |
| `LuceneIndexProvider` | `LuceneIndexProviderService.activate` (`bundleContext.registerService(QueryIndexProvider…)`) | `AggregateIndex(new LuceneIndex(tracker, aggregator))` and `new LucenePropertyIndex(tracker, augmentorFactory)` (`LuceneIndexProvider.getQueryIndexes`) | `LuceneIndex.MIN_COST` = **2.2** (through `AggregateIndex.getMinimumCost`); `FulltextIndex.MIN_COST` = **2.1** |
| `OrderedPropertyIndexProvider` | `oak-core`, `configuration-policy="require"` | **inactive** — the feature configures no PID for it; even active it returns an empty list | — |

There is **no** counter query index: the `counter` index is only read for
estimates (§5.6). `TraversingIndex` is not a provider; `QueryImpl` adds it
itself (§5.4). Every distinct minimum cost differs, so the service order of the
whiteboard never decides anything (§5.1).

`aggregator` is the `NodeAggregator` service Sling registers
(`OakSlingRepositoryManager.getNodeAggregator`: `nt:file` → `jcr:content`). It
is consulted only by the compatVersion-1 `LuceneIndex` (§6.6).

### 1.2 `QueryEngineSettings`

`QueryEngineSettingsService` (`oak-core` `query/QueryEngineSettingsService.java`)
is `configuration-policy="require"` and the feature has no configuration for
it, so it never activates. `SessionQuerySettingsProviderService` is likewise
required-config and inactive. The settings object the engine uses is `Oak`'s
own `QueryEngineSettings` (`Oak.queryEngineSettings`, reached through
`MutableRoot.getQueryEngine` → `ExecutionContext.getSettings`), with JVM
defaults (no `-Doak.*` property is set by `bin/launch.sh` or the feature):

| Setting | Value in the image | Source |
| --- | --- | --- |
| `limitInMemory` | **500000** | `DEFAULT_QUERY_LIMIT_IN_MEMORY`, `oak.queryLimitInMemory` |
| `limitReads` | **100000** | `DEFAULT_QUERY_LIMIT_READS`, `oak.queryLimitReads` |
| `failTraversal` | **false** | `oak.queryFailTraversal` |
| `fullTextComparisonWithoutIndex` | **false** | `oak.queryFullTextComparisonWithoutIndex` |
| `sql2Optimisation` | **true** | `oak.query.sql2optimisation` |
| `SQL2_OPTIMIZATION_2` | **true** | `oak.query.sql2optimisation2` (static) |
| `strictPathRestriction` | **`DISABLE`** | field default |
| `prefetchCount` | **0** (−1 resolved through a disabled feature, §1.3) | `oak.prefetchCount` |
| `isInferenceEnabled` | false | `oak.query.InferenceEnabled` |
| query length warn / error | 1 MiB / 100 MiB of `String.length()` | `oak.query.length.warn.limit` / `.error.limit` |
| `fastQuerySize` | **true** (set by `Jcr.withFastQueryResultSize(true)` from `oak.query.fastResultSize`) — affects `getSize()` only | `OakSlingRepositoryManagerConfiguration` |
| query validator | no patterns | `QueryValidator` |
| `MAX_UNION` | 1000 | `oak.sql2MaxUnion` |
| `QuerySelectionMode` | `CHEAPEST` | `QueryEngineImpl.querySelectionMode` |
| `traversalEnabled` | true | `QueryEngineImpl.traversalEnabled` |

### 1.3 Feature toggles: all off

`Oak.with(Whiteboard)` creates five `Feature`s with `Feature.newFeature(name,
whiteboard)` (`oak-core-spi` `spi/toggle/Feature.java`): a new `AtomicBoolean`
(false) exposed as a `FeatureToggle` service. Nothing in the image enables a
toggle, so each is **non-null and disabled**. The getters then answer:

| Toggle | Getter | Rule | Image |
| --- | --- | --- | --- |
| `FT_OAK-10490` | `getPrefetchCount()` | `prefetchCount == -1` → `20` if enabled else `0` | **0**: no prefetch cursor (`SelectorImpl.executeInternal`) |
| `FT_OAK-10532` | `getImprovedIsNullCost()` | `feature == null \|\| enabled` | **false** (§6.5.3) |
| `FT_OAK-11214` | `getOptimizeInRestrictionsForFunctions()` | `feature == null \|\| enabled` | **false**: `lower()`, `upper()`, `name()`, `localname()`, `path()` operands add **no** `IN` restriction to the filter (`LowerCaseImpl.restrictList` etc. return early) |
| `FT_OAK-11949` | `isSortUnionQueryByScoreEnabled()` | `feature != null && enabled` | **false** (§7.6) |
| `FT_OAK-12007` | `isOptimizeXPathUnionEnabled()` | `feature != null && enabled` | **false** (XPath conversion) |

Note the asymmetry: the first three default to *enabled* when Oak runs without
a whiteboard (tests, oak-run), but are *disabled* in the image.

### 1.4 The image's JVM (observed)

Read from the running Sling JVM by the oracle probe
(`crates/froe-cli/tests/interop/query/oracle.rs`, `image_facts`; task 1318):

| Fact | Value in the image | Consequence |
| --- | --- | --- |
| JDK | Temurin `21.0.10+7-LTS` (Eclipse Adoptium), `linux/amd64` | the JDK texts froe copies (QL §16) are this build's |
| `user.language` / `user.country` | `en` / `US` (`LANG=en_US.UTF-8`); `Locale.getDefault()` = `en-US` | locale-sensitive lower- and upper-casing is the non-Turkish one |
| `user.timezone` | `Etc/UTC` (`TimeZone.getDefault()`, offset 0) | default-zone date formatting and parsing is UTC |
| `file.encoding` | `UTF-8` | — |
| JVM arguments | `--add-opens=java.base/java.lang=ALL-UNNAMED` and the launcher's own `-Dproject.*`, `-Dapp.*`, `-Dbasedir`, `-Dfile.encoding=UTF-8`: **no** `-Xss`, `-Xmx` or `-Doak.*` | every `oak.*` property has its code default; one system property `oak.fastQuerySize=false` is set at run time (by Sling's repository manager), which only `getSize()` reads |
| `ThreadStackSize` | 1024 KiB (`DEFAULT`) | the stack every request thread recurses on (QL §13.5) |
| `MaxHeapSize` | `ERGONOMIC`: a quarter of the container's memory (2 074 083 328 bytes on an 8 GiB podman machine) | the heap depends on the host, so froe bounds nothing by it (QL §13.5) |
| `ShowCodeDetailsInExceptionMessages` | true (`DEFAULT`) | `NullPointerException`s carry the helpful text (QI §2.3.3, §2.4.1; §8.4 below) |
| `BooleanQuery.getMaxClauseCount()` | **1024** (QI §5) | a full-text expression of 1025 `OR` terms throws `TooManyClauses` inside the cursor, which swallows it: **no rows, no exception**; 1024 terms answer |
| commons-collections4 | bundle `4.5.0`; oak-core's `ArrayListValuedHashMap` is wired to it (`new HashMap<>(16)` of `ArrayList`s created on a key's first `put`, verified from its bytecode) | froe's `JavaListValuedHashMap` |
| `Math.log`, `Math.pow(1.1, k)` | correctly rounded at every sampled point (`log(2)` = `0x1.62e42fefa39efp-1`, `log(1.1)` = `0x1.8663f793c46ccp-4`, `pow(1.1, 10)` = `0x1.4bffc0c03023ep1`, `pow(1.1, 200)` = `0x1.6a372f8ebc20ep27`) | QI §5.4.2, §2.3.3 |

---

## 2. `QueryEngineImpl`: candidates and selection

`oak-core` `query/QueryEngineImpl.java`.

### 2.1 `parseQuery`

1. Length check: `statement.length() > queryLengthErrorLimit` → `ParseException`.
2. `settings.getQueryValidator().checkStatement(statement)` (no patterns).
3. Languages: `JCR-SQL2`, `JCR-JQOM` parse directly; `sql` with
   `setSupportSQL1(true)`; `xpath` is converted by `XPathToSQL2Converter` and
   parsed with `setIncludeSelectorNameInWildcardColumns(false)`. A
   `-noLiterals` suffix forbids literals.
4. `parser.parse(statement, false)` — **not** initialised yet.
5. If `settings.isSql2Optimisation()` and the query is not internal
   (`statement` contains `QueryEngine.INTERNAL_SQL2_QUERY`), `q2 =
   q.buildAlternativeQuery()`; if `q2 != q` it is appended. The list is
   `[original, alternative?]`.
6. Every query in the list is `init()`ed (§3.1); a failure becomes a
   `ParseException("<statement>: <message>")`.

### 2.2 The alternative: `OR` converted to `UNION`

`QueryImpl.buildAlternativeQuery`: if `constraint != null`,
`unionList = constraint.convertToUnion()` (an `UnsupportedOperationException`
— more than `MAX_UNION` — returns `this`). With **more than one** element a
union is built. The constraint conversion (`oak-core` `query/ast/`):

* `ConstraintImpl.convertToUnion()` — empty set (not convertible).
* `OrImpl.convertToUnion()` — a **`java.util.HashSet`**: for each operand, its
  own conversion if non-empty, else the operand itself. Iteration order is
  therefore Java `HashSet` order over `ConstraintImpl.hashCode() =
  toString().hashCode()` (equality is `toString()` equality, so textually equal
  operands collapse); `AndImpl`/`OrImpl`, `InImpl` and
  `PropertyExistenceImpl`/`PropertyInexistenceImpl` hash otherwise (QL §10.4).
* `AndImpl.convertToUnion()` — operands with a non-empty conversion are
  collected into a `LinkedHashSet` `union` (throwing past `MAX_UNION`), the
  rest into a `HashSet` `nonUnion`. If `union` is non-empty and `nonUnion` has
  exactly one element `r`, the result is `{c AND r | c ∈ union}` (a
  `LinkedHashSet` in `union` order). Otherwise (`SQL2_OPTIMIZATION_2`)
  `addToUnionList` distributes: `pullOrRight()`, and if the last constraint is
  an `OrImpl`, recursively `AND(first constraints…, c)` for each `c` of that
  `OR` in its list order; a result of one element means "not a union" (empty).

The union tree is built **left-deep from the end** (`buildAlternativeQuery`):
for the elements `c1, c2, …, cn` in set order, with `qi` a copy of the query
whose constraint is `ci`,

```
n = 2:  union(q2, q1)
n = 3:  union(q3, union(q2, q1))
n:      union(qn, union(qn-1, … union(q2, q1)))
```

so without `ORDER BY` the alternative's rows come **`qn` first, `q1` last**
(§7.6). Each `qi` is `copyOf()` — columns and source copied, `explain`,
`measure`, `isInternal`, `distinct`, `queryOptions` copied, **orderings not**;
the union receives the orderings and gives each side its own copy
(`UnionQueryImpl.setOrderings`). The union is `unionAll = false`, i.e.
**distinct**.

`qi.statement` is recomposed (`recomposeStatement`): `original.substring(0,
upper.indexOf(" WHERE ") + 7) + constraint.toString()`, plus
`original.substring(upper.indexOf(" ORDER BY "))` when present. `" WHERE "`
must be delimited by single spaces; when it is not found `indexOf` is −1 and the
prefix is the first six characters. This statement is what `EXPLAIN` prints for
a union (§10.2).

### 2.3 `prepareAndSelect`

* One candidate: `prepare()`, then `verifyNotPotentiallySlow()` (§5.5).
* Several: each is `prepare()`d in list order; `cost =
  q.getEstimatedCost()`, but **`+∞` if `q.containsUnfilteredFullTextCondition()`**
  (an `OR` mixing full-text and non-full-text operands, `OrImpl`); the first
  query, or one with `cost < bestCost` **strictly**, becomes the result — so a
  tie keeps the **original**. `CHEAPEST` mode keeps that result.
  `verifyNotPotentiallySlow()` runs on the result only if **every** candidate
  was potentially slow.

`UnionQueryImpl.getEstimatedCost() = 10 + left + right` (so a union must beat
the original by more than ten). `QueryImpl.getEstimatedCost()` is the prepared
source's cost (§3.2).

### 2.4 Limit and offset

`executeQuery(statement, language, limit, offset, …)`: an absent limit (the JCR
`Query` without `setLimit`) takes the first candidate's own `getLimit()` (from
`OPTION(LIMIT n)`), else `Long.MAX_VALUE`; likewise offset, else 0; negative
values throw `IllegalArgumentException`. Every candidate then gets
`setLimit`/`setOffset`, bindings, `setTraversalEnabled(true)`. A union passes
`limit + offset` (saturated) to both sides as their limit and applies offset and
limit itself (`UnionQueryImpl.applyLimitOffset`).

---

## 3. `QueryImpl`

`oak-core` `query/QueryImpl.java`.

### 3.1 `init`

1. `constraint = constraint.simplify()` — **after** the union conversion of
   §2.2, which therefore saw the unsimplified tree.
2. An `AstVisitorBase` binds every AST node to the query and to its selector;
   two selectors with one name throw `IllegalArgumentException("Two selectors
   with the same name: …")`. `selectors` is in visit order.
3. `source.setQueryConstraint(constraint)`; columns bound.
4. `distinctColumns[i] = false` for a column whose property is `jcr:score` or
   starts with `rep:facet(`, else true (§7.4).

### 3.2 `prepare`

`sources = source.getInnerJoinSelectors()`, `conditions =
source.getInnerJoinConditions()`.

* **One source** (no join, or an outer join whose inner part is one source):
  `estimatedCost = source.prepare().getEstimatedCost()`, then
  `isSortedByIndex = canSortByIndex()`.
* **Several** (inner joins): a greedy order. Repeat until `sources` is empty:
  for each remaining source `i` in list order, `test = buildJoin(result,
  sources[i], conditions)` — the source itself when `result == null`, else a
  new `JoinImpl(result, sources[i], INNER, j)` with the **first** condition `j`
  that cannot be evaluated on `result`'s selectors but can with `sources[i]`
  added, or `null` (skipped) if none — then `test.prepare()`; the lowest cost
  wins, **ties keep the earlier index**; every test is `unprepare()`d; the
  winner is removed, `best.prepare(bestPlan)` re-applied, `result = best`. The
  final `result` replaces `source`; so the executed (and explained) join order
  is the greedy one, not the statement's.

`JoinImpl.prepare()` cost = `left + 2 × right`.

The trials share state, so a trial's cost depends on what earlier calls left
behind: a trial join reuses the partial result's kept plan when it has one,
and `unprepare()` of a trial clears the plans, pushed-down constraints and
join conditions of **every** selector in it, the partial result's included.
So the first trial of a step costs the partial result's selectors with their
kept plans, and later trials re-plan them — now with the trial's join
condition added, whose push-down (`[p] IS NOT NULL` for an equi-join, §4.4)
can change their filter and plan. A source that no remaining condition links
to the partial result is not tried; when no source can be, `best` is null and
`best.prepare(bestPlan)` throws the `NullPointerException` of §8.4.

### 3.3 `getRows`

1. `prepare()`; log-only path-filter warnings.
2. `explain` → one row (§10.1).
3. `RowIterator` over the source: `source.execute(baseState)` once; then
   repeatedly `source.next()`; a row is produced only if `constraint == null ||
   constraint.evaluate()`. If evaluation fails and `constraint.evaluateStop()`
   is true, iteration **ends**. The **entire** `WHERE` constraint is evaluated
   for every row the source returns, whatever the index already guaranteed —
   with the exceptions built into the constraints themselves (a
   `FullTextSearchImpl` answers `true` under a `FulltextQueryIndex` and `false`
   under any other index, `NativeFunctionImpl` likewise for `NativeQueryIndex`;
   see their `evaluate()`).
4. `orderBy = isSortedByIndex ? null : ResultRowImpl.getComparator(orderings)`
   (null without `ORDER BY`).
5. `FilterIterators.newCombinedFilter(rowIt, distinct, limit, offset, orderBy,
   settings)` (§7.1). With an `orderBy`, `hasNext()` is forced immediately and
   `size = max(0, min(limit+offset, readCount) − offset)`.
6. `measure` → `MeasuringIterator` (§10.3).

`currentRow()` captures, per row: `trees[i] = selectors[i].currentTree()` (in
`selectors` order — the order of `init`, not the greedy join order), column
values `c.currentProperty()`, and `orderValues[i] =
orderings[i].getOperand().currentProperty()`.

### 3.4 `canSortByIndex`

True only if there are orderings, **exactly one selector**, the selector's plan
is an `IndexPlan` (an `AdvancedQueryIndex`) with a non-null `getSortOrder()` of
**the same length** as the orderings, and for each position `i`
`orderings[i].getOperand().getOrderEntryPropertyName(selector)` equals the
entry's property name and the direction matches. Otherwise Oak sorts in memory.
`getOrderEntryPropertyName`: a `PropertyValueImpl` on this selector → the
normalized property name; `lower()`/`upper()`/`name()`/`localname()`/
`path()`/`coalesce()`/`first()` → `"function*" + getFunction(selector)`;
`score()` (`FullTextSearchScoreImpl`) → **null**, so `ORDER BY score()` is
never index-sorted (but `ORDER BY [jcr:score] DESC` can be, §6.5.4).

---

## 4. Selectors and filters

### 4.1 Node-type sets

`SelectorImpl` constructor (`oak-core` `query/ast/SelectorImpl.java`), with the
`NodeTypeInfo` of `NodeStateNodeTypeInfoProvider` over
`baseState/jcr:system/jcr:nodeTypes/<type>` (`query/NodeStateNodeTypeInfoProvider.java`):

* `matchesAllTypes = nodeTypeName.equals("nt:base")`; then all three sets are
  empty `Set.of()`.
* Otherwise, each a **`java.util.HashSet`** (`SetUtils.toSet` of the stored
  `NAMES`, then `add`):
  * `supertypes` = `rep:supertypes` + the type itself;
  * `primaryTypes` = `rep:primarySubtypes` (+ the type itself if not
    `jcr:isMixin`);
  * `mixinTypes` = `rep:mixinSubtypes` (+ the type itself if `jcr:isMixin`).

`rep:supertypes`, `rep:primarySubtypes` and `rep:mixinSubtypes` are the
transitive closures Oak's type registry wrote; froe reads them, it does not
compute them. The `HashSet` iteration order (insertion of the stored names in
their stored order, then the type) is what `NodeTypeIndex`'s plan string and
query order expose (§6.3).

The reads are strict (`getNames`, `getName`, `getBoolean` of
`SegmentNodeState`): a property whose stored type is not exactly `NAMES`,
`NAME` or `BOOLEAN` reads as absent, without throwing and without its
values being read; only a failed record read of a property the query
actually reads throws (QL §4.4, "Strict reads").

Row matching (`evaluateTypeMatch`, §4.5): the row's tree's `jcr:primaryType` is
in `primaryTypes`, **or** one of its `jcr:mixinTypes` is in `mixinTypes`.

### 4.2 `createFilter(preparing)`

A new `FilterImpl(selector, query.getStatement(), settings)` with
`setPreparing(preparing)`, then, in this order:

1. `joinCondition.restrict(f)` — the join condition for which this selector is
   the right-hand side (§8.2).
2. For each **column** of this selector: `oak:scoreExplanation` →
   `restrictProperty("oak:scoreExplanation", NOT_EQUAL, null)`; a column name
   starting with `rep:excerpt` → `restrictProperty("rep:excerpt", EQUAL,
   '<column name>')`; starting with `rep:facet` →
   `restrictProperty("rep:facet", EQUAL, '<column name>')`.
3. `queryConstraint.restrict(f)` and `f.setFullTextConstraint(queryConstraint.getFullTextConstraint(this))`.
4. Each pushed-down `selectorConstraints` entry's `restrict(f)` (§4.4).
5. `OPTION(INDEX NAME x)` → `restrictProperty(":indexName", EQUAL, 'x')`;
   `OPTION(INDEX TAG t)` → `restrictProperty(":indexTag", EQUAL, 't')`.

The preparing filter (`true`) is used for costing and `EXPLAIN`; a fresh
executing filter (`false`) is built at `execute` (§4.5) — they differ only when
a join supplies real values (§8).

### 4.3 `FilterImpl`

`oak-core` `query/index/FilterImpl.java`; the SPI types are `oak-query-spi`
`spi/query/Filter.java`.

**Fields and defaults**: `path = "/"`, `pathRestriction = NO_RESTRICTION`,
`pathPlan = null`, `alwaysFalse = false`, `fullTextConstraint = null`,
`propertyRestrictions` an `ArrayListValuedHashMap<String, PropertyRestriction>`
(a `HashMap` of `ArrayList`s; `getPropertyRestrictions()` iterates keys in Java
`HashMap` order — capacity 16 growing ×2 at load 0.75 — and each key's list in
insertion order), `matchesAllTypes` copied from the selector.

**`restrictProperty(name, op, v, type = UNDEFINED)`** builds a
`PropertyRestriction` and adds it unless an `equals` one exists:

| `op` | Fields set |
| --- | --- |
| `EQUAL` | `first = last = v` (one reference), both inclusive |
| `NOT_EQUAL`, `v != null` | `isNot = true`, `not = v` |
| `NOT_EQUAL`, `v == null` | nothing: the "is not null" restriction |
| `GREATER_THAN` / `GREATER_OR_EQUAL` | `first = v`, `firstIncluding` false / true |
| `LESS_THAN` / `LESS_OR_EQUAL` | `last = v`, `lastIncluding` false / true |
| `LIKE` | `isLike = true`, `first = v` |

`restrictPropertyAsList(name, list)` sets `list`.
`isNullRestriction()` = `first, last, list` null and both inclusive (an `EQUAL`
with `null`); `isNotNullRestriction()` = all null, both exclusive and
`!isNot`.

**`getPropertyRestriction(name)`** (one restriction for a name): none → null;
one → it; several → the first with the highest `sortOrder()`: `10` if `first ==
last` **by reference** and non-null, `5` for a list or a range, `0` for
neither.

**`restrictPath(p, r)`** intersects with the current restriction. `p == null`
means `/`. A `p` starting with `//` (a join placeholder, §8.2) changes **only
`pathPlan`** (`"<p><r>"`, joined with `" && "`) — path and restriction are
untouched. Otherwise (current state `cur`, `path`):

| added ↓ / current → | `NO_RESTRICTION` | `PARENT` | `EXACT` | `ALL_CHILDREN` | `DIRECT_CHILDREN` |
| --- | --- | --- | --- | --- | --- |
| `NO_RESTRICTION` | unchanged | unchanged | unchanged | unchanged | unchanged |
| `PARENT p` | → `PARENT p` | → `PARENT p` | false unless `isAncestor(path, p)`; → `PARENT p` | same as EXACT | same as EXACT |
| `EXACT p` | → `EXACT p` | false unless `isAncestor(p, path)`; → `EXACT p` | false unless `p == path`; → `EXACT p` | false unless `isAncestor(path, p)`; → `EXACT p` | false unless `parent(p) == path`; → `EXACT p` |
| `ALL_CHILDREN p` | → `ALL_CHILDREN p` | false unless `isAncestor(p, path)`; unchanged | same | `isAncestor(path, p)` → path = p; else false unless `p == path` or `isAncestor(p, path)` | false unless `p == path` or `isAncestor(p, path)`; unchanged |
| `DIRECT_CHILDREN p` | → `DIRECT_CHILDREN p` | false unless `isAncestor(p, path)`; unchanged | false unless `parent(path) == p`; unchanged | false unless `p == path` or `isAncestor(path, p)`; else → `DIRECT_CHILDREN p` | false unless `p == path`; unchanged |

"false" is `setAlwaysFalse()`: restrictions cleared, `path = "/"`,
`EXACT`, `alwaysFalse = true`; later calls keep operating on that state, but
`isAlwaysFalse()` stays true.

**String forms** (used by plans and by `PropertyIndex`'s plan cache):

* `PathRestriction.toString()`: `NO_RESTRICTION` `*`, `PARENT` `/..`, `EXACT`
  `` (empty), `DIRECT_CHILDREN` `/*`, `ALL_CHILDREN` `//*`.
* `getPathPlan()`: `(path == "/" ? "" : path) + restriction`, plus
  `" && " + pathPlan` when set — e.g. `/content//*`, `*`, `/a/b`.
* `PropertyRestriction.toString()`: `(fromTo + " " + list).trim()` where
  `fromTo` is `is null` / `is not null` / the single value when `first` and
  `last` print the same / else `[`|`(` + first + `..` + last + `]`|`)`
  (brackets only on the bound present), and `list` is `in(v1, v2)`.
  Values print with `PropertyStateValue.toString()` — multi-values joined by
  `,` without spaces. Note `isNot`/`not` and `isLike` print nothing extra.
* `FilterImpl.toString()`: `Filter(always false)` or
  `Filter(query=<statement> fullText=<ft>, path=<pathPlan>, property=[<name>=[<restrictions>], …])`
  with names in `TreeMap` (sorted) order and each list as `ArrayList.toString()`.

`testPath`, `getSupertypes/PrimaryTypes/MixinTypes` (the selector's sets),
`containsNativeConstraint()` (a restriction name starting with `native*`),
`isAccessible(path)` (`permissionProvider.isGranted(path, READ)`, true for the
administrative session).

### 4.4 Push-down

`SelectorImpl.prepare()`/`prepare(plan)` call `pushDown()` before costing:
`queryConstraint.restrictPushDown(this)`, and — unless the selector is on either
side of an outer join — every recorded join condition's
`restrictPushDown(this)`. Constraints add themselves (or derived ones) to
`selectorConstraints` with `restrictSelector`. Two rules the engine relies on:

* `OrImpl.restrictPushDown` pushes the property-existence conditions common to
  all operands, and folds `x = a OR x = b OR x IN (…)` (all on one selector and
  one operand, possibly inside `AND` operands) into one `InImpl` pushed down —
  this is how an `OR` of equalities reaches a property index as an `IN` list
  without the union. An `OR` over *different* operands with no `AND` operand
  pushes the whole `OR` as a selector constraint.
* `EquiJoinConditionImpl.restrictPushDown` pushes `property IS NOT NULL` on
  both sides.

`unprepare()` clears `selectorConstraints`, the plan, and join bookkeeping.

### 4.5 Per-row work in the selector

`SelectorImpl.execute` (`executeInternal`): with an `IndexPlan`, `p.setFilter(
createFilter(false))` and `cursor = adv.query(p, root)`; otherwise
`cursor = index.query(createFilter(false), root)`. A null index (traversal
disabled; never in the image) yields an empty cursor. No prefetch (§1.3).

`nextInternal()` for each cursor row (`scanCount++` per row read):

1. `isParent` (this selector is the ancestor/parent side of a
   descendant/child join condition): no existence check.
   A **virtual row** (spellcheck/suggest, §9): accepted as is, no further check.
   Otherwise the row is skipped unless `query.getTree(path)` exists —
   `getTree` returns **null for a hidden path** (`NodeStateUtils.isHiddenPath`:
   the path starts with `:` or contains `/:`), else `root.getTree(path)` of the
   session; for the administrative session this exists iff the node exists.
2. `evaluateCurrentRow()`: virtual → true; if not `matchesAllTypes` the type
   match of §4.1 (non-existent tree → false); each `selectorConstraints` entry
   must evaluate true, and a failing one with `evaluateStop()` ends the cursor;
   the selector's own join condition must evaluate true.
3. At cursor end, `cursor = null` (so `currentPath()` is null: an outer join's
   unmatched side reads as null).

`currentOakProperty` (§9, §7.2): `jcr:path` → the local path; `jcr:score`,
`rep:excerpt…`, `oak:scoreExplanation`, `rep:spellcheck()`, `rep:suggest()`,
`rep:facet(…)` → the index row's value; a relative name walks `..`, `.` and
child names; a `*` in the name collects values from several properties/children
(merged to `STRINGS` when types differ); otherwise the tree's property.

---

## 5. Index selection

`QueryImpl.getBestSelectorExecutionPlan(rootState, filter, indexProvider,
traversalEnabled)`.

### 5.1 Candidates and the skip rule

`queryIndexes = provider.getQueryIndexes(root)` **stably sorted by
`getMinimumCost()`**: `reference` (1), `property` (2), `nodeType` (2.05),
`lucene-property` (2.1), `aggregate lucene` (2.2). `maxEntryCount =
offset + limit` (saturated). `sortOrder = getSortOrder(filter)`: each
ordering's `getOrderEntry(selector, o)` (null entries dropped; an empty list is
`null`) — a property on this selector gives `OrderEntry(name, Type.UNDEFINED,
ASC|DESC)`, a function `OrderEntry("function*…", Type.STRING, …)`, `score()`
null.

Loop over the sorted indexes, keeping `bestCost` (initially `+∞`), `bestIndex`,
`bestPlan`:

* **Skip rule**: if `index.getMinimumCost() > bestCost`, stop the loop —
  unless `|minCost − bestIndex.getMinimumCost()| < 0.00001` (never the case
  with the image's indexes). So a reference-index cost of 1 ends the search; a
  property cost of 2.0 (a unique hit) ends it before `nodeType`.
* An `AdvancedQueryIndex` (`lucene-property`, `aggregate`): §5.2.
* Otherwise `cost = index.getCost(filter, root)`; `cost < bestCost`
  **strictly** → best (`bestPlan = null`).

### 5.2 Advanced plans

For each `IndexPlan p` of `getPlans(filter, sortOrder, root)`, in list order:

```
entryCount = p.getEstimatedEntryCount()
if p.getSupportsPathRestriction(): entryCount = scaleEntryCount(root, filter, entryCount)
if sortOrder == null || p.getSortOrder() != null: entryCount = min(maxEntryCount, entryCount)
c = p.getCostPerExecution() + entryCount * p.getCostPerEntry()
best if  c < bestCost
     or (c == bestCost && bestPlan != null && p.getPlanName().compareTo(bestPlan.getPlanName()) < 0)
```

**Confirmed in the pinned image** (the limit-planning follow-up to task 1371
of plan 0013): the cap applies to a JCR `Query.setLimit`/`setOffset` and to
`OPTION(LIMIT …)` alike, in `EXPLAIN` too. On QI §8.4's store, `…
ISDESCENDANTNODE(s, '/content/sc') AND CONTAINS(s.*, 'banana')` plans
`/oak:index/scoring` (129 entries, cost 130; `/oak:index/lucene`, 8409
entries, costs 8410) with no limit; with `setLimit(70)`/`setOffset(45)` or
`setLimit(115)` both cost 116 and the name tie-break picks
`/oak:index/lucene`; with `setLimit(1)` both cost 2 (the executed
`QueryImpl`'s `getLimit`, `getOffset` and `getEstimatedCost`, read by
reflection). With an `ORDER BY [jcr:score] DESC` both plans sort, so the cap
still applies (65.5 unlimited, 1.5 at `setLimit(1)`). An earlier reading of
uncapped costs under `setLimit` came from the interop probe losing `limit`
before Oak saw it (an empty `bind` parameter, sent by curl as nothing, made
Sling drop the parameter after it), not from Oak.

The tie-break compares plan names (`String.compareTo`, UTF-16) and needs a
previous **advanced** best plan: a plan costing exactly what a non-advanced
index (property, node type, reference) costs does **not** displace it, and a
non-advanced index never displaces an equal advanced plan.

`scaleEntryCount` (only for `ALL_CHILDREN` and a real path):

```
filterPathCount = NodeCounter.getEstimatedNodeCount(root, path, true)   // < 0 → unchanged
total           = NodeCounter.getEstimatedNodeCount(root, "/", true)    // ≤ 0 → 1
scaledDown = (long) ((double) count / total * filterPathCount)
count = max(min(count, (long) (filterPathCount * 0.8)), scaledDown)
```

### 5.3 Traversal last

If traversal is enabled (always): `cost = new TraversingIndex().getCost(filter,
root)` (§6.1); traversal is chosen if `cost < bestCost` **or `bestCost == +∞`**
— so a selector always gets an index, even when every cost (traversal's too) is
infinite (a full-text condition with no full-text index: §6.1).

The result is `SelectorExecutionPlan(selector, bestIndex, bestPlan, bestCost)`.

### 5.4 Ties, summarised

| Situation | Winner |
| --- | --- |
| two `PropertyIndex` definitions, equal cost | the first in `/oak:index` child order (§6.2.1) |
| two properties of one definition, equal cost | the first in the definition's `propertyNames` `HashSet` order (§6.2.2) |
| two Lucene plans, equal cost | the smaller `indexPath` (plan name) |
| property/nodetype/reference vs. a Lucene plan, equal cost | whichever was evaluated first (lower minimum cost) |
| an index vs. traversal, equal cost | the index (`cost < bestCost` strict) |
| original vs. alternative union, equal cost | the original |
| join orders, equal cost | the earlier source |

### 5.5 Potentially slow (warnings, never results)

`potentiallySlowTraversalQuery = bestIndex == null` before traversal; if
traversal then wins, `TraversingIndex.isPotentiallySlow(filter)`: true for a
full-text or native constraint, `NO_RESTRICTION` and `ALL_CHILDREN`; false for
always-false, `EXACT`, `PARENT`, `DIRECT_CHILDREN`. `verifyNotPotentiallySlow`:
query option `traversal` (`OPTION(TRAVERSAL OK|WARN|FAIL|DEFAULT)`), `DEFAULT` →
`FAIL` if `failTraversal` else `WARN`. `FAIL` throws
`IllegalArgumentException("Traversal query (query without index): <statement>;
called by <caller>; consider creating an index")` (JCR:
`InvalidQueryException`), where `<caller>` is `IndexUtils.getCaller` over
`QueryEngineSettings.getIgnoredClassNamesInCallTrace()`: empty in the image
(§1.2: only the inactive `QueryEngineSettingsService` or JMX sets it), so
always `(<function not configured>)`; `WARN` logs; `OK` nothing. In the image only
`OPTION(TRAVERSAL FAIL)` fails a query.

`potentiallySlowTraversalQuery` is one field of the query, overwritten by every
selector's `getBestSelectorExecutionPlan`. With one inner source it keeps what
the **last** selector planned left in it — for `a LEFT OUTER JOIN b`, `b`'s
(`JoinImpl.prepare` plans the left side, then the right). With several, §3.2
reads it after each trial and the query is slow only if every trial was.

### 5.6 Node counts

Every count estimate goes through `NodeCounter.getEstimatedNodeCount(root, path,
max)` (`oak-core` `plugins/index/counter/jmx/NodeCounter.java`), specified in
IPS §10. froe implements it as `index::counter::estimated_node_count`; the
engine needs Oak's raw `long`: `Count(n)` → `n`, `Unknown` → **−1**,
`Fallback` → **2000** for `max == true` (**0** for `false`). The query engine
always passes `max == true` (traversal cost §6.1, scaling §5.2, property-index
scaling §6.2.3). A missing target path answers **0**.

---

## 6. The indexes

### 6.1 `TraversingIndex` (`oak-core` `query/index/TraversingIndex.java`)

**Cost** (`getCost`):

| Condition, in order | Cost |
| --- | --- |
| full-text constraint, native constraint, or a `rep:facet` restriction | `+∞` |
| always false | 0 |
| `EXACT` | 1 |
| `PARENT` | 0 for `/`, else 1 |
| `NO_RESTRICTION`, `ALL_CHILDREN`, `DIRECT_CHILDREN`: `n = getEstimatedNodeCount(root, NO_RESTRICTION ? "/" : path, true)`; if `n ≥ 0` | `n` (`n / 2`, integer division, for `DIRECT_CHILDREN`) |
| else `NO_RESTRICTION` | 1.0E8 |
| else `ALL_CHILDREN` at `/` | 1.0E8 |
| else `ALL_CHILDREN` at depth `d ≥ 1` | `x = 1e8; repeat d times: x = max(200000 − d, x / 10)` |
| else `DIRECT_CHILDREN` | 100000 |

(The `//`-prefixed join path never reaches the filter's `path`, §4.3, so the
"join" exemption in the code is dead.)

**Cursor** (`plugins/index/cursor/TraversingCursor.java`), from `filter.getPath()`:

* native constraint or always-false → empty; a `rep:facet` restriction →
  `IllegalArgumentException("<restriction> can't be evaluated by traversal")`.
* Descend from the root to `path` by `getChildNode`; a missing node → empty.
* `NO_RESTRICTION`, `EXACT`, `ALL_CHILDREN`: start with the node at `path`
  itself; `PARENT`: the parent (none for `/` → empty); `DIRECT_CHILDREN`: the
  node's children.
* Then a pre-order depth-first walk (an explicit stack of child iterators,
  `getLast()`): each entry read increments `readCount`; a **hidden** name
  (starting with `:`) is skipped *after* counting and not descended; otherwise
  the entry is returned and, for `ALL_CHILDREN` and `NO_RESTRICTION` only, its
  children are pushed. Children come from the base `NodeState`'s
  `getChildNodeEntries()` — the **persisted map order** (WSS §4.2), **not**
  `:childOrder`.
* Read limit: when `readCount % 1000 == 0` and `readCount != 20000`,
  `checkReadLimit(readCount)` — the first failure is at **101000** entries
  read (§7.1). `next()` returns the row fetched before and then fetches the
  next one, so the failing read loses the row before it: with no hidden
  entries, **100998** rows are returned before the exception.

`EXACT` therefore yields the node itself, `PARENT` the parent, and
`ALL_CHILDREN` the start node **plus** its descendants (the start node is
removed later by the `ISDESCENDANTNODE` constraint itself).

**Plan** (`getPlan`): `traverse\n` + one of `    oneNode: <path>`,
`    parent: <path>`, `    allNodes (warning: slow)`,
`    allDescendents: <path>`, `    onlyDirectChildren: <path>`, then
`\n    estimatedEntries: <Double.toString(getCost)>\n`.

### 6.2 `PropertyIndex` (`oak-core` `plugins/index/property/`)

#### 6.2.1 Which definition (`PropertyIndex.createPlan`)

Only the **root** `/oak:index` children, in their child-entry (map) order. A
child is considered if `wrongIndex` is false and `type == "property"` and it has
a `:index` child. For each, a `PropertyIndexPlan`; plans with `+∞` cost are
dropped; the first strictly cheapest wins, and a plan costing exactly
`COST_OVERHEAD` (2.0) stops the scan.

`wrongIndex(entry, filter)`:
1. `useIfExists` set and not satisfied → wrong (a path whose last element may
   be `@property`; an invalid path → wrong).
2. `:indexName` restriction with a value: equal to the child name → **right**
   (tags then ignored); else remember "wrong".
3. `:indexTag` restriction: the definition's `tags` must contain it (no `tags`
   → wrong); else, without a tag in the query, `selectionPolicy == "tag"` →
   wrong.
4. Otherwise the remembered verdict.

`PropertyIndex.getCost`: `+∞` with a full-text constraint, a native
constraint, or **no property restrictions at all**; else the best plan's cost,
or `+∞`. The best plan is cached per `PropertyIndex` instance and reused while
`filter.toString()` is unchanged.

#### 6.2.2 `PropertyIndexPlan`

Per definition: `unique` (strict `BOOLEAN`), `properties = HashSet(propertyNames)`,
the `PathFilter` of the definition, `matchesAllTypes = !has(declaringNodeTypes)`,
`matchesNodeTypes = matchesAllTypes || any declaringNodeTypes ∈
filter.getSupertypes()`, the definition's `ValuePattern`. If `matchesNodeTypes`
and `pathFilter.areAllDescendantsIncluded(filter.getPath())`, for each
`property` in **`HashSet` iteration order**:

1. `restriction = filter.getPropertyRestriction(property)`, `depth = 1`; if
   none, the **last** restriction (in `getPropertyRestrictions()` order) whose
   name ends with `"/" + property` is used, with `depth =
   PathUtils.getDepth(name)`.
2. Skip if absent, if `isNullRestriction()`, or if `depth != 1 &&
   !matchesAllTypes` (OAK-3589).
3. `values = ValuePatternUtil.getValues(restriction, MATCH_ALL)`: for
   `first == last` (by `equals`) with both inclusive, the `HashSet` of the
   value's strings; for a `list`, the union in list order (`LinkedHashSet`);
   **otherwise `null`** — ranges, `LIKE`, `<>`, and `IS NOT NULL` all read
   "all values".
4. Value pattern: if it does not match all, then for `values == null` the
   longest common prefix (`getLongestPrefix`, which reads `LIKE` prefixes and
   range bounds) must satisfy `matchesPrefix`, else every value must match.
5. `values = PropertyIndexUtil.encode(values)` — a new **`HashSet`**: `""` →
   `":"`, longer than 100 chars → first 100, then
   `URLEncoder.encode(v, UTF_8)` (IPS §4).
6. `cost = Σ strategy.count(filter, root, definition, values, 100)`; for a
   unique definition `cost ≤ 1 → 0`. Strictly lower cost wins; 0 stops.

`cost = 2 + bestCost`, `values` and `depth` of the winning property.

#### 6.2.3 Counting (`ContentMirrorStoreStrategy.count`, `UniqueEntryStoreStrategy.count`)

Mirror strategy (`strategy/ContentMirrorStoreStrategy.java`), `max = 100`:

* `values == null`: `entryCount` on the definition if present (negative →
  count), else `ApproximateCounter.getCountSync(:index)` (−1 → count). To
  count: a `CountingNodeVisitor(max)` over `:index` (pre-order, counting nodes
  having `match`, stopping at `max`); its estimate is the count if below `max`,
  else `max(count, (int) min(count × 1.1^⌊depthTotal / count⌋, Integer.MAX))`
  (`averageDepth` is integer-truncated), and then **× 10**.
* `values` empty → **0** (returned before scaling).
* `values` given: with `entryCount ≥ 0`: `keyCount = keyCount property ?:
  entryCount / 10000` (`10 × NodeCounterEditor.DEFAULT_RESOLUTION`, which is
  1000), `max(1, keyCount)`, `count = (long)(entryCount /
  keyCount) + values.size()`. Without `entryCount`: if
  `getCountSync(:index) != −1`, sum `getCountSync(:index/<v>)` over existing
  value nodes (a value node without one adds 10000 only once something was
  added); a positive sum is the count. Still negative: count with
  `max' = max(10, 100 / size)`: for each value in set order, stop once `count >
  max'` and more than three values were read (extrapolate `count × size / i`),
  else add the visitor estimate of `:index/<v>`.
* Then, for `ALL_CHILDREN`: the same scaling as §5.2 with
  `getEstimatedNodeCount(…, true)`, skipped when either estimate is −1.

Unique strategy (`strategy/UniqueEntryStoreStrategy.java`, no scaling):
`values == null`: `entryCount ≥ 0` → it; `entryCount` absent → approximate
count if not −1; else `(1 + :index.getChildNodeCount(100)) × 10`. One value →
its `entry` property's value count (0 if absent). Several → `values.size()`.

`ApproximateCounter` values are random at write time (IPS §11) but fixed in the
store, so a reader of the same store computes the same cost.

#### 6.2.4 Execution and order

`PropertyIndexPlan.execute()`: `Cursors.newPathCursor(chain(strategy.query(…)))`
(a **distinct** `PathCursor`), wrapped in an `AncestorCursor(depth − 1)` when the
restriction was relative (each path mapped to its ancestor at that level, paths
shallower than the level dropped, then distinct again).

Mirror `query` (`PathIterator`): with `values == null`, the walk starts at
`:index`'s children (every key) and the first element (the key) is stripped
from each emitted path, with **duplicates suppressed** (`knownPaths`); with
values, each existing `:index/<v>` is enqueued, **in set order, onto a stack
that is popped from the end** — so the keys are visited in **reverse `HashSet`
order**. Within a key, a pre-order DFS of the mirror tree in persisted child
order, emitting a node when it carries `match` (before its descendants), hidden
names skipped. For `ALL_CHILDREN` with a non-root path, branches neither
ancestor nor descendant of the filter path are pruned. `readCount` counts
emitted matches; `checkReadLimit` at every 10000 (first failure at **110000**).

Unique `query`: values in set order (not reversed), each key's `entry`
(several entries joined `", "` — a corrupt state); `values == null` → keys in
child order.

**Plan string** (`PropertyIndexPlan.toString()`):

```
property <name>
    indexDefinition: /oak:index/<name>
    values: <values>
    estimatedCost: <Double.toString(cost)>
```

each line ending `\n`, where `<values>` is `all values in the index (warning:
may be slow)` for `null`, `not applicable` for an empty set, else the encoded
values in set order as `SQL2Parser.escapeStringLiteral` (`'…'`, `'` doubled)
joined by `", "`. `getPlan` without a plan: `property index not applicable`.

### 6.3 `NodeTypeIndex` (`plugins/index/nodetype/`)

**Cost**: `+∞` for a full-text or native constraint, `matchesAllTypes`,
`:indexName` other than `nodetype`, or any `:indexTag`; `+∞` unless
`NodeTypeIndexLookup.isIndexed(filter.getPath())`; else
`lookup.getCost(jcr:primaryType, newName(primaryTypes)) +
lookup.getCost(jcr:mixinTypes, newName(mixinTypes))`.

`PropertyIndexLookup.isIndexed(name, path)` (`property/PropertyIndexLookup.java`):
true if an index node for `name` exists in `/oak:index` of the root or of any
ancestor along `path` (both `jcr:primaryType` and `jcr:mixinTypes` must be
indexed at one level; recursion walks down the path). `getIndexNode`: the first
`/oak:index` child (child order) with `type == "property"` (non-array),
`propertyNames` containing the name and an `:index` child, whose
`declaringNodeTypes` intersects the filter's supertypes — or, failing that, the
first such child **without** `declaringNodeTypes` (for `matchesAllTypes`, the
first one without it). `getCost` = `2 + Σ strategy.count(filter, root, def,
encode(value), 100)` (§6.2.3, so an empty type set adds 0) or `+∞` without an
index node.

**Query**: `newPathCursorDistinct(chain(lookup.query(primaryTypes),
lookup.query(mixinTypes)))` — all primary-type hits first, each lookup in the
order of §6.2.4 (reverse `HashSet` order of the encoded type names).

**Plan**: `nodeType\n    path: <filter.getPath()>\n    primaryTypes: <Set.toString()>\n    mixinTypes: <Set.toString()>\n`
— the selector's `HashSet`s (§4.1) as `[a, b]`.

### 6.4 `ReferenceIndex` (`plugins/index/reference/ReferenceIndex.java`)

**Cost** 1 if some property restriction has `propertyType` `REFERENCE` or
`WEAKREFERENCE` and `first == last` (by reference) non-null — the
`property([x], 'Reference') = $uuid` form; `+∞` otherwise (and for full-text or
native constraints). **Query**: the first such restriction (in
`getPropertyRestrictions()` order); a mirror lookup of key `uuid` under
`/oak:index/reference/:references` (or `:weakreferences`), keeping paths whose
last element equals the property name (all for `*`), mapped to their parent,
distinct. **Plan**: `reference\n` + `    on: property([<name>], 'Reference') = '<uuid>'`
(`'WeakReference'`) for the first typed restriction, then `\n`. No cost line.

### 6.5 `LucenePropertyIndex` (`oak-lucene`, over `oak-search` `FulltextIndex`)

#### 6.5.1 Candidate definitions

`FulltextIndex.getPlans`: `IndexLookup(root, type == "lucene").collectIndexNodePaths(filter)`
— the definitions of type `lucene` in `/oak:index` of the root **and of every
ancestor along `filter.getPath()`**, as a `HashSet` of paths. (Replaced-index
filtering applies only with non-default mounts: not in the image.) For each, the
tracker's index node; none (not opened: no readers and no NRT, `LuceneIndexNodeManager.open`)
→ no plan; a planner exception is logged and the definition skipped.

#### 6.5.2 Planner conditions (`FulltextIndexPlanner.getPlanBuilder`)

In order, returning no plan when:

1. `wrongIndex()`: definition disabled; `:indexName`/`:indexTag`/`selectionPolicy`
   as in §6.2.1 (the name compared with the last path element).
2. Format version below V2 (LOD §1) — those go to §6.6.
3. A full-text constraint and the definition is not full-text enabled.
4. No applicable indexing rule (`getApplicableRule`): `matchesAllTypes` →
   the rule applicable to `nt:base`; else the first rule, in **rule order**,
   whose type is in the filter's supertypes and applicable (or named exactly
   as the selector type), or the first `nt:base` rule met on the way.
5. Full-text constraint and the rule is not full-text enabled.
6. `queryPaths` set and no entry equals or is an ancestor of `filter.getPath()`.

Then: a native function restriction (`native*<funcName>`) → the native plan
(estimated entry count 1; `suggest?`/`spellcheck?` need suggest/spellcheck
enabled and the rule's base type equal to the selector type, and disable unique
paths). Otherwise the indexed properties are collected (function restrictions;
for each restriction with a property-index-enabled definition, skipping
`:localname`, `function*…`, null restrictions without `nullCheckEnabled`, value
pattern mismatches; weight-0 definitions do not count; relative names resolved
through an `nt:base` rule). A plan is produced only if there is an indexed
property, a usable sort, a full-text constraint, an evaluable path restriction
(`evaluatePathRestrictions` and a non-root/non-unrestricted path and the rule
indexes all nodes of its type), an evaluable node-type restriction (rule indexes
all nodes of its type and is not `nt:base`-based), or an evaluable
`:localname` (rule indexes node names) — and the full text, if any, must be
fully evaluable (`canEvalAllFullText`).

#### 6.5.3 Cost inputs

`defaultPlan()` (no plan if `getIndexStatistics() == null`):
`costPerExecution = costPerExecution` (default 1.0),
`costPerEntry = costPerEntry` (default 1.0; 1.5 for V1),
`estimatedEntryCount = entryCount` if defined else `numDocs`,
`supportsPathRestriction = evaluatePathRestrictions`, `planName = indexPath`,
`pathPrefix` = the definition's parent of `oak:index` (`""` at the root).

Then:

* without a defined `entryCount`, `estimatedEntryCount =
  getMaxPossibleNumDocs(propDefns, filter)`: start at `numDocs`; for each
  planned property, `docCount = getDocCountFor(field)` (the Lucene
  `Terms.getDocCount()` of that field in the reader; −1 → skip; 0 for a
  property field absent from the index); weight = the property definition's
  `weight` (default 5); with a restriction: `IS NOT NULL` → 1; otherwise a
  non-equality restriction caps the weight at 3 (`IS NULL` is a non-equality
  here because `improvedIsNullCost` is **false** in the image, §1.3, and its
  field stays the property name); weight > 1 → candidate
  `ceil(docCount / weight)`, else `docCount`; keep the minimum. Then, with
  `evaluatePathRestrictions`: `EXACT`/`PARENT` → 1, `DIRECT_CHILDREN` → `/2`,
  any other restriction but `NO_RESTRICTION` → `(int)(n × 0.9)`.
* no sort and no full text: a synchronous **unique** property → entry count 1.
* `costPerEntry = costPerEntry / (1 + sortOrder.size())` (the plan's own sort
  entries, §6.5.4).

The engine then applies §5.2.

`numDocs` is the reader's `numDocs()` (live documents over all segments, plus
NRT readers when present). Both statistics are read once per searcher
(`LuceneIndexStatistics`).

#### 6.5.4 Sort

`createSortOrder(rule)`: for each requested `OrderEntry`, an entry is kept if
its property's definition is `ordered` and the entry's type is non-null and not
an array (`Type.UNDEFINED` qualifies) — or the entry is `jcr:score` (then the
**native** entry `jcr:score DESCENDING` is added, whatever was asked) — or a
function definition is ordered for a `function*` name. The plan's sort order is
that list (possibly shorter than asked; `canSortByIndex` then fails and Oak
sorts in memory, §3.4). At execution, `getSort` drops `jcr:score` entries and
sorts on `":dv" + name` with `SortField.Type` `LONG` for `LONG`/`DATE`,
`DOUBLE` for `DOUBLE`, else `STRING`, where the type is the property
definition's `type` if set, else the entry's (`UNDEFINED` → `STRING`).

#### 6.5.5 Execution and order

`LucenePropertyIndex.query`: batches of 50, doubling to at most 100000
(`searcher.search(query, n[, sort])`, then `searchAfter(lastDoc, …)`). Each hit's
stored `:path` (`""` → `/`), transformed for a relative full-text parent
(dropped when the transform fails or repeats), filtered by `shouldInclude`
(the filter's `EXACT`/`DIRECT_CHILDREN`/`ALL_CHILDREN` relative to the path
prefix). Rows then pass a `PathCursor`, distinct unless unique paths were
disabled (spellcheck/suggest). With a synchronous property result
(`hasPropertyIndexResult` or synchronous node-type restriction), the
`:property-index` hybrid lookup's paths come **first**, then the Lucene hits.
Read limit: every 10000 rows, first failure at **110000**.

**Order without a sort**: Lucene's `TopScoreDocCollector` order — score
descending, then global doc id ascending (segment order of `segments_N`, then
document number). Scores are Lucene 4.7 `DefaultSimilarity` floats; a pure
property/path query scores every hit equally (no norms, docs-only fields — LOD
§3), so its order is index order. **With a sort**: Lucene's comparator chain on
the `:dv` doc values, then doc id ascending; this order is final (no
re-sort, §3.4), with Lucene's semantics, not Oak's (§7.3).

#### 6.5.6 The Lucene request (outline)

`getLuceneRequest(plan, augmentor, reader)` builds a list of queries — the
full-text query; a native function's query; or, when
`evaluateNonFullTextConstraints`, node-type terms (`SHOULD` over
`jcr:primaryType`/`jcr:mixinTypes` of the filter's sets), the path restriction
(`:ancestors`, `:depth`, `:path`, `///` for the root's parent), and one query
per restriction in `getPropertyRestrictions()` order (`createQuery`: numeric
ranges for `LONG`/`DATE`/`DOUBLE`, terms/ranges/wildcards otherwise, `:nullProps`/
`:notNullProps` terms) — combined by `performAdditionalWraps` (one query kept
as is, a lone `MUST_NOT` gets a `MatchAllDocsQuery SHOULD`; several →
`BooleanQuery` of `MUST`s with `MUST_NOT`s unwrapped first). With no query but
a sort, existence queries on the sort fields; with nothing at all,
`MatchAllDocsQuery` (`*:*`) when node types are evaluated (or for `EXPLAIN`).
Its exact translation is outside this document; the plan prints its
`Query.toString()`. **`EXPLAIN` calls it with `reader == null`**: a
`spellcheck?`/`suggest?`/`mlt?` request then contributes nothing (the plan
shows `*:*`), and `contains(*, uuid)`-style reference constraints print
`*:<uuid>`.

#### 6.5.7 Plan string (`FulltextIndex.getPlanDescription`)

```
lucene:<last element of indexPath>
    indexDefinition: <indexPath>
    estimatedEntries: <plan.getEstimatedEntryCount()>
    luceneQuery: <Query.toString()>
    sortOrder: <List<OrderEntry>.toString()>          (only when a sort order exists)
    fulltextCondition: <FullTextExpression.toString()> (only with full text)
    propertyCondition: <name>[<restriction name>] <restriction>   (synchronous property result)
    synchronousNodeType: primaryTypes=<set> mixinTypes=<set>      (synchronous node type)
```

every line ending `\n`. `estimatedEntries` is the plan's own count (a `long`,
before the engine's scaling and capping). `OrderEntry.toString()` is
`{ propertyName : <n>, propertyType : <Type>, order : ASCENDING|DESCENDING }`
(`Type.toString()` e.g. `UNDEFINED`, `STRING`). `FullTextTerm` prints
`[-][prop:]"text"[^boost]`; `FullTextAnd` joins with a space, `FullTextOr` with
` OR `, parenthesising lower-precedence children. `propertyCondition` prints
`[<pr.propertyName>]` only when it differs from the mapped name.

### 6.6 `AggregateIndex` over `LuceneIndex` (compatVersion 1)

`LuceneIndex.getPlans` answers only with a full-text constraint and a V1
`lucene` definition (`LuceneIndexLookupUtil.getOldFullTextIndexPath`, root
`/oak:index` only), one plan of `numDocs` (or `min(entryCount, numDocs)`),
`costPerEntry` 1.5 by default. `AggregateIndex` passes through, or splits a
composite full-text expression into per-term plans combined with
intersection/union cursors. Plan string: `aggregate ` + the base description
(`<lucene query> ft:(<ft>)[ parent:<p>]`). The Sling `lucene` definition is V2
(created fresh, LOD §1), so this index is inert unless a store carries a V1
definition.

---

## 7. Result handling

### 7.1 `FilterIterators.newCombinedFilter`

`oak-core` `query/FilterIterators.java`. Applied in this order:

1. **Distinct** (if `SELECT DISTINCT`, or always for an `OR` union):
   a `HashSet` of rows (§7.4); `checkMemoryLimit(size)` after each new row.
2. **Sort** (if `orderBy`): read everything into a list, `checkMemoryLimit`
   after each add; when the list exceeds `2 × max` (`max = min(MAX_INT,
   min(MAX_INT, offset) + min(MAX_INT, limit))`), `Collections.sort` (stable
   TimSort) and keep the first `max`; at the end sort and keep `max`. The
   first comparison that throws (§7.2: a DATE text shorter than 23
   characters, an unreadable binary) ends the sort with its exception, and
   an inconsistent comparator (DATE texts compared partly by text, partly
   by instant) can make TimSort throw `IllegalArgumentException:
   Comparison method violates its general contract!`; both depend on
   TimSort's exact comparator calls, which froe reproduces
   (`crate::java::tim_sort`, probed in the image).
3. **Offset**: skip `offset` rows.
4. **Limit**: at most `limit` rows (only if `limit < Long.MAX_VALUE`).

Limits (exact messages; the exception surfaces from the row iterator, i.e. from
JCR `RowIterator.hasNext/next`, after earlier rows may have been returned):

| Check | Throws when | Exception |
| --- | --- | --- |
| `checkMemoryLimit(n)` | `n > 500000` | `UnsupportedOperationException("The query read more than 500000 nodes in memory. To avoid running out of memory, processing was stopped.")` |
| `checkReadLimit(n)` | `n > 100000` | `RuntimeNodeTraversalException("The query read or traversed more than 100000 nodes. To avoid affecting other tasks, processing was stopped.")` |

Where they are called: `PathCursor`'s distinct filter checks the set size
**before** adding (fails on the 500002nd distinct path); traversal every 1000
reads (§6.1); mirror lookups and Lucene cursors every 10000 rows (§6.2.4,
§6.5.5); sort and distinct per row.

### 7.2 In-memory ordering: `ResultRowImpl.getComparator`

For each ordering in turn: both values null → equal; **null sorts before any
value** (ascending; so last when descending); else `a.compareTo(b)`; the first
non-zero result, negated for `DESC`, decides; all equal → 0, and the stable sort
keeps the arrival order.

`PropertyStateValue.compareTo` (`oak-store-spi` `plugins/memory/PropertyStateValue.java`):

* **Different type tags**: `signum(other.tag − this.tag)` — the value with the
  **higher** `PropertyType` tag sorts **first**. Tags: `STRING` 1, `BINARY` 2,
  `LONG` 3, `DOUBLE` 4, `DATE` 5, `BOOLEAN` 6, `NAME` 7, `PATH` 8,
  `REFERENCE` 9, `WEAKREFERENCE` 10, `URI` 11, `DECIMAL` 12. Single and
  multi-valued values of one base type share a tag.
* Same tag, element-wise over the values (single values are one-element
  lists): `BOOLEAN` (`false < true`), `DECIMAL` (`BigDecimal.compareTo`:
  scale-insensitive), `DOUBLE` (`Double.compareTo`: `-0.0 < 0.0`, `NaN`
  largest), `LONG`; `BINARY` byte-wise on the streams (unsigned bytes; a
  shorter stream that is a prefix sorts first); `DATE` (below); everything
  else — `STRING`, `NAME`, `PATH`, `REFERENCE`, `WEAKREFERENCE`, `URI` — Java
  `String.compareTo` (UTF-16 code units, **case-sensitive**, Oak-internal
  names, e.g. `jcr:content`).
* **Multi-values**: the first differing element decides; if one list **runs
  out first, it sorts after** the other (`if (!i1.hasNext()) return 1`) — the
  reverse of lexicographic order. An empty array sorts after every non-empty one
  of its type.
* `DATE`: if neither string starts with `+`/`-` and `substring(23)` (the zone
  part after `yyyy-MM-ddTHH:mm:ss.SSS`) is equal, `String.compareTo`; else both
  parsed with `ISO8601.parse` and compared as `Calendar`s (instants), falling
  back to `String.compareTo` when one fails to parse. (A date string shorter
  than 23 characters throws `StringIndexOutOfBoundsException`; Oak stores
  dates canonically with milliseconds, so this is not reachable from stored
  `DATE`s.)

Order values are the operand's `currentProperty()`: a property → its stored
value (no conversion, any type); `[jcr:path]` → the path as `STRING`;
`[jcr:score]` → the index row's score (`DOUBLE` from Lucene, null elsewhere);
`score()` → that score or `0.0`; functions → their own value. So `ORDER BY [x]`
over nodes where `x` is sometimes `LONG` and sometimes `STRING` puts every
`LONG` before every `STRING` ascending.

### 7.3 Index-sorted order (Lucene)

When `isSortedByIndex`, rows arrive in Lucene 4.7 sort order and are not
re-sorted. Its semantics differ from §7.2 (LOD §3.5 for the fields): `STRING`
sort compares the `SortedDocValues` ords — unsigned UTF-8 byte order — and a
document **without** the field (ord −1) sorts **first** ascending, last
descending; `LONG`/`DATE` compare the `NumericDocValues` (a `DATE` as epoch
milliseconds) and `DOUBLE` the decoded doubles, a missing value reading as
**0**; ties by doc id ascending in both directions. A multi-valued property
writes no doc value at all (`FulltextDocumentMaker.addTypedOrderedFields`
ignores an array, with a warning), so its documents sort as **missing**: first ascending and last
descending for `STRING`, as 0 for `LONG`/`DOUBLE`.

Observed in the image (task 1318, `crates/froe-cli/tests/interop/query/oracle.rs`
`lucene_sort_missing_values`), over a definition with ordered `s`
(`String`), `n` (`Long`) and `f` (`Double`) and documents with single,
missing and multi-valued values:

* the rules above, each confirmed;
* the rows of a query the index sorts carry `jcr:score` **NaN**: Lucene's
  `TopFieldCollector` does not track scores when sorting by a field;
* the plan's `sortOrder` line names the property with
  `propertyType : UNDEFINED`, e.g.
  `sortOrder: [{ propertyName : num, propertyType : UNDEFINED, order : ASCENDING }]`;
* `ORDER BY [jcr:score]` (ascending) is planned as `DESCENDING` by the index
  and then re-sorted ascending in memory (§7.2, stable).

### 7.4 Distinct

`ResultRowImpl.equals`: equal path arrays (`Tree.getPath()` per selector, null
for an unmatched outer-join side), equal `distinctValues` flags, and equal
values for every column whose flag is true — `PropertyStateValue.equals` is
`compareTo == 0` (so `1` (LONG) and `'1'` (STRING) differ, `1.0` and `1.00`
DECIMAL are equal). `jcr:score` and `rep:facet(…)` columns are ignored. The
first occurrence is kept. `hashCode` = `31 × (31 + Arrays.hashCode(paths)) +
hashCodeOfValues()`, where `hashCodeOfValues` folds `h = 31 × h + v` from
`h = 1` over the columns whose flag is true (`v` the value's `hashCode`, the
type tag XOR the comma-joined strings' `String.hashCode`; 0 for null), all in
wrapping `int` arithmetic. `HashSet.add` treats a row as present only when an
earlier row has the same `hashCode` **and** is `equals`, which is consistent
with that equality except where `compareTo == 0` but the strings differ (dates
in different zones, decimals of different scale); then the two equal rows hash
apart and **both** are kept — reproduce by hashing exactly.
Observed (task 1318, `crates/froe-cli/tests/interop/query/oracle.rs` `compare_equal_values`): on one
node, `[d]` = `2020-01-01T00:00:00.000Z` `UNION` `[e]` =
`2020-01-01T01:00:00.000+01:00` keeps **both** rows, as does `DECIMAL` `1.0`
`UNION` `1.00`; the same column twice collapses to one row.

### 7.5 Explicit `UNION`

`SQL2Parser.parse`: `select … UNION [ALL] select …` builds
`UnionQueryImpl(unionAll, q, q2)` left-deep (`(a UNION b) UNION c`), the
trailing `ORDER BY` belonging to the union. Execution as §7.6 with `distinct =
!unionAll`.

### 7.6 Union execution (`UnionQueryImpl.getRows`)

1. `prepare()` both sides; `EXPLAIN` → §10.2.
2. Rows: `left.getRows()` and `right.getRows()` (each a full `QueryImpl`
   pipeline with `limit + offset` as its limit and its own copy of the
   orderings, so each side is already sorted).
3. Without `ORDER BY`: left rows then right rows (the score-merge feature is
   off, §1.3). With `ORDER BY`: a two-way merge (`IteratorUtils.mergeSorted`, a
   `java.util.PriorityQueue` of peeking iterators): repeatedly take the root;
   when the taken side has more, it is re-inserted and becomes the root only if
   its next row compares **strictly** smaller — on a tie the other side goes
   next.
4. `newCombinedFilter(it, distinct = !unionAll, limit, offset, null)`.

Facet columns are merged across the sides (`FacetMerger`) when both have rows.

---

## 8. Joins

### 8.1 Execution (`oak-core` `query/ast/JoinImpl.java`)

Nested loops: `next()` advances the left source; for each left row the right
source is **re-executed** (`right.execute(root)` builds a fresh executing filter
carrying the left row's values, §8.2) and iterated; a combined row is produced
when `joinCondition.evaluate()`. For an outer join (`right.isOuterJoinRightHandSide()`),
when the right side is exhausted with no match for the current left row, one
row is produced with the right side null. Row order is therefore left order,
then, within each left row, right order — each side in its own index's order
(§11).

`RIGHT OUTER JOIN` is rewritten at prepare (`applyJoinConditions`) to `LEFT
OUTER JOIN` with the sides swapped, which also changes `toString()` and the
plan. Outer joins are not reordered: `getInnerJoinSelectors()` of a
`LEFT_OUTER` join returns only the left side's inner selectors, so the greedy
of §3.2 sees one source and the join is prepared as written.

Condition evaluation: `EquiJoinConditionImpl` — both properties present; single
values: the right converted to the left's type, then `PropertyValues.match`;
single vs. multi: any match; multi vs. multi: `match`. `ischildnode(c, p)`:
`c` not root and `parent(c) == p`. `isdescendantnode(d, a)`:
`isAncestor(a, d)`. `issamenode(s1, s2[, path])`: `p1 == p2` (or
`p2/path == p1`).

### 8.2 What a join condition adds to the other side's filter

| Condition | On selector | Known value | Preparing, other side prepared | Unknown |
| --- | --- | --- | --- | --- |
| `[s1].[p1] = [s2].[p2]` | s1 | `p1 = value(s2.p2)` (array → treated unknown) | `p1 = 'valueFromTheJoinSelector'` | `p1 IS NOT NULL` |
| same | s2 | `p2 = value(s1.p1)` | `p2 = 'valueFromTheJoinSelector'` | `p2 = null`, i.e. `IS NULL`-shaped restriction (EQUAL null) |
| `ischildnode(c, p)` | p | `EXACT parent(c)` | `EXACT //parent/of/join` | — |
| same | c | `DIRECT_CHILDREN p` | `DIRECT_CHILDREN //path/from/join` | — |
| `isdescendantnode(d, a)` | a | — | — | — |
| same | d | `ALL_CHILDREN a` | `ALL_CHILDREN //path/from/join` | — |
| `issamenode(s1, s2, path)` | s1 | `EXACT p2[/path]` | `EXACT //path/from/join` | — |
| same | s2 | `EXACT p1` (only for `.`) | `EXACT //path/from/join` | — |

A `//…` placeholder only extends `pathPlan` (§4.3): it shows in
`Filter.toString()` but leaves the path `/` and the restriction unchanged, so
the right side's cost and `EXPLAIN` line are those of an unrestricted selector
(e.g. `traverse … allNodes (warning: slow)`), while execution restricts it per
left row. Because `PropertyIndex` re-plans whenever `filter.toString()` changes
(§6.2.1), the definition it uses at execution can differ from the one it
explained.

### 8.3 Plan string

`JoinImpl.getPlan`: `<left plan> <join type> <right plan> on <condition>`, join
type `inner join` / `left outer join` / `right outer join` (only before the
rewrite), conditions `[a].[x] = [b].[y]`, `ischildnode([c], [p])`,
`isdescendantnode([d], [a])`, `issamenode([a], [b][, [path]])`.

### 8.4 Outer and inner joins mixed (observed)

Settled in the image (task 1318, `crates/froe-cli/tests/interop/query/oracle.rs` `mixed_joins`):

* `a LEFT OUTER JOIN b ON ischildnode(b, a) INNER JOIN c ON issamenode(c, a)`
  — the greedy of §3.2 sees the inner selectors `a` and `c` only and builds
  `a INNER JOIN c`: **`b` is dropped from the tree**. The plan is
  `[nt:unstructured] as [a] /* … */ inner join [nt:unstructured] as [c] /* … */ on issamenode([c], [a], [.])`,
  the selector names are `[c, b, a]`, every row has `b` null, and the rows
  are those of `a INNER JOIN c`.
* `a INNER JOIN b … LEFT OUTER JOIN c …` — preparing fails: `EXPLAIN` and
  execution both throw, at the execute stage,
  `java.lang.NullPointerException: Cannot invoke "org.apache.jackrabbit.oak.query.ast.SourceImpl.prepare(org.apache.jackrabbit.oak.query.plan.ExecutionPlan)" because "best" is null`.

---

## 9. Columns answered by the index

`IndexRowImpl.getValue` (property, node-type, reference, traversal rows) is
always **null**. The Lucene row (`FulltextIndex.IndexResultRow.getValue`):

| Column | Value |
| --- | --- |
| `jcr:score` | `DOUBLE` of the hit's score (0 for synchronous property-index rows) |
| `rep:spellcheck()`, `rep:suggest()` | the suggestion (virtual rows, path `/`) |
| `oak:scoreExplanation` | `Explanation.toString()` when that column is selected |
| `rep:excerpt`, `rep:excerpt(<prop>)` | the excerpt computed for that column, else falls through |
| `rep:facet(<prop>)` | JSON `{"label":count,…}` of the top facets |

So `SELECT [jcr:score]` reads `null` under every non-Lucene index, and
`score()` reads `0.0`.

**Excerpts** (`LucenePropertyIndex.getExcerpt`): the postings highlighter over
the document's stored analyzed fields (when the field infos have positions and
offsets), the first passage per field, kept only if it contains `<b>`; failing
that, the `Highlighter` with `<strong>`/`</strong>` over stored `:fulltext` and
analyzed fields, best fragment; `rep:excerpt` (node level) joins the fragments
with `...`. This needs the stored text in the index (LOD) and a reimplementation
of both Lucene highlighters. Through JCR, `Row.getValue("rep:excerpt(…)")` for
a column **not** selected falls back to `SimpleExcerptProvider` over the node's
properties; for a selected column the stored value (possibly null) is returned.

**Spellcheck / suggest** (`spellcheck('x')`, `suggest('x')`): the restriction
`native*lucene = 'spellcheck?term=x'` (`'suggest?term=x'`); only a Lucene
definition with spellcheck (suggest) enabled whose rule base type equals the
selector type plans it, with entry count 1. Execution: Lucene's
`DirectSpellChecker` / the persisted suggester (`:suggest-data`), then one phrase
query per suggestion restricted by the filter path; a suggestion is returned
(as a virtual row) if a hit is readable — always, for the administrative
session. Without such an index the selector traverses and
`NativeFunctionImpl.evaluate` returns false: no rows.

---

## 10. `EXPLAIN` and `MEASURE` output

### 10.1 `EXPLAIN` of a `QueryImpl`

Exactly one row; columns `plan` and `statement` (selector `explain`; `getPath()`
throws "This query does not have a selector"):

* `plan` = `source.getPlan(baseState)`; with `EXPLAIN MEASURE`, plus
  `" cost: { " + source.getIndexCostInfo(baseState) + " }"`.
* `statement` = the query's statement with the first case-insensitive
  `\bexplain\s+` removed (so `EXPLAIN MEASURE SELECT …` → `MEASURE SELECT …`).

`SelectorImpl.getPlan`: `[<node type>] as [<selector>] /* <index plan> */`
(`]` in names doubled), where `<index plan>` is the advanced index's
`getPlanDescription(plan)` or `index.getPlan(createFilter(true))`, or
`no-index\n`. Every index plan of §6 ends with `\n`, so the comment closes on a
new line as ` */`. Example:

```
[nt:base] as [a] /* property slingResourceType
    indexDefinition: /oak:index/slingResourceType
    values: 'sling%2Fexample'
    estimatedCost: 3.0
 */
```

`getIndexCostInfo` per selector: `"<selector>": { perEntry: <double>,
perExecution: <double>, count: <long> }` for an advanced plan (`count` is the
plan's own estimate), `"<selector>": <double cost>` otherwise (`"` doubled in
names); a join prints `<join toString>{ <left>, <right> }`.

Numbers: every `double` prints with Java `Double.toString` (JDK 21:
shortest repr; `1.0`, `2.0`, `1.0E8`, `100000.0`, `199998.0`); `long`s plainly.

### 10.2 `EXPLAIN` of a union

`UnionQueryImpl.getRows`: one row; `plan` = `left.getPlan() + " union " +
["all "] + right.getPlan()` (recursively for nested unions); **no cost info
even with `MEASURE`**; `statement` = `left.getStatement()` with `explain`
removed — for an `OR` alternative, the **recomposed statement of the left-most
branch** (§2.2), i.e. the constraint of the last element of the union set.

### 10.3 `MEASURE` without `EXPLAIN`

The query runs to completion; the rows are replaced by: `("query",
<RowIterator readCount>)`, then one row per selector `(<name>, <scanCount>)` in
the `HashMap<String, Long>` iteration order of selector names. Columns
`selector` and `scanCount`. `readCount` counts rows that passed the `WHERE`
constraint (before distinct, sort, offset and limit — but an `OFFSET`/`LIMIT`
read stops it early only without sort). For a union, counts are summed per
selector name and the query count is `left + right`.

---

## 11. Row order when there is no `ORDER BY`

The order is the chosen index's cursor order, filtered (§3.3, §4.5), then
distinct (first occurrence), offset, limit.

| Index | Order |
| --- | --- |
| traversal | pre-order DFS from the start node of §6.1 over persisted child-map order (WSS §4.2), hidden children skipped |
| property (mirror), one value | pre-order DFS of `:index/<key>` in persisted child order, a node at its `match` |
| property (mirror), `IN` list | per key in **reverse** `HashSet` order of the encoded keys, each as above; duplicates removed (first kept) |
| property (mirror), all values (`IS NOT NULL`, range, `LIKE`, `<>`) | keys in `:index` child order, each DFS; duplicates removed |
| property (unique) | keys in `HashSet` order (lists), or `:index` child order (all values) |
| relative property (`[a/b] = x`) | as above, mapped to the ancestor, duplicates removed |
| node type | primary types (reverse `HashSet` order of encoded names), then mixin types, each key a DFS |
| reference | DFS of `:references/<uuid>` (or `:weakreferences`), mapped to parents |
| Lucene | synchronous property-index rows first; then score desc, doc id asc |
| `OR` alternative union | branch `qn` … `q1` (§2.2), each in its index order, distinct |
| explicit `UNION` | left then right, distinct unless `ALL` |
| join | left order; per left row, right order |

---

## 12. Access control and visibility for the administrative session

The interop session is Sling's request session for `admin:admin`
(`write-session-semantics.md` §Sources), administrative: its permission provider
grants everything. Consequences:

* `FilterImpl.isAccessible` is always true (spellcheck/suggest, facets).
* `SelectorImpl` keeps a row iff the node **exists in the session's base
  state** and its path has **no hidden element** (§4.5). Index rows for
  deleted nodes (a lagging Lucene index, a stale mirror entry) are dropped.
* Nothing else is filtered: `jcr:system`, `oak:index` definitions, version
  storage, `rep:` nodes are all visible to traversal and type matches.
* The JCR layer's `QueryResultImpl` additionally drops rows whose tree does not
  exist when it builds nodes — never more rows than above for this session.

---

## 13. What froe cannot know

1. **NRT (hybrid) readers.** A definition with `async = [async, nrt|sync]` is
   answered from `:data` **plus** in-memory near-real-time readers holding
   documents indexed since the last async cycle (`NRTIndex`,
   `LuceneIndexNodeManager.open`); they are never persisted. froe sees only the
   persisted `:data` (and the persisted `:property-index` of synchronous
   properties). On a store written by a running Oak whose async lane has not
   caught up, results, `numDocs` and costs can differ. The Sling `lucene`
   definition is plain `async`, so the default image is unaffected.
2. **The tracker's view.** Oak answers from the index node its `IndexTracker`
   last opened — the head seen by the last `contentChanged`, after the async
   cycle. froe reads the store as it is; the two agree for a quiescent store
   (async lane caught up, nothing pending), which interop must ensure.
3. **Runtime changes to settings and toggles** — a `QueryEngineSettingsMBean`
   or `FeatureToggle` changed over JMX, `-Doak.*` system properties: invisible
   in the store; froe assumes §1.
4. **Unsaved session changes** (`UUIDDiffIndexProviderWrapper`) — not
   applicable to a read-only offline query.
5. **Time-based behaviour**: `loadDocs` gives up after 3 minutes
   (`oak.lucene.loadDocsStop`); a searcher change mid-query rewinds. Not
   reproducible and not relevant offline.

Everything else — counter estimates, approximate counters, child order,
Lucene statistics and scores, Java hash orders — is a function of the store and
the JDK and can be reproduced.

---

## 14. Interop test cases

Run on the pinned image through the existing query probe
(`crates/froe-cli/tests/interop/sling.rs` `sling_install_query_probe` /
`sling_query`; an `xpath` case needs a `language` parameter added to the probe).
Procedure for every case: install the probe; create the fixture with Sling
POST under `/content/qe`; wait until `/:async` shows the `async` lane past the
fixture commit (for Lucene cases); run the statement **and** its `EXPLAIN`
through Oak; stop Sling, copy the store; run `froe query` (and `--explain`) on
the copy; compare rows **in order**, columns, and the plan text. Because the
probe and the fixture live in the same store, traversal and counter-based
numbers are comparable.

Fixtures (all `nt:unstructured` unless said):

* **F1** — `/content/qe/t` with children `b`, `a`, `c` (created in that
  order), `a` having children `a1`, `a2`; `b` an `sling:Folder`.
* **F2** — 30 nodes `/content/qe/p/n00…n29`, property `kind` (`'x'` for even,
  `'y'` for odd), `num` LONG = index, `n05.num` STRING `'5'`, `n07` without
  `num`, `n09.num` multi-valued `[1, 2]`, `n10.num` `[1]`, `title` mixed case
  (`'b'`, `'B'`, `'a'`, `'é'`, `'z'`).
* **F3** — a property index `/oak:index/qeKind` (`propertyNames = [kind]`)
  and a unique one `/oak:index/qeId` (`propertyNames = [qeId]`, `unique`),
  reindexed; `n00…n29.qeId = 'id-NN'`.
* **F4** — `mix:referenceable` node `/content/qe/r/target`, nodes `r1`, `r2`
  with `REFERENCE` `ref` to it and `r3` with `WEAKREFERENCE` `weak`.
* **F5** — Lucene: text nodes `/content/qe/l/d1…d6` with `text` containing
  `alpha`, `alpha beta`, `beta`, `alpha alpha`; a definition
  `/oak:index/qeLucene` with an `nt:unstructured` rule, `text` analyzed, `num`
  `propertyIndex` + `ordered` + `type = Long`, `kind` `propertyIndex`,
  `evaluatePathRestrictions = true`.
* **F6** — 1200 children under `/content/qe/big` (so the counter index
  may sample them). The counter samples at random with a seed that
  differs per store, so after the lane the 1200 children are sampled in
  some stores and not in others (both observed, task 1369); #43's
  sampled answer is also taken on 110 000 children, which are.

| # | Setup | Statement | Checks |
| --- | --- | --- | --- |
| 1 | F1 | `SELECT * FROM [nt:base] WHERE ISCHILDNODE('/content/qe/t')` | traversal `onlyDirectChildren`; child-map order, not creation order |
| 2 | F1 | `SELECT * FROM [nt:base] WHERE ISDESCENDANTNODE('/content/qe/t')` | pre-order DFS; start node excluded; `estimatedEntries` from the counter |
| 3 | F1 | `SELECT * FROM [nt:base] WHERE ISSAMENODE('/content/qe/t/a')` | `oneNode`, `estimatedEntries: 1.0` |
| 4 | F1 | `SELECT * FROM [nt:base] WHERE [jcr:path] = '/content/qe/t/zz'` | missing node: no rows, plan still `oneNode` |
| 5 | F1 | `SELECT * FROM [sling:Folder] WHERE ISDESCENDANTNODE('/content/qe')` | node-type index plan; `primaryTypes:` set order |
| 6 | F1 | `SELECT * FROM [mix:referenceable] WHERE ISDESCENDANTNODE('/content')` + F4 | mixin type set; type match by mixin |
| 7 | F2 | `SELECT * FROM [nt:base] WHERE [kind] = 'x'` (no index) | traversal over the whole repository with a property filter; row order |
| 8 | F2,F3 | same as 7 | property plan `values: 'x'`, `estimatedCost` |
| 9 | F2,F3 | `… WHERE [kind] IN ('y', 'x')` | reverse-`HashSet` key order of rows; plan `values:` order |
| 10 | F2,F3 | `… WHERE [kind] = 'x' OR [kind] = 'y'` | `OR` folded to `IN` (§4.4); original vs. union selection |
| 11 | F2,F3 | `… WHERE [kind] = 'x' OR [num] = 3` | union alternative chosen or not; branch order `qn…q1`; `EXPLAIN` statement column |
| 12 | F2,F3 | `… WHERE [kind] IS NOT NULL` | `all values in the index (warning: may be slow)`; ×10 count |
| 13 | F2,F3 | `… WHERE [kind] > 'w'` and `… WHERE [kind] LIKE 'x%'` | ranges/LIKE use all values |
| 14 | F2,F3 | `… WHERE [qeId] = 'id-07'` | unique: `estimatedCost: 2.0`; search stops before node type |
| 15 | F2,F3 | `… WHERE [qeId] IN ('id-03', 'id-01', 'id-02')` | unique list order (`HashSet`, not reversed) |
| 16 | F2,F3 | `… WHERE [kind] = 'x' AND ISDESCENDANTNODE('/content/qe/p')` | `ALL_CHILDREN` scaling of the mirror count |
| 17 | F2 | `… ORDER BY [num]` | mixed types: STRING `'5'` after all LONGs; null (`n07`) first; arrays |
| 18 | F2 | `… ORDER BY [num] DESC` | null last; multi-value prefix rule (`[1]` vs `[1, 2]`) |
| 19 | F2 | `… ORDER BY [title]` | case-sensitive UTF-16 order (`B` < `a` < `b` < `z` < `é`) |
| 20 | F2 | `… ORDER BY [jcr:path] DESC` | path ordering |
| 21 | F2 | `… ORDER BY [kind], [num] DESC` | multi-key, stable ties |
| 22 | F2 | `SELECT DISTINCT [kind] FROM [nt:unstructured] WHERE ISCHILDNODE('/content/qe/p')` | distinct includes the path → no collapse (per-row paths) |
| 23 | F2 | `… OPTION(LIMIT 5, OFFSET 3)` with and without `ORDER BY` | offset/limit placement; limit caps the advanced entry count |
| 24 | F2 | `EXPLAIN MEASURE SELECT … WHERE [kind] = 'x'` (F3) | ` cost: { "a": 12.0 }`-style suffix; `statement` keeps `MEASURE` |
| 25 | F2 | `MEASURE SELECT … WHERE [kind] = 'x'` | rows `query`/selector scan counts |
| 26 | F4 | `SELECT * FROM [nt:base] WHERE PROPERTY([ref], 'Reference') = '<uuid>'` | reference plan string, rows `r1`, `r2` |
| 27 | F4 | `… WHERE PROPERTY(*, 'WeakReference') = '<uuid>'` | `*` keeps every property name |
| 28 | F5 | `SELECT * FROM [nt:unstructured] WHERE ISDESCENDANTNODE('/content/qe/l') AND CONTAINS(*, 'alpha')` | Lucene plan lines; score order |
| 29 | F5 | same with `ORDER BY [num]` | `sortOrder:` line; index-sorted, missing `num` sorts as 0 |
| 30 | F5 | same with `ORDER BY [jcr:score] DESC` and `ORDER BY [jcr:score]` | native sort accepted only descending |
| 31 | F5 | `… WHERE [kind] = 'x' AND ISDESCENDANTNODE('/content/qe/l')` (both qeKind and qeLucene apply) | property vs. Lucene cost comparison and tie rule |
| 32 | F5 | `SELECT [jcr:score], [rep:excerpt(text)] FROM …` | score column, excerpt markup |
| 33 | F5 | `SELECT [rep:spellcheck()] FROM [nt:base] WHERE SPELLCHECK('alpah')` on a definition with `useInSpellcheck` | virtual rows; `EXPLAIN` shows `*:*` |
| 34 | — | `SELECT * FROM [nt:base] WHERE CONTAINS(*, 'x')` with no full-text index for the type (e.g. `[sling:Folder]` rule-less definition) | traversal with infinite cost, no rows |
| 35 | F1 | `SELECT * FROM [nt:base] AS a INNER JOIN [nt:base] AS b ON ISCHILDNODE(b, a) WHERE a.[jcr:path] = '/content/qe/t'` | greedy order, plan text with `//parent/of/join`-free lines |
| 36 | F2 | `SELECT * FROM [nt:unstructured] AS a LEFT OUTER JOIN [nt:unstructured] AS b ON a.[num] = b.[num] WHERE ISCHILDNODE(a, '/content/qe/p')` | outer rows with null right side, order |
| 37 | F2 | same as `RIGHT OUTER JOIN` | rewrite to left outer with swapped sides in the plan |
| 38 | F2 | `SELECT * FROM [nt:base] WHERE [kind] = 'x' UNION SELECT * FROM [nt:base] WHERE [num] = 3` and `UNION ALL` | explicit union order, distinct |
| 39 | F2 | same union with `ORDER BY [num]` | merge order and tie alternation |
| 40 | F3 | `… WHERE [kind] = 'x' OPTION(INDEX NAME qeKind)` / `OPTION(INDEX TAG nope)` | `wrongIndex` rules |
| 41 | — | `SELECT * FROM [nt:base] OPTION(TRAVERSAL FAIL)` | `InvalidQueryException` message |
| 42 | F6 | `SELECT * FROM [nt:base]` on a store over 101000 nodes | read-limit exception after the same prefix of rows |
| 43 | F6 | `EXPLAIN SELECT * FROM [nt:base] WHERE ISDESCENDANTNODE('/content/qe/big')` before and after the counter has sampled | `estimatedEntries` from `:cnt` vs. fallback 2000.0 |
| 44 | — | a query whose path contains a hidden element, e.g. `WHERE ISDESCENDANTNODE('/oak:index/qeKind')` | hidden `:index` rows never returned |
| 45 | F2 | `/jcr:root/content/qe/p/*[@kind = 'x'] order by @num` (xpath) | the XPath path reaches the same engine |

---

## 15. Implementation notes for froe

What exists and maps directly:

| Engine need | froe today |
| --- | --- |
| node states, persisted child-map order | `content::node::NodeState`, `content::map::map_entries` (WSS §4.2) |
| `String.hashCode`, Java `String.compareTo` | `hashing::utf16_string_hash`, `hashing::compare_utf16_strings` |
| `HashMap`/`HashSet` iteration order (filter restrictions, type sets, `encode`, `OrImpl` unions, selector-name maps) | `java_hash::JavaHashMap` (and `java_hash::immutable_set` for `Set.of`) |
| `Double.toString` for plans | `tika::javanum::double_to_string` (JDK 21 algorithm) — promote to a shared module |
| index definitions, discovery, `useIfExists`, tags | `index::definition`, `index::inventory` |
| path filter (`areAllDescendantsIncluded`) | `index::path_filter` |
| value pattern | `index::value_pattern` |
| property mirror/unique storage, key encoding | `index::property::{mirror, unique, key_encoding}` |
| declaring node types | `index::property::type_predicate` |
| node counter estimate | `index::counter::estimated_node_count` (map per §5.6) |
| Lucene files, segments, postings, stored fields, doc values, norms | `index::lucene::{codec, segments, compound, directory}`; `index::lucene::term_lookup` already walks block-tree terms and stored `:path` |
| analyzers (for full-text query terms) | `index::lucene::analysis`, `documents` |
| ISO-8601 dates | `java::iso8601` |

New work, proposed as a `crates/froe/src/query/` module (read-only):

1. **`engine`** — parse → `[original, alternative?]` → prepare → select →
   rows (§2–§3), with the settings of §1 as constants.
2. **`filter`** — `FilterImpl`, `PropertyRestriction`, `restrictPath`
   intersection, string forms (§4.3), backed by `JavaHashMap` for
   `propertyRestrictions`.
3. **`selector`** — type sets from `jcr:nodeTypes` (§4.1), push-down
   bookkeeping, per-row checks (§4.5).
4. **`indexes`** — `traversal`, `property`, `nodetype`, `reference`,
   `lucene` behind one trait with `min_cost`, `cost`/`plans`, `cursor`,
   `plan_description`; cursors as Rust iterators reproducing the exact walk and
   the read-limit counters (§6), so a limit error fires after the same rows.
5. **`lucene` query side** — `IndexStatistics` (`numDocs`, per-field
   `docCount`), `getLuceneRequest` with `Query.toString()` identical to Lucene
   4.7, `TermQuery`/`BooleanQuery`/`NumericRangeQuery`/`TermRangeQuery`/
   `WildcardQuery`/`PrefixQuery` execution, `DefaultSimilarity` scoring in `f32`
   exactly as Lucene computes it (norm decoding, `queryNorm`, `coord`), top-N
   collection with doc-id tie-break, `searchAfter` paging, doc-values sort. This
   is the largest piece and should get its own specification.
6. **`result`** — comparator (§7.2), stable sort with truncation, distinct
   with Java-exact hashing (§7.4), offset/limit, union merge (§7.6), measure
   rows.
7. **`explain`** — the plan strings of §6 and §10, byte for byte.

A staged path: traversal + property + node type + reference + ordering + unions
+ joins first (deterministic, no scoring), then Lucene property restrictions
(constant scores → index order), then full text with scoring, then excerpts,
facets, spellcheck and suggest.

---

## 16. Open questions

All four are settled (task 1318):

1. **Settled.** Lucene query translation and scoring have their own
   specification, [`query-indexes.md`](query-indexes.md) §3–§5.
2. **Settled.** The Lucene 4.7 sort of §7.3 is confirmed in the image,
   with one correction: a multi-valued property has no `:dv` and sorts as
   missing; index-sorted rows score NaN (`lucene_sort_missing_values`).
3. **Settled.** Mixed outer and inner joins: §8.4 (`mixed_joins`).
4. **Settled.** `compareTo`-equal values with different strings are both
   kept (§7.4, `compare_equal_values`).
