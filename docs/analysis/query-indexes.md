# Query indexes: how each index Oak 1.90.0 has answers a `Filter`

Behaviour-exact specification of the query side of every index type the
pinned Sling image's Oak 1.90.0 consults when it executes a query for an
admin session: the property family (`property`, unique, node-type,
`reference`, counter-based estimates) and the Lucene property index
(`LucenePropertyIndex` over `oak-search`'s planner), down to the Lucene
4.7.2 `Query` objects, their scoring arithmetic, the collectors that order
the hits, and the auxiliary columns (excerpts, facets, spellcheck, suggest,
similarity, native queries). It is written for `froe query`, which must
return exactly the rows, in exactly the order, with exactly the columns and
plan text Oak returns, using the store's own indexes as Oak would choose
them.

This document specifies what **one index** returns for one `Filter`: whether
it plans, the plan's cost inputs, the plan text, the cursor's rows and their
order. How the query engine parses a statement, builds the `Filter`,
compares the plans of all indexes (including traversal), re-evaluates
conditions on each row, sorts, unions and limits is the engine's
specification, written alongside this one; it is referred to below as "the
engine specification".

**Sources.** Every citation is to the `jackrabbit-oak-1.90.0` tag
(`git archive jackrabbit-oak-1.90.0` of the clone at the commit
[`README.md`](README.md) pins, `4984c4cf26`), which differs from that commit in
`FulltextIndexPlanner`, `FulltextIndex`, `IndexDefinition`, `QueryImpl`,
`FilterImpl` and others — **the 1.90.0 sources were read, not the pinned
commit**, per the README's rule that the consumer build wins. Lucene core is
the 4.7.2 source `oak-lucene` vendors (`oak-lucene/src/main/java/org/apache/lucene/`,
exported as `4.7.2-oak2`). The query parser, highlighter, facet, suggest and
`MoreLikeThis` classes are **not** vendored: the bundle inlines the
`lucene-queryparser`, `lucene-queries`, `lucene-highlighter`, `lucene-suggest`
and `lucene-facet` 4.7.2 jars (`Embed-Dependency: … lucene-*;inline=true` in
the bundle manifest; versions from `oak-lucene/pom.xml` and
`oak-parent/pom.xml` `<lucene.version>4.7.2</lucene.version>`), whose
published Maven Central source jars were read. Each section states its own
path abbreviations. Where Javadoc and code disagree the code wins.

Builds on (does not repeat):

- [`index-property-storage.md`](index-property-storage.md) — the on-disk
  property-family structures and key encoding.
- [`index-definitions.md`](index-definitions.md) — definition discovery,
  `useIfExists`, tags, path filters, `:index-definition`, `compatVersion`.
- [`lucene-oak-documents.md`](lucene-oak-documents.md) — the Lucene document
  model: every field name (`:path`, `:ancestors`, `:depth`, `:fulltext`,
  `full:*`, `:dv*`, `:nullProps`, `:notNullProps`, `:nodeName`, facets), which
  is indexed, stored, analyzed or a doc value.
- [`lucene-oak-analysis.md`](lucene-oak-analysis.md),
  [`lucene-custom-analysis.md`](lucene-custom-analysis.md) — the analyzers the
  query side reuses.
- [`index-lucene-storage.md`](index-lucene-storage.md),
  [`lucene-4-7-codec.md`](lucene-4-7-codec.md) — the files a reader opens.
- [`record-layer.md`](record-layer.md) §7 — the map record whose order is
  every `getChildNodeEntries()` order below.

## Contents

1. [The index contract and the orders that matter](#1-the-index-contract-and-the-orders-that-matter)
2. [The property family at query time](#2-the-property-family-at-query-time-property-node-type-and-reference-indexes)
3. [The Lucene property index: planning, query construction, execution](#3-the-lucene-property-index-planning-query-construction-execution)
4. [Full-text constraints: from `contains()` to a Lucene `Query`](#4-full-text-constraints-from-contains-to-a-lucene-query)
5. [Lucene 4.7.2 search semantics froe must reproduce](#5-lucene-472-search-semantics-froe-must-reproduce)
6. [Auxiliary result features of the Lucene index](#6-auxiliary-result-features-of-the-lucene-index)
7. [What depends on things froe cannot know](#7-what-depends-on-things-froe-cannot-know)
8. [Interop test cases](#8-interop-test-cases)
9. [Implementation notes for froe](#9-implementation-notes-for-froe)

---

## 1. The index contract and the orders that matter

Every index is an `org.apache.jackrabbit.oak.spi.query.QueryIndex`
(`oak-query-spi/.../spi/query/QueryIndex.java`). The property family
implements the simple form — `getCost(Filter, NodeState)`,
`getPlan(Filter, NodeState)` (the plan text) and `query(Filter, NodeState)` —
and the Lucene indexes implement `AdvancedQueryIndex`:
`getPlans(Filter, List<OrderEntry>, NodeState)` returns `IndexPlan`s, then
`getPlanDescription(IndexPlan, NodeState)` and `query(IndexPlan, NodeState)`.
An `IndexPlan.Builder` starts from `costPerExecution = 1.0`,
`costPerEntry = 1.0`, `estimatedEntryCount = 1000000`, `pathPrefix = "/"`,
`supportsPathRestriction = false` (`QueryIndex.IndexPlan.Builder` fields).
`getMinimumCost()` lets the engine stop evaluating indexes early.

A cursor yields `IndexRow`s: a path (made absolute) and, for the Lucene
index, columns such as `jcr:score`. The engine re-evaluates every condition
of the statement on each row, **except** full-text conditions on rows from a
full-text index (`FullTextSearchImpl.evaluate`: when the selector's index is
a `FulltextQueryIndex` it returns true, checking only property existence for
`contains([prop], …)`). The test is on the index's type, not its name: both
`LucenePropertyIndex` (`lucene-property`) and compatVersion 1's
`AggregateIndex` (`aggregate lucene`) are `FulltextQueryIndex`es. Only the
first is a `NativeQueryIndex`, so `NativeFunctionImpl.evaluate` rejects every
row of the second. Consequences for this document:

* an index returning a **superset** is harmless for correctness (the engine
  filters), but changes `getSize`, facets and cost;
* an index returning a **subset** (a false negative, e.g. §3.5.2's
  `Double.MIN_VALUE` not-null query) loses rows irrevocably;
* the **order** of rows is the index's order unless the engine sorts
  (it does not when the plan declares it serves the `ORDER BY`), so every
  ordering rule below is observable.

Three kinds of order recur and each must be replayed, not approximated:

1. **Map-record child order** of the segment store — the order
   `getChildNodeEntries()` returns, which governs mirror traversal
   (§2.3) and definition discovery.
2. **Java `HashMap`/`HashSet` iteration order** of `String` keys — of index
   paths, of property-restriction names (`FilterImpl.propertyRestrictions` is
   a commons-collections `ArrayListValuedHashMap`), of node-type sets
   (`SetUtils.toSet` → `HashSet`), of property-index lookup values, of
   `MoreLikeThis` term maps. It depends on the keys' `String.hashCode`, the
   table's capacity history and insertion order within a bucket; froe already
   replays it in `crates/froe/src/java_hash.rs` (`JavaHashMap`, JDK 21).
3. **Lucene's document order** — segment order, then doc id within a
   segment — which breaks every score or sort-key tie (§5.7).

And one kind of arithmetic: Java `float`/`double` evaluation in source order
(§5 preamble), since the Lucene score decides result order.

## 2. The property family at query time: property, node-type and reference indexes

How the three `QueryIndex` implementations Oak 1.90.0 builds from the property
family answer a `Filter`: whether they apply, what they cost, what plan text
they print, and — the part a reimplementation most easily gets wrong — the
**order** in which they return paths. Index *selection* across indexes (the
query engine's comparison of costs, `option(...)` handling in the engine,
traversal) is specified elsewhere; this section states only what each index
returns to it.

Sources are the Oak 1.90.0 tree (`git archive jackrabbit-oak-1.90.0`). Paths
are relative to
`oak-core/src/main/java/org/apache/jackrabbit/oak/plugins/index/` unless
another module is named; `oak-query-spi` paths are under
`oak-query-spi/src/main/java/org/apache/jackrabbit/oak/spi/query/`; the query
engine is under `oak-core/src/main/java/org/apache/jackrabbit/oak/query/`.
`PathUtils`, `PathFilter`, `AbstractNodeState`, `NodeStateUtils` and
`SetUtils` were read at the pinned commit; `git diff jackrabbit-oak-1.90.0`
shows no change to any of them.

Builds on (does not repeat):

- [`index-property-storage.md`](index-property-storage.md) — the on-disk
  shape of `:index`, `:references`/`:weakreferences` and the counter index;
  key derivation (§4), the value pattern's match rule (§4.1), the strict versus
  converting reads of definition properties (§6), reading a mirror back (§7),
  `NodeCounter`'s estimate (§10) and `ApproximateCounter` (§11).
- [`record-layer.md`](record-layer.md) §7 — the map record, whose hash order
  *is* the child order every `getChildNodeEntries()` below iterates in.
- [`index-definitions.md`](index-definitions.md) — `useIfExists`, `tags`,
  `selectionPolicy`, `includedPaths`/`excludedPaths`.

---

### 2.1 The registered indexes and their minimum costs

| Provider (`@Component(service = QueryIndexProvider.class)`) | Index class | `getIndexName()` | `getMinimumCost()` |
| --- | --- | --- | --- |
| `property/PropertyIndexProvider.java` | `property/PropertyIndex.java` | `"property"` (`PROPERTY`) | `PropertyIndexPlan.COST_OVERHEAD` = **2** |
| `nodetype/NodeTypeIndexProvider.java` | `nodetype/NodeTypeIndex.java` | `"nodeType"` (capital T) | `NodeTypeIndexLookup.MINIMUM_COST` = **2.05** |
| `reference/ReferenceIndexProvider.java` | `reference/ReferenceIndex.java` | `"reference"` (`NodeReferenceConstants.NAME`) | `COST` = **1** |
| `property/OrderedPropertyIndexProvider.java` | — | — | — |

Each provider returns exactly one index instance per call
(`List.of(new PropertyIndex(mountInfoProvider))`, etc.). None of the three is
an `AdvancedQueryIndex`: they implement the plain `QueryIndex` contract
(`getCost`, `query`, `getPlan`), so they never declare a sort order, never
return a score, and the engine sorts and scores on its own.

**The ordered index does not exist at query time.** `OrderedPropertyIndexProvider`
is declared with `configurationPolicy = ConfigurationPolicy.REQUIRE` and its
`getQueryIndexes` returns `new ArrayList<>()` after logging
`OrderedIndex.DEPRECATION_MESSAGE` every `TRACK_DEPRECATION_EVERY` (10000)
calls; `IndexUpdate` lists `"ordered"` with `"disabled"` in its ignore set
(`IndexUpdate.java`, `Set.of("disabled", "ordered")`). A definition of
`type = "ordered"` therefore neither updates nor answers anything in 1.90.0,
and `PropertyIndex` ignores it because its type is not `"property"` (N.2).
froe must treat it as absent.

**Mounts.** Every strategy set below comes from `Multiplexers.getStrategies`.
With the default `MountInfoProvider` (`Mounts.defaultMountInfoProvider()`,
which is what the Sling image runs — no non-default mounts), that returns
exactly one strategy: `Set.of(UNIQUE)` or `Set.of(MIRROR)` over `:index`
(`Multiplexers.getStrategies`, `else` branch), and for the reference index
one mirror strategy over `:references` or `:weakreferences`. Mount-suffixed
storage children (`:<mount>-index`) are **not read** under the default
provider. The rest of this section assumes the default provider.

---

### 2.2 `PropertyIndex`: applicability and the plan

#### 2.2.1 `getCost` gates (`PropertyIndex.getCost`)

In order, each returning `Double.POSITIVE_INFINITY`:

1. `filter.getFullTextConstraint() != null` — any `contains()`.
2. `filter.containsNativeConstraint()` — any `native(...)`.
3. `filter.getPropertyRestrictions().isEmpty()`. A node-type-only query
   (`select * from [nt:unstructured]`) has no property restriction — the
   selector's type is not a restriction — and is left to the node-type index.
   Note that `option(index name x)` and `option(index tag x)` arrive as
   property restrictions on `:indexName` / `:indexTag`
   (`IndexConstants.INDEX_NAME_OPTION`, `INDEX_TAG_OPTION`), so they make this
   collection non-empty without making any definition applicable.
4. No plan (`getPlan` → `createPlan` returned `null`).

Otherwise the cost is the best plan's `getCost()`.

`getPlan` caches the last plan and reuses it when
`plan.getFilter().toString().equals(filter.toString())`; the cache is an
optimisation with no observable effect on results.

#### 2.2.2 Which definitions are candidates (`PropertyIndex.createPlan`)

Only definitions directly under `/oak:index` are considered ("currently, only
indexes on the root node are supported"). They are visited in
`root.getChildNode("oak:index").getChildNodeEntries()` order — the raw
`NodeState` order, i.e. the map record's hash order
([`record-layer.md`](record-layer.md) §7), **not** `:childOrder` (that is
applied only by `Tree`). For each child:

1. `wrongIndex(entry, filter, root)` (below) → skip.
2. `PROPERTY.equals(definition.getString("type"))` — strict `STRING` read
   ([`index-property-storage.md`](index-property-storage.md) §6) — and
   `definition.hasChildNode(":index")`; otherwise skip. So `type = disabled`,
   `ordered`, `lucene`, a `NAME`-typed `type`, or a missing `:index` all
   exclude the definition. Nothing else is checked: **not** `async`, **not**
   `reindex`, **not** `reindexCount`, **not** a `corrupt` flag.
3. `new PropertyIndexPlan(name, root, definition, filter, mountInfoProvider)`;
   if its cost is not infinite and is strictly less than the best so far, it
   becomes the best; if its cost `== COST_OVERHEAD` (2.0) the loop stops.

**Ties keep the first definition in hash order** (`plan.getCost() <
bestPlan.getCost()` is strict).

`wrongIndex` (a copy of the logic in `oak-lucene`'s `IndexPlanner`):

1. `!isEnabled(definition, root)` → wrong. `isEnabled`: no `useIfExists`
   (strict `getString`) → enabled; an invalid path (`!PathUtils.isValid`) →
   disabled; otherwise walk its elements from the root — an element starting
   with `@` answers `nodeState.hasProperty(element.substring(1))` immediately;
   a missing child answers disabled; reaching the end answers enabled.
2. If `:indexName` restriction with non-null `first`: its `getValue(STRING)`
   equal to the definition's node name → **not wrong (return immediately,
   tags ignored)**; otherwise remember `wrong = true` and continue.
3. If `:indexTag` restriction with non-null `first`: the definition's `tags`
   (converting `getValue(Type.STRINGS)`) must contain the tag exactly → not
   wrong; no `tags` property or no match → wrong.
4. Else if the definition's `selectionPolicy` (strict `getString`) equals
   `IndexSelectionPolicy.TAG` (`"tag"`) → wrong (a tag-policy index is used
   only when a query names one of its tags).
5. Return the remembered `wrong`.

#### 2.2.3 The plan (`PropertyIndexPlan` constructor)

Constants: `COST_OVERHEAD = 2` (double), `MAX_COST = 100` (int).

Fields read from the definition:

- `unique` — strict `getBoolean("unique")`.
- `properties` — `SetUtils.toSet(definition.getNames("propertyNames"))`, a
  **`java.util.HashSet`** (`oak-commons/.../collections/SetUtils.toSet`); the
  strict `NAMES` read means a `STRING`/`STRINGS`/`NAME` `propertyNames` yields
  no properties and the definition is never selected
  ([`index-property-storage.md`](index-property-storage.md) §6).
- `pathFilter` — `PathFilter.from(definition.builder())`: `PathFilter.ALL`
  when neither `includedPaths` nor `excludedPaths` exists.
- `matchesAllTypes = !definition.hasProperty("declaringNodeTypes")`.
- `deprecated` — strict `getBoolean("deprecated")`; only logs on execute.
- `matchesNodeTypes = matchesAllTypes || any(getNames("declaringNodeTypes") ∈ filter.getSupertypes())`.
  `filter.getSupertypes()` is the selector type plus all its supertypes
  (`SelectorImpl` constructor: `nodeTypeInfo.getSuperTypes()` then
  `supertypes.add(nodeTypeName)`), and is **empty for `nt:base`**. So an index
  with `declaringNodeTypes` is never usable from `select * from [nt:base]`,
  and is usable from `[T]` exactly when one declared type is `T` or a
  supertype of `T`.
- `valuePattern = new ValuePattern(definition)` (strict reads; §4.1 and §6 of
  the storage document).

**Exceptions while planning.** These reads run for every definition that
passes `wrongIndex`, `type` and `:index`, so a definition Oak cannot plan
fails the whole query before any row:

- `PathFilter.from` throws `IllegalStateException`:
  `Invalid path in included paths list: <p>. Paths must be absolute.`
  (`excluded` likewise), or, when unification empties the includes,
  `No valid include provided. Includes [<a, b>], Excludes [<c>]`.
- `Pattern.compile(valuePattern)` throws its `PatternSyntaxException`.
- A `valueIncludedPrefixes`/`valueExcludedPrefixes` stored as a **single**
  non-`STRING` value reads as `singleton(null)`. Nothing fails until a value
  or a prefix reaches it, then `String.startsWith(null)` throws
  `NullPointerException: Cannot invoke "String.length()" because "prefix" is
  null` (probed in the image's JDK, Temurin 21.0.10+7). `matchesPrefix(null)`
  answers false before reaching it.

Then, only if `matchesNodeTypes && pathFilter.areAllDescendantsIncluded(filter.getPath())`:

`PathFilter.areAllDescendantsIncluded(path)`
(`oak-store-spi/.../spi/filter/PathFilter.java`): false if any excluded path
equals `path`, is an ancestor of it, **or is a descendant of it**; else true if
any included path equals `path` or is its ancestor; else false.
`filter.getPath()` is `"/"` with no path restriction (`FilterImpl.path`
default), so **an index with `includedPaths` other than `/`, or with any
`excludedPaths`, is unusable unless the query is path-restricted** to a
subtree wholly inside an include and disjoint from every exclude. The check
uses the path literally whatever the restriction kind (`EXACT`, `PARENT`,
`DIRECT_CHILDREN`, `ALL_CHILDREN`). `queryPaths` plays no part in the
property index.

For each `property` in `properties` (**HashSet iteration order**):

1. `restriction = filter.getPropertyRestriction(property)`. When a property
   has several restrictions, `FilterImpl.getPropertyRestriction` returns the
   first with the highest `PropertyRestriction.sortOrder()`: 10 when
   `first == last` (reference equality — i.e. `=`), 5 for a list (`IN`) or a
   range bound, 0 for neither bound and no list (`is not null`, `is null`,
   `<>`). Ties keep the first added.
2. If none, look for a **relative** restriction: every restriction in
   `filter.getPropertyRestrictions()` whose `propertyName.endsWith("/" +
   property)`; the **last** such one wins, with `depth =
   PathUtils.getDepth(relative.propertyName)` (`jcr:content/foo` → 2).
   `getPropertyRestrictions()` is `ArrayListValuedHashMap.values()`
   (`FilterImpl.propertyRestrictions`), i.e. property names in
   `java.util.HashMap` order, then each name's list in insertion order — so
   "last" is a function of Java hash order.
3. `restriction.isNullRestriction()` (`is null`: no bounds, no list, both
   `including` flags true) → skip this property ("covering indexes are not
   currently supported"). **`IS NULL` is never served.**
4. `depth != 1 && !matchesAllTypes` → skip (OAK-3589: a relative condition
   cannot be served by an index with `declaringNodeTypes`).
5. `values = ValuePatternUtil.getValues(restriction, new ValuePattern())`
   (match-all pattern):
   - `firstIncluding && lastIncluding && first != null && first.equals(last)`
     → `read(first)`: `first.getValue(Type.STRINGS)` into a `HashSet` (`=`;
     a multi-valued literal contributes every value);
   - else `list != null` → a `LinkedHashSet` of `read(v)` for every list value
     in list order (`IN`);
   - else **`null`** — meaning "every value in the index". This covers
     `is not null`, every range (`>`, `>=`, `<`, `<=`, and a two-sided range,
     whose bounds Oak 1.90.0's `FilterImpl` keeps as two restrictions; step 1
     chooses one), `LIKE`
     (`restrictProperty` sets `isLike = true; first = v` with
     `firstIncluding == false`), and `<>` (`isNot = true; not = v`).
6. Value-pattern admission:
   - `valuePattern.matchesAll()` → admitted;
   - `values == null` → `ValuePatternUtil.getLongestPrefix(filter, property)`
     must satisfy `valuePattern.matchesPrefix(prefix)`, else skip;
   - otherwise every value must satisfy `valuePattern.matches(v)`
     (`matchesAll(values)`), else skip.

   `getLongestPrefix`: over `filter.getPropertyRestrictions(property)`, a
   `LIKE` contributes its literal prefix (`getPrefixForLikeRestriction`: null
   when the pattern starts with `%` or `_`; else characters up to the first
   unescaped `%`/`_`, with `\` escaping the next character) and sets both
   `first` and `last` seen; any other restriction contributes `first` and/or
   `last` (an array value → return null). Unless both a lower and an upper
   bound were seen, null. Otherwise the longest common prefix of the
   collected strings, shortening the first one character at a time; empty →
   null. `matchesPrefix`: a regex `valuePattern` → **false** (never
   admitted); no includes/excludes → true; null/empty prefix → false;
   includes → `prefix.startsWith(inc)` for some include; excludes → false if
   `prefix.startsWith(exc) || exc.startsWith(prefix)` for some exclude, else
   true.
7. `values = PropertyIndexUtil.encode(values)` — the key derivation of
   [`index-property-storage.md`](index-property-storage.md) §4 (empty → `:`,
   truncate to 100 UTF-16 units, `URLEncoder.encode(…, UTF_8)`), into a **new
   `HashSet`**. `encode(null)` returns null.
8. `cost = strategies.isEmpty() ? MAX_COST : 0`, plus, for each strategy,
   `strategy.count(filter, root, definition, values, MAX_COST)` (N.3.3,
   N.4.2) — a `long` added to a `double`.
9. `unique && cost <= 1` → `cost = 0`.
10. `cost < bestCost` (strict) → remember `depth`, `values`, `cost`; if
    `bestCost == 0`, stop the property loop.

Finally `this.cost = COST_OVERHEAD + bestCost` (initial `bestCost` is
`+∞`, so a definition with no usable property costs `+∞` and is dropped),
`this.values = bestValues` (initially `emptySet()`), `this.depth = bestDepth`.

**What is served, summarised:**

| Condition | Served? | `values` |
| --- | --- | --- |
| `[p] = v` (also multi-valued literal) | yes | keys of `v` |
| `[p] in (a, b, …)` | yes | keys of the list |
| `[p] is not null` | yes, scan | `null` |
| `[p] > v`, `>=`, `<`, `<=`, ranges | yes, **full scan** of all keys | `null` |
| `[p] like 'x%'` | yes, **full scan** of all keys | `null` |
| `[p] <> v` | yes, full scan (the engine also adds `is not null`) | `null` |
| `[p] is null` | **no** | — |
| `[child/p] = v` | yes, via relative restriction, only without `declaringNodeTypes` | keys of `v` |
| `lower([p]) = v`, `name() = v`, `localname() = v` | no — the restriction names are `function*…` / `:localname` (`QueryConstants.FUNCTION_RESTRICTION_PREFIX`, `RESTRICTION_LOCAL_NAME`), which no `propertyNames` contains | — |
| `[jcr:path] = v` | no — `PropertyValueImpl.restrict` turns it into a `PathRestriction.EXACT`, not a property restriction | — |
| `jcr:score` | no — never a restriction | — |

The index returns a **superset**: it does not evaluate ranges, `LIKE`, `<>`,
or the path restriction (except the `ALL_CHILDREN` pruning of N.3.2); the
engine re-evaluates every condition on every row.

**Literal conversion.** The key looked up is the *restriction value's* string
form, `PropertyValue.getValue(Type.STRINGS)`, so `[p] = 1` looks up `1`,
`[p] = 1.0` looks up `1.0`, and a `DATE` literal looks up its canonical
string. Which type the engine gives a literal (and whether it converts it to
the property's declared type) is the query-engine document's matter; the
index sees only the `PropertyValue` it is handed. A multi-valued *indexed*
property has one key per value (storage §4), so `=` finds a node when any of
its values matches.

#### 2.2.4 Execution (`PropertyIndexPlan.execute`)

1. If `deprecated`, log a warning (no effect on results).
2. For each strategy, `s.query(filter, name, definition, values)`; chain the
   iterables (`IterableUtils.chainedIterable`).
3. `Cursors.newPathCursor(…, settings)` — a `PathCursor` with
   **`distinct = true`** (both `newPathCursor` and `newPathCursorDistinct`
   pass `true`): a `HashSet` of returned paths drops repeats, the first
   occurrence wins; before each `add`, `FilterIterators.checkMemoryLimit(known.size(), settings)`
   throws `UnsupportedOperationException("The query read more than <n> nodes in memory. …")`
   when the set already holds more than `limitInMemory` (default
   `QueryEngineSettings.DEFAULT_QUERY_LIMIT_IN_MEMORY` = 500000, overridable
   by the image's `QueryEngineSettingsService` configuration). Each path is
   made absolute: `isAbsolute(path) ? path : "/" + path`.
4. If `depth > 1`, wrap in `Cursors.newAncestorCursor(cursor, depth - 1, settings)`:
   drop paths with `PathUtils.getDepth(path) < depth - 1`, map each to
   `PathUtils.getAncestorPath(path, depth - 1)`, and dedup again (it is a
   `PathCursor` with `distinct = true`). Order: first occurrence of each
   ancestor in the inner order.

`PropertyIndex.query` asserts a plan exists
(`Validate.checkState(plan != null, "Property index is used even when no index is available for filter " + filter)`).

#### 2.2.5 Plan text (`PropertyIndex.getPlan`, `PropertyIndexPlan.toString`)

No plan → `property index not applicable`. Otherwise, exactly:

```
property <name>
    indexDefinition: /oak:index/<name>
    values: <values>
    estimatedCost: <cost>
```

each line ending in `\n`. `<values>`:

- `values == null` → `all values in the index (warning: may be slow)`;
- empty → `not applicable`;
- otherwise each **encoded key** (`%3A` etc., `:` for the empty value) passed
  through `SQL2Parser.escapeStringLiteral` (`'` + value with `'` doubled +
  `'`), joined with `, ` **in `HashSet` iteration order** of the encoded keys.

`<cost>` is Java `Double.toString(double)` (`StringBuilder.append(double)`):
`2.0`, `3.0`, `102.0`, `1.0E7` for ten million — froe's
`content::property::double_to_text` already reproduces it. The engine
embeds this text in `SelectorImpl.getPlan`:
`<selector> /* <index.getPlan(createFilter(true), root)> */`, with a fresh
filter, so the plan is recomputed for explain.

---

### 2.3 The mirror strategy at query time (`property/strategy/ContentMirrorStoreStrategy.java`)

#### 2.3.1 `query`

`query(filter, indexName, indexMeta, ":index", values)` returns a lazily
evaluated `Iterable`; each `iterator()` builds a `PathIterator(filter,
indexName, pathPrefix = "", prependPathPrefix = true)` and:

- `values == null`: `setPathContainsValue(true)` and enqueue **one** iterator
  over `index.getChildNodeEntries()` — the key nodes, in stored order;
- otherwise, **for each `p` in `values` (HashSet order)**, if
  `index.getChildNode(p).exists()`, enqueue a one-element iterator over
  `new MemoryChildNodeEntry("", keyNode)`.

`enqueue` is `nodeIterators.addLast(it)`.

#### 2.3.2 `PathIterator`: the exact traversal

State: `nodeIterators` (an `ArrayDeque`), `parentPath = ""`,
`currentPath = "/"`, `filterPath` = `filter.getPath()` if the path restriction
is `ALL_CHILDREN` (with `/` turned into `""`), else `""`;
`knownPaths` (a `HashSet`), `readCount`, `intermediateNodeReadCount`.

`fetchNextPossiblyDuplicate()`:

```
while nodeIterators not empty:
    it = nodeIterators.getLast()          // the LAST enqueued iterator
    if it.hasNext():
        (name, node) = it.next()
        if isHidden(name): continue       // name non-empty and starts with ':'
        currentPath = PathUtils.concat(parentPath, name)
        if filterPath != "":
            p = currentPath
            if pathContainsValue: p = relativize(firstElement(p), p)
            p = concat("/", p)            // pathPrefix is ""
            if p != filterPath && !isAncestor(p, filterPath) && !isAncestor(filterPath, p):
                continue                  // prune: do not descend
        nodeIterators.addLast(node.getChildNodeEntries().iterator())
        parentPath = currentPath
        if node.getBoolean("match"):      // strict BOOLEAN read
            readCount++; every TRAVERSING_WARN (10000) reads: checkReadLimit + warn
            return                        // currentPath is the hit
        else: intermediateNodeReadCount++
    else:
        nodeIterators.removeLast()
        parentPath = getParentPath(parentPath)
currentPath = null; closed = true
```

`fetchNext()` wraps it: when `pathContainsValue`, strip the first element
(the key) with `relativize`, and **skip any path already in `knownPaths`**
(first occurrence wins). `next()` returns `concat(pathPrefix, currentPath)` =
`currentPath` (no leading `/`; `PathCursor` adds it).

Consequences that decide result order:

1. **Within one key, the order is depth-first pre-order** over the mirror
   tree, children in raw `getChildNodeEntries()` order — the map record's
   hash order ([`record-layer.md`](record-layer.md) §7) — **not** sorted and
   **not** `:childOrder`. A node with `match` is returned before its own
   indexed descendants (it returns on reaching the node, its children
   iterator already pushed).
2. **Across keys of an `=`/`IN` lookup, keys are visited in reverse of the
   `values` HashSet's iteration order**: each key's one-element iterator was
   `addLast`ed, and `getLast()` always takes the most recently added one;
   only when a key's whole subtree and its one-element iterator are
   exhausted does the previous key start. Example: `values = {"a", "b"}`
   iterates `a`, `b` (`"a".hashCode() = 97`, `"b"` = 98, buckets 1 and 2 of
   16), so all `b` hits come before all `a` hits. A path matching both keys
   (multi-valued property) appears once, at its first occurrence
   (`PathCursor` dedup).
3. **Under `values == null`, keys are visited in stored order**, and the key
   level goes through the hidden-name check: **the key `:` — the empty
   string's key — is skipped**, so `is not null`, ranges, `LIKE` and `<>`
   served by a mirror index never return a node whose only indexed value is
   `""`. (An `=` lookup of `''` reaches it, because `getChildNode(":")` does
   not go through the check.) Below the key level, hidden content names are
   skipped too, as the editor never writes them (storage §6.3).
4. **`ALL_CHILDREN` pruning** keeps a mirror node whose content path is the
   filter path, an ancestor of it, or a descendant of it; so the node *at*
   the filter path and its ancestors may still be returned (the engine
   removes them). `EXACT`, `PARENT` and `DIRECT_CHILDREN` do not prune at
   all. The key-level node maps to `p = "/"`, always kept.
5. **A hit on the key node itself** (the indexed node is the root, inserted
   with no path elements) yields `currentPath = ""`, returned as `/`.
6. **The read limit.** At every 10000th hit,
   `FilterIterators.checkReadLimit(readCount, settings)` throws
   `RuntimeNodeTraversalException("The query read or traversed more than <n> nodes. To avoid affecting other tasks, processing was stopped.")`
   if `readCount > limitReads` (default
   `QueryEngineSettings.DEFAULT_QUERY_LIMIT_READS` = 100000). Because the
   check runs only at multiples of 10000, the default throws on reaching
   the **110000th** hit. `PathIterator.next()` fetches the following hit
   before it returns, so that hit is reached inside the `next()` that would
   return the 109999th: the iterator returns **109998** paths and then
   throws (fewer rows if `knownPaths` or the `PathCursor` dropped repeats
   among them). Intermediate (non-`match`) nodes do not count.

#### 2.3.3 `count` (the cost estimate)

`count(filter, root, indexMeta, ":index", values, max = 100)`:

**`values == null`:**

1. `entryCount` present (`indexMeta.getProperty("entryCount")`, converted
   with `getValue(Type.LONG)`) → `count = entryCount`; else
   `count = ApproximateCounter.getCountSync(index)` (storage §10/§11: `-1`
   when the `:index` node has no `:count_*` property).
2. If `count < 0`: `CountingNodeVisitor(max).visit(index)`;
   `count = getEstimatedCount()`; if `count >= max`, `count *= 10`.

**`values != null`:**

1. `size == 0` → **return 0** (no path scaling).
2. `entryCount` present: `count = entryCount`; if `count >= 0`:
   `keyCount = count / (10 * NodeCounterEditor.DEFAULT_RESOLUTION)` (=
   `count / 10000`, long division), replaced by the `keyCount` property's
   `getValue(LONG)` when present; `keyCount = max(1, keyCount)`;
   `count = (long) ((double) count / keyCount) + size`.
3. No `entryCount`: if `getCountSync(index) != -1`, for each `p` in `values`
   (HashSet order) whose key node exists: `a = getCountSync(keyNode)`;
   `a != -1` → `approxMax += a`; else if `approxMax > 0` → `approxMax += 10000`
   (a key without a counter adds nothing until one with a counter has been
   seen — order-dependent). If `approxMax > 0`, `count = approxMax`.
4. Still `count < 0` (including a negative `entryCount`): `count = 0`;
   `max = Math.max(10, max / size)` (int division); for each `p` (HashSet
   order), with `i` counting iterations so far: if `count > max && i > 3`,
   `count = count * size / i` (long arithmetic) and stop; else, if the key
   exists, `count += CountingNodeVisitor(max).visit(key).getEstimatedCount()`;
   `i++`.

**Path scaling (both branches, not after the `size == 0` return):** if
`filter != null` and the path restriction is `ALL_CHILDREN`:
`total = NodeCounter.getEstimatedNodeCount(root, "/", true)`; if `total != -1`,
`sub = NodeCounter.getEstimatedNodeCount(root, filter.getPath(), true)`; if
`sub != -1`:

```java
long countScaledDown = (long) ((double) count / totalNodesCount * filterPathCount);
long mostNodesFromThisSubtree = (long) (filterPathCount * 0.8);
count = Math.min(count, mostNodesFromThisSubtree);
count = Math.max(count, countScaledDown);
```

Java semantics matter: the division is in `double`, left to right; `(long)`
truncates toward zero, maps NaN to 0 and saturates. A filter path that does
not exist gives `sub = 0` and so `count = 0` (cost 2.0). `getEstimatedNodeCount`
is storage §10 with `max = true`, i.e. `getCombinedCount + 100`, the summed
counter data `+ 100`, `2000` when the sum is zero, `-1` when
`/oak:index/counter` or its data node is missing — in which case no scaling
happens.

**`CountingNodeVisitor(maxCount)`** — recursive, pre-order, children in
stored order, **no hidden-name check** (the `:` key and any hidden child are
counted):

```
visit(state):
    if state.hasProperty("match"): count++; depthTotal += depth
    if count < maxCount:
        depth++
        for child in state.getChildNodeEntries():
            if count >= maxCount: break
            visit(child)
        depth--
```

`depth` starts at 0 on the visited node (`:index` itself, or the key node).
`getEstimatedCount()`: `count` if `count < maxCount`; else
`averageDepth = (double) (int) (depthTotal / count)` (long division, then int),
`estimatedNodes = (long) (count * Math.pow(1.1, averageDepth))`, clamped to
`Integer.MAX_VALUE`, and `max(count, (int) estimatedNodes)`.

`Math.pow` is specified only to within 1 ulp (HotSpot uses an intrinsic), so
`(long)(count * Math.pow(1.1, k))` can in principle differ from a correctly
rounded `pow` when the product lands within an ulp of an integer. froe
should compute `pow(1.1, k)` for the small integer `k` that occur and pin
the products against the image's JVM (§8.1 #11).

**Pinned.** A probe of the image's JVM for every `int` `k` from 0 to 7500
(`crates/froe/tests/fixtures/clean-room/q13-math-pow/`) shows
`Math.pow(1.1, k)` is the correctly rounded power of the double `1.1` for
every `k` except 317, 630 and 5308, where it is one unit in the last place
off, and `Infinity` from 7448 on. (`StrictMath.pow` differs from it at 705
of those exponents, so the two must not be confused.) froe rounds the exact
power and substitutes the three probed values
(`query::indexes::property::counting::math_pow_1_1`).

---

### 2.4 The unique strategy at query time (`property/strategy/UniqueEntryStoreStrategy.java`)

#### 2.4.1 `query`

`query0` over `indexMeta.getChildNode(":index")`:

- `values == null`: iterate **every** key child in stored order — **no hidden
  check**, so unlike the mirror the `:` key *is* returned — producing each
  key node's `entry` property: its single value, or, for a key in the
  duplicate state (storage §3), the values joined with `", "` (a path that
  does not exist; the engine's later node read finds nothing and drops it).
- otherwise: an `ArrayList` built by iterating `values` in **HashSet order
  (forward, not reversed)**, one path per existing key.

No path pruning of any kind; the engine filters.

#### 2.4.2 `count`

`count(filter, …)` ignores `filter` — **no path scaling**:

- `values == null`: `entryCount` present → `count = entryCount`, returned if
  `>= 0`; if `count == 0` (only possible when `entryCount` is absent) and
  `getCountSync(index) != -1` → return it; otherwise
  `count = (1 + index.getChildNodeCount(max)) * 10`. (A negative
  `entryCount` skips the approximate counter.)
- one value: the key's `entry` property `count()` (1 normally), or 0 if the
  key is absent;
- several values: `values.size()`.

With `unique`, `PropertyIndexPlan` then maps any `cost <= 1` to 0, so a hit
or a miss on one key both cost **2.0** and end the definition loop.

---

### 2.5 `NodeTypeIndex` (`nodetype/NodeTypeIndex.java`, `NodeTypeIndexLookup.java`, `property/PropertyIndexLookup.java`)

The node-type index is not a separate structure: it answers a selector type
by looking up the property index(es) over `jcr:primaryType` and
`jcr:mixinTypes` — normally `/oak:index/nodetype`
([`index-property-storage.md`](index-property-storage.md) §1).

#### 2.5.1 `getCost`

`+∞` when: a full-text constraint; a native constraint;
`filter.matchesAllTypes()` (the selector is `nt:base`); `wrongIndex(filter)`;
or `!lookup.isIndexed(filter.getPath(), filter)`. Otherwise
`lookup.getCost(filter)`.

`wrongIndex`: an `:indexName` restriction with non-null `first` → wrong
unless its value is exactly **`"nodetype"`** (lower-case — not the
`"nodeType"` that `getIndexName()` returns); else any `:indexTag` restriction
with non-null `first` → wrong (tags unsupported). `useIfExists`,
`selectionPolicy` and `tags` on the definition are **not** consulted.

`NodeTypeIndexLookup.isIndexed(path, f)`: true if
`PropertyIndexLookup.isIndexed("jcr:primaryType", path, f) &&
isIndexed("jcr:mixinTypes", path, f)`; else strip a leading `/`, and if a
further `/` exists, recurse into the first element's child with the rest.
`PropertyIndexLookup.isIndexed(prop, path, f)`: for `/`,
`getIndexNode(root, prop, f) != null`; otherwise walk the path's elements,
returning true as soon as `getIndexNode(node, …)` finds a definition at the
current node (the root first), then descending — so the node *at* `path` is
never itself checked.

`getCost(filter)` is evaluated **at the root only**:

```
PropertyIndexLookup(root).getCost(filter, "jcr:primaryType", newName(filter.getPrimaryTypes()))
+ PropertyIndexLookup(root).getCost(filter, "jcr:mixinTypes",  newName(filter.getMixinTypes()))
```

`PropertyIndexLookup.getCost(filter, prop, value)`:
`indexMeta = getIndexNode(root, prop, filter)`; null → `+∞`; else
`COST_OVERHEAD (2) + Σ strategy.count(filter, root, indexMeta, encode(value, new ValuePattern(indexMeta)), MAX_COST (100))`.
So the node-type cost is `2 + c_primary + 2 + c_mixin`, never below 4 despite
`getMinimumCost() = 2.05`. With no mixin subtypes (`[nt:unstructured]`),
`encode` yields an empty set, `count` returns 0, and the mixin half
contributes exactly 2.0. `ALL_CHILDREN` scaling (N.3.3) applies to each half
separately.

`filter.getPrimaryTypes()` = all primary subtypes of the selector type plus
the type itself if it is a primary type; `getMixinTypes()` = all mixin
subtypes plus the type itself if it is a mixin (`SelectorImpl` constructor,
from `rep:primarySubtypes` / `rep:mixinSubtypes` of the type's node under
`/jcr:system/jcr:nodeTypes`, `NodeStateNodeTypeInfoProvider`). Both are
`HashSet`s (`SetUtils.toSet`, then `add`). `newName(Iterable)`
(`PropertyValues.newName`) wraps them as a `NAMES` value; `encode` reads them
through the definition's value pattern into a `HashSet` and URL-encodes into
another (`nt:file` → `nt%3Afile`).

`getIndexNode(node, prop, filter)` — iterates `node/oak:index` children in
stored order; considers a child only if `type` is a single-valued property
whose `getValue(STRING)` (converting) is `"property"`, its `propertyNames`
(read with `getNames` — **converting with a warning**, storage §6) contains
`prop`, and its `:index` exists. Then, with `supertypes =
filter.getSupertypes()` (null when `matchesAllTypes`):

- a candidate **with** `declaringNodeTypes` is returned **immediately** if any
  declared type is in `supertypes` (and is never a fallback);
- a candidate **without** it is returned immediately when `supertypes == null`,
  and otherwise becomes the fallback if none has been recorded yet.

The result is the first type-matching candidate, else the first
type-agnostic one. `useIfExists`, `tags`, `selectionPolicy`, the path filter
and `unique` are **not** checked (`unique` only chooses the strategy).
`type = disabled` on `/oak:index/nodetype` makes the lookup return null, and
the node-type index declines.

#### 2.5.2 `query`

`Cursors.newPathCursorDistinct(lookup.query(filter), limits)` where
`lookup.query` chains `PropertyIndexLookup.query(filter, "jcr:primaryType", newName(primaryTypes))`
then the same for `jcr:mixinTypes`. Each runs the definition's strategy with
`encode(value, pattern)` as `values`, so the order is:

- all primary-type hits, keys in **reverse HashSet order** of the encoded
  type names (N.3.2 consequence 2), each key depth-first in stored order;
- then all mixin-type hits, likewise;
- each path once (first occurrence) by the `PathCursor`'s dedup.

A selector type with no subtypes yields exactly one key.
`IllegalStateException("NodeType index is used even when no index is available for filter " + filter)`
if called without a usable index.

#### 2.5.3 Plan text (`NodeTypeIndex.getPlan`)

```
nodeType
    path: <filter.getPath()>
    primaryTypes: <filter.getPrimaryTypes()>
    mixinTypes: <filter.getMixinTypes()>
```

each line ending in `\n`; the sets print with `AbstractCollection.toString`:
`[` + elements joined by `, ` in **HashSet iteration order of the
un-encoded names** + `]` (`[]` when empty). No cost is printed.

---

### 2.6 `ReferenceIndex` (`reference/ReferenceIndex.java`)

#### 2.6.1 `getCost`

`+∞` for full-text or native constraints. Otherwise **1.0** if any property
restriction (in `getPropertyRestrictions()` order) satisfies
`isEqualityRestrictionOnType(pr, REFERENCE)` or `(pr, WEAKREFERENCE)`:
`pr.propertyType == type && pr.first != null && pr.first == pr.last`
(reference identity, i.e. built by `=`). Such restrictions come from
`PROPERTY([name], 'Reference') = $id` / `'WeakReference'` (SQL-2's
`PropertyValueImpl` with a type passes `propertyType` into
`restrictProperty`); `name` may be `*`. Else `+∞`.

**Nothing about the definition is checked**: not its existence, `type`,
`disabled`, `useIfExists`, tags, `option(index name …)`. The cost is 1.0
even when `/oak:index/reference` does not exist.

#### 2.6.2 `query`

The **first** qualifying restriction in `getPropertyRestrictions()` order
(HashMap order of property names; `REFERENCE` is tested before
`WEAKREFERENCE` for each restriction) decides: `uuid = pr.first.getValue(STRING)`,
`name = pr.propertyName`, storage child `:references` or `:weakreferences`.
`lookup`:

1. `indexRoot = /oak:index/reference` (fixed name). Absent → an **empty
   cursor** (so a deleted reference index makes `getReferences()`-style
   queries return nothing, rather than falling back).
2. For the one mirror strategy over that child, `s.query(filter,
   "<child>(<uuid>)", indexRoot, Set.of(uuid))` — the key is the **raw,
   unencoded** identifier (storage §8.1). Order: depth-first within that key
   (N.3.2), with `ALL_CHILDREN` pruning applied to the **property** paths.
3. If `name != "*"`: keep only paths whose last element (`PathUtils.getName`)
   equals `name`.
4. Map each property path to its parent (`getParentPath`).
5. `newPathCursor` — absolute-ised and **deduplicated**: a node holding two
   referencing properties appears once, at its first occurrence. A
   reference property on the root node maps to `""` and becomes `/`.

No qualifying restriction at execute → empty cursor.

#### 2.6.3 Plan text (`ReferenceIndex.getPlan`)

`reference\n`, then, for the first restriction (in `getPropertyRestrictions()`
order) whose `propertyType` is `REFERENCE` or `WEAKREFERENCE` — **regardless
of operator** —
`    on: property([<name>], 'Reference') = <escapeStringLiteral(first)>` (or
`'WeakReference'`), then `\n`. With no such restriction the text is
`reference\n\n`.

---

### 2.7 Counter-based estimates used by these indexes

The property family consults the counter index only through
`NodeCounter.getEstimatedNodeCount(root, path, max = true)` in the mirror
strategy's `ALL_CHILDREN` scaling (N.3.3), and through `ApproximateCounter.getCountSync`
on `:index` and key nodes. Both are storage §10–§11; the default
(`USE_OLD_COUNTER` false) path is the one the image runs. The `:count_*`
properties are random at write time but **fixed in a given store**, so froe
reading the same store computes the same costs; the randomness matters only
when comparing two *rebuilt* stores (storage §11).

The same `getEstimatedNodeCount` feeds `TraversingIndex`'s cost
(`query/index/TraversingIndex.java`) and `QueryImpl`'s path-restriction
scaling; those belong to the query-engine document.

`NodeCounter.getCombinedCountIfAvailable` reads `:cnt` and then `:count`
with `getValue(Type.LONG)`, which **throws** for a value that does not
convert; every caller propagates it, so the `EXPLAIN` and the query fail
at execute (plan 0013 follow-up, `crates/froe/tests/fixtures/query-exact/`
`counter/*`). In the image: a multi-valued count, even of one or no
values: `IllegalStateException` (null message); `STRING` `abc`, `" 5"` or
`""`, `NAME`, `BOOLEAN`: `NumberFormatException: For input string: "…"`
(through JCR: `InvalidQueryException` wrapping it); `STRING` `12` → 12;
`DOUBLE` 2.7 → 2, `DECIMAL` 3.9 → 3, a `DATE` → its milliseconds; an
unparsable `DATE`: the `Conversions$5.toCalendar()` `NullPointerException`;
a `BINARY` inline → `Long.parseLong` of its UTF-8 text (`7` → 7, `zé` →
`NumberFormatException`); a `BINARY` in an external blob store →
`IllegalStateException: String is too long: N; possibly trying to read a
BLOB using getString; can not convert BLOB to String`, `N` being
`readString`'s length decoded from the blob-id record's first eight bytes.
The target node's own count is read before the counter's, the mirror reads
`/` before the filter path, and `QueryImpl.scaleEntryCount` the filter path
before `/`. froe: `query::indexes::property::counting::estimated_node_count`;
`index::counter::estimated_node_count` is the inventory's lossy report.

Definition properties are read the same way (`SegmentPropertyState`): the
node-type lookup's `type` (`getValue(Type.STRING)`), `propertyNames` and
`declaringNodeTypes` (`getNames`, falling back to `getValue(Type.STRINGS)`)
and the property index's `tags` (`getValue(Type.STRINGS)`) read a `BINARY`
value as its UTF-8 text inline and throw the `String is too long`
`IllegalStateException` for an external one; the property index's own
`getString("type")` is null for a `BINARY`, so that definition is skipped
(`binary/*`).

**Cost values the engine compares, for reference:** reference `1.0`; a
unique hit or miss `2.0`; a mirror `=` with `entryCount` absent and no
approximate counters, `2.0 + Σ matches under the key` (capped by the
`CountingNodeVisitor` estimate when ≥ 100); node-type `≥ 4.0`.

---

### 2.8 Things froe cannot know, or must emulate rather than compute

- **Java hash-collection order is load-bearing**, not incidental: the
  `properties` loop (tie-breaking between properties of one definition), the
  `values` set (result order of `=`/`IN`/node-type lookups — reversed for the
  mirror, forward for unique — and the plan text), `FilterImpl`'s
  `ArrayListValuedHashMap` (relative-restriction choice, reference
  restriction choice), and `getPrimaryTypes()`/`getMixinTypes()` in the
  node-type plan text. All are `java.util.HashSet`/`HashMap` with `String`
  keys built from `new HashSet<>()` (default capacity) by known insertion
  sequences, so they are reproducible by replay — froe has
  `crates/froe/src/java_hash.rs` (`JavaHashMap`/`JavaHashSet`, JDK 21) for
  exactly this. The insertion sequence must be replayed too, e.g. `encode`
  iterates the *source* set when filling the result set, which matters only
  within a bucket.
- **Raw child order** of `/oak:index`, `:index` and every mirror node is the
  map record's order; froe's `NodeState::child_node_entries` must be that
  order (not `children_in_tree_order`, not sorted).
- **Query limits** (`limitReads`, `limitInMemory`) come from the image's
  `QueryEngineSettingsService` OSGi configuration; the defaults above apply
  only if the image does not override them — the query-engine document
  should pin the image's values.
- `Math.pow` within 1 ulp (N.3.3) — pin by test.
- Nothing in this section depends on wall-clock, randomness at read time, or
  JVM state beyond the above.

---

---

## 3. The Lucene property index: planning, query construction, execution

Java sources: `oak-lucene/.../lucene/` = `oak-lucene/src/main/java/org/apache/jackrabbit/oak/plugins/index/lucene/`, `oak-search/.../` = `oak-search/src/main/java/org/apache/jackrabbit/oak/plugins/index/search/`, `oak-core/.../query/` = `oak-core/src/main/java/org/apache/jackrabbit/oak/query/`; all at `jackrabbit-oak-1.90.0`.

### 3.1 Discovery: which definitions are planned

`LuceneIndexProvider.getQueryIndexes` (`oak-lucene/.../lucene/LuceneIndexProvider.java`)
returns two query indexes, in this order:
`List.of(new AggregateIndex(newLuceneIndex()), newLucenePropertyIndex())`.

* `LucenePropertyIndex` (`getIndexName()` = `"lucene-property"`) plans every
  definition whose version is at least V2 (§3.2, gate 3).
* `LuceneIndex` (`getIndexName()` = `"lucene"`), wrapped in oak-core's
  `AggregateIndex`, is the compatVersion 1 query path (§3.9).

`FulltextIndex.getPlans` (`oak-search/.../spi/query/FulltextIndex.java`):

1. `new IndexLookup(rootState, getIndexDefinitionPredicate()).collectIndexNodePaths(filter)`
   (`oak-search/.../search/IndexLookup.java`). The predicate is
   `LuceneIndexLookupUtil.LUCENE_INDEX_DEFINITION_PREDICATE`:
   `TYPE_LUCENE.equals(state.getString(TYPE_PROPERTY_NAME))` — `type = "lucene"`
   as a **single string** (`getString`; a `disabled` type, or a multi-valued
   `type`, is not found). Definitions are collected from `/oak:index` and then
   from `<ancestor>/oak:index` of every ancestor of `filter.getPath()` down to
   and including the path itself (`collectIndexNodePaths(Filter, true)`:
   `PathUtils.elements(filter.getPath())`, appending each element). The
   collection is a `java.util.HashSet<String>` of definition paths
   (`createIndexNodePath` = `PathUtils.concat(parentPath, "oak:index", name)`).
2. Only when `tracker.getMountInfoProvider().hasNonDefaultMounts()`
   (`LucenePropertyIndex.filterReplacedIndexes`) are replaced versions
   filtered (`IndexName.filterReplacedIndexes`). The stock image has no
   non-default mounts, so **all** matching definitions — including several
   versions `foo-1`, `foo-2-custom-1` of one index — are planned and compete on
   cost. (The mounts-only filter is out of scope for froe.)
3. For each path in **HashSet iteration order**: `acquireIndexNode(path)`;
   a null node (§3.1.1) contributes no plan; otherwise
   `getPlanner(...).getPlan()`; a non-null plan is appended. Any exception from
   planning is logged and that index contributes no plan.

The order of the returned list only matters for equal-cost ties, which the
query engine breaks by plan name (`QueryImpl.getBestSelectorExecutionPlan`:
`c < bestCost || (c == bestCost && bestPlan != null && p.getPlanName().compareTo(bestPlan.getPlanName()) < 0)`),
so froe may iterate definition paths in any order **provided** it applies the
same tie rule; the plan name is the definition path (`setPlanName(indexPath)`).
The tie rule compares Java `String.compareTo` (UTF-16 code units).

#### 3.1.1 When an index node exists

`LucenePropertyIndex.acquireIndexNode(String)`: with the default
`oak.lucene.nonLazyIndex = true` (`NON_LAZY`) it is
`tracker.acquireIndexNode(indexPath)` (`IndexTracker.acquireIndexNode`), which:

* returns null for a path marked bad (`badIndexTracker.isIgnoredBadIndex`) —
  runtime state froe cannot know; a freshly started JVM has none;
* opens `LuceneIndexNodeManager.open(path, root, node, readerFactory, nrtFactory)`
  only when `isLuceneIndexNode(node)`; any `Throwable` marks the index bad and
  yields null.

`LuceneIndexNodeManager.open` builds
`new LuceneIndexDefinition(root, defnNodeState, indexPath)` — whose constructor
reads `IndexDefinition.getIndexDefinitionState(defn)`, i.e. the stored
`:index-definition` snapshot when present (see
[`index-definitions.md`](index-definitions.md) §6.2); a state without
`indexRules` (the old format) has its rules synthesized in memory by
`createIndexRules(defn)` and read as stored ones, the state unchanged; the
rule and property order follows `Set.copyOf`, salted per JVM, which froe
takes at salt 0 as the synchronous editor does — then
`readerFactory.createReaders(...)`. With no non-default mounts
(`DefaultIndexReaderFactory.createReaders`) that is **at most one** reader, over
the `:data` directory (and `:suggest-data` for the suggester). It returns a
manager only if `!readers.isEmpty() || (nrtIndex != null && !hasAsyncIndexerRun(...))`;
otherwise null — so a definition whose `:data` has never been written (async
lane not yet run) has no index node and **no plan**.

The searcher (`LuceneIndexNodeManager.createReader`): one primary reader and no
NRT readers → that `DirectoryReader` itself; otherwise a
`new MultiReader(readerArr, false)` over primary readers followed by NRT
readers (`IterableUtils.chainedIterable(readers, nrtReaders)`). The searcher is
`new IndexSearcher(reader)` with Lucene's default similarity — Oak never calls
`setSimilarity` in oak-lucene. `LuceneIndexStatistics` is computed once per
searcher from `searcher.getIndexReader()` (`SearcherHolder` constructor).

**What froe reads.** NRT readers hold documents written by a running JVM's
hybrid (`async = [async, nrt|sync]`) indexing and never persisted; a JVM
restarted on the same store starts with empty NRT indexes. froe reproduces the
restarted-JVM view: one `DirectoryReader` over the persisted `:data` of the
head state (§3.10 lists this as an unknowable).

### 3.2 `FulltextIndexPlanner.getPlan`: eligibility gates

`FulltextIndexPlanner` (`oak-search/.../spi/query/FulltextIndexPlanner.java`).
`getPlan` returns null when `definition == null`; otherwise
`getPlanBuilder()`; then, if `definition.isTestMode()` (`testMode` property,
default false) a null builder throws `IllegalStateException` (unless
`notSupportedFeature()`) — which `FulltextIndex.getPlans` catches and logs,
so the definition contributes no plan either way — and a non-null builder
is overridden to
`estimatedEntryCount 1, costPerExecution 1e-3, costPerEntry 1e-3`.

`getPlanBuilder` gates, in order — the first failing one returns null:

1. **`wrongIndex()`** — true if `!definition.isEnabled()` (`useIfExists`: an
   invalid path, a missing node, or for a final `@name` element the absence of
   that property); else, with an `option(index name X)` restriction
   (`IndexConstants.INDEX_NAME_OPTION`, property `:indexName`): matches iff
   `PathUtils.getName(definition.getIndexName())` (the definition path's last
   element) equals X; with `option(index tag T)` (`:indexTag`): matches iff the
   definition's `tags` contain T (no tags → wrong); with neither tag option
   and `selectionPolicy = "tag"` → wrong. An index-name option that does not
   match still lets a matching tag option decide (the tag branch runs after).
2. **Strict path restriction** — `filter.getQueryLimits().getStrictPathRestriction()`
   is `"ENABLE"` and `!isPlanWithValidPathFilter()`
   (`definition.getPathFilter().areAllDescendantsIncluded(filter.getPath())`).
   The default (`QueryEngineSettings.strictPathRestriction = DISABLE`) skips this.
   `"WARN"` only sets `logWarningForPathFilterMismatch` on the plan.
3. **Version** — `!definition.getVersion().isAtLeast(IndexFormatVersion.V2)`.
4. **Full-text support** — the filter has a full-text constraint
   (`filter.getFullTextConstraint() != null`) and `!definition.isFullTextEnabled()`.
5. **Rule** — `getApplicableRule()` is null:
   * `filter.matchesAllTypes()` → `definition.getApplicableIndexingRule("nt:base")`;
   * else iterate `definition.getDefinedRules()` (rule order, see
     [`lucene-oak-documents.md`](lucene-oak-documents.md) §2.1): the first rule
     whose node type is in `filter.getSupertypes()` and for which
     `getApplicableIndexingRule(ruleType)` is non-null (or null but the rule's
     type equals `filter.getNodeType()`) is returned; **a rule for `nt:base`
     met before any match is returned immediately** (mixin queries).
6. `ft != null && !indexingRule.isFulltextEnabled()`.
7. **`checkForQueryPaths()`** — `queryPaths` (multi-valued, optional): absent →
   pass; else pass iff some entry equals `filter.getPath()` or is an ancestor
   of it (`PathUtils.isAncestor`).

After the gates, `result = new PlanResult(indexPath, definition, indexingRule)`.

8. **Native function short-cut.** `definition.hasFunctionDefined()` —
   `funcName = "native*" + (functionName property, or "lucene" when the
   definition is full-text enabled and has none: `LuceneIndexDefinition.getDefaultFunctionName`)`
   — and the filter has a restriction on that name (`native('lucene', '...')`
   becomes a restriction on `native*lucene`) → `getNativeFunctionPlanBuilder`:
   for `suggest?term=` it requires `isSuggestEnabled()` and
   `indexingRule.getBaseNodeType().equals(filter.getNodeType())` and disables
   unique paths; likewise `spellcheck?term=` with `isSpellcheckEnabled()`;
   anything else (including `mlt?`) is accepted. The plan is `defaultPlan()`
   with `estimatedEntryCount 1`. Nothing else below applies. The query text
   is `filter.getPropertyRestriction(funcName).first.getValue(STRING)`: a
   restriction without `first` (the "is not null" one
   `restrictProperty(funcName, NOT_EQUAL, null)` leaves while a join's other
   selector is unprepared) throws a `NullPointerException`, and an array an
   `IllegalStateException`; `getPlans` catches and logs both, so that
   definition gives no plan and no text reaches the caller.

### 3.3 `getPlanBuilder`: what the plan can evaluate

#### 3.3.1 Property restrictions

`indexedProps` (a list) starts with every function restriction
(`indexingRule.getFunctionRestrictions()` × `filter.getPropertyRestrictions()`
where `pr.propertyName.equals(pd.function)`), registering
`result.propDefns.put(f, pd)`.

Then, **only if `indexingRule.propertyIndexEnabled`**, for each
`PropertyRestriction pr` in `filter.getPropertyRestrictions()`:

* skip `:localname` (`QueryConstants.RESTRICTION_LOCAL_NAME`) and names
  starting with `function*` (`FUNCTION_RESTRICTION_PREFIX`);
* `rep:facet` (`QueryConstants.REP_FACET`): `parseFacetField(value)` (strip
  `rep:facet(` and `)`); the rule's `getConfig(facetProp)` must exist and have
  `facet = true`, **else the whole index opts out** (return null); the facet
  property is collected into `facetFields`. Processing of the restriction
  continues below (a `rep:facet` property definition is normally absent, so it
  is then ignored);
* `pd = indexingRule.getConfig(pr.propertyName)` (exact name, then name
  patterns in order — `IndexingRule.getConfig`);
* if `pd == null` and the rule is the `nt:base` rule: `getSimpleProperty` —
  for a relative name `a/b/p` (not starting `../` or `./`) take
  `getConfig("p")`; such a match is a *relative* match;
* if `pd != null && pd.propertyIndexEnabled()`:
  * `pr.isNullRestriction() && !pd.nullCheckEnabled` → skip;
  * `!matchesValuePattern(pr, pd)` → skip — for a definition with a
    `valuePattern` that does not match everything: `ValuePatternUtil.getAllValues(pr)`
    (null for non-equality conditions) → for null, the longest LIKE/range
    prefix (`ValuePatternUtil.getLongestPrefix(filter, name)`) must satisfy
    `valuePattern.matchesPrefix`; otherwise all values must match
    (froe's `index/value_pattern.rs` is this class);
  * non-relative and `pd.weight != 0` → `indexedProps.add(name)`;
  * relative → `relativePropDefns.put(name, pd)`, else
    `result.propDefns.put(name, pd)` (**including** weight-0 definitions).

#### 3.3.2 Capability flags

* `canEvalNodeTypeRestrictions(rule)`: false if `filter.matchesAllTypes()`;
  else `rule.indexesAllNodesOfMatchingType() && !rule.isBasedOnNtBase()`.
  `indexesAllNodesOfMatchingType` (`IndexingRule.areAlMatchingNodeByTypeIndexed`)
  is true for a pure node-type index (`nodeTypeIndex`), for
  `nodeFullTextIndexed`, for any non-relative `nullCheckEnabled` property, or
  if `getConfig("jcr:primaryType") != null`.
* `canEvalPathRestrictions(rule)`: false for `NO_RESTRICTION` and for
  `ALL_CHILDREN` of `/`; else `definition.evaluatePathRestrictions() && rule.indexesAllNodesOfMatchingType()`.
* `canEvalAllFullText(rule, ft)`: false when `ft == null`. Otherwise visit
  every `FullTextContains`/`FullTextTerm` property name `p`:
  * null → relPath `""`; `../x` or `./x` → relative-parent (fatal);
  * depth > 1 → relPath = parent; if `p` ends with `/*` it is a node path
    (`isNodePath`) and is "non-indexed" unless `rule.isAggregated(parent)`;
    otherwise property path `p`;
  * depth 1 → property path `p`, relPath `""`;
  * a property path is non-indexed if `rule.getConfig(propertyPath)` is null or
    not `analyzed`;
  * `p` null, `.` or `*` is node-scoped and requires `rule.isNodeFullTextIndexed()`.
  Relative parents → false. With non-indexed paths: more than one distinct
  relPath → false; else `result.setParentPath(thatRelPath)` and the `nt:base`
  rule (`definition.getApplicableIndexingRule("nt:base")`, must exist) must
  index each non-indexed path's last element as analyzed (or, for a node
  path, be node-full-text indexed). Without non-indexed paths →
  `setParentPath("")`.
  `PlanResult.setParentPath(rel)`: `parentPathSegment = "/" + rel`; for `""`
  it enables non-full-text constraints; otherwise `relativize = true`,
  `parentDepth = getDepth(rel)`.
* `canEvalNodeNameRestriction(rule)`: a `:localname` restriction exists and
  `rule.isNodeNameIndexed()`.

`ft != null && !canEvalAllFullText` → null.

If `indexedProps` is empty, `relativePropDefns` is not, and full text cannot be
evaluated: `planForRelativeProperties` groups the relative names by parent
path (a commons-collections `ArrayListValuedHashMap` iterated in `HashMap`
order of `relativePropDefns`), picks the parent with the most properties (the
first to reach the maximum count in that iteration wins a tie — this is the
one Java-hash-order dependency in planning), calls `setParentPath(parent)`,
and registers those names with `relPropMapping[name] = lastElement`.

#### 3.3.3 Sort order

`createSortOrder(rule)` keeps, in query order, each `OrderEntry o` with
`rule.getConfig(o.name)` `ordered` and a non-null, non-array
`o.getPropertyType()` (registering the definition in `sortedProperties`), and
the native `jcr:score DESC` entry (`IndexDefinition.NATIVE_SORT_ORDER`) for any
`jcr:score` entry (whatever its direction), plus ordered function definitions
matching the entry. Partially supported orders are returned partially.
`canSort` = the list is non-empty and is not exactly `[jcr:score]`.

#### 3.3.4 Plan or no plan

A plan is built iff any of: `indexedProps` non-empty, `canSort`, `ft != null`,
path restrictions evaluable, node-type restrictions evaluable, node-name
restriction evaluable. Otherwise null (there is no plan for a pure
`IS NOT NULL` on a non-indexed property, nor for a filter with only a
restriction whose definition has weight 0).

Then:

* `costPerEntryFactor = 1 + sortOrder.size()`;
* `defaultPlan()` — null when `indexNode.getIndexStatistics() == null`;
  otherwise a builder with `costPerExecution = definition.getCostPerExecution()`
  (property `costPerExecution`, default `1.0`),
  `costPerEntry = definition.getCostPerEntry()` (property `costPerEntry`,
  default `1.0` for V2, `1.5` for V1 — `LuceneIndexDefinition.getDefaultCostPerEntry`),
  `fulltextIndex = definition.isFullTextEnabled()`, `includesNodeData = false`,
  the filter, `pathPrefix = getPathPrefix()` (the definition path's ancestor two
  levels up, `""` for `/oak:index/x`), `supportsPathRestriction =
  definition.evaluatePathRestrictions()`, `delayed = true`, `deprecated`, the
  `PlanResult` attribute, `estimatedEntryCount = estimatedEntryCount()` and
  `planName = indexPath`;
* `queryFilterRegex` (else `valueRegex`) only adds `WARN` messages;
* sort order (if non-empty), facet fields attribute;
* `ft == null` → `result.enableNonFullTextConstraints()`;
  node-type and node-name flags;
* **entry count** (`useActualEntryCount`, system property
  `oak.fulltext.useActualEntryCount`, default true): if no `entryCount`
  property is defined, `getMaxPossibleNumDocs(result.propDefns, filter)` (when
  ≥ 0) replaces the estimate (§3.4);
* if the sort order is empty and `ft == null`: `planForSyncIndexes` (§3.6.3);
  a unique sync property found → `estimatedEntryCount = 1`;
* finally `costPerEntry = definition.getCostPerEntry() / costPerEntryFactor`
  (Java `double` division).

### 3.4 Cost: entry-count estimate, bit-exactly

`estimatedEntryCount()` (default plan): with `useActualEntryCount` true:
`entryCount` property if defined, else `getNumDocs()` =
`indexStatistics.numDocs()` (`IndexReader.numDocs()` = `maxDoc − deletedDocs`
summed over leaves). (The compat branch for the property set to false uses
`getFulltextEntryCount` / `min(entryCount, numDocs)`; out of scope.)

`getMaxPossibleNumDocs(propDefns, filter)` — `int` arithmetic, iterating
`result.propDefns` (a `HashMap`; the result is order-independent because every
branch only lowers a running minimum):

```
minNumDocs = statistics.numDocs()
for (key, pd) in propDefns:
    if relPropMapping has key: key = getName(key)
    pr = filter.getPropertyRestriction(key)      # the "best" restriction, see below
    fieldName = key
    if improvedIsNullCost && pr != null && pr.isNullRestriction(): fieldName = ":nullProps"
    docCnt = statistics.getDocCountFor(fieldName)
    if docCnt == -1: continue
    weight = pd.weight
    if pr != null:
        if pr.isNotNullRestriction(): weight = 1
        elif improvedIsNullCost && pr.isNullRestriction(): weight = 1
        elif weight > 1 && !(pr.first != null && pr.first == pr.last):   # reference equality
            weight = min(3, weight)
    if weight > 1:
        scaled = Math.ceil((double) docCnt / weight)
        if minNumDocs < scaled: continue
        minNumDocs = (int) scaled
    elif docCnt < minNumDocs:
        minNumDocs = docCnt
if definition.evaluatePathRestrictions():
    EXACT or PARENT      -> minNumDocs = 1
    DIRECT_CHILDREN      -> minNumDocs /= 2            (int division)
    ALL_CHILDREN         -> minNumDocs = (int)(minNumDocs * 0.9)   (double multiply, truncation)
return minNumDocs
```

* `pd.weight` defaults to `DEFAULT_PROPERTY_WEIGHT` = `Integer.getInteger("oak.fulltext.defaultPropertyWeight", 5)`
  (see `PropertyDefinition`); so an equality on an ordinary property divides
  the field's doc count by 5, rounded up.
* "Equality" is **reference** equality `pr.first == pr.last`, which
  `FilterImpl.restrictProperty` produces for `=` (`x.first = x.last = v`).
* `filter.getPropertyRestriction(name)` with several restrictions on one
  property returns the one with the highest `PropertyRestriction.sortOrder()`
  (first wins on ties) — `FilterImpl.getPropertyRestriction`.
* `improvedIsNullCost` is `QueryLimits.getImprovedIsNullCost()`: in an
  `Oak`-built repository the feature toggle `FT_OAK-10532` is registered
  disabled (`Oak.with...`: `newFeature(FT_NAME_IMPROVED_IS_NULL_COST, whiteboard)`;
  `Feature.newFeature` starts with `new AtomicBoolean()` = false), so it is
  **false** unless a `FeatureToggle` is flipped at runtime (unknowable; the
  image does not).
* `LuceneIndexStatistics` (`oak-lucene/.../LuceneIndexStatistics.java`):
  `numDocs = reader.numDocs()`; for every field name of
  `MultiFields.getFields(reader)` that `isPropertyField` (not `full:`, not
  `fullnode:`, not `:`-prefixed, not `*_facet`) or is `:nullProps`, it stores
  `reader.getDocCount(field)` — Lucene's per-field `docCount` statistic summed
  over segments, which **counts deleted documents** (it is a terms-dictionary
  statistic). `getDocCountFor(f)`: −1 if the statistics failed to initialize;
  else the stored count, else 0 for a property-shaped name absent from the
  index, −1 for other names. A failure to read fields leaves every lookup at
  −1 (not reproducible offline; froe assumes success).

The query engine then turns the plan into a cost (`QueryImpl.getBestSelectorExecutionPlan`):
`entryCount = plan.getEstimatedEntryCount()`, scaled by
`scaleEntryCount(rootState, filter, entryCount)` when
`supportsPathRestriction` (i.e. `evaluatePathRestrictions`), capped at the
query's `maxEntryCount` when unordered or index-sorted, and
`cost = costPerExecution + entryCount * costPerEntry`. Those steps belong to
the engine specification; `FulltextIndex.getMinimumCost()` returns
`MIN_COST = 2.1` for the engine's early cut-off.

**EXPLAIN shows the estimate.** `FulltextIndex.getPlanDescription` prints
`plan.getEstimatedEntryCount()` (§3.8), so every number above is directly
observable and must match.

### 3.5 The non-full-text Lucene query (`getLuceneRequest`)

`LucenePropertyIndex.getLuceneRequest(plan, augmentorFactory, reader)` builds a
list `qs`, in this order:

1. the full-text query, if `ft != null` (`getFullTextQuery`, see §4);
2. if `defn.hasFunctionDefined()` and the filter restricts the function name:
   the native query (`mlt?` → MoreLikeThis / similarity; `spellcheck?` and
   `suggest?` return a non-`Query` request immediately when a reader is
   given; anything else → classic `QueryParser(VERSION, "", analyzer).parse(query)`,
   a `ParseException` becoming a `RuntimeException`);
3. **else if** `planResult.evaluateNonFullTextConstraints()`:
   `addNonFullTextConstraints(qs, plan, reader)`;
4. if still empty and the plan has a sort order: one existence query per
   non-native sort entry, `createQuery(name, new PropertyRestriction(), pd)` —
   an empty restriction is a *not-null* restriction (`first`/`last` null,
   both `including` false), so §3.5.3's not-null rows apply;
5. if still empty: `reader == null` (planning, i.e. EXPLAIN) →
   `MatchAllDocsQuery`; node-type evaluation enabled → `MatchAllDocsQuery`;
   else `IllegalStateException("No query created for filter " + filter)`.

Then `performAdditionalWraps(qs)`:

* exactly one query: if it is a `BooleanQuery` whose clauses are all
  `MUST_NOT`, a `MatchAllDocsQuery` is added to it as `SHOULD` (mutating it);
  return it;
* several: a new `BooleanQuery`; for each `q`, if `q` is a `BooleanQuery`
  with at least one `MUST_NOT` clause (`unwrapMustNot`), its `MUST_NOT`
  clauses are copied in clause order, then its `MUST` clauses — **its `SHOULD`
  clauses are dropped**; otherwise `q` is added as `MUST`.

Where `getLuceneRequest` throws during execution, `loadDocs` catches the
exception, logs a warning, and the cursor yields **no rows** (§3.7.1). During
EXPLAIN it propagates.

#### 3.5.1 Node type, path, and the order of clauses

`addNonFullTextConstraints` appends, in order:

1. **node type** (`!filter.matchesAllTypes()`): `addNodeTypeConstraints` — a
   `BooleanQuery` of `SHOULD` `TermQuery(jcr:primaryType, t)` for each `t` in
   `filter.getPrimaryTypes()` if the rule's `jcr:primaryType` definition has
   `propertyIndex`, then `TermQuery(jcr:mixinTypes, t)` for each
   `filter.getMixinTypes()` if the rule's `jcr:mixinTypes` definition has
   `propertyIndex`; added only if it has clauses. **Clause order is the
   iteration order of `java.util.HashSet`s** built by
   `SetUtils.toSet(type.getNames(REP_PRIMARY_SUBTYPES))` with the queried
   type added last (`SelectorImpl` constructor) — reproduce with froe's
   `java_hash` module.
2. **path** (`path = getPathRestriction(plan)`: `filter.getPath()`, or
   `"/" + relativize(pathPrefix, filter.getPath())` for a non-root
   definition):
   * `ALL_CHILDREN`: if `evaluatePathRestrictions` and path ≠ `/`:
     `TermQuery(:ancestors, path)`;
   * `DIRECT_CHILDREN`: if `evaluatePathRestrictions`: `BooleanQuery`
     `+:ancestors:path +:depth:[d TO d]` with
     `d = getDepth(path) + planResult.getParentDepth() + 1` as
     `NumericRangeQuery.newIntRange(":depth", d, d, true, true)`;
   * `EXACT`: `TermQuery(:path, path)` — for a transformed (relative) plan,
     `TermQuery(:path, path + parentPathSegment)` unless the segment contains
     a `*` element, in which case nothing;
   * `PARENT`: for `/` the impossible `TermQuery(:path, "///")`; otherwise as
     EXACT with `getParentPath(path)`;
   * `NO_RESTRICTION`: nothing.
   `newPathTerm` / `newAncestorTerm` (`TermFactory`) prefix `/` when missing.
   EXACT and PARENT are added **regardless of `evaluatePathRestrictions`**
   (`:path` is always indexed).
3. **property restrictions**, iterating `filter.getPropertyRestrictions()` —
   `FilterImpl.propertyRestrictions` is an `ArrayListValuedHashMap`, so the
   order is **`HashMap` iteration order of the property names** (insertion
   order within one name). Skipped: `rep:excerpt`, `oak:scoreExplanation`,
   `rep:facet`, `:indexTag`, `:indexName`; `:localname` → `createNodeNameQuery`
   when node-name evaluation is enabled (`TermQuery(:nodeName, v)` for `=`,
   the LIKE query for LIKE, else `IllegalStateException`). For an inclusive
   equality (`first.equals(last)`, both including) with `\` removed from the
   value: `jcr:path` → `TermQuery(:path, v)`; `*` → reference constraint
   (§3.5.4). Otherwise `pd = planResult.getPropDefn(pr)` (by restriction name);
   no definition → skipped (the query engine still filters the row);
   else `createQuery(planResult.getPropertyName(pr), pr, pd)` (the field is
   the relative name's last element for relative plans).

Clause order matters twice: it is visible in EXPLAIN's `luceneQuery` text, and
it fixes the order in which a `BooleanScorer`/`BooleanScorer2` sums sub-scores
in `float` (§5), which can change `jcr:score` and thus
the order of score-sorted results.

#### 3.5.2 `createQuery`: one restriction → one Lucene query

`createQuery(propertyName, pr, defn)` (`LucenePropertyIndex`):

* `propType = determinePropertyType(defn, pr)` (`FulltextIndex`): the
  definition's `type` if set (`defn.isTypeDefined()`), else
  `pr.propertyType`, else the type tag of `first`, `last`, or `list[0]`
  (first non-UNDEFINED);
* `pr.isNullRestriction()` (first, last, list null; both including) →
  `TermQuery(:nullProps, defn.name)`;
* `pr.isNotNullRestriction()` (first, last, list null; both **not** including;
  not `isNot`) and `defn.notNullCheckEnabled` → `TermQuery(:notNullProps, defn.name)`;
* then by `propType`:

| Condition (tested in this order) | DATE | DOUBLE | LONG | other (string) |
| --- | --- | --- | --- | --- |
| `=` (first.equals(last), both incl.) | `newLongRange(f, v, v, true, true)` | `newDoubleRange(f, v, v, true, true)` | `newLongRange(...)` | `TermQuery(f, v)` |
| first and last | `newLongRange(f, a, b, fi, li)` | double | long | `TermRangeQuery.newStringRange(f, a, b, fi, li)` |
| first only (`>`, `>=`) | `newLongRange(f, a, null, fi, true)` | double | long | `newStringRange(f, a, null, fi, true)` |
| last only, `!last.equals(first)` | `newLongRange(f, null, b, true, li)` | double | long | `newStringRange(f, null, b, true, li)` |
| `list != null` (IN) | `BooleanQuery` of `SHOULD newLongRange(v,v)` | `SHOULD newDoubleRange(v,v)` | `SHOULD newLongRange(v,v)` | `SHOULD TermQuery(f, v)` |
| not null | `newLongRange(f, Long.MIN_VALUE, Long.MAX_VALUE, true, true)` | `newDoubleRange(f, Double.MIN_VALUE, Double.MAX_VALUE, true, true)` | `newLongRange(MIN, MAX)` | `new TermRangeQuery(f, null, null, true, true)` |
| `isNot && not != null` (`!=`) | `BooleanQuery[MUST_NOT newLongRange(n,n)]` | `MUST_NOT newDoubleRange(n,n)` | `MUST_NOT newLongRange(n,n)` | `MUST_NOT TermQuery(f, n)` |
| none of the above | `IllegalStateException("PropertyRestriction not handled ...")` | | | |

* For strings `pr.isLike` is tested **first**: `createLikeQuery(f, first)` (§3.5.3).
  For DATE/LONG/DOUBLE `isLike` is not tested: a LIKE restriction has only
  `first`, so it falls into the "first only" row and converting the pattern
  (`getValue(Type.LONG)` of `"1%"`) throws — EXPLAIN fails; execution yields
  no rows (§3.5).
* Dates are `FieldFactory.dateToLong(value.getValue(Type.DATE))` — the same
  millisecond conversion the document maker applies (see
  [`lucene-oak-documents.md`](lucene-oak-documents.md) §3.6).
* **`Double.MIN_VALUE` is the smallest positive double** (`4.9E-324`), so the
  DOUBLE not-null query (without `notNullCheckEnabled`) matches only values in
  `[4.9E-324, Double.MAX_VALUE]`: zero, negative values, `-Infinity` and
  `+Infinity` are **not** returned by `x IS NOT NULL` on a double-typed
  property, and the engine cannot restore them (it only filters). Reproduce.
* `!=` (`NOT_EQUAL`) alone becomes a pure-MUST_NOT query: alone in `qs` it
  gets `MatchAllDocsQuery` as SHOULD; next to other queries it is unwrapped.
  Documents **without** the property therefore match; the engine's own
  re-evaluation then removes rows whose property is absent.
* Multiple restrictions on one property each produce their own query
  (`x > 1 AND x < 5` → two range queries, both MUST).

Numeric range queries use Lucene's default precision step 4
(`NumericUtils.PRECISION_STEP_DEFAULT`), matching the `LongField`/`DoubleField`/`IntField`
the document maker writes; their rewrite and scoring is in the §5.

#### 3.5.3 LIKE

`createLikeQuery(name, first)`: `QueryUtils.sqlLikeToLuceneWildcardQuery`
replaces each unescaped `%` with `*` and unescaped `_` with `?` (a wildcard is
escaped when preceded by an odd number of `\`; the backslashes are kept). Then
`indexOfWS == len || indexOfWC == len` is tested — `String.indexOf` never
returns the length, so **the PrefixQuery branch is dead**: every LIKE becomes
`WildcardQuery(new Term(name, pattern))` (`jcr:path` → `WildcardQuery(:path, …)`
with the `/` prefix rule). `WildcardQuery.toAutomaton` treats `\` as escaping
the next character, so `\%` matches a literal `%` and `\\` a literal `\`.
A LIKE without wildcards never reaches here: `ComparisonImpl.restrict` turns it
into `=` on the unescaped lower bound (`LikePattern.getLowerBound`).

#### 3.5.4 The reference constraint (`*` = value)

`addReferenceConstraint(uuid, qs, reader)`: when planning (`reader == null`)
`TermQuery(new Term("*", uuid))` (only for EXPLAIN); when executing, a
`BooleanQuery` with one `SHOULD TermQuery(f, uuid)` for **every indexed field**
`f` of `MultiFields.getIndexedFields(reader)` — a `java.util.HashSet<String>`
filled from `getMergedFieldInfos(reader)` (every leaf's `FieldInfos` in
field-number order added to a fresh `FieldInfos.Builder`, which renumbers
them; the merged fields in merged-number order, kept when any leaf indexes
them), so the clauses come in **that `HashSet`'s iteration order**, not name
order (`search/reader/view.rs`, `IndexReaderView::indexed_fields`). The
planner only gets here if some definition matched `*`, which in practice
means a name-pattern definition `.*` with `propertyIndex`.

### 3.6 Ordering, hybrid sync results, and path transformation

#### 3.6.1 Sort

`getSort(plan)` (`LucenePropertyIndex`): null if the plan has no sort order.
Native `jcr:score` entries are removed; for each remaining entry `i`,
`SortField(":dv" + name, toLuceneSortType(oe, sortedProperties[i]), reverse = order != ASCENDING)`.
`toLuceneSortType`: the definition's `type` if defined, else the order entry's
type tag; LONG and DATE → `SortField.Type.LONG`, DOUBLE → `DOUBLE`, everything
else → `STRING`. An empty list → null (score order).

Consequences:

* `ORDER BY [jcr:score] DESC` alone: the plan carries `[jcr:score DESC]` (the
  index "sorts"), `getSort` is null, results come in score order. `ASC` also
  maps to `NATIVE_SORT_ORDER` (`createSortOrder` adds the native entry for any
  `jcr:score` entry), so an ascending score order is **also served
  descending**; whether the engine re-sorts depends on its own coverage check
  (engine specification).
* With a `Sort`, `IndexSearcher.search(query, n, sort)` and
  `searchAfter(after, query, n, sort)` run with `doDocScores = false`
  (`IndexSearcher.search(Weight, int, Sort, boolean, boolean)` is called with
  `false, false`): every `ScoreDoc.score` is **`Float.NaN`**, so the
  `jcr:score` column of rows from a property-sorted Lucene query is `NaN`.
* A sort mixing properties and `jcr:score` sorts by the properties only; ties
  fall back to document id.
* Documents lacking the sort field: STRING sorts them by ord −1 (first when
  ascending), LONG/DOUBLE by the comparator's missing value `0` — see the
  Lucene-search section.

#### 3.6.2 Path transformation (relative plans)

When `planResult.isPathTransformed()` (§3.3.2), each stored `:path` `p` maps
through `transformPath(p)`: with non-full-text constraints, `null` if
`getDepth(p) < parentDepth`; without, `null` unless `p.endsWith(parentPathSegment)`;
otherwise `getAncestorPath(p, parentDepth)`. Null rows are skipped; a
transformed path already seen (`seenPaths`, a `HashSet` per cursor) is skipped
— the first document (in Lucene order) wins.

#### 3.6.3 Synchronous property indexes merged in front

`planForSyncIndexes(rule)` (only when sort order is empty and `ft == null`):
requires `definition.hasSyncPropertyDefinitions()` — some defined rule's
`syncProps` is non-empty: a synchronous `nodeTypeIndex` rule's two
definitions, every non-function definition created with `sync` (one a later
same-named child replaced included), and the `jcr:mixinTypes` definition
`ensureNodeTypeIndexingIsConsistent` adds beside a property-indexed
`jcr:primaryType`, whatever its `sync` — and either some
`propDefns` or node-type evaluation. Iterating `filter.getPropertyRestrictions()`
(HashMap order again), restrictions with a definition are split into unique
(`pd.unique`) and non-unique; `propertyIndexResult` is the first unique one,
else the first non-unique one. With none and node-type evaluation, and the
rule's `jcr:primaryType` definition `sync`, `syncNodeTypeRestrictions = true`.

At query time (`LucenePropertyIndex.query`), when either is set,
`mergePropertyIndexResult` prepends the paths from
`HybridPropertyIndexLookup` (`oak-lucene/.../property/HybridPropertyIndexLookup.java`)
— the `:property-index/<name with / replaced by _>` structure under the
definition node, queried through `UniqueEntryStoreStrategy` (unique) or
`ContentMirrorStoreStrategy` on the `head` bucket then the `previous` bucket,
with the plan's path prefix; values via `ValuePatternUtil.getAllValues(pr)` +
`PropertyIndexUtil.encode` (or the primary-then-mixin type names). These rows
carry score `0` and come **before** all Lucene rows; since the cursor removes
duplicate paths keeping the first, a node found by both is reported once, with
score 0, at its property-index position. For a transformed plan the paths go
through `transformPath` (nulls dropped). Property-family ordering rules
(mirror traversal order) apply to these rows — see §2.

### 3.7 Execution: paging, rows, and the cursor

#### 3.7.1 `loadDocs`

`LucenePropertyIndex.query(plan, root)` returns a `FulltextPathCursor` over a
`LuceneResultRowIterator`. State: `lastDoc` (ScoreDoc), `nextBatchSize =
LUCENE_QUERY_BATCH_SIZE = 50`, `noDocs`, the searcher, `indexNodeId`.

Each `loadDocs()`:

1. acquire the index node; `getCurrentSearcher`: if the node's id differs from
   the remembered one (a new searcher after an index update), take the new
   searcher, **reset `lastDoc = null`** and (if not the first time) increment
   `rewoundCount` — the result restarts from the top of the new searcher, and
   `FulltextPathCursor` resets its read counter; the cursor's distinct filter
   drops already-returned paths. froe reads one immutable head state, so this
   never happens.
2. build the request with the live reader (§3.5);
3. loop: first call `searcher.search(query, n)` (or with `sort`), later calls
   `searcher.searchAfter(lastDoc, query, n[, sort])`; after each search
   `nextBatchSize = (int) Math.min(nextBatchSize * 2L, 100000)` — batches of
   50, 100, 200, … 100 000;
4. for each `ScoreDoc` in order: optional excerpt / explanation, then
   `convertToRow` — read the stored `:path` (`PathStoredFieldVisitor`: the
   first `:path` stored value, `""` → `/`), apply §3.6.2, then
   `shouldInclude(path, plan)` (EXACT: equal; DIRECT_CHILDREN: parent equal;
   ALL_CHILDREN: `isAncestor`; others: true) against `getPathRestriction(plan)`;
   rows passing are queued; `lastDocToRecord = doc` regardless;
5. if the queue is still empty but the batch was non-empty, search again after
   `lastDocToRecord` (with the doubled size); otherwise stop. (A warning after
   `oak.lucene.loadDocsWarn` = 30 s and a hard stop after
   `oak.lucene.loadDocsStop` = 3 min of such repeats — wall-clock behaviour
   froe does not reproduce.)
6. any exception → warning, and the rows queued so far are returned; `lastDoc`
   is set to `lastDocToRecord`. The cursor ends when a `loadDocs` queues nothing.

**Paging is order-transparent.** `searchAfter` returns the documents strictly
after `lastDoc` in the collector's total order (score descending then doc id
ascending; or the sort fields then doc id), and scores are recomputed
identically on every page, so the concatenation of pages equals one search
for all hits, in that total order. froe can therefore run the query once and
sort all hits, **provided** it reproduces (a) the per-document `float` score
bit-exactly, (b) the comparator, and (c) the paging predicate's treatment of
equal scores (§5) — and the one exception: the
`mlt?` similarity re-rank (`SimSearchUtils.bruteForceFVRerank`, applied to the
first batch only when more than one hit and a `similarityRerank` property
exist) sets `noDocs = true` after the **first batch of 50**, so such queries
return at most 50 rows.

#### 3.7.2 The cursor and the row

`FulltextPathCursor` wraps the row iterator in a `PathCursor(pathIterator,
planResult.isUniquePathsRequired(), settings)`; with unique paths (the default;
disabled only for suggest/spellcheck) a `HashSet` filter drops repeated paths,
checking `FilterIterators.checkMemoryLimit` (the engine's `limitInMemory`).
Every 10 000 rows read it calls `Cursors.checkReadLimit` (`limitReads`).

`IndexResultRow.getPath()`: virtual rows (suggest/spellcheck) return the raw
path (`/`); otherwise the plan's `pathPrefix` is re-applied (`pathPrefix` for
`/`, `pathPrefix + sub` for absolute `sub`).

`IndexResultRow.getValue(column)`:

* `jcr:score` → `PropertyValues.newDouble(row.score)`, the `float` score
  widened to `double` (`FulltextResultRow.score` is a `double` assigned from
  `ScoreDoc.score`, a `float`): the value is the float's exact binary value,
  and anything printed from it is `Double.toString` of that double, not
  `Float.toString` — froe must widen, not re-round;
* `rep:spellcheck()` / `rep:suggest()` → the suggestion;
* `oak:scoreExplanation` → `searcher.explain(query, doc).toString()`;
* `rep:excerpt…` → the excerpt map;
* `rep:facet(…)` → JSON from the facet provider;
* anything else → the underlying `IndexRowImpl` (null: the engine reads the
  node).

`getSize` → `getSizeEstimator(plan)`: a `TotalHitCountCollector` search over
the same query, ignoring path filtering (`shouldInclude`) and the hybrid
merge — that is the value `NodeIterator.getSize()` style callers see when the
engine asks for an `EXACT`/`APPROXIMATION` size through this index.

### 3.8 EXPLAIN text

`FulltextIndex.getPlanDescription(plan, root)`:

```
lucene:<last element of the definition path>
    indexDefinition: <definition path>
    estimatedEntries: <plan.getEstimatedEntryCount()>
    luceneQuery: <getLuceneRequest(plan, augmentorFactory, null).toString()>
    sortOrder: <plan.getSortOrder()>                 (only when non-empty)
    fulltextCondition: <ft.toString()>                (only with a full-text constraint)
    propertyCondition: <name>[<restriction name>] <pr> (hybrid unique/non-unique result; "[...]" only when they differ)
    synchronousNodeType: primaryTypes=<set> mixinTypes=<set>
```

Each line ends with `\n` (including the last); `getType()` is `"lucene"`. The
query text is built with `reader == null`, so: reference constraints print as
`*:<uuid>`, `mlt?`/`spellcheck?`/`suggest?` produce no query (then
`MatchAllDocsQuery` → `*:*`), and the request facade's `toString` is the
`Query.toString()` (formats in §4). `sortOrder` prints
`List.toString()` of `OrderEntry.toString()` (engine specification). The
`synchronousNodeType` sets print `Set.toString()` in `HashSet` order. The
estimated entries are the value *before* the engine's path scaling.

### 3.9 compatVersion 1: `LuceneIndex`

`LuceneIndex.getPlans` (`oak-lucene/.../LuceneIndex.java`) plans only when the
filter has a full-text constraint, `LuceneIndexLookupUtil.getOldFullTextIndexPath`
finds an old-format full-text Lucene definition, and the constraint has at
most one relative parent; estimate `defn.getFulltextEntryCount(numDocs)`,
`costPerEntry` default 1.5. Its plan description is
`<luceneQuery> ft:(<ft>)[ parent:<rel>]`, and it is wrapped by
`AggregateIndex`. froe answers it (task 1358 of plan 0013,
`query/indexes/lucene/cursor/compat.rs`): `AggregateIndex`'s split of a
composite condition into one `LuceneIndex` plan per term (plan text
`aggregate ` + each term's description and a space, in the `HashMap` order
of the term paths ` and(i)`/` or(i)`), Sling's `nt:file` → `jcr:content`
aggregator, and the intersection/concatenation cursors. Notes:

* `getOldFullTextIndexPath` reads the tracker's definition, which a tracker
  that has not opened the index builds only from a stored
  `:index-definition`. froe answers as a freshly started JVM's first query
  (thread-race policy): a V1 definition without `:index-definition` is
  skipped.
* A V1 definition's default `costPerEntry` is 1.5
  (`LuceneIndexDefinition.getDefaultCostPerEntry`).
* Oak's plans of this index have a `null` plan name; froe carries `""` (an
  aggregate plan's name is the base names joined, `null,null`).
* `loadDocs` catches only `IOException`; any other exception escapes.
* `getOldFullTextIndexPath` builds `new LuceneIndexDefinition` for each
  candidate, and nothing in `getPlans` catches what it throws: the
  `IndexDefinition` body's `IllegalStateException` `e` as
  `new IllegalStateException(e)` (message `e.toString()`), then, outside
  that `try`, the analyzers' and the codec's exceptions as they are.
* Excerpts (`rep:excerpt` IS NOT NULL): one shared
  `Highlighter(SimpleHTMLFormatter("<strong>", "</strong>"),
  SimpleHTMLEncoder, null)` scoring `QueryScorer(query)` with
  `setExpandMultiTermQuery(true)`; per hit, each stored field named
  `:fulltext…` or `full:…`, analyzed under its name, gives
  `getBestTextFragments(stream, text, true, 2)` (best first, contiguous
  ones merged, score > 0), joined by `...`; the first field with a
  fragment wins, none gives `""`. A V1 definition stores a property
  under its own name (`full:` is V2's) and a string's `:fulltext`
  unstored, so only an extracted binary's text can give a non-empty one.
* Row columns (`LucenePathCursor`): `rep:excerpt` (exactly) is
  `PropertyValues.newString(excerpt)`, so a row without one throws a
  `NullPointerException` with a `null` message when read: a hit whose
  filter's `rep:excerpt` restriction is not IS NOT NULL, and the virtual
  row. A selected `rep:excerpt…` column restricts `rep:excerpt` to EQUAL
  (`SelectorImpl.createFilter`), and `getPropertyRestriction` prefers it
  (and a LIKE) over a condition's IS NOT NULL, so selecting the column
  always throws; only an `[rep:excerpt] IS NOT NULL` condition (alone, or
  with a `<>`) computes an excerpt, and only its existence is ever tested.
  `rep:excerpt(…)` reads the path cursor's null. `rep:spellcheck()` and
  `rep:suggest()` of a hit are `IterableUtils.toString(emptySet())`,
  `[]`. `AggregationCursor`'s rows read the current row's values, a
  throwing column included (probed,
  `fixtures/query-lucene-review/out/v1old.tsv`, `v1.tsv`).
* A skip-tokenization property (`jcr:uuid`, …) restricted by an upper
  bound alone reads `pr.first.getValue(STRING)` of a `null`:
  `NullPointerException: Cannot invoke "org.apache.jackrabbit.oak.api.
  PropertyValue.getValue(org.apache.jackrabbit.oak.api.Type)" because
  "pr.first" is null`, from the plan text and the cursor. It needs an
  `includePropertyTypes` naming the type: unset, `all` is -1, which
  `includePropertyType` reads as no type (probed, `v1types.tsv`).
* `mlt?` against a live reader adds `MoreLikeThisHelper`'s query and is
  parsed too (on the default field `""`, a MUST clause no document
  matches). `spellcheck?` and `suggest?` return the helpers' requests,
  whose one virtual row (`/`, score 1.0, the words as `[a, b]`)
  `AggregationCursor` drops; their re-check phrase is unescaped, on
  `:suggest` (spellcheck) or `:fulltext` (suggest), and only an
  `IOException` is caught. `spellcheck?` without `term` throws
  `new Term(":spellcheck", null)`'s `NullPointerException`. The
  `:suggest` field's terms are whole property values (measured in the
  image, `fixtures/query-lucene-compat/`), so a spellcheck word survives
  its re-check only when it is a whole `useInSuggest` value; the
  `:spellcheck` field is not analyzed with the definition's analyzer, so
  a suggestion that analyzer drops (a custom `Length` filter's short
  word) has no token and the re-check searches `null`:
  `NullPointerException: Cannot invoke "org.apache.lucene.search.Query.
  rewrite(org.apache.lucene.index.IndexReader)" because "query" is null`,
  through `AggregationCursor` too.
* `tokenize` reads `text.charAt(offset)`: an analyzer offset past the end
  throws `StringIndexOutOfBoundsException` (`Index i out of bounds for
  length n`).
* Constructor failures as Java words them: a pattern's
  `PatternSyntaxException` (unwrapped, its `getMessage()`); `PathFilter`'s
  `IllegalStateException("No valid include provided. Includes [..],
  Excludes [..]")` printing the sets as read (`[/]` for the default
  include), wrapped by the constructor's `try`; a DATE setting `ISO8601`
  cannot parse, read as a LONG or DOUBLE: `NullPointerException: Cannot
  invoke "java.util.Calendar.getTimeInMillis()" because the return value
  of "org.apache.jackrabbit.oak.plugins.value.Conversions$5.toCalendar()"
  is null` (probed, `CompatVectors.java`).
* The highlighter's runtime exceptions escape `getExcerpt` and
  `loadDocs`: `WeightedSpanTermExtractor`'s `new List[maxPosition + 1]`
  (`NegativeArraySizeException: -4`) and `disjunctLists[position]`
  (`ArrayIndexOutOfBoundsException: Index -2 out of bounds for length
  4`), and `substring`'s `StringIndexOutOfBoundsException: Range [5, 3)
  out of bounds for length 10` (unreachable with Lucene's own offsets,
  which `OffsetAttribute.setOffset` validates). The extractor throws in
  `QueryScorer.init`, before the highlighter's `try`, so the analyzer's
  stream is left unclosed (a later query of the same JVM thread sees
  `TokenStream contract violation: close() call missing`; JVM history).
* `SimpleNodeAggregator.isNodeType` reads `jcr:primaryType` with
  `getValue(STRING)`: a multi-valued one throws `Validate.checkState`'s
  bare `IllegalStateException` (null message) out of the cursor; a
  single BINARY is its record read as a string (an inline blob's UTF-8
  content), so a binary `nt:file` aggregates. An external one throws
  `readString`'s `IllegalStateException: String is too long: N; …` (probe
  follow-up 2 of plan 0013).
* Still refused: the plan text of a native query over an external
  binary (§6.7).

The Sling image's `/oak:index/lucene` is compatVersion 2 (see
[`../interop.md`](../interop.md)).

### 3.10 Lucene inputs froe cannot know

* **NRT / hybrid in-memory documents** of a running JVM (§3.1.1). Interop
  comparisons must be taken after the async lane has indexed the content and,
  for `nrt`/`sync` definitions, after a restart (or must avoid hybrid
  definitions).
* **Bad-index marks** and **`useIfExists`-driven** state changes after
  startup: state of the JVM, not the store.
* **Feature toggles** (`FT_OAK-10532`) and **system properties**
  (`oak.fulltext.useActualEntryCount`, `oak.fulltext.defaultPropertyWeight`,
  `oak.lucene.nonLazyIndex`, `oak.lucene.oldFacetProvider`,
  `oak.lucene.cacheFacetResults`): froe assumes the defaults stated above.
* **Mid-query index updates** (searcher swap, §3.7.1).

---

## 4. Full-text constraints: from `contains()` to a Lucene `Query`

> Sources: the Oak 1.90.0 tree
> (`git archive jackrabbit-oak-1.90.0`) and the Lucene 4.7.2 module sources
> Oak's `oak-lucene` bundle inlines (`Embed-Dependency: ... lucene-*;inline=true`
> in the bundle manifest; `oak-lucene/pom.xml` depends on
> `lucene-queryparser`, `lucene-queries`, `lucene-highlighter`, `lucene-suggest`,
> `lucene-facet` at `${lucene.version}` = `4.7.2`, `oak-parent/pom.xml`).
> Path abbreviations used below:
>
> * `spi/fulltext/` = `oak-query-spi/src/main/java/org/apache/jackrabbit/oak/spi/query/fulltext/`
> * `query/` = `oak-core/src/main/java/org/apache/jackrabbit/oak/query/`
> * `LPI` = `oak-lucene/.../plugins/index/lucene/LucenePropertyIndex.java`
> * `LID` = `oak-lucene/.../plugins/index/lucene/LuceneIndexDefinition.java`
> * `search/` = `oak-search/src/main/java/org/apache/jackrabbit/oak/plugins/index/search/`
> * `qp/` = `lucene-queryparser-4.7.2` `org/apache/lucene/queryparser/flexible/`
> * `lucene/` = `oak-lucene/src/main/java/org/apache/lucene/` (vendored core)

The one fact that governs everything below: **the Lucene index does not use
Oak's parsed full-text tree for the leaves.** For every `contains()` it hands
the *raw search string* to Lucene's flexible `StandardQueryParser`
(`LPI.getFullTextQuery` → `visit(FullTextContains)` →
`visitTerm(contains.getPropertyName(), contains.getRawText(), null, contains.isNot())`).
Oak's own `FullTextParser` still runs — it validates the string, supplies
`isNot()` for the leaf, and produces the `fulltextCondition:` text in
EXPLAIN — but the Lucene query's shape, its operators and its precedence are
the Lucene parser's. Where the two parsers disagree (§4.6), Lucene's reading
decides which documents the index returns.

### 4.1 What the filter carries

`query/ast/FullTextSearchImpl.getFullTextConstraint(SelectorImpl)`:

1. Property name. `AstElementFactory.fullTextSearch` splits the parsed name
   at its last `/` into `relativePath` and `propertyName`, and turns a
   `propertyName` of `"*"` into `null`. `getFullTextConstraint` rebuilds
   `p`: `propertyName`, or `relativePath + "/" + (propertyName ?? "*")`, then
   `normalizePropertyName(p)` (`query/ast/AstElement.java`; maps each
   non-`*` element to its Oak name). So:
   * SQL-2 `contains(*, ..)`, `contains(s.*, ..)`, XPath `jcr:contains(., ..)`
     → `null`;
   * `contains([title], ..)` → `title`;
   * `contains([jcr:content/title], ..)` → `jcr:content/title`;
   * `contains([jcr:content/*], ..)`, XPath `jcr:contains(jcr:content, ..)`
     (`xpath/Expression.Contains.toString` appends `/*` when there was no `@`)
     → `jcr:content/*`.
2. Raw text. `rawText = getRawText(v)` = the static operand's string value.
   `NotFullTextSearchImpl.getRawText` (the `NOT contains(..)` form) rewrites
   it: split on `" "`, trim, drop empties, prefix every word with `-` except
   the keyword `or` (case-insensitive, `KEYWORDS = Set.of("or")`), re-join with
   single spaces. `not contains(*, 'a b')` → `-a -b`; `not contains(*, 'a OR b')`
   → `-a OR -b`.
3. Inference prefix. `new VectorQuery(rawText).getQueryText()` is what Oak's
   parser sees (`spi/fulltext/VectorQuery.parseText`): with the default prefix
   `"?"` (`INFERENCE_QUERY_CONFIG_PREFIX`, system property
   `org.apache.jackrabbit.oak.search.inference.query.prefix`): text not starting
   with `?` → `text.trim()`; `?{json}?rest` → `rest` (first `?` after which the
   prefix part is valid JSON); `?{...` with no closing `?` → the text after the
   leading `?`; `?x` (no `{`) → the **untrimmed original**; exactly `?` →
   `StringIndexOutOfBoundsException` from `text.charAt(0)` (not a
   `ParseException`, so it escapes as a query failure).
4. `FullTextParser.parse(p2, queryText)` → tree; wrapped as
   `new FullTextContains(p2, rawText, tree)` — note: **`rawText`, not
   `queryText`**, is stored. A `ParseException` becomes
   `IllegalArgumentException("Invalid expression: ...")` — the query fails at
   preparation, before any index is asked.

Combining: `AndImpl.getFullTextConstraint` → the single child, or
`new FullTextAnd(list)` (no simplification); `OrImpl.getFullTextConstraint` →
`new FullTextOr(list)`, or `null` as soon as one disjunct has no full-text
constraint (`contains(..) or x=1` is not a full-text filter at all).
`SelectorImpl` stores the result with `FilterImpl.setFullTextConstraint`.

### 4.2 Oak's `FullTextParser` (validation, `isNot`, EXPLAIN text)

`spi/fulltext/FullTextParser.java`, exactly:

* `parseOr`: `parseAnd`, then while the remaining text **starts with `"OR "`**
  (upper case, one trailing space required), skip 3 chars and `parseAnd`
  again. Result `new FullTextOr(list).simplify()`.
* `parseAnd`: `parseTerm` until end of text or remaining text starts with
  `"OR "`. Result `new FullTextAnd(list).simplify()`.
* `parseTerm`:
  * empty remainder → error `"term"`;
  * leading `-` followed by a char that is not `' '` (and not the last char)
    → `not = true`, skip it;
  * `"` → phrase until the next unescaped `"`; `\x` appends `x` and sets
    `escaped`; after the closing quote the next char must be end of text,
    `' '` or `'^'` (else error `"space"`), and is skipped unconditionally
    (`parseIndex++`). **Consequence:** `"a b"~2` is a syntax error, and two
    spaces after a closing quote make the next `parseTerm` start at a space
    and fail with `"term"`;
  * `'` → the same, with `'` as delimiter (`JACKRABBIT_2_SINGLE_QUOTED_PHRASE = true`);
  * otherwise a word: chars up to the first char `<= ' '` (then all following
    chars `<= ' '` are skipped), or `^` (starts a boost); `\x` appends `x`;
  * boost: after `^`, consume chars while they are `0-9` or `.`; the first
    other char **is consumed too** (`c = text.charAt(parseIndex++)` before the
    test);
  * empty term text → error `"term"`.
  * `new FullTextTerm(propertyName, text, not, escaped, boost)`.
* `simplify` (`FullTextAnd`/`FullTextOr`): de-duplicate through a
  `LinkedHashSet` whose `equals`/`hashCode` are `toString()`'s
  (`FullTextExpression.equals`); a single survivor replaces the list.

Errors raised here (unbalanced quotes, `"x"y`, `"x"~1`, trailing `\`, a lone
`-` followed by space is *not* an error — it is the word `-`) fail the query.

`toString()` forms (used verbatim on the EXPLAIN `fulltextCondition:` line,
`search/spi/query/FulltextIndex.getPlanDescription`):
`FullTextTerm.toString` = `[-]` + `[prop:]` (only if `propertyName` is
non-null and not `*`) + `"` + text with `\` → `\\` and `"` → `\"` + `"` +
`[^boost]`. `FullTextAnd` joins with `' '`, `FullTextOr` with `" OR "`,
parenthesising a child of lower precedence (`PRECEDENCE_OR=1 < AND=2 < TERM=3`).
`FullTextContains.toString` = its base's.
Examples: `contains(*, 'hello world')` → `"hello" "world"`;
`contains(title, 'a OR -b')` → `title:"a" OR -title:"b"`;
`contains(*, 'foo^2')` → `"foo"^2`.

`FullTextTerm`'s `filteredText`/`LikePattern` and `evaluate` are used only
when the query engine evaluates the condition itself (traversal); the Lucene
index never consults them.

### 4.3 `LucenePropertyIndex.getFullTextQuery` — the outer tree

`LPI.getFullTextQuery(plan, ft, analyzer, augmentor)` visits the filter's
expression with a `FullTextVisitor` (not `FullTextVisitorBase`, so no
automatic descent):

| Node | Lucene result |
|---|---|
| `FullTextContains c` | `visitTerm(c.getPropertyName(), c.getRawText(), null, c.isNot())` — the whole raw string, no boost |
| `FullTextTerm t` | `visitTerm(t.getPropertyName(), t.getText(), t.getBoost(), t.isNot())` — **unreachable from SQL-2/XPath in 1.90.0**: every term reaches the index inside a `FullTextContains` (the only `new FullTextTerm` is in `FullTextParser`, whose output is always wrapped by `FullTextSearchImpl`) |
| `FullTextOr or` | `new BooleanQuery()` (coord on) with each child's query `SHOULD`, in list order |
| `FullTextAnd and` | `new BooleanQuery()`; per child `x`: if `x` is a `BooleanQuery` with **exactly one clause** and that clause is `MUST_NOT`, add that clause itself (unwrapped); else add `x` as `MUST` |

`visitTerm(propertyName, text, boost, not)`:

1. `p = getLuceneFieldName(propertyName, pr)` (§4.4).
2. If `propertyName == null`: `text = new VectorQuery(text).getQueryText()`
   (strip the inference prefix again — the raw text still carries it; same
   rules as §4.1 step 3, including the trim).
3. `q = tokenToQuery(text, p, pr, analyzer, augmentor)` (§4.5); `null` →
   `return false` and nothing is set (only possible with a `null` analyzer,
   which `LID` never produces).
4. `boost != null` → `q.setBoost(Float.parseFloat(boost))` (only the
   unreachable `FullTextTerm` path).
5. `not` → `bq = new BooleanQuery(); bq.add(q, MUST_NOT)`; result `bq`.
   Otherwise result `q`.

`contains.isNot()` is `base.isNot()`; `FullTextExpression.isNot()` is `false`
for `FullTextAnd`/`FullTextOr`, so only a contains whose *whole* text is one
negated term (`'-a'`, or `not contains(x, 'a')`) is wrapped here. The minus
is then **also** in the raw text, and the Lucene parser drops it for a
single clause (§4.5.4: a top-level `ModifierQueryNode` builds to its child),
so the net effect is one `MUST_NOT` — not a double negation.

After `getFullTextQuery`, the result joins the other clauses in
`getLuceneRequest`'s list `qs` (first position), and
`performAdditionalWraps(qs)` (`LPI`) finishes:

* `qs.size() == 1` and the query is a `BooleanQuery` all of whose clauses are
  `MUST_NOT` — **including the vacuous case of zero clauses** — →
  `ibq.add(new MatchAllDocsQuery(), SHOULD)` (mutating it), return it.
* `qs.size() > 1`: `bq = new BooleanQuery()`; for each `q`: if `q` is a
  `BooleanQuery`, `unwrapMustNot(q, bq)`: if it has any `MUST_NOT` clause,
  copy **all its `MUST_NOT` clauses, then all its `MUST` clauses** into `bq`
  (its `SHOULD` clauses are **dropped**) and report unwrapped; otherwise add
  `q` as `MUST`.

### 4.4 Field names — `LPI.getLuceneFieldName(p, pr)`

| `p` (from §4.1) | not path-transformed | path-transformed (`pr.isPathTransformed()`) |
|---|---|---|
| `null` | `:fulltext` (`FieldNames.FULLTEXT`) | same |
| ends with `/*` (`FulltextIndex.isNodePath`) | `fullnode:` + parent, e.g. `fullnode:jcr:content` (`FieldNames.createFulltextFieldName`, prefix `FULLTEXT_RELATIVE_NODE = "fullnode:"`) | `PathUtils.getName(p)` = `*` → then mapped to `:fulltext` |
| other | `full:` + `p`, e.g. `full:title`, `full:jcr:content/title` (`createAnalyzedFieldName`, `ANALYZED_FIELD_PREFIX = "full:"`) | `full:` + last element, e.g. `full:title` |

The final `if ("*".equals(p)) p = FULLTEXT` matters only for the transformed
node-path row. Whether a plan is path-transformed is decided by
`FulltextIndexPlanner.canEvalAllFullText` → `PlanResult.setParentPath`
(non-empty relative parent of a non-indexed term ⇒ `relativize = true`); see
the planner section. Which documents carry `full:*`, `fullnode:*` and
`:fulltext` terms is `lucene-oak-documents.md`'s subject.

### 4.5 `tokenToQuery` — the field expansion and the parser

#### 4.5.1 The 5-argument overload (`LPI.tokenToQuery(text, fieldName, pr, analyzer, augmentor)`)

1. If `fieldName` is `:fulltext` **and** the rule's
   `getNodeScopeAnalyzedProps()` is non-empty: `in = new BooleanQuery()`
   (coord on); for each such `PropertyDefinition pd`, **in rule order**:
   `q = tokenToQuery(text, "full:" + pd.name, analyzer); q.setBoost(pd.boost); in.add(q, SHOULD)`;
   then `in.add(tokenToQuery(text, ":fulltext", analyzer), SHOULD)` (unboosted).
   `ret = in`. Otherwise `ret = tokenToQuery(text, fieldName, analyzer)`.
   * `nodeScopeAnalyzedProps` = the rule's property definitions with
     `nodeScopeIndex && analyzed && !isRegexp`
     (`search/IndexDefinition.java`, `IndexingRule` constructor loop, comment
     "Include props with name, boosted and nodeScopeIndex").
   * `pd.boost` = the definition's `boost` property, default `1.0f`
     (`search/PropertyDefinition`, `FIELD_BOOST`, `DEFAULT_BOOST`).
   * `setBoost` replaces whatever boost the parser put on the top query (a
     user `foo^3` on a single-term text is overwritten by `pd.boost`).
2. Only if `fieldName` is `:fulltext` (expanded or not):
   `subQuery = new BooleanQuery()`; then
   * if `pr.indexDefinition.isDynamicBoostLiteEnabled()`:
     `subQuery = tokenToQuery(text, "simtags", analyzer)`
     (`FieldNames.SIMILARITY_TAGS = "simtags"`, no colon),
     `subQuery.setBoost(DYNAMIC_BOOST_WEIGHT)` (`0.0001f`,
     `FulltextIndexConstants`);
   * else if `augmentor != null`: `subQuery = augmentor.getQueryTerm(text, analyzer, defnNodeState)`;
   * if `subQuery != null`: `ret = BooleanQuery{ SHOULD ret, SHOULD subQuery }`.

   `dynamicBoostLite` = the definition's `dynamicBoostLite` property, default
   true only if the index `type` is listed in system property
   `oak.search.dynamicBoostLite` (default `""` → never)
   (`IndexDefinition` constructor, `DYNAMIC_BOOST_LITE`).

   **Augmentor in the image.** `LuceneIndexProviderService` has a mandatory
   `@Reference IndexAugmentorFactory`, so `augmentor` is never `null` under
   OSGi; `IndexAugmentorFactory.getFulltextQueryTermsProvider(nodeType)`
   returns `FulltextQueryTermsProvider.DEFAULT` when no provider is bound for
   the rule's node type, and `DEFAULT.getQueryTerm` returns `null` → no
   wrapping. Stock Sling binds **no** `FulltextQueryTermsProvider` (assumption
   to verify once against the image's service registry; AEM does bind some).
   Note the trap for a non-OSGi port: with a `null` factory the empty
   `new BooleanQuery()` survives and every `:fulltext` query gets wrapped as
   `(ret) ()`. froe must model the OSGi case: no wrap.

#### 4.5.2 The 3-argument overload — parser configuration

`LPI.tokenToQuery(text, fieldName, analyzer)`:

```java
StandardQueryParser parserHelper = new StandardQueryParser(analyzer);
parserHelper.setAllowLeadingWildcard(true);
parserHelper.setDefaultOperator(StandardQueryConfigHandler.Operator.AND);
text = rewriteQueryText(text);
return parserHelper.parse(text, fieldName);   // QueryNodeException → RuntimeException
```

Effective configuration (`qp/standard/config/StandardQueryConfigHandler`
constructor, then `qp/standard/StandardQueryParser` constructor which calls
`setEnablePositionIncrements(true)`, then Oak's two setters):

| Key | Value |
|---|---|
| `ANALYZER` | `LID.getAnalyzer()` (§4.5.3) |
| `DEFAULT_OPERATOR` | `AND` (Oak) |
| `ALLOW_LEADING_WILDCARD` | `true` (Oak) |
| `ENABLE_POSITION_INCREMENTS` | `true` |
| `LOWERCASE_EXPANDED_TERMS` | `true` |
| `LOCALE` | `Locale.getDefault()` of the JVM, captured at parser construction |
| `PHRASE_SLOP` | `0` |
| `FUZZY_CONFIG` | `prefixLength = 0`, `minSimilarity = FuzzyQuery.defaultMinSimilarity = 2.0f` |
| `MULTI_TERM_REWRITE_METHOD` | `MultiTermQuery.CONSTANT_SCORE_AUTO_REWRITE_DEFAULT` |
| `FIELD_BOOST_MAP`, `FIELD_DATE_RESOLUTION_MAP` | empty |

A `QueryNodeException` is rethrown as `RuntimeException`. Where it lands:
in `loadDocs` it is caught by `catch (Exception e)` (`LOG.warn("query [{}] via {} failed.")`)
and the cursor is simply **empty**; in `getPlanDescription` (EXPLAIN, and the
debug-only cost log in `QueryImpl`) it propagates — EXPLAIN fails; the size
estimator (`getSizeEstimator`) catches only `IOException`, so a size request
fails too.

`BooleanQuery.getMaxClauseCount()` is `1024` in the image
(`LuceneIndexProviderService.PROP_BOOLEAN_CLAUSE_LIMIT_DEFAULT`, applied by
`configureBooleanClauseLimit`); the builders turn `TooManyClauses` into a
`QueryNodeException` (`qp/standard/builders/BooleanQueryNodeBuilder.build`).

The `RuntimeException`'s message is the `QueryNodeException`'s
`toString()`, `KEY + ": " + localized message` (`qp/core/QueryNodeException`),
with the messages of `qp/core/messages/QueryParserMessages.properties` under
the image's `en_US` (verified in the image, task 1350 of plan 0013,
`crates/froe/tests/fixtures/lucene-standard-query-parser/`):

* every grammar error — a misplaced token, a bad `\u` escape, a fuzzy
  similarity `>= 1` that is not integral — is a `ParseException` that
  `StandardSyntaxParser.parse` catches and gives the message
  `INVALID_SYNTAX_CANNOT_PARSE` with an empty detail:
  `INVALID_SYNTAX_CANNOT_PARSE: Syntax Error, cannot parse <text>:  ` (colon,
  two spaces; the property value ends in a space);
* a lexical error (`TokenMgrError`, an `Error`) is caught there too and
  becomes a `QueryNodeParseException` whose detail is JavaCC's text:
  `…cannot parse a ]: Lexical error at line 1, column 4.  Encountered: <EOF> after : "" `.
  The `TokenMgrError` is kept as its cause (`new QueryNodeParseException(tme)`),
  the third link under Oak's `RuntimeException`.
  The column is the offset after the characters the token automaton read
  (plus one when the input ended there); a final `\n` or `\r` gives line 2,
  column 0; `after` is the token's characters read so far, escaped by
  `TokenMgrError.addEscapes`. Tokens are made only when the grammar asks
  for them, so a grammar error before the bad character wins;
* `TooManyClauses`: `TOO_MANY_BOOLEAN_CLAUSES: Too many boolean clauses, the
  maximum supported is 1,024: <the boolean node's toQueryString>` (the limit
  goes through `MessageFormat`, hence `1,024`), the `TooManyClauses`
  (`maxClauseCount is set to 1024`) its cause, the chain's third link
  (probed through EXPLAIN, `fixtures/query-lucene-review/out/v2.tsv`);
* exceptions that are not `QueryNodeException`s escape unwrapped: lower-casing
  an escaped text that grows (§4.5.6 step 8) throws
  `java.lang.ArrayIndexOutOfBoundsException: arraycopy: last source index 5 out of bounds for boolean[4]`
  (for `İst*`), and a custom analyzer's runtime exception propagates as it is.
* the `TOO_MANY_BOOLEAN_CLAUSES` text quotes the node's `toQueryString`,
  whose `EscapeQuerySyntaxImpl.escape` finds special characters in the
  text lower-cased with the default locale and cuts the **original** text
  at those indices (`replaceIgnoreCase`). A text that lower-casing
  lengthens (U+0130 → `i` U+0307) shifts the indices: observed in the image
  (task 1318, `crates/froe-cli/tests/interop/query/oracle.rs` `escape_texts`), `escape("aİİ\"b")`
  (`STRING` and `NORMAL`) throws
  `java.lang.StringIndexOutOfBoundsException: Range [5, 6) out of bounds for length 5`,
  `escape("İİİ:x", NORMAL)` throws `… Range [0, 6) out of bounds for length 5`,
  and `escape("İ İ*", NORMAL)` answers `İ \İ*` (the escape lands before the
  wrong character). The exception is not a `QueryNodeException`, so it
  escapes unwrapped like the one above.

#### 4.5.3 Which analyzer

There is **one** analyzer for indexing and querying. `LID.getAnalyzer()`
returns the field `analyzer` built once by `LID.createAnalyzer()`:

1. default = `LuceneIndexConstants.ANALYZER` (`new OakAnalyzer(VERSION)`), or
   `analyzers/default` if the definition has it (`ANL_DEFAULT = "default"`).
   `LID.collectAnalyzers` instantiates **every** child of `analyzers` by name,
   but only the `default` key is ever read — there is no query-time analyzer
   key in 1.90.0. `analyzers/@indexOriginalTerm = true` without a `default`
   child → `new OakAnalyzer(VERSION, true)` (word-delimiter
   `PRESERVE_ORIGINAL`).
2. If `evaluatePathRestrictions()`: `PerFieldAnalyzerWrapper(default, {":ancestors": path-hierarchy chain})`
   — irrelevant to full-text fields.
3. If `maxFieldLength >= 0`: wrapped in `LimitTokenCountAnalyzer(result, maxFieldLength)`
   (`consumeAllTokens = false`). **This cap applies to query text too**:
   tokens beyond `maxFieldLength` in one parsed term are silently dropped.

The chain itself (tokenizer, lower-casing, word delimiter, custom chains) is
specified in `lucene-oak-analysis.md` and `lucene-custom-analysis.md`. The
writer-only second wrapper for `:spellcheck`/`:suggest` does not apply here.

#### 4.5.4 `FulltextIndex.rewriteQueryText` (Oak's pre-escaping)

`search/spi/query/FulltextIndex.rewriteQueryText(textsearch)`:

1. `textsearch.replaceAll("AND", "and")`, then `replaceAll("NOT", "not")` —
   regex replace of the literal substrings **anywhere**, including inside
   words and quoted phrases (`ANDROID` → `andROID`, `NOTE` → `notE`). Effect:
   the Lucene `AND`/`NOT` keywords can never occur; the words become plain
   terms. With `OakAnalyzer` (lower-cases, no stop filter) the in-word
   rewrite is invisible; with a custom analyzer that does **not** lower-case
   it changes the term.
2. A char-by-char copy with a flag `escaped`:
   * `\`: if `escaped` → emit `\\`, `escaped = false`; else `escaped = true`
     (nothing emitted yet);
   * `'`: emit `'`, clear `escaped` (an escaped quote loses its backslash);
   * one of `: / ! & | =` (`QUERY_OPERATORS`): emit `\` + char; `escaped` is
     **not** cleared;
   * any other char: if `escaped`, emit `\` and clear; emit char.
   * A trailing lone `\` is dropped.

   So `\:` → `\:` with `escaped` still set, and the *next* ordinary char gets
   an extra `\` before it (`a\:b` → `a\:\b`, harmless: `\b` unescapes to `b`).

Net effect on Lucene syntax: field syntax (`:`/`=`), regexps (`/`), `!`,
`&&`, `||` are disabled. **Still live:** whitespace, `OR`, `+`, `-`, `(`,
`)`, `"`, `^`, `~`, `[ ] { } TO` ranges, `<`, `<=`, `>`, `>=` (only directly
after a term, see below), `*`, `?`, `\` escapes including `\uXXXX`.

#### 4.5.5 The syntax (`qp/standard/parser/StandardSyntaxParser.jj`)

Tokens (DEFAULT state): whitespace (`' ' \t \n \r 　`) skipped; `AND`/`&&`,
`OR`/`||`, `NOT`/`!`, `+`, `-`, `(`, `)`, `:`, `=`, `<`, `<=`, `>`, `>=`,
`^` (switches to the Boost state where only a `NUMBER` = `[0-9]+(\.[0-9]+)?`
is read), `QUOTED` = `"` (non-`"`/`\` | `\`any)* `"`, `TERM` = a start char
(anything except whitespace and `+ - ! ( ) : ^ < > = [ ] " { } ~ \ /`, or an
escaped char) followed by term chars (start chars, escapes, `-`, `+`),
`FUZZY_SLOP` = `~` digits[.digits]?, `REGEXPTERM` `/.../`, `[`/`{` (Range
state: `TO`, `]`, `}`, quoted, or "goop" = non-space non-`]}` run).

Grammar (precedence by non-terminal):

```
TopLevelQuery := Query <EOF>
Query     := DisjQuery ( DisjQuery )*        → 1 child: the child; else BooleanQueryNode(children)
DisjQuery := ConjQuery ( OR ConjQuery )*     → OrQueryNode when ≥2
ConjQuery := ModClause ( AND ModClause )*    → AndQueryNode when ≥2 (unreachable after F.5.4)
ModClause := [ + | - | NOT ] Clause          → ModifierQueryNode(MOD_REQ / MOD_NOT) when present
Clause    := TERM (':'|'=') Term
           | TERM ('<'|'<='|'>'|'>=') (TERM|QUOTED|NUMBER)     → TermRangeQueryNode, field = that TERM
           | [TERM (':'|'=')] ( Term | '(' Query ')' ['^' NUMBER] )   → GroupQueryNode(...)
Term      := (TERM | REGEXPTERM | NUMBER) [FUZZY_SLOP] ['^' NUMBER [FUZZY_SLOP]]
           | ('['|'{') goop [TO] goop (']'|'}') ['^' NUMBER]           → TermRangeQueryNode
           | QUOTED [FUZZY_SLOP] ['^' NUMBER]                          → QuotedFieldQueryNode [SlopQueryNode]
```

Every term text goes through `EscapeQuerySyntaxImpl.discardEscapeChar`:
`\x` → `x` flagged as escaped (an `UnescapedCharSequence` remembers which),
`\uXXXX` → that UTF-16 unit; a truncated `\u` or trailing `\` is a
`ParseException`. A boost `^N` wraps the node in `BoostQueryNode(q, Float.valueOf(N))`.
`TERM~` / `TERM~N`: `FuzzyQueryNode` with similarity `N` (default `2.0f`
when absent/unparsable); `< 0` or `>= 1` and non-integral is a
`ParseException`. `x<5` style (no space, because `<` ends a `TERM`) yields a
`TermRangeQueryNode` on field **`x`** with the open side `*`.

Because the phrase-slop form `"a b"~2` is a syntax error for Oak's own
parser (§4.2), phrase slop is unusable; fuzzy `foo~` is accepted by both.

`REGEXPTERM` (`/` then non-`/` characters or `\/` pairs, then `/`) builds a
`RegexpQueryNode` and a `RegexpQuery`, but `rewriteQueryText` escapes every
`/` (§4.5.4), so no Oak full-text text reaches it: `\/` is an escaped
character inside a `TERM`. Only native `lucene` queries (§6.7, the classic
parser, which takes the text unescaped) build a `RegexpQuery` (§4.7).

#### 4.5.6 The processor pipeline, in order (`qp/standard/processors/StandardQueryNodeProcessorPipeline`)

Each processor walks the tree pre-order/post-order (`QueryNodeProcessorImpl`);
only effects that can occur under Oak's configuration are listed.

1. `WildcardQueryNodeProcessor` — a `FieldQueryNode`/`FuzzyQueryNode` that is
   not quoted, not a range bound and non-empty becomes
   `PrefixWildcardQueryNode` if its text has an unescaped `*` as last char,
   length > 1, no `?`, and no other unescaped `*` before it; else
   `WildcardQueryNode` if it has any unescaped `*` or `?`.
2. `MultiFieldQueryNodeProcessor` — no-op (field always given).
3. `FuzzyQueryNodeProcessor` — sets `prefixLength = 0`.
4. `MatchAllDocsQueryNodeProcessor` — `*:*` → `MatchAllDocsQueryNode`;
   unreachable (the `:` is escaped).
5. `OpenRangeQueryNodeProcessor` — an unescaped `*` range bound → `""` (open).
6. `NumericQueryNodeProcessor`, 7. `NumericRangeQueryNodeProcessor` — no-op
   (no numeric config).
8. `LowercaseExpandedTermsQueryNodeProcessor` — `String.toLowerCase(LOCALE)`
   on the text of `WildcardQueryNode` (incl. prefix), `FuzzyQueryNode`,
   regexp nodes and range bounds. **These are never analyzed** — only
   lower-cased, with the **JVM default locale** (Turkish dotless-i hazard).
   `UnescapedCharSequence.toLowerCase` copies the escape flags over the
   **new** length, so a parsed text that lower-casing lengthens (U+0130
   becomes `i` + U+0307) throws `ArrayIndexOutOfBoundsException` (§4.5.2);
   a plain-string text (an open range bound, a regexp) does not.
9. `TermRangeQueryNodeProcessor` — tries `DateFormat.getDateInstance(SHORT, LOCALE)`
   on each bound, then `DateTools.dateToString(d, null)`; with no resolution
   configured that throws inside the `try`, which swallows it — **no-op** in
   practice (bounds stay as lower-cased text).
10. `AllowLeadingWildcardProcessor` — skipped (`true`).
11. `AnalyzerQueryNodeProcessor` — see §4.5.7.
12. `PhraseSlopQueryNodeProcessor` — a `SlopQueryNode` whose child is not a
    phrase is replaced by the child.
13. `BooleanQuery2ModifierNodeProcessor` — see §4.5.8.
14. `NoChildOptimizationQueryNodeProcessor` — a `BooleanQueryNode`,
    `BoostQueryNode`, `TokenizedPhraseQueryNode` or `ModifierQueryNode`
    whose children are all `DeletedQueryNode` (or none) →
    `MatchNoDocsQueryNode`.
15. `RemoveDeletedQueryNodesProcessor` — removes `DeletedQueryNode` children
    (`NoTokenFoundQueryNode` and `MatchNoDocsQueryNode` both extend it); a
    non-leaf whose children are all deleted becomes deleted; a deleted
    **root** becomes `MatchNoDocsQueryNode`.
16. `RemoveEmptyNonLeafQueryNodeProcessor` — drops childless non-leaf
    children; a childless non-leaf root → `MatchNoDocsQueryNode`.
17. `BooleanSingleChildOptimizationQueryNodeProcessor` — a
    `BooleanQueryNode` with one child is replaced by that child if the child
    is not a `ModifierQueryNode`, or is a `BooleanModifierNode`, or has
    `MOD_NONE`. (A user-written `+x`/`-x` single child keeps its boolean.)
18. `DefaultPhraseSlopQueryNodeProcessor` — wraps phrases in
    `SlopQueryNode(0)` (no effect).
19. `BoostQueryNodeProcessor` — no-op (empty field boost map).
20. `MultiTermRewriteMethodProcessor` — tags wildcard/prefix/range/regexp
    nodes with `CONSTANT_SCORE_AUTO_REWRITE_DEFAULT` (also Lucene's own
    default for those queries; `FuzzyQuery` is not tagged and keeps the
    rewrite its constructor sets, `TopTermsScoringBooleanQueryRewrite(50)`
    (`search/FuzzyQuery.java`, `maxExpansions` 50)).

Every walk that is a no-op still `set`s each non-leaf's children, which
re-parents them; `QueryNodeImpl.removeFromParent` removes a node from a
*copy* of its parent's list, so it only clears the pointer. The parent
pointers decide steps 1, 8, 11 and 13 and the parentheses of
`toQueryString` in the too-many-clauses message (a boolean node prints
`( … )` unless its parent is a `GroupQueryNode` or it has none).

#### 4.5.7 Analysis of one term (`AnalyzerQueryNodeProcessor.postProcessNode`)

Applies to every `TextableQueryNode` that is **not** a `WildcardQueryNode`
(incl. prefix), `FuzzyQueryNode`, `RegexpQueryNode`, or a range bound — i.e.
plain `FieldQueryNode`s and `QuotedFieldQueryNode`s. Runs
`analyzer.tokenStream(field, text)` through a `CachingTokenFilter`, counting
`numTokens`, `positionCount` (sum of non-zero position increments) and
`severalTokensAtSamePosition` (any increment 0). Then:

| Case | Node produced | Query built |
|---|---|---|
| 0 tokens | `NoTokenFoundQueryNode` (deleted) | removed; see §4.5.9 |
| 1 token (quoted or not) | the same `FieldQueryNode`, text = the token | `TermQuery(field, token)` |
| ≥2 tokens, `positionCount == 1` (all at one position), quoted or not | `GroupQueryNode(StandardBooleanQueryNode(children, disableCoord=true))`, children plain `FieldQueryNode`s | `BooleanQuery(disableCoord=true)` of `SHOULD` `TermQuery`s, token order |
| ≥2 tokens, **unquoted**, `positionCount > 1` | `GroupQueryNode(StandardBooleanQueryNode(disableCoord=false))`; each position's token(s) added as `ModifierQueryNode(.., MOD_REQ)` (default operator AND); tokens with increment 0 join the previous one in a nested `StandardBooleanQueryNode(disableCoord=true)` | `BooleanQuery(coord on)` of `MUST` clauses, each a `TermQuery` or a `BooleanQuery(disableCoord=true)` of `SHOULD` terms |
| ≥2 tokens, quoted, no increment 0 | `TokenizedPhraseQueryNode`; position of token i = running sum of increments starting at −1 (`positionIncrementsEnabled = true`) | `PhraseQuery`, `add(term, position)`, slop 0 |
| ≥2 tokens, quoted, some increment 0, `positionCount > 1` | `MultiPhraseQueryNode`; tokens grouped by position | `MultiPhraseQuery`, one `Term[]` per position, ascending (`TreeMap`) |

**An analyzer that throws.** The rule depends on where the exception is
raised:

* An `IOException` from `tokenStream` or `reset()` is rethrown as
  `new RuntimeException(e)`. The classic parser and `QueryBuilder` use
  `"Error analyzing query text"` as the message instead.
* An `IOException` from `incrementToken()` or `end()` is caught and
  ignored. The `CachingTokenFilter` has cached nothing, so this counts as 0
  tokens.
* Any unchecked exception propagates.
* `close()` failures are swallowed by `IOUtils.closeWhileHandlingException`.

Oak's factories raise only unchecked exceptions at stream time. The
checked cases are therefore probed with a scripted analyzer, in
`crates/froe/tests/fixtures/lucene-query-analyzer-failures/`.

There is no `autoGeneratePhraseQueries` in the flexible parser: an unquoted
term that analyzes to several positions is a conjunction, **never** a phrase
(`foo-bar` → `+foo +bar`). A single-token quoted string is a `TermQuery`.

#### 4.5.8 Boolean modifiers (`BooleanQuery2ModifierNodeProcessor`)

`usingAnd = true` (Oak's default operator). Pre-order:

* a `BooleanQueryNode` (any subclass: `OrQueryNode`, `AndQueryNode`,
  `StandardBooleanQueryNode`) whose **parent is also a `BooleanQueryNode`** is
  tagged *remove* — it is **flattened into the parent**, its own precedence
  discarded; otherwise it is tagged *root*;
* a non-boolean child of a parent that is an `AndQueryNode`, or whose class
  is **exactly** `BooleanQueryNode` (the implicit juxtaposition list), is
  tagged `MOD_REQ` unless it is a `ModifierQueryNode` with a modifier other
  than `MOD_NONE` (explicit `+`/`-` win).
* Children of an `OrQueryNode` or a `StandardBooleanQueryNode` (analyzer
  output) are **not** tagged → `SHOULD`.

Post-order on a *root*: its children list is rebuilt by recursively inlining
*remove*-tagged children's children; tagged nodes are wrapped in
`BooleanModifierNode(node, MOD_REQ)`.

Consequences (all reproduced by Lucene, regardless of what Oak's parser
thought):

* `a b` → `+a +b`.
* `a OR b` → `a b` (both `SHOULD`; the `OrQueryNode` is the root).
* `a b OR c` → `Query` = `BooleanQueryNode[a, Or[b, c]]` → flattened to
  `+a b c` — `b OR c` becomes **optional** (scoring only); a document with
  `a` alone matches. Oak's own parser reads it as `a AND (b OR c)`.
* `a OR b c` → `a b +c`.
* `(a OR b) c` → `+(a b) +c` (a `GroupQueryNode` is not a boolean node, so
  the inner `OrQueryNode` is a root of its own).
* `-a b` → `-a +b`; `a -b` → `+a -b`; `a OR -b` → `a -b`.

Builders (`qp/standard/builders/`): `BooleanQueryNode`/`OrQueryNode` →
`BooleanQueryNodeBuilder` (`new BooleanQuery()`, coord on);
`StandardBooleanQueryNode` → `new BooleanQuery(isDisableCoord())`; clause
occur from the child: `ModifierQueryNode` `MOD_REQ` → `MUST`, `MOD_NOT` →
`MUST_NOT`, `MOD_NONE`/non-modifier → `SHOULD`. A child whose built query is
`null` is skipped. `ModifierQueryNode`/`BooleanModifierNode` and
`GroupQueryNode` build to **their child's query** — so a lone top-level
`-a` builds to plain `TermQuery(a)`; Oak's `isNot()` wrapping (§4.3) restores
the negation. `BoostQueryNode` → child's query with `setBoost(value)`.
`FieldQueryNode` → `TermQuery`; `PrefixWildcardQueryNode` →
`PrefixQuery(text minus trailing '*')`; `WildcardQueryNode` →
`WildcardQuery(text)` — the escape flags are lost here, so an escaped `\*`
inside a term that is a wildcard for another reason is a **wildcard** too;
`FuzzyQueryNode` → `FuzzyQuery(term, FuzzyQuery.floatToEdits(sim, codePointCount), prefixLength 0)`
(`floatToEdits(2.0, n) = 2`); `TermRangeQueryNode` →
`TermRangeQuery.newStringRange(field, lower or null if "", upper or null if "", incl, incl)`;
`TokenizedPhraseQueryNode` → `PhraseQuery`; `MultiPhraseQueryNode` →
`MultiPhraseQuery`; `SlopQueryNode` → `setSlop`; `MatchNoDocsQueryNode` →
**`new BooleanQuery()`** (zero clauses); `MatchAllDocsQueryNode` →
`MatchAllDocsQuery`.

#### 4.5.9 Texts that analyze to nothing

* A token-less term among others (`hello \!` — `rewriteQueryText`
  escapes `!`, and a bare `!` is `NOT`, so `hello !` is a parse error —
  or `hello ...`): its
  `NoTokenFoundQueryNode` is tagged `MOD_REQ`, wrapped, eliminated by
  steps 14–15; a single surviving child is unwrapped by step 17 →
  `TermQuery(:fulltext:hello)`.
* The whole text token-less (`contains(*, '...')`, `contains(*, '!')`,
  rewritten `\!`):
  root → `MatchNoDocsQueryNode` → **empty `BooleanQuery`**, whose
  `toString` is `""`. Then:
  * if it is the only entry of `qs`, `performAdditionalWraps` treats it as
    "only MUST_NOT clauses" (vacuously) and adds `MatchAllDocsQuery` →
    `*:*` → **every document of the index matches**;
  * inside the `:fulltext` expansion it is a `SHOULD` sub-query of a
    non-empty boolean → matches nothing;
  * among several `qs` it is added as `MUST` → matches nothing.

  Whether the query engine re-filters such rows depends on the engine's
  handling of full-text conditions for full-text-index plans (other
  section); interop case 12 pins it.

### 4.6 Where Oak's parser and Lucene's disagree

| Text | Oak `FullTextParser` | Lucene (what the index does) |
|---|---|---|
| `a b OR c` | `a AND (b OR c)` | `+a b c` (b, c optional) |
| `a AND b` | terms `a`, `AND`, `b` | `+a +and +b` — the word "and" is required |
| `a NOT b` | terms `a`, `NOT`, `b` | `+a +not +b` |
| `'a b'` (single quotes inside the literal) | phrase `a b` | `+a +b` (apostrophes stripped by the tokenizer) |
| `"a b"~2` | syntax error → query fails | (never reached) |
| `a\*` | term `a*`, escaped | `a\*` → not a wildcard → analyzed `a` |
| `foo*bar\*` | — | `WildcardQuery(foo*bar*)` (escape lost) |
| `x<5` | term `x<5` | `TermRangeQuery x:[* TO 5}` on field **`x`** |
| `-a` alone | `not` term | `-` dropped by builder, restored by Oak (§4.3) |
| `a OR` | terms `a`, `OR` | `ParseException` → empty result, EXPLAIN fails |

### 4.7 `toString` forms (EXPLAIN `luceneQuery:` line)

EXPLAIN prints `"    " + getType() + "Query: " + getFulltextRequestString(...)`
(`FulltextIndex.getPlanDescription`), i.e. `    luceneQuery: ` followed by
`LuceneRequestFacade.toString()` = `luceneRequest.toString()` of the final
query from `getLuceneRequest(plan, augmentorFactory, null)` (reader `null`:
`mlt?` builds nothing, reference constraints use the placeholder
`TermQuery(new Term("*", uuid))`). `Query.toString()` = `toString("")`, so
every field name is printed. Per class (`lucene/search/*.toString(String field)`),
`B(x)` = `ToStringUtils.boost(x)` = `""` if `x == 1.0f` else `"^" + Float.toString(x)`:

| Query | Form |
|---|---|
| `TermQuery` | `field:text` + `B(boost)` |
| `BooleanQuery` | `(` if `boost != 1.0` or `minShouldMatch > 0`; clauses joined by `' '`, each prefixed `-` (`MUST_NOT`), `+` (`MUST`) or nothing (`SHOULD`); a sub-`BooleanQuery` is wrapped in `(`…`)` (in addition to its own parens if boosted); a `null` sub-query would print `null`, but no Oak path builds one (below); then `)` ; `~n` if `minShouldMatch > 0`; `B(boost)`. Zero clauses → `""`. |
| `PhraseQuery` | `field:"` + per position 0..maxPosition the term(s) (`a|b` if several at one position, `?` for a gap) joined by `' '` + `"` + `~slop` if non-zero + `B`. No terms: `field` is `null` (no prefix) and `maxPosition` 0 → `"?"` |
| `MultiPhraseQuery` | `field:"` + per entry `(t1 t2)` or `t`, `? ` for each skipped position + `"` + `~slop` + `B`; a `null` field (no arrays) prints `null:` |
| `PrefixQuery` | `field:prefix*` + `B` |
| `WildcardQuery` | `field:pattern` + `B` |
| `FuzzyQuery` | `field:text~maxEdits` + `B` |
| `RegexpQuery` | `field:` + `/` + text + `/` + `B` (native queries only, §4.5.5) |
| `TermRangeQuery` | `field:` + `[`/`{` + lower (`*` if null, `\*` if literally `*`) + ` TO ` + upper + `]`/`}` + `B` |
| `NumericRangeQuery` | `field:` + `[`/`{` + `min.toString()` (`*` if null) + ` TO ` + max + `]`/`}` + `B` (Java `Long`/`Integer`/`Double.toString`) |
| `MatchAllDocsQuery` | `*:*` + `B` |
| `ConstantScoreQuery` | `ConstantScore(` + inner + `)` + `B`; a `MultiTermQueryWrapperFilter` inner prints `query.toString()`, i.e. with the field `""` whatever the argument |

Every `field:` prefix is printed only when the query's field differs from
the `toString` argument; Oak's EXPLAIN passes `""`, so only the classic
parser's default field `""` (native `lucene` queries, §6.7) goes unprinted.
`Term.text()` decodes the bytes as strict UTF-8 and, for bytes that are not
well-formed, prints `BytesRef.toString()`: `[` + each byte as lower-case hex
without leading zeros, space-separated + `]`.

**No `null` clause reaches `toString`.** `BooleanClause` accepts a `null`
query, but no Oak 1.90.0 path that EXPLAIN or a search reaches adds one
(established from the Apache source, task 1343 of plan 0013):

* `LucenePropertyIndex.getFullTextQuery` returns `null` (and its `FullTextAnd`/`FullTextOr`
  visitors would add that `null` as a clause) only when the 3-argument
  `tokenToQuery` returns `null`. That needs a `null` analyzer or a `null`
  `StandardQueryParser.parse` result. `LuceneIndexDefinition.createAnalyzer`
  never returns `null`; its default is `LuceneIndexConstants.ANALYZER`, and
  `NodeStateAnalyzerFactory.createInstance` either builds an analyzer or throws.
  `QueryParserHelper.parse` returns the root's builder tag. The only builder that
  answers `null` is `DummyQueryNodeBuilder`, for a `NumericQueryNode`. That
  node is created only under a `NUMERIC_CONFIG`, which Oak never sets.
  `RemoveDeletedQueryNodesProcessor` turns a deleted root into
  `MatchNoDocsQueryNode`, which builds an empty `BooleanQuery`. Both
  boolean node builders skip a child whose tag is `null`.
* The augmentor's sub-query, `MoreLikeThisHelper`, `SimSearchUtils` and
  every `qs` entry from a property restriction or a sort are added only when
  they are non-`null`, or are freshly constructed queries.
* The classic `QueryParser` (native queries) drops a `null` term query in
  `QueryParserBase.addClause` and answers an empty `BooleanQuery` for a
  `null` top-level query.
* `LuceneIndex` (compatVersion 1, §3.9) adds no `null` clause either: its
  `getFullTextQuery` visitors add what its own `tokenToQuery` returns, which
  is never `null` (no token answers an empty `BooleanQuery`), and a `null`
  token list from `tokenize`'s caught `IOException` throws a
  `NullPointerException` before any clause is added (re-checked by task 1358
  of plan 0013).

One gap is left, and no real analyzer reaches it. The classic parser's
`createFieldQuery` builds an unquoted text whose first token has position
increment 0 and that spans several positions with `currentQuery = null`.
It adds that `null` as a `SHOULD` clause of the first position's nested
`BooleanQuery(disableCoord=true)`. `toString` prints it as `null`
(`(null t0) t1`), and a search throws `NullPointerException` in
`BooleanQuery.rewrite`.

Every Lucene 4.7.2 class that drops a token carries its increment:
`FilteringTokenFilter`, the `CodepointCountFilter` inside
`NGramTokenFilter`, and `EdgeNGramTokenFilter`. Other filters turn a leading
0 into 1. So no factory chain starts at 0. The probe in
`crates/froe/tests/fixtures/lucene-query-analyzer-failures/` shows this:
Synonym "a, bb" followed by NGram 2–2 gives `bb/1`. froe nonetheless
carries the form as `Query::Null`, which only the classic parser builds,
and replays the probe's scripted analyzer.

The standard parser instead throws `IllegalArgumentException` ("This node
does not support this action."), and a quoted text builds a phrase from
position −1.

`Float.toString` for boosts: `2.0`, `0.5`, `1.0E-4` (the dynamic-boost
weight), shortest repr that round-trips the float (Java's algorithm, not
Rust's `{}` — e.g. Rust prints `0.0001`; froe must emit `1.0E-4`).

### 4.8 Worked examples

Assume a definition whose `nt:base` rule has no node-scope analyzed
properties, `OakAnalyzer`, no `dynamicBoostLite`, the stock augmentor, and a
filter with no other restriction (so `qs` = the full-text query alone).

1. `contains(*, 'hello world')` — Oak: `And["hello","world"]`, `isNot` false.
   Lucene: `BooleanQueryNode[hello, world]` → both `MOD_REQ` →
   `BooleanQuery{MUST TermQuery(:fulltext,hello), MUST TermQuery(:fulltext,world)}`.
   `luceneQuery: +:fulltext:hello +:fulltext:world`.
2. `contains(*, '"hello world"')` — `QuotedFieldQueryNode` → 2 tokens, 2
   positions → `PhraseQuery{(:fulltext,hello)@0, (:fulltext,world)@1}`.
   `luceneQuery: :fulltext:"hello world"`.
3. `contains(*, 'hello OR world')` — `OrQueryNode` root →
   `BooleanQuery{SHOULD hello, SHOULD world}`.
   `luceneQuery: :fulltext:hello :fulltext:world`.
4. `contains(*, '-hello world')` — Oak: `And[-"hello","world"]`, `isNot`
   false. Lucene: `[Mod(NOT,hello), world]` → `BooleanQuery{MUST_NOT hello, MUST world}`.
   Sole query, has a non-`MUST_NOT` clause → unchanged.
   `luceneQuery: -:fulltext:hello +:fulltext:world`. With another `qs`
   entry (say a node-type clause `T`) → `unwrapMustNot` → outer
   `BooleanQuery{MUST_NOT hello, MUST world, MUST T}`:
   `-:fulltext:hello +:fulltext:world +(…T…)`.
5. `contains(*, '-hello')` — Lucene builds `TermQuery(hello)` (modifier
   dropped); Oak `isNot` → `BooleanQuery{MUST_NOT hello}`; sole → plus
   `MatchAllDocsQuery SHOULD`: `luceneQuery: -:fulltext:hello *:*`.
6. `contains([title], 'foo*')` — field `full:title`; `PrefixWildcardQueryNode`
   (lower-cased, not analyzed) → `PrefixQuery(full:title, "foo")`, rewrite
   `CONSTANT_SCORE_AUTO_REWRITE_DEFAULT`. `luceneQuery: full:title:foo*`.
   `contains([title], 'Foo*')` gives the same (locale lower-casing).
7. `contains(*, 'a:b')` — rewritten `a\:b`; one `TERM` with text `a:b`
   (escaped colon); analyzed by `OakAnalyzer`: the standard tokenizer keeps
   `a:b` as one word (`:` is a UAX#29 MidLetter), the word-delimiter filter
   splits it into `a`, `b` at successive positions (`lucene-oak-analysis.md`
   §4) → unquoted, 2 positions → `+:fulltext:a +:fulltext:b`, which, being
   a `GroupQueryNode` at the root, prints without outer parens:
   `luceneQuery: +:fulltext:a +:fulltext:b`.
8. `contains(*, 'foo^2 bar')` — `[Boost(foo,2.0), bar]` → both `MOD_REQ` →
   `+:fulltext:foo^2.0 +:fulltext:bar`. (Oak's `fulltextCondition:` line:
   `"foo"^2 "bar"`.)
9. Same as 1 with a rule property `title` (`nodeScopeIndex`, `analyzed`,
   `boost = 2.0`): `in = {SHOULD (+full:title:hello +full:title:world)^2.0, SHOULD (+:fulltext:hello +:fulltext:world)}`:
   `luceneQuery: ((+full:title:hello +full:title:world)^2.0) (+:fulltext:hello +:fulltext:world)`.
   With a single word `hello`: `full:title:hello^2.0 :fulltext:hello`.
10. With `dynamicBoostLite = true`, `contains(*, 'hello')`:
    `BooleanQuery{SHOULD TermQuery(:fulltext,hello), SHOULD TermQuery(simtags,hello)^1.0E-4}`:
    `:fulltext:hello simtags:hello^1.0E-4`.
11. SQL `contains(a, 'x') and not contains(b, 'y')`: `FullTextAnd[C(a,"x"), C(b,"-y", isNot)]`
    → `{MUST full:a:x, MUST_NOT full:b:y}` (the single-`MUST_NOT` child is
    unwrapped): `+full:a:x -full:b:y`.

---

## 5. Lucene 4.7.2 search semantics froe must reproduce

> This section covers what happens
> **after** `LucenePropertyIndex` has built a `org.apache.lucene.search.Query`:
> the searcher, the weight and scorer tree, the floating-point arithmetic, the
> collectors, paging, sorting, and what froe's reader must be able to read to
> do the same. How the `Query` itself is built from a `Filter` is §3 and §4's.

Java sources are the Lucene sources `oak-lucene` 1.90.0 vendors, under
`oak-lucene/src/main/java/org/apache/lucene/` (prefix elided, so
`search/BooleanQuery.java`), read from tag `jackrabbit-oak-1.90.0`. Oak's
own classes are under
`oak-lucene/src/main/java/org/apache/jackrabbit/oak/plugins/index/lucene/`
(cited by class name). The query parser and `MoreLikeThis` are **not**
vendored: they come from `lucene-queryparser-4.7.2` and
`lucene-queries-4.7.2`, which the bundle embeds; cited as
`queryparser/...` and `queries/mlt/...`.

**Notation.** `f32(x)` is Java's `float` rounding, `f64` Java `double`.
Every formula below is written in Java's evaluation order, left to right,
with the operand types Java uses; a `float * float` is one IEEE binary32
multiply (round-to-nearest-even), a `(float)` cast of a double is one
rounding. Java has no fused multiply-add and no extended precision on the
JVMs in question (`strictfp` is the default since Java 17), so a Rust port
that performs the same operations in the same order on `f32`/`f64`
reproduces the bits — **except** for `Math.log` (§5.4.2).

---

### 5.1 The searcher Oak builds

`LuceneIndexNodeManager.createReader(List<LuceneIndexReader> nrtReaders)`:

* one persisted reader and no NRT readers → that reader itself
  (`DirectoryReader.open(directory)` in `reader/DefaultIndexReader`);
* otherwise `new MultiReader(readerArr, false)` over
  `chainedIterable(readers, nrtReaders)` — **persisted readers first, NRT
  readers after**.

`createHolder` wraps it as `new IndexSearcher(reader)` — executor `null`,
so every search runs single-threaded over `leafContexts`
(`IndexSearcher(IndexReaderContext, ExecutorService)`:
`leafSlices = executor == null ? null : ...`). No similarity is set
anywhere in `oak-lucene` (no `setSimilarity` call): the searcher uses
`IndexSearcher.defaultSimilarity = new DefaultSimilarity()`.

**Leaf order and `docBase`.** `StandardDirectoryReader.open` creates one
`SegmentReader` per `SegmentInfos` entry and stores it at
`readers[i]` for `sis.info(i)`, so leaves are in **`segments_N` order**.
`BaseCompositeReader` sets `starts[i]` to the running sum of the previous
sub-readers' `maxDoc()`; `CompositeReaderContext.build` assigns each leaf
`docBase = starts[i]` and `ord` = its index in `leaves()`. For a
`MultiReader` the sub-readers' leaves are flattened in sub-reader order,
docBase continuing across them. A **global doc id** is
`docBase + segment-local doc`; it is the tie-breaker in every collector
below, so leaf order is result order for equal scores.

**What froe can know.** Offline, froe sees only the persisted reader: the
last commit under `:data`. NRT readers (`hybrid/NRTIndex.createReader`,
`DirectoryReader.open(indexWriter, false)`) live in the running JVM's
local index directory and are never in the segment store. They change
both the **result set** (documents added since the last async cycle) and
the **scores of every document** (they add to `maxDoc` and to `docFreq`,
§5.4). See §5.14.

**Deleted documents.** Each `SegmentReader.getLiveDocs()` is the segment's
`.del` (`Lucene40LiveDocsFormat`, `BitVector`), or `null` when
`delGen == -1`. `IndexSearcher.search(List, Weight, Collector)` passes
`ctx.reader().getLiveDocs()` as `acceptDocs` to `Weight.scorer`; every
postings enum filters by it. Deleted documents are **not** removed from
statistics (§5.4).

---

### 5.2 How Oak drives the searcher: batches and pages

`LucenePropertyIndex.query` → `LuceneResultRowIterator.loadDocs()`:

1. `getCurrentSearcher(indexNode)`: held for the cursor's life; if the
   `LuceneIndexNode` id changes (new async generation), `lastDoc = null`
   and the query **restarts from the top** (`rewoundCount++`). Offline this
   never happens.
2. Query: `getLuceneRequest(plan, augmentorFactory, reader)`; sort:
   `getSort(plan)` (§5.7.2).
3. First batch: `searcher.search(query, nextBatchSize)` or
   `searcher.search(query, nextBatchSize, sort)`. Later batches:
   `searcher.searchAfter(lastDoc, query, nextBatchSize[, sort])`.
4. `nextBatchSize` starts at `LUCENE_QUERY_BATCH_SIZE = 50` and after
   **every** search becomes `(int) Math.min(nextBatchSize * 2L, 100000)`:
   50, 100, 200, …, 51200, 100000, 100000, …
5. Every `ScoreDoc` of the batch is converted (`convertToRow`: stored
   `:path` via `PathStoredFieldVisitor`, `""` → `/`, path transform,
   `shouldInclude`); `lastDocToRecord` is the **last ScoreDoc of the batch
   whether or not it produced a row**. If no row survived and the batch was
   non-empty, the loop searches again after it (same batch growth).
6. Any exception inside `loadDocs` — `TooManyClauses`, the doc-values
   "Type mismatch" `IllegalStateException` (§5.7.3), a phrase on a field
   without positions (§5.5.7) — is caught by
   `catch (Exception e) { LOG.warn("query [{}] via {} failed.", ...) }` and
   the batch yields **no rows**; if it is the first batch, the query
   returns nothing, silently.

**Page boundaries do not change the order.** Within one searcher, every
document's score is a deterministic function of the document and the
normalized weight (the weight is rebuilt per call by
`createNormalizedWeight`, from the same statistics, so it is bit-identical
each time). Both collectors (§5.7) impose a strict total order — score
descending then global doc ascending, or sort keys then global doc
ascending — and `searchAfter` skips exactly the prefix up to and including
`after` in that order. Concatenating the batches therefore equals one
search with `n = ∞`. froe may compute the full ordered list once; the batch
sizes matter only for (a) the number of `explain`/excerpt calls and (b)
where a mid-query exception would truncate the result (not reachable
offline except via §5.7.3, which fails on the first batch).

One caveat, verified: the scorer *type* chosen for the first batch and for
`searchAfter` batches is the same (both collectors of a pair report the same
`acceptsDocsOutOfOrder`, §5.7), so the float path, and hence the order, is
the same across batches.

---

### 5.3 `createNormalizedWeight`

`IndexSearcher.createNormalizedWeight(Query)`:

```
query  = rewrite(query)              // loop query.rewrite(reader) to a fixpoint
weight = query.createWeight(this)
v      = weight.getValueForNormalization()          // float
norm   = getSimilarity().queryNorm(v)               // float
if (Float.isInfinite(norm) || Float.isNaN(norm)) norm = 1.0f
weight.normalize(norm, 1.0f)
```

`DefaultSimilarity.queryNorm(s) = (float)(1.0 / Math.sqrt(s))` — `s`
widened to double, `Math.sqrt` is correctly rounded, one division, one
cast. `v == 0` gives `+Inf` → `norm = 1.0f`.

#### 5.3.1 Rewrites that change the tree

* `BooleanQuery.rewrite`: if `minNrShouldMatch == 0 && clauses.size() == 1`
  and the clause is not `MUST_NOT`, the query **is replaced by its rewritten
  clause** with boost `getBoost() * query.getBoost()` (clone first if the
  clause's rewrite was a no-op). A single `MUST` or single `SHOULD` clause is
  therefore unwrapped; coord disappears with it. Otherwise each clause is
  rewritten and the BooleanQuery is cloned only if one changed.
* `PhraseQuery.rewrite`: no terms → empty `BooleanQuery` with the boost;
  one term → `TermQuery` with the boost; else unchanged.
* `MultiPhraseQuery.rewrite`: no arrays → empty `BooleanQuery` with the
  boost; one array → `new BooleanQuery(true)` (coord disabled) of one
  `SHOULD TermQuery` (boost 1) per term, with the boost; else unchanged.
* `MultiTermQuery` (Prefix, Wildcard, TermRange, NumericRange) → §5.6.
* `ConstantScoreQuery.rewrite`: rewrites its inner query, re-wrapping with
  the same boost if it changed. Over a filter it is unchanged unless the
  filter is a `QueryWrapperFilter`, which Oak never builds.
* `TermQuery`, `MatchAllDocsQuery`: `Query.rewrite`'s default, unchanged.
* `IndexSearcher.rewrite` loops until a step returns the same object; a
  single-clause `BooleanQuery` always returns a different one (the rewritten
  clause, or a clone of it to carry the boost, or the clause itself), so the
  loop goes on into the clause.

#### 5.3.2 `getValueForNormalization` and `normalize`, per weight

| Weight | `getValueForNormalization()` | `normalize(norm, tlb)` |
| --- | --- | --- |
| `TermQuery.TermWeight` → `TFIDFSimilarity.IDFStats` | `qw * qw` where `qw = idf * boost` (set in the `IDFStats` constructor) | `queryNorm = norm * tlb; qw = qw * queryNorm; value = qw * idf` |
| `PhraseQuery.PhraseWeight` | same `IDFStats`, with `idf` = sum of the terms' idfs (§5.4.3) | same |
| `BooleanQuery.BooleanWeight` | `sum = 0.0f; for each clause i in order: s = w_i.value(); if (!prohibited) sum += s;` then `sum *= getBoost() * getBoost()` (i.e. `sum = sum * (b*b)`) | `tlb = tlb * getBoost()`; `w.normalize(norm, tlb)` for **every** clause weight, prohibited included |
| `ConstantScoreQuery.ConstantWeight` | `qw = getBoost(); return qw * qw` (the inner weight's value is ignored) | `queryNorm = norm * tlb; qw = qw * queryNorm;` inner weight normalized with `(norm, tlb)` but ignored |
| `MatchAllDocsQuery.MatchAllDocsWeight` | `qw = getBoost(); return qw * qw` | `queryNorm = norm * tlb; qw = qw * queryNorm` |

`IDFStats.value` is the per-term multiplier every score of that term uses
(§5.5.1). Spelled out for a term under nested BooleanQueries with boosts
`b_1 … b_k` from the root down and own boost `b`:

```
idf   = f32 (§5.4.2)
qw0   = idf * b                                    // f32
tlb   = ((1.0f * b_1) * b_2) ... * b_k             // f32, root first
qn    = norm * tlb                                 // f32
qw    = qw0 * qn                                   // f32
value = qw * idf                                   // f32
```

and the constant score of a `ConstantScoreQuery`/`MatchAllDocsQuery` with
own boost `b` is `b * (norm * tlb)`. A lone top-level `MatchAllDocsQuery`
(boost 1) scores `1.0f * (1.0f * 1.0f) = 1.0f`; a lone constant-score
query with boost `b` scores `b * f32(1/sqrt(b*b))`, which is **not always
exactly 1.0f** — compute it, do not assume it.

---

### 5.4 Statistics

#### 5.4.1 What is counted

* `TermQuery.createWeight` → `TermContext.build(topReaderContext, term)`:
  for each leaf in order, `fields.terms(field).iterator().seekExact(bytes)`;
  if found, `register(termState, ctx.ord, termsEnum.docFreq(),
  termsEnum.totalTermFreq())`, which **sums `docFreq` as int** across
  leaves (and `totalTermFreq`, which becomes −1 if any leaf has −1).
  `TermsEnum.docFreq()` is the dictionary's stored count — **deleted
  documents included**.
* `IndexSearcher.collectionStatistics(field)` →
  `new CollectionStatistics(field, reader.maxDoc(), …)`; `maxDoc()` of the
  top reader = sum of segment `maxDoc` (= `.si` document count),
  **deleted documents included**, NRT sub-readers included.
* `IndexSearcher.termStatistics` → `new TermStatistics(bytes,
  context.docFreq(), context.totalTermFreq())`.

`DefaultSimilarity` uses only `maxDoc` and `docFreq`; `docCount`,
`sumDocFreq`, `sumTotalTermFreq` are read but unused. A term absent from
every leaf still builds a weight (docFreq 0) and contributes to `v`.

#### 5.4.2 `idf`

`DefaultSimilarity.idf(long docFreq, long numDocs)`:

```
(float)(Math.log(numDocs / (double)(docFreq + 1)) + 1.0)
```

`numDocs` is `maxDoc` (long → double in the division), `docFreq + 1` is a
long add then a double cast; one double division, `Math.log`, a double add,
one cast.

**`Math.log` is not `StrictMath.log`.** On HotSpot (JDK 21 in the image)
`Math.log` is an intrinsic whose result may differ from fdlibm and from a
correctly rounded log by up to 1 ulp in double. The subsequent `+ 1.0` and
cast to float absorb almost all such differences, but not provably all. froe
should use a correctly rounded `ln` (e.g. a CORE-MATH port) and record any
mismatch the interop suite finds against the image's architecture as a
known residual (§5.14).

#### 5.4.3 Phrase idf

`TFIDFSimilarity.idfExplain(CollectionStatistics, TermStatistics[])`:
`idf = 0.0f; for each term in the phrase's term order: idf += idf(df_i, maxDoc)`
(float adds, phrase order as added, not sorted).

---

### 5.5 Scorers and their arithmetic

`IndexSearcher.search(List<AtomicReaderContext>, Weight, Collector)`:

```
for ctx in leaves:
    collector.setNextReader(ctx)
    scorer = weight.scorer(ctx, !collector.acceptsDocsOutOfOrder(), true, ctx.reader().getLiveDocs())
    if (scorer != null) scorer.score(collector)
```

(Lucene 4.7 has no `BulkScorer`; `topScorer = true` plays its role.)
`Scorer.score(Collector)` default: `setScorer(this)`, then `collect(doc)`
for each `nextDoc()` — doc ids ascending.

**Which collector is in-order.** `IndexSearcher` creates its collectors
with `docsScoredInOrder = !weight.scoresDocsOutOfOrder()`. Only
`BooleanWeight.scoresDocsOutOfOrder()` can be `true` — when the
BooleanQuery has **no `MUST` clause** — and `ConstantWeight` forwards its
inner weight's answer. Every other weight returns `false` (the `Weight`
default).

#### 5.5.1 `TermScorer`

`TermWeight.scorer`: `null` when the leaf has no term state; else
`new TermScorer(this, termsEnum.docs(acceptDocs, null),
similarity.simScorer(stats, context))`. `docs(…, null)` requests
`FLAG_FREQS`; for a `DOCS_ONLY` field `freq()` returns 1.

`TFIDFSimScorer.score(doc, freq)`:

```
raw = tf(freq) * weightValue            // tf = (float)Math.sqrt(freq); weightValue = IDFStats.value
return norms == null ? raw : raw * decodeNormValue(norms.get(doc))
```

`norms = context.reader().getNormValues(field)` — **per leaf**: `null`
when the field omits norms *in that segment* or is absent from it.
`DefaultSimilarity.decodeNormValue(long n) = NORM_TABLE[(int)(n & 0xFF)]`,
`NORM_TABLE[i] = SmallFloat.byte315ToFloat((byte) i)`:

```
b == 0 → 0.0f
else Float.intBitsToFloat(((b & 0xff) << 21) + ((63 - 15) << 24))
```

So a document whose norm byte is 0 scores 0.0 for that term (it still
matches). Which Oak fields have norms is in `lucene-4-7-codec.md` §1.4 and
`froe::index::lucene::codec::norms` (`:fulltext`, `fullnode:*`,
`:ancestors`, `sim*`; not `full:*`, `:spellcheck`, nor property fields).
Note that a path restriction's `TermQuery(:ancestors, path)` is therefore a
**scored, norm-carrying** clause: its contribution falls with depth.

`tf(freq)` with `freq` an int widened to float, `Math.sqrt` on its double
widening, cast to float.

#### 5.5.2 `BooleanWeight.scorer` — the selection

```
for each clause (weights in clause order):
    sub = w.scorer(ctx, true, false, acceptDocs)       // children always in-order, never top
    if sub == null: if clause.isRequired(): return null; else skip
    else bucket into required / prohibited / optional (clause order kept)

if (!scoreDocsInOrder && topScorer && required.isEmpty() && minNrShouldMatch <= 1)
    return new BooleanScorer(...)                                  // "BS1", §5.5.4
if (required.isEmpty() && optional.isEmpty()) return null
if (optional.size() < minNrShouldMatch) return null
if (optional.isEmpty() && prohibited.isEmpty())
    return new ConjunctionScorer(this, required, disableCoord ? 1f : coord(required.size(), maxCoord))
if (required.isEmpty() && prohibited.isEmpty() && minNrShouldMatch <= 1 && optional.size() > 1)
    return new DisjunctionSumScorer(this, optional, coord[0..optional.size()])  // coord[i] = coord(i, maxCoord)
return new BooleanScorer2(...)                                     // §5.5.5
```

`maxCoord` = number of non-prohibited **clauses** (counted in the
`BooleanWeight` constructor, so clauses whose scorer is `null` still
count). `BooleanWeight.coord(overlap, maxOverlap) = maxOverlap == 1 ? 1F :
overlap / (float) maxOverlap` (int → float, one division). `disableCoord`
is a `BooleanQuery` constructor flag: `new BooleanQuery()` (all of Oak's own
queries) has coord **enabled**; the auto-rewrite's and the parser's
`StandardBooleanQueryNode` ones may disable it (§5.6.1, §5.10).

So BS1 is used exactly when the query, **at the top of the tree** (or
directly under a top-level `ConstantScoreQuery`), is a BooleanQuery with no
`MUST` clause — Oak's IN lists (`in.add(..., SHOULD)`), the NOT wrap
(`MatchAllDocsQuery` SHOULD + `MUST_NOT`, `performAdditionalWraps`), the
node-type disjunction, `MoreLikeThis` — whenever it is not nested in a
`MUST`.

#### 5.5.3 `ConjunctionScorer`

Constructor: wraps each scorer as `DocsAndFreqs(scorer)` with
`cost = scorer.cost()`, then `ArrayUtil.timSort(docsAndFreqs, by
Long.signum(o1.cost - o2.cost))` — **stable**, so equal costs keep clause
order. `score()`:

```
float sum = 0.0f;
for (DocsAndFreqs d : docsAndFreqs)  sum += d.scorer.score();   // cost order
return sum * coord;
```

Because float addition is not associative, the cost order is part of the
result. Costs, by scorer (each is the segment-local value):

| Scorer | `cost()` |
| --- | --- |
| `TermScorer` | `docsEnum.cost()` = the term's **segment** `docFreq` (`Lucene41PostingsReader` enums) |
| `ExactPhraseScorer` | `postings[0].postings.cost()` after sorting by `PostingsAndFreq.compareTo` (docFreq asc, then position, then terms) = min docFreq |
| `MatchAllScorer` | segment `maxDoc` |
| `ConstantScorer` | `docIdSetIterator.cost()`: filter path → `FixedBitSet` iterator → `numBits` = segment `maxDoc`; query path → the inner scorer's cost |
| `ConjunctionScorer` | `lead.scorer.cost()` (the cheapest) |
| `DisjunctionScorer` | sum of the sub-scorers' costs (current heap) |
| `BooleanScorer2` | `countingSumScorer.cost()` |
| `ReqExclScorer`, `ReqOptSumScorer` | `reqScorer.cost()` |
| `BooleanScorer` | `Integer.MAX_VALUE` (never a child) |

#### 5.5.4 `BooleanScorer` (BS1, out of order)

Constructor (`search/BooleanScorer.java`): for each optional scorer in
order, `if (scorer.nextDoc() != NO_MORE_DOCS)` push a `SubScorer` **at the
head** of the linked list; then the same for prohibited scorers with mask
`PROHIBITED_MASK = 1`. The list is therefore *prohibited (reverse order),
then optional (reverse order)*. `coordFactors[i] = disableCoord ? 1.0f :
weight.coord(i, maxCoord)` for `i in 0..=optional.size()`.

`score(collector, Integer.MAX_VALUE, -1)` works in windows of
`BucketTable.SIZE = 2048` documents: each sub-scorer in list order scores
its documents `< end` into a bucket table indexed `doc & 2047`
(`BooleanScorerCollector.collect`): the first scorer to touch a doc sets
`bucket.score = scorer.score()` (float → **double**), `bits = mask`,
`coord = 1`; later ones do `bucket.score += scorer.score()` (double add),
`bits |= mask`, `coord++`. Buckets are then visited and, if not
prohibited and `coord >= minNrShouldMatch`, collected with

```
bs.score = current.score * coordFactors[current.coord];   // double * float → double
BucketScorer.score() = (float) score
```

Within a window the collection order is the reverse of first-touch order —
**not ascending**. The out-of-order collectors (§5.7) make the final order
independent of that, so only the **summation order** matters: for a doc,
`((double)s_last + s_{last-1}) + …` over the optional clauses in reverse
clause order (prohibited scorers also add, but the doc is then dropped).

Contrast with `DisjunctionSumScorer` (§5.5.5) for the same SHOULD clauses
nested under a `MUST`: there the score is `(float)sum * coord` (cast first,
float multiply). With one matching clause both give the correctly rounded
product of the same two floats and agree; with ≥ 2 matching clauses the
double rounding can differ in the last bit. froe must choose the scorer by
§5.5.2, not by query shape.

#### 5.5.5 `DisjunctionSumScorer`, `BooleanScorer2` and friends

`DisjunctionScorer` keeps the sub-scorers in a binary min-heap on
`docID()` (`heapify`, `heapAdjust`, `heapRemoveRoot`; initial array = the
optional scorers in clause order, all at doc −1). `nextDoc`/`advance`
advance the root and re-adjust until the root moves past the current doc.
`DisjunctionSumScorer.afterNext()`:

```
doc = subScorers[0].docID(); score = subScorers[0].score() (→ double); nrMatchers = 1
countMatches(1); countMatches(2)
countMatches(r): if r < numScorers && subScorers[r].docID() == doc:
                     nrMatchers++; score += subScorers[r].score(); countMatches(2r+1); countMatches(2r+2)
score() = (float) score * coord[nrMatchers]
```

The summation order is the heap's pre-order over the matching sub-heap, so
froe must port the heap verbatim (including the tie behaviour of
`heapAdjust`: a child replaces the parent only when strictly smaller,
left preferred unless right is strictly smaller than left).

`BooleanScorer2` (`makeCountingSumScorer`) composes:

* no required: `optional.size() > max(1, minNrShouldMatch)` → counting
  `DisjunctionSumScorer` (score `(float) score`, no coord) or, for
  `minNrShouldMatch > 1`, `MinShouldMatchSumScorer`; one optional →
  `SingleMatchScorer`; otherwise a counting `ConjunctionScorer` over the
  optional scorers;
* some required: if `optional.size() == minNrShouldMatch` all become one
  counting conjunction; else the required part (`SingleMatchScorer` for
  one, counting conjunction otherwise) and, for `minNrShouldMatch == 0`,
  `ReqOptSumScorer(addProhibited(req), opt)` where `opt` is a
  `SingleMatchScorer` or a counting disjunction; for
  `minNrShouldMatch > 0`, `addProhibited` of a *non-counting*
  `ConjunctionScorer(req, countingDisjunction(optional, minNrShouldMatch))`
  (`dualConjunctionSumScorer`, coord `1f`, its two parts summed in cost
  order);
* `addProhibitedScorers`: `ReqExclScorer(req, single prohibited or
  MinShouldMatchSumScorer(prohibited))`.

Arithmetic: `ReqOptSumScorer.score()` = `reqScore + optScorer.score()`
(float) when the optional scorer is on the doc, else `reqScore`;
`ReqExclScorer.score()` = the required score; the outer
`BooleanScorer2.score()`:

```
coordinator.nrMatchers = 0
float sum = countingSumScorer.score()            // children increment nrMatchers
return sum * coordinator.coordFactors[coordinator.nrMatchers]
```

with `coordFactors[i] = disableCoord ? 1.0f : coord(i, maxCoord)` for
`i in 0..=optional.size()+required.size()`. For Oak's usual top-level shape
(all `MUST`) the conjunction's coord is `coord(n, n) = n/(float)n = 1.0f`
exactly.

#### 5.5.6 Constant scores

`ConstantScoreQuery.ConstantScorer.score()` returns `theScore =
ConstantWeight.queryWeight` (§5.3.2); `MatchAllScorer` returns its
`queryWeight` and iterates `0..maxDoc` skipping `!acceptDocs.get(doc)`.

#### 5.5.7 Phrases

`PhraseWeight.scorer`: for each term, `te.docsAndPositions(liveDocs, null,
FLAG_NONE)`; a term absent from the leaf → `null` scorer; a field indexed
without positions → **`IllegalStateException`** ("was indexed without
position data"), which Oak's `loadDocs` swallows (§5.2). Slop 0 →
`ExactPhraseScorer`; `freq` = number of positions `p` at which every term
`i` occurs at `p + position_i` (each `ChunkState` offset is
`-position_i`); `score() = docScorer.score(docID, freq)` with the phrase
`IDFStats` (§5.4.3). Slop > 0 → `SloppyPhraseScorer`, `freq = Σ
sloppyFreq(matchLength)` with `DefaultSimilarity.sloppyFreq(d) = 1.0f / (d +
1)`; Oak's own queries never set a slop; only a user `"…"~N` through the
parser does (§5.10). Positions are those written by the analyzer chain
(`lucene-oak-documents.md`); froe must read `.pos`.

---

### 5.6 Multi-term queries

#### 5.6.1 Rewrite

`MultiTermQuery.rewriteMethod` defaults to
`CONSTANT_SCORE_AUTO_REWRITE_DEFAULT` (`ConstantScoreAutoRewrite`, the
parser sets the same, `StandardQueryConfigHandler`):

```
docCountCutoff = (int) ((0.1 / 100.) * reader.maxDoc())      // 0.1 PERCENT, not 10%
termCountLimit = Math.min(BooleanQuery.getMaxClauseCount(), 350)
for each leaf, each accepted term:  pendingTerms.add(term); docVisitCount += docFreq
    if (pendingTerms.size() >= termCountLimit || docVisitCount >= docCountCutoff) → cut off
cut off   → CONSTANT_SCORE_FILTER_REWRITE: ConstantScoreQuery(MultiTermQueryWrapperFilter(q)), boost = q.getBoost()
otherwise → ConstantScoreQuery(BooleanQuery(disableCoord=true){ TermQuery(t) SHOULD for t in sorted pendingTerms }), boost = q.getBoost()
```

With `maxDoc < 1000`, `docCountCutoff == 0` and the very first term cuts
off: small indexes always take the filter path. Both paths match **the
same documents** (union of the accepted terms' postings, minus deleted) and
score **the same constant** (§5.5.6); they differ only in `cost()`
(§5.5.3: `maxDoc` vs. the inner scorer's cost), which reorders a
surrounding conjunction's float sum. froe must evaluate the cutoff exactly
(it depends on `maxDoc`, docFreqs summed **in leaf order**, and the term
count) to pick the cost.

`BooleanQuery.maxClauseCount` is static, default 1024, but Oak sets it
from the OSGi property `booleanClauseLimit`
(`LuceneIndexProviderService`, default
`PROP_BOOLEAN_CLAUSE_LIMIT_DEFAULT = 1024`). Exceeding it while building
(`BooleanQuery.add` → `TooManyClauses`) fails the query → empty (§5.2).
Observed in the image (task 1318, `crates/froe-cli/tests/interop/query/oracle.rs` `image_facts`): the limit
reads 1024, a full-text `OR` of 1024 terms answers, and one of 1025 answers
no rows and no exception (the log shows `maxClauseCount is set to 1024`).

#### 5.6.2 Which terms each accepts

All comparisons are on the term's bytes (UTF-8) with `BytesRef.compareTo`
— **unsigned byte order = code point order**, which differs from Java
`String.compareTo` (UTF-16) for supplementary characters versus
`U+E000..U+FFFF`.

* `PrefixQuery`: empty prefix → every term of the field; else terms whose
  bytes start with the prefix bytes (`PrefixTermsEnum`).
* `WildcardQuery.toAutomaton`: over code points of the pattern text, `*` →
  any string, `?` → any single **code point**, `\` → the next code point
  literally (a trailing `\` is literal), anything else literal. A term
  matches if its code points match the concatenation.
* `TermRangeQuery`: lower > upper (both non-null) → nothing;
  `(lower == null || (includeLower && lower.length == 0)) && upper == null`
  → every term; else `TermRangeTermsEnum` with the given inclusivity. Oak's
  string NOT NULL is `new TermRangeQuery(name, null, null, true, true)` =
  every document with any term in the field.
* `NumericRangeQuery` (`precisionStep = NumericUtils.PRECISION_STEP_DEFAULT
  = 4`): if `min != null && max != null && min.compareTo(max) > 0` →
  nothing (`Long.compareTo` / `Double.compareTo`: `-0.0 < 0.0`, NaN
  greatest). Bounds: long → value or `Long.MIN/MAX_VALUE`; double →
  `NumericUtils.doubleToSortableLong` or `LONG_NEGATIVE/POSITIVE_INFINITY`;
  exclusive bounds `++`/`--` on the sortable long (giving up at the
  extremes). `splitLongRange` emits prefix-coded sub-ranges over all
  precisions; **the matched document set equals the documents whose
  full-precision (shift 0) term's sortable long lies in
  `[minBound, maxBound]`** (term `SHIFT_START_LONG + 0`, 7-bits-per-byte
  encoding of `val ^ 0x8000000000000000L`,
  `NumericUtils.longToPrefixCodedBytes`; ints use `SHIFT_START_INT = 0x60`,
  used for `:depth`). **Correction (task 1345):** the *terms* enumerated are
  every sub-range's terms at every shift (a term is accepted when it lies
  in any `[lower, upper]` sub-range, byte order), and those terms — not the
  shift-0 ones — drive the §5.6.1 cut-off (`docVisitCount`, the term count)
  and the clauses of the boolean path, so a document set computed on
  shift-0 terms alone is not enough to pick the rewrite. `minBound ==
  Long.MAX_VALUE` with an exclusive min (or `maxBound == Long.MIN_VALUE`
  with an exclusive max; `Integer` for ints) yields no sub-range at all.
  The double bounds go through `Double.doubleToLongBits` (every NaN
  canonical). Oak's double NOT NULL is `newDoubleRange(name, Double.MIN_VALUE,
  Double.MAX_VALUE, true, true)` (`LucenePropertyIndex.createQuery`, also
  `LuceneIndex`): it **excludes zero, all negatives, −∞ and +∞** — a quirk
  froe must reproduce, not fix.
* `RegexpQuery` (native `lucene` queries only, §4.7): `new
  RegExp(term.text(), RegExp.ALL).toAutomaton(provider)` in Lucene's own
  syntax (`|` `&` `~` `*` `+` `?` `{n,m}` `[…]` `[^…]` `.` `#` `@` `"…"`
  `()` `<n-m>` `<name>`, `\` quoting); the provider knows no name, so
  `<name>` throws `IllegalArgumentException: 'name' not found` at
  construction, as do syntax errors (positions in UTF-16 units) and
  `NumberFormatException` for an over-long repetition count. Every
  composite step is minimized.
* `AutomatonQuery` (wildcard, regexp) enumerates through
  `CompiledAutomaton`: a language `p·Σ*` (Σ = every code point
  `0..=0x10FFFF`, surrogates included) is enumerated as `ALL` (`p` empty)
  or `PREFIX` (`PrefixTermsEnum` on `UTF8(p)`), which accept terms whose
  bytes are not UTF-8; every other language runs over `UTF32ToUTF8`'s
  encoding (`NORMAL`), which accepts only shortest-form UTF-8 up to
  U+10FFFF — with surrogate code points as their three-byte `ED A0..BF`
  forms. A wildcard is `p·Σ*` exactly when it is literals followed by
  `*`s only; a regular expression when its minimal automaton is.
* `FuzzyQuery` (default rewrite `TopTermsScoringBooleanQueryRewrite(
  maxExpansions)`, §4.5.6): `maxEdits == 0` or `prefixLength >=
  term.text().length()` (UTF-16 units) → only the query's own bytes, boost
  1. Otherwise a term is accepted when its first `min(prefixLength,
  codePoints)` code points are the text's and the rest is within
  `maxEdits` of the text's rest — Levenshtein, or with transpositions the
  restricted (optimal string alignment) distance, where `ca`→`abc` is 3 —
  and `similarity = 1f - (float) ed / (float) min(termCodePoints,
  textCodePoints)` is `> 0`; its boost is that similarity (`ed == 0` →
  1). The top `min(maxExpansions, maxClauseCount)` terms by boost (ties:
  smaller term) become `SHOULD` term queries in term order, boosted by the
  query's boost × the term's, under `BooleanQuery(disableCoord = true)`.
* `SCORING_BOOLEAN_QUERY_REWRITE` (the fallback highlighter, §6.2.2) takes
  every accepted term (overriding fuzzy's top-N) the same way and throws
  `TooManyClauses` ("maxClauseCount is set to 1024") on the 1025th
  distinct term.

The image's jar confirms all of the above on the vectors in
`crates/froe/tests/fixtures/lucene-multi-term`.

---

### 5.7 Collectors and `searchAfter`

#### 5.7.1 Unsorted: `TopScoreDocCollector`

`search(Weight, ScoreDoc after, int nDocs)`: `limit = max(reader.maxDoc(),
1)`; `after.doc >= limit` → `IllegalArgumentException`; `nDocs =
min(nDocs, limit)`; `TopScoreDocCollector.create(nDocs, after,
!weight.scoresDocsOutOfOrder())`, which is backed by `HitQueue(numHits,
true)`: pre-filled with sentinels `score = -Infinity, doc =
Integer.MAX_VALUE`; `lessThan(a, b) = a.score == b.score ? a.doc > b.doc :
a.score < b.score`. `pqTop` is the current minimum.

| Variant | `collect(doc)` |
| --- | --- |
| in order | `totalHits++; if (score <= pqTop.score) return;` replace top with `(doc + docBase, score)` |
| in order, paging | `totalHits++; if (score > after.score \|\| (score == after.score && doc <= afterDoc)) return; if (score <= pqTop.score) return; collectedHits++;` replace |
| out of order | `totalHits++; if (score < pqTop.score) return; doc += docBase; if (score == pqTop.score && doc > pqTop.doc) return;` replace |
| out of order, paging | the `after` test, then as above with `collectedHits++` |

`afterDoc = after.doc - docBase` per leaf (negative in later leaves, so the
`<=` never holds there). `topDocs()` pops `pq.size() - size` entries, then
fills the result array from the end, giving **score descending, global doc
ascending**; `size = min(totalHits, pq.size())`, or `collectedHits` for
paging. The `after` comparison uses the float score bit-for-bit (`==`), so
the paging cut is exact.

NaN scores are asserted against but not handled: with them the order is
undefined. Negative boosts are not rejected; negative scores order
normally.

#### 5.7.2 Sorted: `TopFieldCollector`

Oak's `getSort(plan)`: drop `jcr:score` entries (`removeNativeSort`), then
one `new SortField(":dv" + propName (FieldNames.createDocValFieldName),
type, reverse)` per remaining order entry, `reverse = order !=
ASCENDING`; none left → `sort = null` (unsorted search, §5.7.1).
`toLuceneSortType`: the property definition's type if any, else the order
entry's — `LONG`/`DATE` → `SortField.Type.LONG`, `DOUBLE` → `DOUBLE`,
everything else → `STRING`.

`search(query, n, sort)` → `search(weight, null, n, sort, fillFields=true,
doDocScores=false, doMaxScore=false)`; `searchAfter(after, query, n, sort)`
→ `(…, true, false, false)` (and `after` must be a `FieldDoc`).
Consequently **`ScoreDoc.score` is `Float.NaN` for every row of a sorted
Lucene query**, and Oak's `FulltextResultRow.score` (a `double`) is NaN →
the `jcr:score` column is `PropertyValues.newDouble(NaN)`.

Collector choice (`TopFieldCollector.create`): one or many comparators,
in-order or out-of-order by `docsScoredInOrder`, or `PagingFieldCollector`
(always `acceptsDocsOutOfOrder() == true`) when `after != null`. All
variants and `FieldValueHitQueue.lessThan` order hits by
`reverseMul[i] * comparator.compare(slotA, slotB)` for each sort field in
turn, then **`hitA.doc > hitB.doc`** — sort keys, then global doc
ascending. Paging (`PagingFieldCollector.collect`): `totalHits++`, then
compare against the queue bottom (equal on all keys → keep the lower doc),
then against `after`: skip if `reverseMul * compareTop(doc) > 0` for the
first differing key, or all keys equal and `doc <= afterDoc`.

Comparators (`SortField.getComparator`; `missingValue` is `null` because Oak
never sets it):

* `STRING` → `FieldComparator.TermOrdValComparator(numHits, field,
  missingLast = false)`: per leaf `FieldCache.DEFAULT.getTermsIndex(reader,
  field)`; a doc without a value has ord −1 → `missingOrd = -1`,
  `missingSortCmp = -1`: **missing sorts first ascending, last when
  reversed**. Values compare by `BytesRef.compareTo` (unsigned bytes);
  ords are compared directly only within one leaf.
* `LONG` → `LongComparator`: `FieldCache.DEFAULT.getLongs(reader, field,
  null, false)`; compares with `>`/`<`. Missing docs read **0** (the
  Lucene45 consumer writes `nv == null ? 0 : nv.longValue()`) and, since
  `missingValue == null`, sort as 0.
* `DOUBLE` → `DoubleComparator`: `getDoubles` →
  `Double.longBitsToDouble(numericDocValues.get(doc))` (raw bits, not the
  sortable encoding); compares with **`Double.compare`** (`-0.0 < 0.0`, NaN
  greatest). Missing → bits 0 → `+0.0`.
* `SCORE`/`DOC` are not produced by Oak's `getSort`.

#### 5.7.3 Where the sort values come from

`FieldCacheImpl.getTermsIndex/getLongs/getDoubles`, per leaf:

1. the leaf has doc values of the right kind for `field` → use them
   (`reader.getSortedDocValues` / `getNumericDocValues`) — Oak's `:dv*`
   fields are always doc values (`LuceneDocumentMaker`:
   `NumericDocValuesField` for LONG and DATE, `DoubleDocValuesField` for
   DOUBLE, `SortedDocValuesField` otherwise);
2. the field is unknown to the leaf → `SortedDocValues.EMPTY` /
   `Longs.EMPTY` (all missing / all 0);
3. the field has doc values **of another type** → `throw new
   IllegalStateException("Type mismatch: " + field + " was indexed as " +
   type)` — e.g. ordering by a property the index stored as SORTED while
   the query's type resolves to LONG, or vice versa. Oak swallows it
   (§5.2) and the query returns **no rows**;
4. indexed without doc values → un-invert the postings (not reachable for
   `:dv*` fields).

So froe needs a doc-values reader, not FieldCache un-inversion.

---

### 5.8 `jcr:score` and `oak:scoreExplanation` rendering

`FulltextResultRow.score` is `double` (`oak-search` `FulltextIndex`), set
from `ScoreDoc.score` (float) by widening; the column is
`PropertyValues.newDouble(resultRow.score)`. Any string form froe prints is
`Double.toString` of the **widened float** (JDK 21: shortest-repr
algorithm, Java's `E` notation outside `[1e-3, 1e7)`), e.g. `0.30685282f`
→ `"0.3068528175354004"`, not `"0.30685282"`.

`oak:scoreExplanation` (`addExplain`): `searcher.explain(query,
doc.doc).toString()`, i.e. `Explanation.toString(0)`: per node
`"  " * depth + getValue() + " = " + getDescription() + "\n"`, children
recursively; `getValue()` is a float printed with **`Float.toString`**.
`TFIDFSimilarity.explainScore` recomputes the factors in a different order
(`queryWeight = boost * idf * queryNorm`, `fieldWeight = tf * idf *
fieldNorm`, value `queryWeight * fieldWeight`; collapses to `fieldExpl` when
`queryExpl.getValue() == 1.0f`), so the printed top value can differ from
`ScoreDoc.score` in the last bit; `BooleanWeight.explain` sums in clause
order and wraps a `coord(i/n)` node only when the factor ≠ 1. Reproducing
this column means porting every `explain` of every weight in the tree.

`IndexSearcher.explain(query, doc)` builds a fresh normalized weight and
picks the leaf with `ReaderUtil.subIndex`, the last leaf whose `docBase` is
at most `doc`; nothing bounds `doc` above. Oak explains every hit of a batch
before `convertToRow`, so a `HitQueue` sentinel (doc `Integer.MAX_VALUE`,
§5.7.1) is explained too, against the last leaf with a local id past its
`maxDoc`. Over several leaves no scorer reaches that id: term, phrase and
constant-score weights answer their non-match texts, while match-all (which
never consults its scorer) answers a match. Over **one** leaf the local id
is the scorer's own `NO_MORE_DOCS`, so a fresh scorer advanced there reports
it as reached: a term or phrase on a field without norms explains a match
with frequency `0.0` (`termFreq=0.0`, `phraseFreq=0.0`), and one on a field
with norms throws `ArrayIndexOutOfBoundsException: Index 2147483647 out of
bounds for length <maxDoc>` from the uncompressed norms array; a constant
score over a query or filter explains a match. Deleted documents are
explained like live ones: postings skip them, match-all does not. Task 1349
of plan 0013 confirmed all of this against the image
(`lucene-explanation-vectors.tsv`).

---

### 5.9 Facets, excerpts, spellcheck, suggest — reader needs only

These are specified elsewhere; what they read:

* **Excerpts** (`getExcerpt`): stored fields of the document
  (`reader.document(docID).getFields()`); for `full:*`-prefixed analyzed
  fields with `fieldInfos.hasProx() && hasOffsets()`,
  `PostingsHighlighter.highlightFields` — **postings with offsets**
  (`.pay`) and its own passage scoring (BM25-style floats, separate spec);
  else `Highlighter.getBestTextFragments` over a re-analysis of the stored
  text with `QueryScorer` (`setExpandMultiTermQuery(true)` → rewrites
  multi-term queries against the reader).
* **Facets**: `SortedSetDocValues` of the facet fields (`$facets`-style
  `SortedSetDocValuesFacetField`), via `FacetHelper`.
* **Spellcheck/suggest ACL check**: a `PhraseQuery` / parsed phrase on
  `:fulltext`/`:spellcheck`/`:suggest`, `search(query, 100)`, stored `:path`.

---

### 5.10 Parser shapes that change scoring

Full-text tokens go through `LucenePropertyIndex.tokenToQuery(text, field,
analyzer)`: `new StandardQueryParser(analyzer)`,
`setAllowLeadingWildcard(true)`, `setDefaultOperator(AND)`, then
`parse(rewriteQueryText(text), fieldName)`. From
`queryparser/flexible/standard/config/StandardQueryConfigHandler` the other
settings stay default: `PHRASE_SLOP = 0`, `LOWERCASE_EXPANDED_TERMS =
true`, `LOCALE = Locale.getDefault()`, rewrite
`CONSTANT_SCORE_AUTO_REWRITE_DEFAULT`; `ENABLE_POSITION_INCREMENTS` is
**`true`**, set by the `StandardQueryParser` constructor (§4.5.2).

* `LowercaseExpandedTermsQueryNodeProcessor`: wildcard, prefix, fuzzy,
  regexp and range texts are lowercased with
  `UnescapedCharSequence.toLowerCase(text, locale)` — **the JVM default
  locale** (Turkish `I` hazard); they are **not** analyzed.
* `AnalyzerQueryNodeProcessor` (non-wildcard, non-range text): analyze with
  the field's analyzer; 0 tokens → dropped; 1 → that term;
  several, unquoted, all at one position → `StandardBooleanQueryNode(…,
  disableCoord = true)` of SHOULD terms; several, unquoted, several
  positions → `StandardBooleanQueryNode(…, false)` with each position
  **`MUST`** (operator AND; same-position tokens grouped into an inner
  disableCoord SHOULD group); quoted with stacked tokens →
  `MultiPhraseQuery`; quoted otherwise → `PhraseQuery` whose positions are
  the running sum of the analyzer's position increments from −1 (§4.5.7),
  so a gap the analyzer leaves stays a gap.
* `StandardBooleanQueryNodeBuilder` → `new
  BooleanQuery(node.isDisableCoord())`; `BooleanQueryNodeBuilder` → `new
  BooleanQuery()` (coord on).

---

### 5.11 `MoreLikeThis` and LSH similarity

`util/MoreLikeThisHelper.getMoreLikeThis` builds a
`queries/mlt/MoreLikeThis` over the searcher's reader with `DefaultSimilarity`
(constructor default) and the `mlt?` parameters. The resulting query is a
`new BooleanQuery()` (coord on) of `TermQuery` SHOULD clauses — scored by **BS1** when it is the only
Lucene clause (top level), by BS2/`DisjunctionSumScorer` when nested under
a `MUST`. Exactness hazards froe must port:

* `createQueue` iterates the term → frequency map in **`java.util.HashMap`
  iteration order** (`words.keySet()`), inserting into `FreqQ` (a Lucene
  `PriorityQueue`, `lessThan = fa > fb`); terms with equal float score
  `tf * idf` come out of `pop()` in an order fixed by heap insertion order,
  and `maxQueryTerms` (default 25) truncates there. Reproducing ties needs
  Java's `HashMap` bucket order for `String.hashCode` (spread `h ^ (h >>>
  16)`, table resizing, treeification over 8 entries per bucket).
* `idf(docFreq, ir.numDocs())` here uses **`numDocs` (live documents)**,
  not `maxDoc`; `docFreq` is the max over the requested fields, ties
  resolved to the first field with the larger count.
* `like(docNum)` re-analyzes **stored** field values when term vectors are
  absent; the field list is the stored fields of the document other than
  `:path`.
* With `boost`, clause boosts are `boostFactor * myScore / bestScore`
  (float).

`util/fv/SimSearchUtils` (feature-vector similarity): `createLSHQuery`
builds `ConstantScoreQuery` clauses and, for `expectedTruePositive >= 1 &&
similarity < 1`, `setMinimumNumberShouldMatch((int) Math.ceil(n *
similarity))` → BS2 with `MinShouldMatchSumScorer`; band size from
`Math.pow` (`computeBandSize`). `bruteForceFVRerank` replaces scores with
`(float)(1d / (euclid + 1e-10))` (`Math.pow(d, 2)` is exactly `d*d`),
filters, then `Arrays.parallelSort` (stable) by `-Double.compare(score)`,
keeps 15, and stops further batches (`earlyStop`).

---

### 5.12 Reader capabilities required

| Query / feature | Structures read per segment |
| --- | --- |
| any search | `segments_N`, `.si`, `.fnm`, `.del` (live docs), stored `:path` (`.fdx`/`.fdt`, Lucene40 or compressing) |
| statistics | per-term `docFreq` (and `totalTermFreq` presence) from `.tim`; segment `maxDoc` |
| `TermQuery` | exact term seek in `.tim` (block tree); `.doc` doc ids **and freqs**; norms (`.nvm`/`.nvd`, Lucene42 numeric formats: delta, table, uncompressed, GCD) when the field has them |
| `PhraseQuery`, `MultiPhraseQuery` | as above plus `.pos` positions (and skipping the payload/offset data in `.pay` when the field stores offsets) |
| Prefix / Wildcard / TermRange / NumericRange | **ordered term enumeration** of a field from a start term (seek-ceil) with per-term docFreq and postings; automaton matching on code points |
| `MatchAllDocsQuery` | `maxDoc` and live docs only |
| sort | `.dvm`/`.dvd` Lucene45 doc values: NUMERIC (all numeric encodings, missing bitset), SORTED (ords + terms dictionary: fixed, variable, prefix-compressed binary), field-type check per leaf |
| facets | SORTED_SET doc values |
| excerpts | all stored fields of a doc; `.pay` offsets for the postings highlighter |
| MLT `like(doc)` | all stored fields of a doc, term vectors if any (`.tvx/.tvd/.tvf` — Oak does not store vectors, so "absent" handling suffices) |
| explain | everything the scorers read, plus `Float.toString` |

---

### 5.13 froe's reader: what exists, what is missing

froe's Lucene code under `crates/froe/src/index/lucene/` is overwhelmingly
**write-side** (`codec/*`, `writer/*`). The read side is below; paths under
`search/reader/` are the search reader plan 0013 builds (tasks 1339–1342).

| Capability | Exists | Where |
| --- | --- | --- |
| Directory listing, file bytes from `:data` | yes | `directory.rs` — `OakDirectory::open`, `file_names`, `file`, `OakIndexFile::reader` |
| Primitive reads (VInt, VLong, strings, maps) | yes | `read.rs` — `Reader::{read_byte, read_int, read_long, read_variable_int, read_string, read_string_map, …}`; `segment_reader/bytes.rs` — `ByteInput` over bytes in memory |
| Codec header | yes | `codec_header.rs` — `read_codec_header` |
| Commit file, `.si`, `segments.gen`, generation choice | yes | `segments.rs` — `read_commit_file`, `read_segment_info`, `commit_generation`, `SegmentEntry::{deletions_file_name, live_document_count}`; `check.rs` — `read_commit` |
| Compound file TOC | yes | `compound.rs` — `read_table_of_contents`, `CompoundTableOfContents::entry` |
| A segment's files, opened once, by random access | yes | `search/reader/segment/mod.rs` — `SegmentFiles` (loose or inside `.cfs`, by segment-stripped name), `SegmentReader` (`maxDoc`, `numDocs`, `docBase`, `is_live`, `document`), `CompositeSegments` (leaves in `segments_N` order, `leaf_of`) |
| `.fnm` field infos (index options, payloads, norms, doc-values type) | yes | `search/reader/segment/field_infos.rs` — `FieldInfos::{by_name, by_number}`, `index_options`, `has_frequencies`, `has_positions`, `has_offsets`, `has_payloads`, `has_norms`, `doc_values_type` |
| Live docs `.del` | yes | `search/reader/segment/live_documents.rs` — `LiveDocuments` |
| Stored fields, every value type | yes | `search/reader/segment/stored_fields.rs` — `Lucene40` records and the LZ4 / Deflate compressing formats, by random access |
| Terms dictionary: `.tim` directory, per-field statistics | yes | `search/reader/terms/mod.rs` — `SegmentTerms::open` (every `.tim` of the segment, the `.doc`/`.pos`/`.pay` headers and `ForUtil` table, `BlockTreeTermsReader`'s directory checks), `FieldTerms::statistics` → `FieldStatistics { size, sum_total_term_freq, sum_doc_freq, doc_count }` |
| Term enumeration: seek-exact, seek-ceil, ordered `next` | yes | `search/reader/terms/block_tree.rs` — `BlockTreeTermsEnum` (`TermsEnum`; blocks walked from the root without the `.tip` FST, across floor blocks and sub-blocks; `docFreq`, `totalTermFreq`, the decoded `TermState`) |
| Postings: documents, frequencies, positions, offsets | yes | `search/reader/terms/postings.rs` — `SegmentPostings` (`Postings`; deleted documents skipped; both `ForUtil` formats, `PACKED` and `PACKED_SINGLE_BLOCK`; payload lengths and bytes skipped; `advance` steps linearly, the skip list unread) |
| Norms and doc values | yes | `search/reader/doc_values/` — `NormsReader` (`Lucene42`), `DocValuesReader` (`Lucene45`, flat or per-field `_Lucene45_0`; `getDVField` semantics) |
| Leaf view and composite statistics | yes | `search/reader/view.rs` — `IndexReaderView` (`DirectoryReader.open` over `FindSegmentsFile`'s commit, every leaf's terms, norms and doc-values producers opened with it; `term_statistics`, `doc_freq`, `collection_statistics` summed over the leaves, deleted documents included; `indexed_fields`), `LeafView` (`LeafReaderView`), `open_index_directory` |
| `FindSegmentsFile` generation choice and fallback | yes | `search/reader/segment/mod.rs` — `find_segments_file`: the larger of the listing's and a coherent `segments.gen`'s generation; on failure the listed `segments_(G-1)` when `G > 1`, then the ten-generation look-ahead by name, else the first failure; a `segments.gen` of another format fails the open |
| One `TermQuery`'s stored `:path`s | yes | `term_lookup.rs` — `stored_paths_for_term` over `search::reader::segment` (the hybrid uniqueness check) |
| A segment decoded whole (merges, deletes, suggester) | yes | `segment_reader/` — `SegmentFiles::{terms, fields_with_terms, stored_documents, …}`. **Its `read_block` decodes every packed block as `PACKED`**, so a block `ForUtil` wrote as `PACKED_SINGLE_BLOCK` (1, 2 or 4 bits per value, §6.1 of `lucene-4-7-codec.md`) reads wrongly there — found by task 1340, outside its files |

What was missing, in the order a query engine needs it (items 1–8 have
landed, as the table shows):

1. **A reusable segment-reader type.** Everything above is private to
   `term_lookup.rs` and re-opens files per call. Needed: an `AtomicReader`
   analogue holding parsed `.fnm`, the terms-dictionary directory per field,
   live docs, `maxDoc`, `docBase`, and lazily opened norms/doc-values
   producers; and a composite over the commit's segments in `segments_N`
   order.
2. **Postings with frequencies.** `read_documents` must return
   `(doc, freq)` pairs (the `code & 1` / freq-block data it skips), honour
   live docs, and support `advance(target)` — linear is correct, the skip
   list (`.doc` skip data, `lucene-4-7-codec.md` §6.6) only for speed.
3. **Positions** from `.pos` (packed blocks + VInt tail, payload and offset
   lengths interleaved when the field has them; `lucene-4-7-codec.md` §6.5)
   for phrase queries; offsets from `.pay` for the postings highlighter.
4. **Term enumeration**: ordered iteration of a field's terms from a seek
   point (seek-ceil), across floor blocks and sub-blocks, yielding each
   term's bytes, `docFreq` and postings pointers — for Prefix, Wildcard,
   TermRange, NumericRange and the auto-rewrite's term count. The current
   walker can only answer "is this exact term here".
5. **Norms reader** (`.nvm`/`.nvd`, `Lucene42NormsProducer`): all four
   numeric encodings (`norms.rs` documents that froe's codes differ from
   doc values': TABLE 1, GCD 3 here). The writer's `float_to_byte_315` has
   a decode counterpart to add (`byte315ToFloat`, §5.5.1).
6. **Doc-values reader** (`.dvm`/`.dvd`, `Lucene45DocValuesProducer`):
   NUMERIC (delta, GCD, table; missing bitset), BINARY (fixed, variable,
   prefix-compressed) as the SORTED dictionary, SORTED (`getOrd`,
   `lookupOrd`, `lookupTerm` binary search), SORTED_SET for facets; and the
   per-field doc-values type for the §5.7.3 type-mismatch rule. Also the
   `Lucene46` per-field suffix (`_Lucene45_0`), which `term_lookup` already
   handles for postings (`_Lucene41_0`).
7. **All stored fields of a document** (excerpts, MLT), generalizing
   `stored_text`/`field_text` beyond one field number, including binary
   values (`sim` feature vectors).
8. **Statistics aggregation**: `docFreq` summed over leaves, `maxDoc`
   including deleted docs.
9. **Scoring layer** — no code exists: weights, normalization, every scorer
   of §5.5 with its exact float order, both collectors, `searchAfter`
   semantics, comparators, `explain`.

Nothing in the read path needs the `.tip` FST; a block walk is
semantically sufficient for seek-exact and seek-ceil (performance aside).

---

### 5.14 What froe cannot know

* **NRT readers.** A live Oak with `async = [async, nrt]` (or `sync`)
  definitions searches a `MultiReader` that includes in-memory NRT
  segments: extra rows for recently changed nodes, and different
  `maxDoc`/`docFreq`, hence **different scores and possibly a different
  order for every row**. Offline froe answers as Oak would with no NRT
  readers (fresh JVM, or right after an async cycle replaced them). The
  interop suite must compare only after async indexing has caught up and
  with NRT disabled or drained.
* **`booleanClauseLimit`** (OSGi, `LuceneIndexProviderService`): changes
  `TooManyClauses` failures and the auto-rewrite's term limit. froe should
  default to 1024 and take an option.
* **The JVM's `Math.log`** (§5.4.2) — residual last-bit risk in `idf`.
* **`Locale.getDefault()`** for the parser's expanded-term lowercasing
  (§5.10).
* `Float.toString`/`Double.toString` behaviour is JDK-version dependent
  (shortest-repr from JDK 19); the image runs JDK 21.

---

---

## 6. Auxiliary result features of the Lucene index

This section specifies everything `LucenePropertyIndex` returns *besides* the
path and the score of an ordinary hit: excerpts, facets, spellcheck and
suggest rows, similarity (`rep:similar`) and native (`native('lucene', …)`)
queries, the explanation column, and the reader and statistics objects the
planner and the cursor run on. Java paths are abbreviated:

| Prefix | Expands to |
| --- | --- |
| `lucene/` | `oak-lucene/src/main/java/org/apache/jackrabbit/oak/plugins/index/lucene/` |
| `search/` | `oak-search/src/main/java/org/apache/jackrabbit/oak/plugins/index/search/` |
| `query/` | `oak-core/src/main/java/org/apache/jackrabbit/oak/query/` |
| `L:` | the Lucene 4.7.2 module sources the `oak-lucene` 1.90.0 bundle inlines (`Embed-Dependency: … lucene-*;inline=true`, `oak-lucene/pom.xml` artifacts `lucene-queryparser`, `lucene-queries`, `lucene-suggest`, `lucene-highlighter`, `lucene-facet`, all `${lucene.version}` = `4.7.2` in `oak-parent/pom.xml`), e.g. `L:highlighter/…/Highlighter.java` |
| `core:` | Lucene core as vendored in `oak-lucene/src/main/java/org/apache/lucene/` (version `4.7.2-oak2`) |

All sources are the `jackrabbit-oak-1.90.0` tag; nothing in this section
differs between that tag and the pinned checkout's HEAD except
`LuceneIndexProviderService` and `NRTIndex`, whose diffs touch only
configuration plumbing not used below.

### 6.1 How a feature reaches the index: the fake restrictions

The query engine tells the index which auxiliary columns it needs by adding
property restrictions to the `Filter` (`query/ast/SelectorImpl.createFilter`):

| Column in the statement | Restriction added |
| --- | --- |
| `oak:scoreExplanation` | `restrictProperty("oak:scoreExplanation", NOT_EQUAL, null)` → an IS NOT NULL restriction |
| any column starting `rep:excerpt` | `restrictProperty("rep:excerpt", EQUAL, <column name>)` |
| any column starting `rep:facet` | `restrictProperty("rep:facet", EQUAL, <column name>)` |

Native functions are pushed as a restriction on the property
`"native*" + language` (`query/ast/NativeFunctionImpl.NATIVE_PREFIX = "native*"`):

| Statement | Restriction value | Source |
| --- | --- | --- |
| `native('lucene', 'q')` | `q` | `NativeFunctionImpl.restrict` |
| `similar([sel], '/a/b')` / `rep:similar(., '/a/b')` | `"mlt?mlt.fl=:path&mlt.mindf=0&stream.body=" + path` | `SimilarImpl.MORE_LIKE_THIS_PREFIX`, `SimilarImpl.restrict` |
| `spellcheck('t')` / `rep:spellcheck('t')` | `"spellcheck?term=" + t` | `SpellcheckImpl.SPELLCHECK_PREFIX` |
| `suggest('t')` / `rep:suggest('t')` | `"suggest?term=" + t` | `SuggestImpl.SUGGEST_PREFIX` |

All three built-in functions use language `"lucene"` (`NATIVE_LUCENE_LANGUAGE`).
An index serves them only if its function name matches: `IndexDefinition`'s
constructor sets `funcName = "native*" + functionName`, where `functionName` is
the definition's `functionName` property or, for a full-text-enabled
definition without one, `getDefaultFunctionName()` — `"lucene"` in
`lucene/LuceneIndexDefinition.getDefaultFunctionName`. A definition that is
not full-text-enabled and has no `functionName` property has **no** function
(`hasFunctionDefined() == false`) and never serves a native restriction.

The planner branch is `FulltextIndexPlanner.getNativeFunctionPlanBuilder`
(§ planner section): `suggest?term=` needs `isSuggestEnabled()` (some property
with `useInSuggest`), `spellcheck?term=` needs `isSpellcheckEnabled()` (some
property or name pattern with `useInSpellcheck`, `IndexDefinition.evaluateSpellcheckEnabled`),
and both additionally require `indexingRule.getBaseNodeType().equals(filter.getNodeType())`
and call `result.disableUniquePaths()`. Every other native string (including
`mlt?`) is accepted. The plan is the default plan with
`setEstimatedEntryCount(1)`, so a native plan's cost is always the minimum for
that index.

**Explain text for native plans.** `getFulltextRequestString` calls
`getLuceneRequest(plan, augmentorFactory, null)` with a **null reader**
(`LucenePropertyIndex.getFulltextRequestString`). With a null reader the `mlt?`,
`spellcheck?` and `suggest?` branches add nothing, `qs` stays empty, and the
method returns `new MatchAllDocsQuery()` — so the plan line reads
`luceneQuery: *:*` for all three (plus any full-text constraint, which is built
normally). A real `native('lucene', q)` plan shows the parsed classic query's
`toString()`.

### 6.2 Excerpts

#### 6.2.1 What is stored

Excerpts are computed only from **stored** fields of the matching document
(`IndexReader.document(docID)` returns stored fields only). From
[`lucene-oak-documents.md`](lucene-oak-documents.md) §3.2 and §6, the stored
fields of an Oak Lucene document are:

* `:path` (always);
* `full:<prop>` — only when the property definition has `useInExcerpt = true`
  (`search/PropertyDefinition` field `stored`, read from
  `FulltextIndexConstants.PROP_USE_IN_EXCERPT`), and only when the name is
  tokenized; such fields use `FieldFactory.OAK_TYPE`:
  `DOCS_AND_FREQS_AND_POSITIONS_AND_OFFSETS`, stored, norms omitted
  (`lucene/FieldFactory` static block);
* `:fulltext` — only the values `addBinary` writes for extracted binary text
  (stored `TextField`, positions, **no offsets**);
* `sim:<prop>` similarity strings and `simbin:<prop>` binary vectors
  (`FieldFactory.newSimilarityField` → `TextField(..., Store.YES)`,
  `newBinarySimilarityField` → `StoredField`), when similarity is configured.

Stored-field order inside a document is the document maker's field order
([`lucene-oak-documents.md`](lucene-oak-documents.md) §3.10); the excerpt
code iterates `document.getFields()` in that order.

#### 6.2.2 `LucenePropertyIndex.getExcerpt`

Called per hit, in `loadDocs`, when the filter carries at least one
`rep:excerpt` restriction. `excerptFields` is the **set** of restriction
values (column names). For each column name (`getExcerpt`, first lambda):

* `"rep:excerpt"` → field name `"."` (`FulltextIndexConstants.EXCERPT_NODE_FIELD_NAME`);
* otherwise `fieldName = columnName.substring("rep:excerpt".length() + 1, columnName.length() - 1)`
  — so `rep:excerpt(.)` → `"."`, `rep:excerpt(jcr:title)` → `"jcr:title"`.
  A column one character longer than `rep:excerpt` (`rep:excerptX`, which
  `SelectorImpl` also restricts, since it only tests the prefix) throws
  `StringIndexOutOfBoundsException: Range [12, 11) out of bounds for length 12`
  inside `loadDocs`, which swallows it: the query answers no rows (probed:
  `tests/fixtures/query-lucene-excerpts/`, task 1359).
* `"."` columns go to `nodeExcerptColumns`; all others go to
  `excerptFieldNames` and `fieldNameToColumnNameMap` (field → column).
* `requireNodeLevelExcerpt = !nodeExcerptColumns.isEmpty()`.

Per-call setup in `loadDocs` (once per batch, not per hit): a `QueryScorer` on
the *whole* Lucene query with `setExpandMultiTermQuery(true)`, installed on
the shared `highlighter` field
(`new Highlighter(new SimpleHTMLFormatter("<strong>", "</strong>"), new SimpleHTMLEncoder(), null)`),
and `mergedFieldInfos = MultiFields.getMergedFieldInfos(reader)`.

**Step 1 — postings highlighter.** `names` = the names of the stored fields
that start with `full:` **and** for which `fieldInfos.hasProx() && fieldInfos.hasOffsets()`
— both flags are of the *merged* `FieldInfos`, i.e. "some field of the index
has positions / offsets", not of this field. Duplicates are kept (one entry
per stored value). Then, if `!requireNodeLevelExcerpt`,
`names.retainAll(excerptFieldNames)`.

> **Quirk (property excerpts never come from the postings highlighter).**
> `names` holds `full:jcr:title`, `excerptFieldNames` holds `jcr:title`, so
> `retainAll` empties the list whenever only property excerpts were
> requested. Property excerpts therefore always come from step 2.

If `names` is non-empty: `postingsHighlighter.highlightFields(names, query, searcher, {docID}, {1,…})`
(`L:highlighter/…/postingshighlight/PostingsHighlighter.java`, default
constructor: `maxLength = DEFAULT_MAX_LENGTH = 10000`; sentence
`BreakIterator.getSentenceInstance(Locale.ROOT)`; `DefaultPassageFormatter()`
= `("<b>", "</b>", "... ", escape=false)`; `PassageScorer()` = BM25-like with
`k1 = 1.2f, b = 0.75f, pivot = 87f`; `getIndexAnalyzer` returns null, so
**no multi-term (wildcard/prefix/range) highlighting** — only terms from
`query.rewrite(EMPTY_INDEXREADER).extractTerms(...)` for that field).
Stored values of a multi-valued field are joined with `' '`
(`getMultiValuedSeparator`) and truncated to 10000 chars. A field with no
matching term gets `getEmptyHighlight`: the first sentence, unhighlighted.

> **Quirk (a duplicated name usually highlights as `[null]`).** Lucene
> sorts `names` and its `LimitedStoredFieldVisitor` routes every value of
> a field to the one slot `Arrays.binarySearch(sortedNames, name)` lands
> on, so the other copies of a duplicated name load empty text and answer
> `null`. Each copy is highlighted in sorted order and `HashMap.put`
> keeps the last, so the field's entry is `[null]` (no `<b>`, so Oak
> drops it) unless the binary search happened to land on the last copy.
> With `names` holding only a two-valued `full:jcr:title`, the answer is
> `{full:jcr:title=[null]}` (probed: `SentenceVectors.java`,
> `duplicate_names`, `three_names`).
The returned map is a `HashMap<String,String[]>`; Oak iterates it and, for
each entry, takes `value = Arrays.toString(entry.getValue())` — **the excerpt
keeps the `[` `]` brackets** of `Arrays.toString` — and keeps it only if
`value.contains("<b>")`, storing it under
`fieldNameToColumnNameMap.get(fieldName)`. For node-level requests that map
has no `full:` keys, so the column key is `null`: `HashMap.put(null, …)` keeps
only the **last** entry of the iteration that contained `<b>`. The iteration
order is Java `HashMap` order over the `full:<prop>` names (hash-bucket order
of `String.hashCode()` spread by `h ^ (h >>> 16)`, table size 16 doubling at
0.75 load) — froe must emulate it to pick the same field when more than one
`full:` field highlights. Any exception (e.g. a field indexed without
offsets) is caught and logged at debug; the step then contributes nothing.

**Step 2 — fallback highlighter**, only if step 1 produced no entry at all.
For each stored field, in document order, whose name starts with `:fulltext`
or `full:`: `text = field.stringValue()`, `tokenStream = analyzer.tokenStream(name, text)`
with `analyzer = indexNode.getDefinition().getAnalyzer()` (the index analyzer,
[`lucene-oak-analysis.md`](lucene-oak-analysis.md)), and
`highlighter.getBestTextFragments(tokenStream, text, true, 1)`. For each
returned fragment: `columnName = fieldNameToColumnNameMap.get(name minus "full:")`
for `full:` fields; if that is null and `requireNodeLevelExcerpt`,
`columnName = name`; if non-null, `columnNameToExcerpts.put(columnName, fragment.toString())`.
After a field that yielded fragments, `if (excerptFieldNames.size() == 0) break;`
— a pure node-level request stops at the **first** stored field with a
positive-scoring fragment. `InvalidTokenOffsetsException` is logged and the
field skipped.

The `Highlighter` algorithm (`L:highlighter/…/highlight/Highlighter.getBestTextFragments`),
with the values Oak uses:

1. `maxDocCharsToAnalyze = DEFAULT_MAX_CHARS_TO_ANALYZE = 50*1024`; tokens whose
   `startOffset >= 51200` end the loop. A token with an offset beyond
   `text.length()` throws `InvalidTokenOffsetsException`.
2. Fragmenter `SimpleFragmenter`, `DEFAULT_FRAGMENT_SIZE = 100`:
   `isNewFragment()` is true when the current token's `endOffset >= 100 * currentNumFrags`
   (then `currentNumFrags++`); it is consulted only when a token group closes.
3. Token groups (`TokenGroup`): consecutive tokens with overlapping offsets
   (`isDistinct()` ⇔ `startOffset >= group.endOffset`) form one group, up to
   `MAX_NUM_TOKENS_PER_GROUP`. When a group closes, the text between the
   previous end and the group's *match* start is appended
   `SimpleHTMLEncoder`-encoded, then the matched span encoded and wrapped by
   `SimpleHTMLFormatter` in `<strong>`…`</strong>` iff the group's total score
   `> 0`.
4. `SimpleHTMLEncoder.htmlEncode`: `"`→`&quot;`, `&`→`&amp;`, `<`→`&lt;`,
   `>`→`&gt;`, `'`→`&#x27;`, `/`→`&#x2F;`, everything else verbatim.
5. Token score (`L:…/QueryScorer.getTokenScore`): the weight of the
   `WeightedSpanTerm` whose text equals the token text, else 0; a
   position-sensitive term (from a phrase/span) scores 0 off-position.
   Because Oak constructs `QueryScorer(query)` with **no field**,
   `WeightedSpanTermExtractor.fieldNameComparator` accepts terms from **every
   field** of the query (`:ancestors`, `jcr:primaryType`, `:fulltext`, …),
   keyed by term text only. Weight = the boost of the (sub)query
   (`extractWeightedTerms`: `new WeightedSpanTerm(query.getBoost(), term.text())`).
   Prohibited (`MUST_NOT`) clauses are skipped. Multi-term queries are
   rewritten with `SCORING_BOOLEAN_QUERY_REWRITE` against a one-document
   `MemoryIndex` built from this token stream (field `shadowed_field`).
   That rewrite accepts every matching term: it replaces a fuzzy query's
   top-terms default. Each term weighs the query's boost times its
   `BoostAttribute`. A later term query for the same text replaces the
   weight, because the map's `put` keeps the newest value.
   A phrase becomes a `SpanNearQuery` of `SpanTermQuery`s whose spans
   over that index give its terms their positions (`WeightedSpanTerm`
   with `positionSensitive`, spans `(start, end - 1)`):
   * a phrase's slop gains its largest position increment when that
     exceeds 1 (`PhraseQuery` positions `[0, 2]` with slop 0 → slop 2);
   * the span is in-order only when that **adjusted** slop is 0, so a
     phrase with a gap (a removed stop word) matches its terms in either
     order;
   * a `MultiPhraseQuery` becomes `SpanNearQuery` of one `SpanOrQuery` per
     distinct position, with slop = its slop + the number of empty
     positions up to the largest; it is in-order iff its **original**
     slop is 0.
   A term that a term query added first keeps its weight and stays
   position-insensitive when a phrase later adds spans to it.

   **The memory index changes the highlighted stream.** The index is
   built at the first clause that needs a reader: a phrase or
   multi-phrase with terms, a multi-term query, or a `MatchAllDocsQuery`
   (whose rewrite returns itself and extracts nothing). Building it wraps
   the stream in
   `CachingTokenFilter(OffsetLimitTokenFilter(stream, 51200))`, and the
   highlighter then replays that cache. `OffsetLimitTokenFilter` stops
   pulling once the **sum of the tokens' `endOffset - startOffset`**
   reaches 51200. Overlapping tokens (position increment 0, shared
   offsets) reach that sum well before offset 51200. A query of term
   queries (and constant-score filters) alone builds no index, and
   highlights the analyzer's stream itself under step 1's limit only.
   An analyzer failure surfaces when either pull reaches it.
6. Fragment score = sum of the weights of the **distinct** token texts that
   matched in the fragment (`QueryScorer.getFragmentScore`, `foundTerms`).
7. After the loop, the tail of the text is appended encoded only if
   `text.length() <= 51200`.
8. `FragmentQueue(1)` keeps the best fragment: higher score wins; on equal
   scores the **lower** `fragNum` (earlier fragment) wins
   (`FragmentQueue.lessThan`). With `mergeContiguousFragments = true` and one
   fragment, merging is a no-op; fragments with score `<= 0` are dropped.
9. `TextFragment.toString()` is the slice of the shared marked-up buffer from
   the fragment's start to end position — so the fragment text is encoded and
   tagged, roughly 100 source characters wide, beginning at a token-group
   boundary, not trimmed.

**Step 3 — assemble.** If `requireNodeLevelExcerpt`, every node column gets
`String.join("...", columnNameToExcerpts.values())` (HashMap value order).
Finally `columnNameToExcerpts.keySet().retainAll(excerptFields)` drops `null`
and field-name keys. The row's `rep:excerpt…` value is
`FulltextIndex.IndexResultRow.getValue`: `excerpts.get(columnName)`; when
absent it falls through to the path row's `getValue`, which yields `null`.

> **Quirk (mixed requests).** If a statement requests both `rep:excerpt` and
> `rep:excerpt(prop)`, step 1 runs over all stored `full:` fields; if any of
> them highlights, `columnNameToExcerpts` is non-empty, step 2 is skipped, and
> the property column ends up `null`.

#### 6.2.3 What the query engine does with it (brief)

`query/ResultRowImpl.getValue(columnName)`: if the column is in the
statement, the stored per-row value (the index value above, or `null`) is
returned as is. Otherwise (OAK-318, a JCR caller asking for an excerpt column
the statement did not select), with `idx = getColumnIndex("rep:excerpt")`:

* if `idx >= 0`, its value is non-null and `columnName` is `rep:excerpt` or
  `rep:excerpt(.)`: `SimpleExcerptProvider.getExcerpt(PropertyValue)` —
  `"<div><span>"` + the value's `toString()` split on `,`, each piece trimmed,
  empty pieces dropped, concatenated **without separator** (commas vanish) +
  `"</span></div>"`;
* else `getFallbackExcerpt`: `SimpleExcerptProvider.getExcerpt(path, columnName, query, true)`;
  if that is non-null and longer than 24 chars it is returned, else the
  index value via `getExcerpt(PropertyValue)` if non-null, else the **path**.

`SimpleExcerptProvider.getExcerpt(path, column, query, highlight)`
(`query/SimpleExcerptProvider.java`):

1. Tree at `path`; absent → `null`. Property = text inside `(`…`)`, or none
   for `rep:excerpt(.)` (case-insensitive compare). A property containing `/`
   descends child by child (missing child → `null`).
2. Text = for each property of the tree in `Tree.getProperties()` order whose
   type tag is STRING (single or multi) and whose name equals the property
   case-insensitively (or any, for node level): separator `" "` between
   properties, multi values concatenated **without** separator.
3. Search tokens = the literal of every `FullTextSearchImpl` reachable
   through `AndImpl`/`OrImpl` from the statement constraint (`extractFulltext`).
4. `highlight`: tokens split on space outside quotes, quotes (`"` or `'`)
   toggling (`tokenize`). Text escaped with jackrabbit-jcr-commons
   `Text.encodeIllegalXMLCharacters` (`&`→`&amp;`, `<`→`&lt;`, `>`→`&gt;`,
   `"`→`&quot;`, `'`→`&apos;`; verified from the 2.22.3 bytecode in the
   image). Per token: a trailing `*` makes it a prefix extended to the next
   delimiter (a lone `*` is ignored); occurrences are found
   case-insensitively via `Pattern.quote` + `CASE_INSENSITIVE` (unless JVM
   property `oak.query.caseSensitiveHighlight`), and marked only when bounded
   by start/end or a delimiter (`!Character.isLetterOrDigit`). Marked runs are
   wrapped in `<strong>`…`</strong>`; the whole in
   `<div><span>`…`</span></div>`. There is **no length limit** in the
   highlighting branch; `noHighlight` (unused from `ResultRowImpl`, which
   always passes `true`) would cut at 150 chars.

### 6.3 Facets

#### 6.3.1 Planning and field naming

`FulltextIndexPlanner.getPlanBuilder` iterates property restrictions; a
`rep:facet` restriction's value (the column, e.g. `rep:facet(jcr:title)`) is
reduced by `FulltextIndex.parseFacetField` (`substring("rep:facet".length() + 1, length - 1)`)
to the property name; the rule's property definition must exist and have
`facets = true` (`PropertyDefinition.facet`), else the index **opts out**
(`return null`). The names are stored in plan attribute `oak.facet.fields`
(`ATTR_FACET_FIELDS`) in restriction order.

The counted field is `FieldNames.createFacetFieldName(prop)` = `prop + "_facet"`,
a sorted-set doc-values field whose terms are
`dim + U+001F + label` with U+001E escaping
([`lucene-oak-documents.md`](lucene-oak-documents.md) §5.2). Only STRING
properties produce facet values (§5.1 there).

#### 6.3.1a The definition's `facets` nodes

Indexing a facet property writes into the **definition**, visibly:
`NodeStateFacetsConfig` (`oak-lucene` `util/NodeStateFacetsConfig`) creates a
`facets` child (`jcr:primaryType` `nt:unstructured`) of the index
definition, and `LuceneDocumentMaker` calls `setMultiValued(dim, true)` for
a multi-valued facet property, which creates `facets/<dim>` (`jcr:primaryType`
`nt:unstructured`, `multivalued` = `true`; a relative dimension `a/b` makes
nested nodes) in the same indexing commit. A store read after Oak indexed a
multi-valued facet property therefore carries those nodes (seen in task
1316's fixtures); a query only reads the store, so froe never writes them.

#### 6.3.2 Counting (`lucene/util/FacetHelper.getFacets`)

Lazily, on the first `getValue("rep:facet(…)")` of any row
(`DelayedLuceneFacetProvider`, the default since
`OLD_FACET_PROVIDER = Boolean.getBoolean("oak.lucene.oldFacetProvider")` is
false). With the default `oak.lucene.cacheFacetResults = true` and
`oak.lucene.cacheFacetEagerFill = true`, the first request computes all
facet columns of the plan (`fillFacetCache`) on a freshly acquired searcher,
caching per `column + "/" + numberOfFacets`.

Per facet property:

1. `state = new DefaultSortedSetDocValuesReaderState(reader, prop + "_facet")`
   — throws `IllegalArgumentException` if no segment has that doc-values
   field; caught, warned "facets for … not yet indexed", that property simply
   has no facets (its column is `null`, §6.3.3).
2. `FacetsCollector.search(searcher, query, null, 1, Sort.INDEXORDER, fc)` —
   collects the **set of all documents matching the Lucene query** (live docs
   only). It is *not* the set of rows the query engine finally returns: path
   post-filtering (`shouldInclude`), path transformation de-duplication,
   query-engine-side conditions the index did not evaluate, and the result
   limit/offset do **not** reduce facet counts.
3. Mode (`search/IndexDefinition.SecureFacetConfiguration.getMode`): the
   definition's `facets/secure` property — BOOLEAN `true`→SECURE,
   `false`→INSECURE; STRING `"insecure"`/`"statistical"`/`"secure"`; absent →
   JVM property `oak.facets.secure`, default → **SECURE**.
   * INSECURE: `SortedSetDocValuesFacetCounts`.
   * SECURE (`lucene/util/SecureSortedSetDocValuesFacetCounts`): computes the
     plain top-N, then for every matching doc whose
     `filter.isAccessible(storedPath + "/" + dim)` is false, decrements each
     label of that doc's ords that is in the top-N; zeroed labels are removed;
     the result's total is re-summed.
   * SECURE reads the stored `:path` of **every** matching document
     (`reader.document(doc).getField(":path").stringValue()`), whatever the
     session. A matching document without a stored `:path` (Oak never writes
     one, but a damaged or foreign index can hold one) makes the count throw
     a `NullPointerException`, which `FulltextIndex.IndexResultRow.getValue`
     wraps (`catch (IOException | RuntimeException e) { throw new RuntimeException(e); }`),
     so reading the column throws
     `java.lang.RuntimeException: java.lang.NullPointerException: Cannot invoke "org.apache.lucene.index.IndexableField.stringValue()" because the return value of "org.apache.lucene.document.Document.getField(String)" is null`
     (probes `query-facets/scripts/nopath`, and `modes` for INSECURE, which
     reads no stored field).
   * STATISTICAL: if total hits `< sampleSize` behaves as SECURE (including
     the stored `:path` read above, probe `sampled`); else samples
     `sampleSize` docs with `TapeSampling(new Random(seed), …)` and scales
     each count by `accessible / sampleSize` (integer `long` arithmetic,
     zeros dropped). `sampleSize`: definition `facets/sampleSize` if > 0, else
     JVM `oak.facet.statistical.sampleSize`, default **1000**.
4. `MultiFacets(facetsMap, NULL_FACETS)`; `getTopChildren(numberOfFacets, prop)`.
   `topN <= 0` (`facets/topChildren` 0 or negative) and a dimension that was
   not indexed (`NULL_FACETS`) throw `IllegalArgumentException`, which
   `DelayedLuceneFacetProvider.getFacetsUncached` catches (returning
   `null`): the column is `null` (probes
   `topzero`, and `edges` for `rep:facet(none)`). When nothing is counted
   (no matching document carries the dimension), `getDim` returns `null`,
   so the column is `null` too (probes `aux` `term:a=9`, `edges` `term:k=9`).
   Each count is an `int` (`LabelAndValue.value.intValue()` into
   `FulltextIndex.Facet(String, int)`).
   Once a label is counted, `getDim` creates its `TopOrdAndIntQueue(topN)`
   lazily: oak-lucene's `PriorityQueue` throws `IllegalArgumentException`
   (`maxSize must be <= 2147483391; got: …`, caught: column `null`) for
   `topN > ArrayUtil.MAX_ARRAY_LENGTH` = `Integer.MAX_VALUE - 256`, and
   otherwise allocates `new Object[topN + 1]`. That allocation fails with
   `java.lang.OutOfMemoryError: Java heap space` — an `Error`, which
   `IndexResultRow.getValue` does not catch — at a point set by the JVM's
   ergonomic heap (probe `query-facets/heap`: `MaxHeapSize` 2 074 083 328
   on an 8 GiB podman machine; `topN` 516 947 963 allocates in an empty
   heap, 516 947 964 does not; the VM's array-size limit is never reached).
   froe refuses `topN` above 2^26 as `R-query-heap`.

`numberOfFacets = IndexDefinition.getNumberOfTopFacets()` = `facets/topChildren`,
default `DEFAULT_FACET_COUNT = 10`.

**Top-N order** (`L:facet/…/sortedset/SortedSetDocValuesFacetCounts.getDim`,
`TopOrdAndIntQueue.lessThan`): iterate global ords of the dimension's range
ascending; a label enters the queue only if its count `> bottomCount` once
the queue is full. Output sorted by **count descending, then ord ascending**
— the ord order is the byte order of the UTF-8 term `dim␟label`, i.e. label
byte order. `label = FacetsConfig.stringToPath(term)[1]` (unescaped).

**Admin sessions.** `FilterImpl.isAccessible(path)` is
`permissionProvider.isGranted(path, Session.ACTION_READ)`. For an
administrative session this is true for every path, so SECURE equals INSECURE
and STATISTICAL never changes a count (`accessibleCount == sampleSize`). The
random seed — definition property `seed` (LONG) or, absent,
`UUID.randomUUID().getMostSignificantBits()` in the `IndexDefinition`
constructor — is therefore **non-deterministic but irrelevant for admin**; it
would matter only for a restricted session (out of scope). Interop test F4
confirms the admin claim.

#### 6.3.3 Column value

`FulltextIndex.IndexResultRow.getValue` (every row of the result gets the same
value): `null` if the provider returns `null`; else
`JsopBuilder().object()`, per facet `key(label).value(count)` (`value(long)`),
`endObject()`. JsopBuilder (`oak-commons/…/json/JsopBuilder`, `lineLength = 0`,
`JSON_NEWLINES = false`) emits no whitespace: `{"a":3,"b":1}`. Key encoding
(`encode`/`escape`): `"`→`\"`, `\`→`\\`, `\b \f \n \r \t` as such, other
chars `< 0x20` as `\u%04x` (lowercase hex), an unpaired surrogate as
`\u%04x`, everything else (including non-ASCII) verbatim. For an
administrative session the facet list is never empty: when nothing is
counted the provider returns `null` (§6.3.2 step 4), so the column never
reads `{}`; `IndexResultRow.getValue` then falls back to the row's own
value for that column, which for `rep:facet(…)` is `null`.

**Union queries** merge facets across branches
(`query/UnionQueryImpl.FacetMerger`, `oak-query-spi/…/query/facet/FacetResult`):
from the **first row** of each side, labels are read with
`JsopTokenizer.getEscapedToken()` (still escaped), counts summed per label in
`LinkedHashMap` insertion order (left first), then
`Collections.sort(…, reverseOrder(comparingInt(count)))` (stable), and
re-encoded with `JsopBuilder` — a label containing `"` or `\` is escaped
**twice**, and the merged list is **not** truncated to `topChildren`. Every row
of both sides then carries the merged JSON.

### 6.4 Spellcheck

Request: `SpellcheckHelper.getSpellcheckQuery("term=…", reader)` — the string
after `"spellcheck?"` (removed with `String.replace`, i.e. every occurrence)
split on `&`, each part on `=`; a part not splitting into exactly 2 throws
(`"Unparsable native Lucene Spellcheck query"`) — a term containing `=` or
`&` therefore fails, the exception is caught in `loadDocs` and the query
returns **no rows**. The last `term` wins; without one, `new Term(":spellcheck", null)`
throws a `NullPointerException`, also caught (no rows). Result:
`SpellcheckQuery(new Term(":spellcheck", text), 10, reader)`.

`DirectSpellChecker.suggestSimilar(term, 10, reader)` with all defaults
(`L:suggest/…/spell/DirectSpellChecker.java`): mode
`SUGGEST_WHEN_NOT_IN_INDEX`; `minQueryLength = 4` code points (shorter → no
suggestions); the term is lowercased with `Locale.ROOT`; if its
`docFreq > 0` in `:spellcheck` → **no suggestions** (`docFreq` counts deleted
documents until a merge drops them, so a word whose only document was
deleted still suppresses suggestions, and is still suggested itself); `maxQueryFrequency = 0.01f`;
`thresholdFrequency = 0`; `inspections = 10 * maxInspections(5) = 50`;
first a `FuzzyTermsEnum` at edit distance 1, then (if fewer than 50) at
`maxEdits = 2`, prefix length `max(minPrefix=1, ed-1)`, transpositions on;
candidates with `df <= 0` or equal to the query are skipped; score
`= boost / scaleFactor + minSimilarity` (internal Levenshtein); `score < accuracy (0.5f)`
skipped. The union is sorted by `reverseOrder(SuggestWordQueue.DEFAULT_COMPARATOR)`
(score desc, then freq desc, then string ascending by `String.compareTo`,
UTF-16 units) with `ArrayUtil.timSort`, trimmed to 10. The per-pass queue
keeps the best 50 by boost, ties to the smaller term bytes; a candidate
whose boost is not above a full queue's least is skipped. The
`MaxNonCompetitiveBoostAttribute` feedback that lowers the enumeration's
edit distance only prunes terms that the skip would drop anyway.

ACL/existence re-check (`LucenePropertyIndex.query`, spellcheck branch): for
each suggestion in order, `aclCheckField = ":fulltext"` if the definition is
full-text-enabled else `":spellcheck"`;
`new QueryParser(LUCENE_47, aclCheckField, definition.getAnalyzer()).createPhraseQuery(aclCheckField, QueryParserBase.escape(s))`,
plus `addDescendantClauseIfRequired` (an `:ancestors` MUST term for a
non-root `ALL_CHILDREN` path restriction when path restrictions are
evaluated); `searcher.search(q, 100)`; the suggestion is emitted if any of the
top 100 hits' `filter.isAccessible(prefix + storedPath)` (`prefix` = filter
path, `""` for `/`). A suggestion whose phrase query finds nothing in
`aclCheckField` is **dropped** even for admin: a word of a deleted document,
or text only `:spellcheck` holds. A stemming default analyzer does not drop
a word, since it analyzes the suggestion too. `createPhraseQuery` is
`QueryBuilder`'s, so it analyzes the **escaped** text as is (the backslashes
reach the analyzer), and `definition.getAnalyzer()` takes `:spellcheck`
through its default chain, not the writer's shingles. An analysis with no
token (a stop word of a custom analyzer) gives a `null` query; the search
throws, `loadDocs` catches it, and the rows queued for earlier suggestions
are returned.

Rows: `FulltextResultRow(suggestion)` — virtual, path `"/"`, score `1.0`,
columns `rep:spellcheck()` and `rep:suggest()` = the suggestion; unique-path filtering is off
(`disableUniquePaths`). Order = suggestion order. `noDocs = true`, so one batch.

The oracle `crates/froe/tests/fixtures/query-spellcheck/` (task 1361) replays
this branch in the pinned image over indexes Oak's own writer built.

### 6.5 Suggest

Data: a separate Lucene index under the definition's `:suggest-data` child
(`SUGGEST_DATA_CHILD_NAME`), opened by `reader/DefaultIndexReaderFactory`
only when `isSuggestEnabled()`, through
`SuggestHelper.getLookup(suggestDirectory, definition.getAnalyzer())`
(`reader/DefaultIndexReader` constructor) — an
`AnalyzingInfixSuggester(LUCENE_47, null, analyzer, analyzer, minPrefixChars = 3)`
whose directory is the Oak directory. It is rebuilt by the async indexer at
most every `suggestUpdateFrequencyMinutes` (default
`DEFAULT_SUGGESTER_UPDATE_FREQUENCY_MINUTES = 10`, from `suggestion/` child or
the definition), from `LuceneDictionary(reader, ":suggest")`, whose weights
are all **1** (`InputIterator.InputIteratorWrapper.weight()`); the suggester
writes with `Lucene46Codec` (`getIndexWriterConfig`). froe reads the
persisted state, exactly what a restarted Oak would open.

Request: any function restriction whose value starts with `suggest?` —
`suggest('t')` and `native('lucene', 'suggest?…')` alike — has every
`suggest?` removed (`String.replace`) and goes to
`SuggestHelper.getSuggestQuery`: same `&`/`=` parsing as spellcheck
(`String.split`, trailing empty strings dropped, so `term=` and a leading
`&` throw while a trailing `&&` does not); the last `term` wins and other
keys are ignored. A missing `term` gives `null`, which is an NPE (caught →
no rows) only when a suggester with documents exists, else simply no rows.
`SuggestHelper.getSuggestions`: if the lookup exists and `getCount() > 0`
(the suggester's `count` field, `reader.numDocs()` when the index node
opened it), `suggester.lookup(text, 10, allTermsRequired = true, doHighlight = false)`
(`L:suggest/…/analyzing/AnalyzingInfixSuggester.lookup`): the query
analyzer tokenizes the text under the field `""`; every token but the last
becomes a MUST `TermQuery("text", tok)`; the last token, if the largest
token end offset equals the stream's final offset after `end()` (the text
does not end in a separator, e.g. `'quick '` does), becomes
`TermQuery("textgrams", tok)` when `tok.length() < 3` (UTF-16 units), else
`PrefixQuery("text", tok)`; otherwise a `TermQuery("text", tok)`. Hits are
collected by `FirstNDocsCollector(10)` — the first 10 matching doc ids in
index order (the build sorts by weight descending; with all weights equal the
build order is `LuceneDictionary` term order). Result: `LookupResult(text from binary DV "text", weight from numeric DV "weight")`.

> **Quirk.** `FirstNDocsCollector.collect` stores the **segment-local** doc
> id (`docBase` is tracked but never added). The suggester index is written as
> one segment by `build`, so this is harmless on stores Oak produced; froe
> should reproduce the segment-local id if it ever meets more than one segment.

ACL re-check: `QueryParser(LUCENE_47, ":suggest", isSuggestAnalyzed() ? definition analyzer : SuggestHelper.analyzer /* CRTokenizer */)`,
`parse("\"" + escape(key) + "\"")`, descendant clause, top 100, first
accessible hit → emit `FulltextResultRow(key, (double) weight)`: virtual,
path `/`, score = weight (1.0), columns `rep:suggest()` **and**
`rep:spellcheck()` = key (`FulltextIndex.IndexResultRow.getValue` answers
both from the row's suggestion). A suggestion whose documents were deleted
from `:data` since the suggester was last built is dropped here: the
dictionary keeps deleted documents' terms until the next build.
`suggestAnalyzed` comes from `suggestion/suggestAnalyzed` or the
definition's `suggestAnalyzed`, default false (`IndexDefinition.evaluateSuggestAnalyzed`).
`loadDocs` catches any exception of this loop, but the rows already queued
for earlier suggestions stay and are returned.

The oracle `crates/froe/tests/fixtures/query-suggest/` (task 1362) replays
this branch in the pinned image over indexes Oak's own writer built.

### 6.6 Similarity: `rep:similar` and `mlt?`

`getLuceneRequest`: `mltQueryString = query.replace("mlt?", "")`. If any
indexing rule has similarity properties (`IndexingRule.getSimilarityProperties()`,
property definitions with `useInSimilarity`), the feature-vector path is
used; otherwise MoreLikeThis.

**Parameters** (`search/MoreLikeThisHelperUtil.getParamMapFromMltQuery`):
split on `&` then `=`; not exactly two parts → `RuntimeException` (a path
containing `&` or `=` makes the query fail → no rows).

**Errors.** Each helper catches every exception it meets and throws a new
`RuntimeException` with its own message and **no cause**:
`could not handle MLT query <q>` (`MoreLikeThisHelper`) and
`could not handle similarity query <q>` (`SimSearchUtils`), `<q>` being the
string after `mlt?` was removed (probes `query-similar/out/text`,
`out/vectors`: e.g. `mlt?` alone gives `could not handle similarity query `
with a trailing space). No inner exception text reaches the caller. Keys: `mlt.fl`,
`mlt.mindf`, `mlt.maxdf`, `mlt.mintf`, `mlt.boost`, `mlt.qf`, `mlt.maxdfp`,
`mlt.maxntp`, `mlt.maxqt`, `mlt.maxwl`, `mlt.minwl`, `stream.body`.
`rep:similar` always sends `mlt.fl=:path&mlt.mindf=0&stream.body=<path>`.

#### 6.6.1 MoreLikeThis (`lucene/util/MoreLikeThisHelper.getMoreLikeThis`)

`new MoreLikeThis(reader)` (DefaultSimilarity) with `setAnalyzer(analyzer)`,
`analyzer` being `getLuceneRequest`'s `defn.getAnalyzer()` — the
definition's analyzer as queries use it, **without** the writer's routing
of `:suggest` to the suggest analyzer;
defaults (`L:queries/…/mlt/MoreLikeThis.java`): `minTermFreq = 2`,
`minDocFreq = 5`, `maxDocFreq = Integer.MAX_VALUE`, `boost = false`,
`boostFactor = 1`, `maxQueryTerms = 25`, `maxNumTokensParsed = 5000`,
`minWordLen = maxWordLen = 0`, no stop words. `mlt.maxdfp` sets
`maxDocFreq = pct * ir.numDocs() / 100` (int arithmetic).

If `fields[0]` is `:path`: `TermQuery(:path, text)` top 1. Not found → `like(new StringReader(text), ":path")`
(analyzes the path string as text). Found → field names = the names of the
document's **stored** fields except `:path` (`doc.getFields()`, binary stored
fields such as `simbin:*` included), one entry per stored value
(duplicates kept), then `like(docNum)`:

* `retrieveTerms(docNum)`: for each field name (duplicates repeat the work):
  term vectors are absent in Oak documents, so the stored values of that field
  are analyzed with the definition analyzer — each value's
  `Field.stringValue()`: a string, a stored number's `toString`, while a
  binary value has none and adds nothing — (`addTermFrequencies(Reader…)`:
  first occurrence counts 1, later `++`, stop after `maxNumTokensParsed`
  tokens per value) into one `HashMap<String,Int>` shared across fields.
* `createQueue`: for each word **in `HashMap` key iteration order**: skip if
  `tf < minTermFreq`; `docFreq` = max over the field names of
  `ir.docFreq(new Term(field, word))`, `topField` = the first field reaching
  that max; with `minDocFreq = 0` (from `rep:similar`) the min filter is off;
  skip `docFreq > maxDocFreq` or `docFreq == 0`;
  `idf = DefaultSimilarity.idf(docFreq, numDocs)` =
  `(float)(Math.log(numDocs/(double)(docFreq+1)) + 1.0)`, `score = tf * idf`
  (float). Inserted into `FreqQ` (a Lucene `PriorityQueue` with
  `lessThan(a,b) = a.score > b.score`, sized to the word count).
* `createQuery`: pop in order (highest score first; equal scores in the
  order the heap yields them, which depends on insertion order), each as a
  `SHOULD TermQuery(topField, word)` of a fresh `BooleanQuery` (coord on), up
  to 25 terms.

**froe must emulate** `java.util.HashMap<String,…>` iteration order and Lucene's
`PriorityQueue` (`core:util/PriorityQueue.java`, `upHeap`/`downHeap`)
exactly: they decide which of equally-scored terms make the 25-term cut and
the clause order, and clause order changes the float summation in
`BooleanScorer`.

The source document itself is a hit and is returned like any other row (Oak
does not exclude it).

#### 6.6.2 Feature-vector similarity (`lucene/util/fv/SimSearchUtils`)

`getSimilarityQuery(sp, reader, mltQueryString)`: splits on `&` and `=` like
`MoreLikeThisHelperUtil`, but **stops at the first `stream.body`**: a
malformed part before it throws, one after it is never read (probe
`vectors`: `mlt?stream.body=/s&broken` builds the query,
`mlt?broken&stream.body=/s` fails). It takes that `stream.body` only;
finds the doc by `TermQuery(:path, text)`; for each similarity property
definition `pd` in rule order, reads `doc.get("sim:" + pd.name)` — the
field's **first string value**; for a string vector that is the original
property text (`FieldFactory.newSimilarityField` stores the value as given,
commas included), for a binary vector the space-separated
`Double.toString` values — and, if it is not blank after `trim()`, builds
`createLSHQuery(field, minhashTokens(LSHAnalyzer, value), 1f, 1f)`:
`bandSize = 1`, so a `BooleanQuery` of `SHOULD ConstantScoreQuery(TermQuery(sim:<p>, minhash))`
per token (no `minimumNumberShouldMatch`, since `similarity < 1` is false).
If the doc has stored `simtags` values, a `BooleanQuery` of `SHOULD TermQuery(simtags, tag)`
over the **raw** stored tag strings (`doc.getValues`, not analyzed) with
boost `0.5f` is added too — inside the per-property loop, so once **per
vector property** that produced a clause. The outer query is `new BooleanQuery(true)`
(**coord disabled**). No source doc, or no non-empty vector → `null` → no
query added → if nothing else, `getLuceneRequest` throws `IllegalStateException`
("No query created") → caught → no rows.

`LSHAnalyzer` (`lucene/util/fv/LSHAnalyzer`): `FVTokenizer` (split on `,`
and whitespace) → `TruncateTokenFilter(3)` (keep first 3 chars) →
`FeaturePositionTokenFilter` (`"<1-based index>_<token>"`) →
`ShingleFilter(5, 5)`, separator `" "`, no unigrams → `MinHashFilter(hashCount = 1, bucketCount = 512, hashSetSize = 1, withRotation = true)`
(`MinHashFilter.DEFAULT_*`; MurmurHash3 x64-128 with seed 0, a port of
Lucene 6's `MinHashFilter`; deterministic).

**Rerank** (`LucenePropertyIndex.query` → `SimSearchUtils.bruteForceFVRerank`),
only when the native string starts with `mlt?`, the batch has more than one
hit, and some similarity property has `similarityRerank`: on the **first
batch only** (50 hits; `earlyStop` sets `noDocs`): for each rerank property,
the first hit is taken as the input vector (from stored `simbin:<p>`, decoded
as big-endian doubles); each hit with a vector gets
`distance = sqrt(Σ (y_i - x_i)^2) + 1e-10` (Java `Math.pow(·,2)`, `Math.sqrt`,
double), NaN/∞ hits discarded, `score = (float)(1d / distance)`; hits with
`distance >= 10 * distSum / counter` (or no distance) are dropped — with no
distance at all, `0d / 0d` makes the threshold NaN and **every** hit is
dropped (probes `vectors` `/n20`, a NaN source vector, and `two` `/c`,
whose first hit has no rerank vector: empty rerank, no rows);
`Arrays.parallelSort` by score descending (stable for ≤ 8192 elements, which
delegates to TimSort); top `k = 15` kept. The rows are emitted in that order
and the cursor ends.

### 6.7 Native `lucene` queries

Any other native string: `new QueryParser(VERSION /* LUCENE_47 */, "", analyzer).parse(query)`
(classic parser, `L:queryparser/…/classic/QueryParserBase` defaults:
`OR_OPERATOR`, `lowercaseExpandedTerms = true`,
`CONSTANT_SCORE_AUTO_REWRITE_DEFAULT`, `allowLeadingWildcard = false`,
`phraseSlop = 0`, `fuzzyMinSim = FuzzyQuery.defaultMinSimilarity`,
`analyzeRangeTerms = false`, `autoGeneratePhraseQueries` false for
`LUCENE_47`). A `ParseException` becomes a `RuntimeException`; at execution
it is caught in `loadDocs` → **no rows**; in `getPlanDescription` it
propagates (explain fails). The query is combined with a full-text
constraint if present, but **not** with the non-full-text constraints
(`addNonFullTextConstraints` runs only in the `else` of `pr != null`) — path
and property conditions of a native query are left to the query engine.

**JVM-dependent:** `QueryParserBase.locale = Locale.getDefault()` and
`timeZone = TimeZone.getDefault()` are used when a range query's endpoints
parse as dates (`getRangeQuery` → `DateFormat.getDateInstance(SHORT, locale)`).
froe cannot know the image JVM's default locale/time zone from the store;
it treats the image's values as constants: `Locale.getDefault()` is `en_US`
and `TimeZone.getDefault()` is `Etc/UTC` (offset 0, no daylight saving),
probed in the pinned image as the `sling` user, with its `LANG`/`LC_ALL=
en_US.UTF-8`, unset `TZ` and `/etc/timezone` of `Etc/UTC` (task 1349 of
plan 0013; `lucene-explanation-vectors.tsv` records them in its header).
Oak sets no date resolution, so `DateTools.dateToString(date, null)` throws
a `NullPointerException` that `getRangeQuery` swallows: an endpoint that
parses as a date (`[1/1/2000 TO 12/31/2000]`) is never converted and stays
its lower-cased text. The locale therefore decides only lower-casing
(task 1351, `lucene-classic-query-parser/vectors.tsv`).

What escapes `parse` (task 1351, probed in the image): a `ParseException`
(syntax, lexical, `'*' or '?' not allowed as first character in
WildcardQuery`, `Fractional edit distances are not allowed!`, a bad
`\uXXXX` escape, and too many boolean clauses) arrives as
`RuntimeException(ParseException("Cannot parse '<q>': <message>", cause))`.
`RegexpQuery`'s constructor parses and compiles `/…/` (lower-cased) and its
`IllegalArgumentException`/`NumberFormatException` escapes unwrapped, as
does `setSlop`'s `IllegalArgumentException: slop value cannot be negative`
for a phrase `"a b"~-1`. A bare `*` fails (no leading wildcard); `*:*` is
`MatchAllDocsQuery`.

The text is `String.valueOf(pr.first.getValue(pr.first.getType()))`,
read before any prefix test (task 1364). A restriction with no `first`
throws `NullPointerException` there; only a join's `EQUAL null` makes
one, at execution (prepare time sees `KNOWN_VALUE`), where `loadDocs`
catches it: no rows for that join row. A BINARY value's text is the
blob's `toString()`. For a stored binary that is a segment record id
(`RecordId.toString`, `String.format("%s.%08x", segmentId,
recordNumber)`, read from the image's `oak-segment-tar` jar), parsed on
the default field `""`, which no Oak document has, so it matches nothing.
A literal or bind value CAST or converted to BINARY is instead a
`StringBasedBlob` (`Conversions.convert(…).toBinary()`), whose
`toString()` is the string itself (`StringBasedBlob.toString` returns its
value, read from the image's `oak-store-spi` jar), which the prefix tests
and the parser then read. So is a BINARY bind value made from text,
`ValueFactory.createValue(text, PropertyType.BINARY)` (what `froe query
--bind NAME=Binary:TEXT` binds): `PartialValueFactory` makes
`BinaryPropertyState.binaryProperty("", text)`, a `StringBasedBlob`, and
`QueryManagerImpl.convertMap` hands that blob on; nothing is written to a
segment, so `native('lucene', $v)` bound to `Binary:title:hello` parses
`title:hello` (probed, task 1375, `fixtures/query-review-1375/`). Only a
binary the caller first wrote to the session's segment store
(`ValueFactory.createBinary(InputStream)`) lands in a fresh segment with a
random id; per the plan's thread-race policy froe prints one record id
Oak could have produced for that write (`native::BOUND_BINARY_RECORD_ID`,
record 0 of a data segment id with the version-4 and data bits). froe
tells the forms apart: `BinaryReference::Bytes` is the `StringBasedBlob`,
`BinaryReference::Created` a binary the caller wrote first (froe itself
never makes one; a library caller binding such a value does), `Stored` a
store's. A stored binary held by an external blob store is a
`SegmentBlob` too: its text is the id of the value record naming the
blob (`BinaryReference::StoredExternal` carries it). A multi-valued value
(a join's value from a multi-valued property) is `getValue(STRINGS…)`, a
`List`, so its text is `AbstractCollection.toString`: `[a, b]`, `[1, -2]`,
`[]`, a binary element its record id — never a Java array's
`[Ljava.lang.String;@…` (probed, review follow-up 3,
`fixtures/query-review-1375-3/out/values.tsv`). Without `first` the
`NullPointerException` is the helpful `Cannot invoke
"org.apache.jackrabbit.oak.api.PropertyValue.getType()" because
"pr.first" is null` (the argument is evaluated first; `npe.tsv`).
`Filter::native_value` gives a `StringBasedBlob`'s string, so a
`CAST('mlt?…' AS BINARY)` (or `spellcheck?`/`suggest?`) reaches that
helper's branch in both versions, as a string would (the compatVersion 1
fixture `fixtures/query-lucene-compat/` checks the plan text and rows).

### 6.8 `oak:scoreExplanation`

When the filter has the IS NOT NULL restriction on `oak:scoreExplanation`,
each hit gets `searcher.explain(query, doc.doc).toString()`
(`core:search/Explanation.toString(depth)`: per node `"  " * depth + summary + "\n"`;
summary `value + " = " + description`, or for `ComplexExplanation` with a
non-null match `value + " = " + ("(MATCH) " | "(NON-MATCH) ") + description`;
`value` is a Java `float` printed with `Float.toString`). The texts come from
each `Weight.explain`/`Similarity.explain` implementation and are part of
the Lucene-search specification section.

### 6.9 Readers, searcher and statistics

**Readers** (`reader/DefaultIndexReaderFactory.createReaders`): without
non-default mounts, one `DefaultIndexReader` over `OakDirectory(defn, ":data", readOnly)`
(or, when there is no `:data` and `persistence` — a single `STRING` —
`equalsIgnoreCase("file")`, `FSDirectory.open(new File(path))` if `path`, a
single `STRING`, names a file that exists on the Oak JVM's file system;
froe refuses a non-empty `path` as `R-query-file-persistence`, since the
store does not hold that file system), opened with
`DirectoryReader.open(directory)` — the latest commit, live docs from the
`.del` files of that commit. No `:data` child → no reader. With mounts (not
the case in the reference image), default-mount reader first, then non-default
mounts with `numDocs() > 0`.

**Index node** (`lucene/LuceneIndexNodeManager.open`): created if there is a
reader, or an NRT index whose async lane has not yet run; otherwise `null` —
then `acquireIndexNode` returns null and the index offers **no plan**
(`FulltextIndex.getPlans`).

**Searcher** (`LuceneIndexNodeManager.createReader`): exactly one primary
reader and no NRT readers → that `DirectoryReader` itself; otherwise
`new MultiReader(primaryReaders ++ nrtReaders, false)` in that order (primary
first). `new IndexSearcher(reader)` (no executor).

**NRT/hybrid.** `NRTIndexFactory.createIndex` creates an `NRTIndex` only for
definitions with `async` containing `nrt` or `sync`
(`isNRTIndexingEnabled`/`isSyncIndexingEnabled`). Its readers
(`NRTIndex.getReaders`) are the local, in-JVM index written by
`LocalIndexObserver` since this JVM started (plus the previous generation's),
never persisted to the store. **froe models a freshly started Oak on the same
store: NRT readers are empty**, so the searcher is the primary
`DirectoryReader`. Results of the running image can differ for content
committed after the last async cycle on hybrid indexes; interop tests must
wait for the async lane (or restart) before comparing. The synchronous
*property* part of hybrid indexes (`propertyIndexResult`, `HybridPropertyIndexLookup`)
is persisted and is covered in the planner/cursor section.

**`LuceneIndexStatistics`** (built once per searcher, in
`SearcherHolder`): `numDocs = reader.numDocs()` (live docs). For every field
of `MultiFields.getFields(reader)` (fields with postings) that is a
"property field" (`FieldNames.isPropertyField`: not starting `full:`,
`fullnode:` or `:`, not ending `_facet`) or is exactly `:nullProps`:
`reader.getDocCount(field)` — the sum over segments of the terms
dictionary's stored `docCount`, which **counts documents deleted later**
(`core:index/BaseCompositeReader.getDocCount`, `AtomicReader.getDocCount`;
`-1` if any segment's codec does not record it). `getDocCountFor(field)`:
`-1` if the fields could not be read; the stored count if present; else `0`
for a property field and `-1` otherwise. These feed
`FulltextIndexPlanner.getMaxPossibleNumDocs` and `getNumDocs`.

**Cursor size** (`LucenePropertyIndex.getSizeEstimator`): a
`TotalHitCountCollector` run of the full Lucene query on a freshly acquired
searcher — the number of matching live documents before path post-filtering;
`-1` for spellcheck/suggest. Used for `getSize()` (e.g. JCR
`NodeIterator.getSize`), not for row content.

### 6.10 Things froe cannot know

| Item | Why | Mitigation |
| --- | --- | --- |
| NRT (hybrid) in-memory documents | never persisted | model a restarted JVM (empty NRT) |
| Facet random seed without `seed` property | `UUID.randomUUID()` per definition load | irrelevant for admin (all accessible) |
| Default `Locale`/`TimeZone` in native range parsing | JVM state | record the image's values once |
| JVM system properties (`oak.facets.secure`, `oak.facet.statistical.sampleSize`, `oak.query.caseSensitiveHighlight`, `oak.lucene.oldFacetProvider`, `oak.lucene.cacheFacetResults`) | runtime config | assume defaults; record from the image |
| `BreakIterator.getSentenceInstance(Locale.ROOT)` rules | JDK ICU-derived data | port JDK's sentence rules (JDK version of the image) |

---

## 7. What depends on things froe cannot know

Each layer lists its own (§2.8, §3.10, §5.14, §6.10). Consolidated, with the
assumption froe makes and how the interop suite pins it:

| Input | Where it matters | froe's assumption | How to pin |
| --- | --- | --- | --- |
| NRT / hybrid in-memory Lucene documents of a running JVM | §3.1.1, §5.1, §6.9 | none: the view of a JVM restarted on the same store | wait for the async lane; restart the image or avoid `nrt`/`sync` definitions before comparing |
| Bad-index marks, mid-query searcher swaps | §3.1.1, §3.7.1 | none occur | — |
| Feature toggle `FT_OAK-10532` (improved IS NULL cost) | §3.4 | disabled (registered with `new AtomicBoolean()`) | `estimatedEntries` of an `IS NULL` query in EXPLAIN |
| System properties (`oak.fulltext.useActualEntryCount`, `oak.fulltext.defaultPropertyWeight`, `oak.lucene.*`, `oak.traversing.warning`) | §3, §6 | the defaults in the code | record the image's JVM arguments once |
| Query limits (`limitReads`, `limitInMemory`, strict path restriction) | §2, §3.7.2 | `QueryEngineSettings` defaults | engine specification pins the image's OSGi values |
| JVM default locale (lower-casing of wildcard/fuzzy/range terms; native-query date parsing) and time zone | §4, §6.7 | `en_US` and `Etc/UTC`, the image's (probed, task 1349 of plan 0013) | recorded in the header of `lucene-explanation-vectors.tsv` |
| `Math.log` (idf) and `Math.pow` (counter cost) results on the image's JVM | §5.4.2, §2.3.3 | the correctly rounded results | idf and cost test cases in §8 |
| A registered `FulltextQueryTermsProvider` / `IndexAugmentorFactory` | §4 | none in the stock image | EXPLAIN `luceneQuery` of a full-text query |
| JDK sentence `BreakIterator` rules (postings highlighter) | §6.2 | a port of the JDK 21 rules | excerpt test cases |

Observed in the pinned image (task 1318, `crates/froe-cli/tests/interop/query/oracle.rs` `image_facts`;
the full list is QE §1.4):

| Input | In the image |
| --- | --- |
| JVM arguments | no `-D` for any `oak.*` or `oak.lucene.*` property, no `-Xss`/`-Xmx`: every property above has its code default |
| `user.language` / `user.country` / `user.timezone` | `en` / `US` / `Etc/UTC` (`Locale.getDefault()` = `en-US`) |
| `booleanClauseLimit` | 1024 (§5.6.1) |
| `Math.log`, `Math.pow(1.1, k)` | correctly rounded at every sampled point (QE §1.4 lists them) |
| JDK | Temurin `21.0.10+7-LTS`: the `BreakIterator` rules froe ports are JDK 21's |
| `getValue(Type.LONG)` of an index property (§2.3.3) | a multi-valued or empty multi-valued property: `IllegalStateException` with a **null** message; `STRING` `x` / `""`, `NAME` `a:b`, `BOOLEAN` `true`: `NumberFormatException: For input string: "<text>"`; `DOUBLE` NaN: 0; `DECIMAL` 12.7: 12, 1e400: 0; a `DATE` `ISO8601.parse` rejects: `NullPointerException: Cannot invoke "java.util.Calendar.getTimeInMillis()" because the return value of "org.apache.jackrabbit.oak.plugins.value.Conversions$5.toCalendar()" is null` (`property_conversions`) |
| a unique key without `entry` (§2.4) | `= 'v'`: `NullPointerException: Cannot invoke "org.apache.jackrabbit.oak.api.PropertyState.count()" because the return value of "org.apache.jackrabbit.oak.spi.state.NodeState.getProperty(String)" is null`; `IN (…)`: `… because "s" is null` (`unique_key_without_entry`) |
| Jackrabbit `XMLChar.isNameStart`/`isName` (jcr-commons 2.22.3) | agree with froe's `xml-chars.txt` on all 65536 BMP units (`xml_chars`) |
| commons-collections4 | 4.5.0, wired to oak-core |

Nothing else read here depends on wall-clock time or randomness: facet
sampling is randomized only in a mode an admin session never reaches (§6.3),
and the `loadDocs` time limits (§3.7.1) only fire on queries running for
minutes.

---

## 8. Interop test cases

Grouped by layer; each group's preamble states how the fixture is built. Every case compares, for an admin session against the pinned image and `froe query` over the same store (after the async lane has indexed the content): the rows in order, the selected columns (`jcr:score` as `Double.toString`), and the EXPLAIN text. Cases are cited as `§8.<group> #<n>`.

### 8.1 Property, node-type and reference indexes

Each runs against the pinned image after creating the content through the
JCR/Sling API (so Oak's editors build the index), then compares froe's
`froe query` (rows in order, and `explain` text) with Oak's
`QueryManager` result and `explain` for an admin session. "Order" means the
exact row sequence with no `ORDER BY`.

1. **Equality, mirror.** `/oak:index/foo` (`type=property`,
   `propertyNames=[foo]` as `NAMES`); 30 `nt:unstructured` nodes under
   `/content/t1` with `foo='x'` at varying depths and sibling names, 5 with
   `foo='y'`. `select * from [nt:base] where [foo] = 'x'` — rows and order
   (depth-first, map-record child order); `explain` shows
   `values: 'x'` and `estimatedCost:` as computed from the store's
   `:count_*`/visitor.
2. **IN across keys — reverse HashSet order.** Same store;
   `[foo] in ('x', 'y')` and `[foo] in ('y', 'x')`: identical row order, all
   `y` hits before all `x` hits; plan prints `'x', 'y'` in both.
3. **Multi-valued property dedup.** A node with `foo=['x','y']`; the IN query
   returns it once, at its `y`-key position.
4. **Empty string.** A node with `foo=''`. `[foo] = ''` returns it (plan
   `values: ':'`); `[foo] is not null` does **not** return it from the
   index (if the property index is the chosen plan — verify with explain).
5. **IS NULL / LIKE / range.** `[foo] is null` → property index not used
   (explain shows another index or traversal); `[foo] like 'x%'` and
   `[foo] > 'a'` → plan `values: all values in the index (warning: may be slow)`,
   rows in key-stored order with path dedup.
6. **Path restriction.** `isdescendantnode('/content/t1/a')` with `[foo]='x'`;
   verify rows and that `estimatedCost` reflects the counter scaling
   (requires `/oak:index/counter` populated — create ≥ a few thousand nodes).
   Also a non-existent descendant path → `estimatedCost: 2.0`.
7. **includedPaths / excludedPaths.** `/oak:index/bar` with
   `includedPaths=['/content/inc']`: unused without a path restriction,
   used under `isdescendantnode('/content/inc')`, unused under
   `isdescendantnode('/content')`; with `excludedPaths=['/content/inc/ex']`
   unused under `isdescendantnode('/content/inc')`.
8. **declaringNodeTypes.** Index with `declaringNodeTypes=[nt:unstructured]`:
   used for `[nt:unstructured]`, not for `[nt:base]`; a relative condition
   `[jcr:content/foo]='x'` on it is not used (OAK-3589), while an index
   without `declaringNodeTypes` serves it and returns the **parents** (ancestor
   cursor).
9. **Unique index.** `unique=true` over `uid`; `[uid]='a'` → cost `2.0`;
   `[uid] in ('a','b','c')` → forward HashSet order; `[uid] is not null` →
   all keys including the empty-string key.
10. **valuePattern.** `valuePattern='a.*'`: `[p]='abc'` served; `[p]='zzz'`
    not; `[p] is not null` not (regex → `matchesPrefix` false).
    `valueIncludedPrefixes=['ab']`: `[p] like 'abc%'` served,
    `[p] like 'a%'` not.
11. **Cost estimate at ≥ 100 matches.** A key with 150 hits at depth 4–6, no
    `entryCount`, no approximate counter on the key (delete `:count_*` is
    not possible through JCR — instead pick a store where the visitor path
    is taken; compare `getIndexCostInfo` / `explain` cost). Pins
    `Math.pow` truncation.
12. **entryCount / keyCount.** Set `entryCount=1000000`, `keyCount=100` on a
    definition; `[foo]='x'` → `estimatedCost: 10003.0` (2 + 10000 + 1);
    `[foo] is not null` → `1000002.0`.
13. **Tie between two definitions.** Two identical property indexes `a` and
    `b` over `foo`; the chosen one is the first in `/oak:index` map-record
    order (explain names it).
14. **option(index name/tag).** `option(index name b)` selects `b`;
    `option(index tag t)` with `tags=['t']` on one definition; a
    `selectionPolicy='tag'` definition unused without the tag; `useIfExists`
    pointing at a missing node disables a definition.
15. **Disabled / ordered.** `type=disabled` and `type=ordered` definitions
    over `foo` are never chosen; `/oak:index/nodetype` set to `disabled`
    makes `select * from [nt:unstructured]` fall back (explain).
16. **Node type.** `select * from [nt:folder]` (subtypes `sling:Folder`,
    `sling:OrderedFolder`): explain
    `nodeType … primaryTypes: [<HashSet order>] mixinTypes: []`; rows:
    per type key in reverse HashSet order of encoded names. Also a mixin
    selector `[mix:referenceable]` (mixin subtypes + primary types that
    inherit it).
17. **Reference.** Node `/content/r/target` (`mix:referenceable`) referenced
    by `ref1` and `ref2` on `/content/r/a`, `ref1` on `/content/r/b`, and a
    weak reference: `PROPERTY([*], 'Reference') = $uuid` → each referrer
    once; `PROPERTY([ref2], 'Reference') = $uuid` → only `/content/r/a`;
    `'WeakReference'` variant; explain text exactly.
18. **Read limit.** Optional/expensive: > 110000 hits on one key → Oak
    raises once the index's iterator has yielded 109998 paths (§2.3.2
    consequence 6; the engine's cursors may hold some back); froe must raise the same error at the same
    point (or document refusal).
19. **Function and path conditions.** `lower([foo]) = 'x'` and
    `[jcr:path] = '/content/t1/a'` never pick the property index.

---

### 8.2 Lucene planning, query construction and execution

Fixture unless stated: a definition `/oak:index/qtest` (`type=lucene`,
`async=async`, `compatVersion=2`, `evaluatePathRestrictions=true`) with one
rule `nt:unstructured` and properties `status {propertyIndex, ordered}`,
`count {propertyIndex, ordered, type=Long}`, `price {propertyIndex, type=Double}`,
`title {analyzed, nodeScopeIndex}`, `marker {propertyIndex, nullCheckEnabled}`;
200 `nt:unstructured` nodes under `/content/q` (some nested two levels) with
mixed values, including `price` values `0.0`, `-1.5`, `2.5`. Wait for the
async lane, then compare.

1. **Discovery and plan text.** `select * from [nt:unstructured] where [status] = 'a'`
   — EXPLAIN's `lucene:qtest`, `indexDefinition:`, `estimatedEntries:`
   (= `ceil(docCount(status)/5)` per §3.4) and `luceneQuery: status:a`
   (a single query is not wrapped, §3.5).
2. **Estimate with path restrictions.** The same with
   `and isdescendantnode('/content/q')`, `ischildnode(...)`, `issamenode(...)`:
   `estimatedEntries` = `(int)(n*0.9)`, `n/2`, `1`.
3. **No `:data` yet.** Create a second definition and query before its first
   async cycle: no plan from it (falls back to another index or traversal).
4. **Version gate.** A definition with `compatVersion=1` and `fulltextEnabled`
   handled by `LuceneIndex` vs one with `compatVersion=2`: which plan text
   appears (`lucene:` vs `... ft:(...)`).
5. **Node type evaluation.** A rule for a custom primary type with
   `jcr:primaryType {propertyIndex}`; `select * from [my:type]`; EXPLAIN shows
   the SHOULD clauses in the `HashSet` order of the type and its subtypes.
6. **DIRECT_CHILDREN.** `where ischildnode('/content/q')` — `luceneQuery` with
   `+:ancestors:/content/q +:depth:[3 TO 3]`.
7. **EXACT / PARENT.** `issamenode('/content/q/n1')` → `:path:/content/q/n1`;
   a join whose filter for one selector carries a PARENT restriction (the
   engine specification gives the statement shape) → `:path:` of the parent,
   and `:path:///` when the child is the root.
8. **Property restriction clause order.** `where [price] = 2.5 and [status] = 'a' and [count] > 3`
   with all three indexed: EXPLAIN's clause order equals the `HashMap`
   iteration order of the three names.
9. **LIKE is always a wildcard.** `[status] like 'ab%'` → `luceneQuery: status:ab*`
   printed as a `WildcardQuery`; `like 'a\%b%'` matches a literal `%`.
10. **Double IS NOT NULL.** `[price] is not null`: rows with `0.0` and `-1.5`
    are **missing** from Oak's result.
11. **`!=` alone.** `[status] <> 'a'` → `-status:a *:*` (MUST_NOT plus the
    added SHOULD `MatchAllDocsQuery`, §3.5); nodes
    without `status` are filtered by the engine.
12. **IS NULL.** `[marker] is null` → `:nullProps:marker`; and on `status`
    (no `nullCheckEnabled`) → no Lucene plan for that restriction.
13. **Ordering by an ordered property.** `order by [count]`, `order by [count] desc`,
    `order by [status]` — row order per Lucene's sort (missing values as 0 for
    LONG, first for STRING), ties by doc id; `jcr:score` column is `NaN`.
14. **Score order and paging.** A full-text query with > 400 hits and many
    equal scores, `order by [jcr:score] desc`: identical order to Oak across
    the 50/100/200 batch boundaries.
15. **Relative property plan.** Rule on `nt:base` with `status`; query
    `[jcr:content/status] = 'a'` — path transformation (§3.6.2), and two
    documents mapping to one parent reported once.
16. **Synchronous property index.** A definition with
    `async=[async, sync]` and `status {propertyIndex, sync}`; after a restart,
    `[status] = 'a'`: EXPLAIN shows `propertyCondition: status = 'a'`; rows
    from `:property-index` first, `jcr:score` 0 for those.
17. **Query failure becomes no rows.** `[count] like '1%'` on the Long-typed
    property: EXPLAIN fails; the query returns zero rows.
18. **`option(index name qtest)` / `option(index tag x)`** with `tags` set and
    with `selectionPolicy=tag`: which definition plans.

**As run against the image (task 1370).** The phase's other definitions
(`qrel`, `qsync`, `ftTest`) undercut `qtest` on cost, so its cases name
their index (`option(index name …)`). A single-node `issamenode(…)`
(#2, #7) always plans traversal (`oneNode`).

### 8.3 Full-text parsing

Store setup for all: an `nt:unstructured` tree under `/content/ft` with
nodes `n1..n8` carrying `text` and `title` strings chosen per case, and a
Lucene index `/oak:index/ftTest` (`type=lucene`, `async=[async]` and
`async`-indexed before querying, `compatVersion=2`, `includedPaths=[/content/ft]`,
`indexRules/nt:unstructured/properties/text{name=text, analyzed=true, nodeScopeIndex=true}`,
`.../title{name=title, analyzed=true, nodeScopeIndex=true, boost=2.0}`). Each
case runs the query and `EXPLAIN` and compares rows (paths, order,
`jcr:score`) and the `luceneQuery:`/`fulltextCondition:` lines byte for byte.

1. `contains(*, 'hello world')` — conjunction; EXPLAIN shows the expansion
   with `title^2.0`.
2. `contains(*, '"hello world"')` vs. a node with `world hello` — phrase
   order matters.
3. `contains(*, 'hello OR world')`.
4. `contains(*, 'a b OR c')` with nodes {`a`}, {`a b`}, {`b c`} — expect the
   node with only `a` **returned** (Lucene flattening), `b c` not.
5. `contains(*, 'a AND b')` with nodes {`a b`}, {`a and b`} — only the
   second matches.
6. `contains(*, '-hello')`, `not contains(*, 'hello')`,
   `contains(*, '-hello world')`, `not contains(*, 'a OR b')`.
7. `contains([title], 'Foo*')`, `contains(*, '*oo')` (leading wildcard),
   `contains(*, 'f?o')`, `contains(*, 'foo~')`.
8. `contains(*, 'a:b')`, `contains(*, 'foo-bar')`, `contains(*, 'x/y')`,
   `contains(*, 'x=y')` — escaping and word-delimiter splits.
9. `contains(*, 'foo^2 bar')` — boost visible in EXPLAIN and score.
10. `contains(*, '"a b"~2')` — expect a query error from Oak's parser.
11. `contains(*, 'a OR')` — expect zero rows and a failing EXPLAIN.
12. `contains(*, '...')` on (a) an index with no node-scope props, (b) this
    index — pins the vacuous match-all wrap and the engine's post-filtering.
13. `contains(*, '[a TO c]')` and `contains(*, 'x<5')`.
14. A custom-analyzer index (`analyzers/default` without a lower-case
    filter) with `contains(*, 'ANDROID')` — the `andROID` rewrite.
15. XPath `//*[jcr:contains(jcr:content, 'x')]` against an index with an
    aggregate on `jcr:content` (field `fullnode:jcr:content`) and one
    without (path-transformed to `:fulltext`).
16. `contains(*, '?{"inferenceModelConfig":"m"}?hello')` — the prefix is
    stripped for `*` but not for a named property.

**As run against the image (task 1370).** `ftNoScope` (no node-scope
property) gives no plan for `contains(*, …)`, so #12 (a) falls to another
plan or traversal rather than the vacuous match-all.

### 8.4 Lucene search semantics (scoring, ties, paging, sorting)

Each runs against the image and froe over the same store; compare rows,
order and `jcr:score` (as `Double.toString`).

1. Full-text single term over 3 documents of different lengths
   (`CONTAINS(*, 'apple')`): exercises idf, tf, norms (byte315), order by
   score then doc id.
2. Same, after deleting one matching node and **without** reindex (the
   segment keeps the deleted doc): idf must still count it.
3. Index with ≥ 2 segments (two async cycles) and equal-scoring documents
   in both: tie order = segment order then doc.
4. Top-level `OR` of two terms (`CONTAINS(*, 'a OR b')`) where a document
   matches both: BS1 double summation and coord(2/2), coord(1/2).
5. The same OR under an `AND` with a property restriction: BS2 /
   `DisjunctionSumScorer` path; compare scores with case 4 for the shared
   document.
6. `CONTAINS(*, 'a b')` (implicit AND across positions) and
   `CONTAINS(*, '"a b"')` (phrase; positions by token index).
7. A path restriction (`ISDESCENDANTNODE`) with full text: `:ancestors`
   norm effect on score.
8. Prefix/wildcard `CONTAINS(*, 'app*')` on an index with < 1000 docs and on
   one large enough that the matched terms' summed `docFreq` stays below
   `(int) (0.001 * maxDoc)` (filter vs. Boolean auto-rewrite, §5.6.1;
   constant score, cost order in the conjunction). 1000 documents are not
   enough: the cutoff is then 1, so a single matching document already takes
   the filter path. The interop phase uses 4000+ documents (cutoff 4) for two
   one-document terms.
9. Double property `IS NOT NULL` with values −1.0, 0.0, 2.5, on a
   definition without `notNullCheck` (which would use `:notNullProps`
   instead): expected only 2.5.
10. `ORDER BY @title` (string, some nodes missing it), ascending and
    descending: missing first/last, `jcr:score` = NaN, BytesRef order with
    a supplementary character and a U+FFFD title.
11. `ORDER BY @n` on a LONG and a DOUBLE property with negative, `-0.0`,
    missing values.
12. A result of > 50 rows (crossing the 50/100/200 batch boundaries) with
    many equal scores: order identical to one unbounded search.
13. `ORDER BY` a property whose definition type and query type disagree
    (SORTED vs LONG doc values): Oak returns zero rows.
14. `IN (…)` with more values than `booleanClauseLimit` (1025 values):
    expected zero rows if the failure happens inside `loadDocs` (verify
    whether planning-time query construction fails first).
15. `oak:scoreExplanation` for case 1 (string equality of the explanation).

### 8.5 Auxiliary features

Each runs against the pinned image as admin; fixtures are created through the
image and the async lane awaited before comparing.

1. **E1 node excerpt, fallback highlighter.** Index with
   `jcr:title {propertyIndex, analyzed, nodeScopeIndex}` (no `useInExcerpt`),
   a binary `nt:file` with text "the quick brown fox … " (> 300 chars);
   `select [rep:excerpt] from [nt:base] where contains(*, 'fox')`.
   Expect a ~100-char `<strong>fox</strong>` fragment from stored `:fulltext`.
2. **E2 property excerpt.** `jcr:title {analyzed, useInExcerpt}`; query
   `select [rep:excerpt(jcr:title)] … contains([jcr:title], 'fox')`; expect
   the Highlighter path (no brackets), with `&#x2F;` for `/` in the title.
3. **E3 node excerpt, postings path.** Same as E2 but select
   `[rep:excerpt]`; expect `"[… <b>fox</b> …]"` with brackets.
4. **E4 mixed** `[rep:excerpt], [rep:excerpt(jcr:title)]`; expect the
   property column `null` (quirk N.2.2).
5. **E5 OAK-318** via JCR `row.getValue("rep:excerpt(.)")` with
   `[rep:excerpt]` selected: `<div><span>…</span></div>` with commas removed.
6. **F1 facets** on `tags` (STRING[] with `facets = true`) over 30 nodes with
   tied counts; `select [rep:facet(tags)] …`; verify label order (count desc,
   label byte order) and the 10-entry cut.
7. **F2 facets vs post-filter**: a query whose path restriction the index
   cannot evaluate (`evaluatePathRestrictions = false`); verify counts include
   documents outside the path.
8. **F3 facet label escaping**: label with `"` and a control char.
9. **F4 statistical mode, admin**: `facets/secure = "statistical"`,
   `sampleSize = 5`, 50 hits; expect exact counts (= insecure).
10. **F5 union facets**: `… where a = 1 union … where b = 2`; verify summed,
    untruncated, stably sorted JSON.
11. **S1 spellcheck**: `useInSpellcheck` on `jcr:title` with words
    "apple", "apply"; `spellcheck('appel')` → rows in score order; a
    term present in the index → no rows; a 3-letter term → no rows.
12. **S2 suggest**: `useInSuggest`, `suggestUpdateFrequencyMinutes = 0`;
    `suggest('qu')` (2 chars → `textgrams`) and `suggest('quick bro')`.
13. **M1 rep:similar (MLT)**: nodes with stored `full:` text (useInExcerpt)
    and binaries; `similar(., '/content/a')`; compare row order and scores.
14. **M2 rep:similar (feature vectors)** with `useInSimilarity` and
    `similarityRerank`; compare the ≤ 15 rows.
15. **N1 native**: `native('lucene', 'full\\:jcr\\:title:fox')` and a
    malformed one (expect zero rows, explain error).
16. **X1 explain**: `explain select … where similar(…)`,
    `spellcheck(…)`, `suggest(…)` → `luceneQuery: *:*`; a
    `native('lucene', q)` plan shows the parsed `q` instead (§6.1), and a
    malformed `q` fails the `EXPLAIN` (§6.7).
17. **X2 oak:scoreExplanation** for a two-term full-text query.
18. **H1 hybrid**: an `async = [async, nrt]` index; add content, query
    before and after the async cycle; froe must match the "after" state.

**As run against the image (task 1372 and its fixture follow-up).**
All 18 cases agree (41 comparisons). What the cases above leave out:

* `includedPaths` does not confine planning: another definition can
  undercut the case's own, so the facet, vector and spellcheck cases name
  their index (`option(index name …)`); unnamed, both sides give 0 rows.
* E2 and E4 as written (`[rep:excerpt(jcr:title)]`) throw
  `IllegalArgumentException: Invalid path` while iterating, in Oak and froe
  alike.
* S1's positive result (apple, apply, apricot) needs `nodeScopeIndex` on
  `jcr:title`, not `useInSuggest`: under a compatVersion 2 rule the
  spellcheck suggestions are re-checked on `:fulltext`, which only
  node-scope properties feed.
* Escaping: E2's Highlighter path encodes with `SimpleHTMLEncoder`
  (`a&#x2F;b &amp; …`, proven by the `auxEscape` index); E3's node excerpt
  comes from the postings highlighter, built with `escape = false` (§6.2
  step 1), so it escapes nothing.

---

## 9. Implementation notes for froe

The query side reuses what froe already reads and adds a search layer on
top of the Lucene codec reader. Module mapping, by layer:

| Need | Existing froe module | Gap |
| --- | --- | --- |
| Definition discovery, `useIfExists`, tags, path filter, value pattern | `crates/froe/src/index/definition.rs`, `inventory.rs`, `path_filter.rs`, `value_pattern.rs` | `areAllDescendantsIncluded`, `queryPaths`, `selectionPolicy` checks as planner gates |
| Property-index storage, key encoding, mirror/unique reads | `index/property/` (`key_encoding.rs`, `mirror.rs`, `unique.rs`) | query-order traversal (§2.3.2) and Java-hash value order (§9.1) |
| Counter estimates | `index/counter/` | `NodeCounter` approximate counts as cost inputs (§2.7) |
| Lucene rules, property definitions, field names, analyzers | `index/lucene/documents/` (`rules.rs`, `definition_settings.rs`, `applied_rule.rs`), `index/lucene/analysis/` | planner-side views: `indexesAllNodesOfMatchingType`, `getNodeScopeAnalyzedProps`, `weight`, `ordered`, `facet`, `sync`/`unique` |
| Lucene files, segments, codec, `.del` | `index/lucene/directory.rs`, `segments.rs`, `compound.rs`, `codec/`, `term_lookup*` | the search reader of §5.12–§5.13 |
| Java hash iteration | `crates/froe/src/java_hash.rs` | — |
| Java `double`/`float` text | `crates/froe/src/java/floating.rs` | `Float.toString` for boosts (§4.7) if not present |
| Hybrid `:property-index` lookup | `index/lucene/documents/` names it; `index/property/` strategies | the lookup of §3.6.3 |

Suggested build order, each step closing interop groups of §8: (1) the
property family and node-type index (§8.1); (2) Lucene planning and EXPLAIN
with statistics only — `numDocs`, per-field `docCount` (§8.2 #1–#8); (3) the
search reader: postings with freqs, norms, `.del`, stored `:path`, term
enumeration for range/prefix/wildcard (§5.13) — then non-full-text queries
and sorting via doc values (§8.2, §8.4); (4) the `StandardQueryParser` port
and TF-IDF scoring (§8.3, §8.4); (5) excerpts, facets, suggest, spellcheck,
similarity (§8.5). Features in (5) may be reported as unsupported until
built, but must then fail loudly rather than return a guess.

### 9.1 Property family

Existing modules under `crates/froe/src/index/` and what each still needs for
query time:

- **`definition.rs`** — `IndexDefinition::read` already holds `index_type`,
  `tags`, `selection_policy`, `use_if_exists`, `deprecated`, `entry_count`,
  `key_count`, `property` (`PropertyIndexFields`: `property_names`,
  `declaring_node_types`, `unique`, `value_pattern`), `path_filter`, and
  `hidden_children`. Query planning must use the **planner's** strictness
  (strict `NAMES` for `propertyNames`/`declaringNodeTypes`; strict `STRING`
  for `type`; `hasProperty` for `declaringNodeTypes` presence) and, for the
  node-type lookup only, the converting read with warning — storage §6 lists
  which; check that `PropertyIndexFields` preserves "present but unreadable"
  distinctly from "absent" (needed for `matchesAllTypes`). `index_paths`
  enumerates definitions but query planning wants raw `/oak:index` child
  order, not sorted paths.
- **`path_filter.rs`** — `PathFilter::from_definition` / `new` /
  `filter` exist; add `are_all_descendants_included(path)` (N.2.3, including
  the "excluded path is a descendant" clause).
- **`value_pattern.rs`** — `ValuePattern::matches` and `matches_all`
  exist; add `matches_all_values(&set)` and `matches_prefix(prefix)` (regex →
  false) and port `ValuePatternUtil.getLongestPrefix` /
  `getPrefixForLikeRestriction`.
- **`property/key_encoding.rs`** — `encode_key` is exactly
  `PropertyIndexUtil.encode` per value; `keys_for_property` returns a
  `BTreeSet`, which is right for the editor's set semantics but **wrong for
  query order**: query-time sets must be built as `java_hash::JavaHashSet`
  replaying `ValuePatternUtil.read` (HashSet), `getValues` (LinkedHashSet for
  `IN`) and `encode` (new HashSet) in sequence.
- **`property/mirror.rs`** — `MirrorIndex::for_each_entry` walks keys
  **sorted** and paths in byte order (`sorted_children`), which serves the
  rebuild comparison but is not Oak's query order. Add a query walker that
  reproduces `PathIterator` exactly: keys from a JavaHashSet visited in
  reverse (or stored order with the hidden-key skip for `values == null`),
  depth-first in raw `child_node_entries()` order, `match` via strict
  BOOLEAN, `ALL_CHILDREN` pruning, `knownPaths` dedup, the 10000-step read
  limit. Add `CountingNodeVisitor` and the full `count` of N.3.3 (with Java
  `long`/`double` semantics). `approximate_counters` exists; add
  `getCountSync` (`max(added / 2, added - removed)`) — `counter/mod.rs`'s private
  `approximate_count` (line 300) is the same rule — expose it.
- **`property/unique.rs`** — `UniqueIndex::paths_for_key` / `entries`
  exist; add the query of N.4.1 (forward HashSet order; `values == null`
  includes `:`, joins duplicate entries with `", "`) and `count` of N.4.2.
- **`property/type_predicate.rs`** — editor-side; query side needs instead the
  selector's supertypes / primary subtypes / mixin subtypes from
  `/jcr:system/jcr:nodeTypes/<type>` (`rep:supertypes`,
  `rep:primarySubtypes`, `rep:mixinSubtypes`), as `JavaHashSet`s.
- **`counter/mod.rs`** — `estimated_node_count(content_root, path,
  CountBound)` implements storage §10 but returns
  `NodeCountEstimate::Fallback` where Oak returns 2000 (max) / 0 (expected)
  and `Unknown` for `-1`; the query cost must map them back to Oak's numbers
  (`Fallback` + `Max` → 2000, `Unknown` → no scaling).
- **New**: a `PropertyIndex`/`NodeTypeIndex`/`ReferenceIndex` planner layer
  producing `(cost: f64, plan_text: String, cursor)` with the exact
  strings of N.2.5, N.5.3, N.6.3 (`double_to_text` for costs, SQL-2 literal
  escaping), and a `PathCursor` equivalent (absolutise + first-occurrence
  dedup + memory limit), plus the ancestor cursor for relative restrictions.
- **Mounts**: refuse or ignore stores whose definitions carry
  `:<mount>-index` children only if froe ever supports a non-default
  `MountInfoProvider`; under the image's default provider they are ignored.

### 9.2 Full-text parsing

froe needs a port of exactly this slice of `lucene-queryparser` 4.7.2: the
`StandardSyntaxParser` token rules and grammar of §4.5.5, the twenty
processors of §4.5.6 in order (most are no-ops under Oak's configuration
and can be collapsed, but the *remove/root* flattening of §4.5.8 and the
deleted-node cleanup of §4.5.9 must be exact), and the builders of §4.5.8,
producing a query tree with the occur flags, `disableCoord` and boosts that
the scoring section consumes. The analysis step reuses froe's ported chains
in `crates/froe/src/index/lucene/analysis/` (`mod.rs` `Analyzer::tokens`,
which already yields `Token { term, position_increment, .. }` — exactly the
inputs §4.5.7 needs; `standard_tokenizer.rs`, `lower_case.rs`,
`word_delimiter.rs`, `token_limit.rs` for the `maxFieldLength` cap,
`custom/` for `analyzers/default`), but must be called with the
*definition* analyzer, not the writer's spellcheck/suggest wrapper.
`rewriteQueryText`, `VectorQuery` stripping, Oak's `FullTextParser` (for
validation, `isNot` and the EXPLAIN text) and `Query::to_string` with Java
`Float.toString` formatting are small, self-contained ports. Two values
come from the JVM and not from the store: `Locale.getDefault()` (lower-casing
of wildcard/fuzzy/range terms, §4.5.6 step 8) and the set of bound
`FulltextQueryTermsProvider` services (§4.5.1); froe should fix both to the
pinned image's observed values (the default locale is `en_US`, probed by
task 1349 of plan 0013; no providers) and record the assumption.

### 9.3 Auxiliary features

Reader capabilities each feature needs (beyond the term lookup froe has):

| Feature | Stored fields | Postings | Doc values | Other |
| --- | --- | --- | --- | --- |
| Row path (all) | `:path` per hit | — | — | live docs |
| Excerpt, postings path | `full:*` values | positions **with offsets** for `full:*` | — | JDK sentence `BreakIterator`, BM25 passage scorer (float) |
| Excerpt, fallback | `:fulltext`, `full:*` | — | — | index analyzer token streams with offsets; WeightedSpanTermExtractor incl. phrase positions; one-doc in-memory index for multi-term rewrite |
| Facets | `:path` (secure mode) | — | **SortedSet** (`<p>_facet`), global ords across segments (`MultiDocValues.OrdinalMap`) | collector over all matches |
| Spellcheck | `:path` of re-check hits | terms enum of `:spellcheck` with docFreq; Levenshtein automata (`FuzzyTermsEnum`, ed 1–2, transpositions) | — | phrase query on `:fulltext` |
| Suggest | — | `text`, `textgrams` terms; prefix enumeration | **Binary** (`text`) and **Numeric** (`weight`) DV, Lucene46 codec | second index under `:suggest-data` |
| MLT | all stored fields of the source doc | docFreq per (field, term) | — | analyzer; Java `HashMap` order; Lucene `PriorityQueue` |
| FV similarity | `sim:*`, `simbin:*`, `simtags` | `sim:*` terms | — | MinHash/Murmur3 port, ShingleFilter |
| Statistics | — | per-field `docCount` from the terms dictionary | — | `numDocs` = maxDoc − deletions |

None of the features needs term vectors (Oak never stores them). froe's
existing modules under `crates/froe/src/index/lucene/` cover the codec,
directory and term lookup; stored-field reading, offsets-bearing postings,
sorted-set/binary/numeric doc values and live docs are the additions these
features require (shared with the core search section's gap list).
Suggested ordering: path/stored fields and statistics first (needed by every
query), then facets and fallback excerpts (common in AEM-style queries), then
spellcheck/suggest, and similarity last.
