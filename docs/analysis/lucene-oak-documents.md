# Oak's Lucene document model

From a node state to the exact set of Lucene fields Oak writes for it. The
formats those fields become are
[`lucene-4-7-codec.md`](lucene-4-7-codec.md); the analyzers that turn a
value into terms are [`lucene-oak-analysis.md`](lucene-oak-analysis.md).
This document is the layer between: which fields exist, what each one is,
and in what order.

Everything is read at commit `4984c4cf26a7ca58ae9ce12c63190b7f492bda78` of
`https://github.com/apache/jackrabbit-oak`, from

* `oak-search/…/plugins/index/search/` — the definition model
  (`IndexDefinition.java`, 2,116 lines at this commit),
  `PropertyDefinition.java`, `FieldNames.java`, `Aggregate.java`,
  `FulltextIndexConstants.java`, and under `spi/editor/` the shared
  `FulltextDocumentMaker.java` and `FulltextIndexEditor.java`;
* `oak-lucene/…/plugins/index/lucene/` — `LuceneIndexDefinition.java`,
  `LuceneDocumentMaker.java`, `FieldFactory.java`,
  `LuceneIndexConstants.java`, and under `writer/`
  `IndexWriterUtils.java`.

Methods are cited rather than files, because the definition model alone is
longer than this document.

### The facet artifact

Oak does not vendor Lucene's facet module, so §5's citations point at the
published artifact:

```
org.apache.lucene:lucene-facet:4.7.2:sources
https://repo1.maven.org/maven2/org/apache/lucene/lucene-facet/4.7.2/lucene-facet-4.7.2-sources.jar
sha256  e9de8b412a7fbae164cb9ebf64b6adab923a6d369865364724d808b3271a09a9
```

Obtained with `curl -sfL -O <the URL above>` and checksummed with
`sha256sum`, exactly as `lucene-oak-analysis.md` §0.2 pins the analyzers.

---

## 1. Which definitions froe reproduces

### 1.1 The codec verdict

`LuceneIndexDefinition.createCodec`:

```java
private Codec createCodec() {
    String mmp = System.getProperty("oak.lucene.compressing-codec");
    if (mmp != null) {
        return new CompressingCodec();
    }
    String codecName = getOptionalValue(definition, LuceneIndexConstants.CODEC_NAME, null);
    Codec codec = null;
    if (codecName != null) {
        …
        codec = Codec.forName(codecName);
    } else if (fullTextEnabled) {
        codec = new OakCodec();
    }
    return codec;
}
```

Four outcomes, in order:

1. **`oak.lucene.compressing-codec` set** — a `CompressingCodec`, whatever
   the definition says. This is a *consumer-JVM system property*, and froe
   cannot observe the JVM that will read the index. **A recorded
   departure**: froe writes as though it were unset, which is what every
   consumer that has not set it sees.
2. **an explicit `codec` property** — resolved by registered name, and
   the name `OakCodec` registers under is `oakCodec`, so a definition
   naming it outright selects the same composition a fulltext-enabled one
   does, **whether or not its rules are fulltext-enabled**: `forName` runs
   before that test.
3. **fulltext-enabled and no explicit codec** — `oakCodec`.
4. **otherwise** — `null`, which leaves Lucene's default, `Lucene46`.

**froe refuses by name any definition whose verdict is not `oakCodec`**,
because `oakCodec` is the composition plan 0009 writes. In practice that
means: fulltext-enabled, or naming `oakCodec` itself, with no `codec`
property naming something else.

"Fulltext-enabled" is `IndexingRule.fulltextEnabled`:

```java
this.fulltextEnabled = aggregate.hasNodeAggregates() || hasAnyFullTextEnabledProperty();
```

with

```java
public boolean fulltextEnabled() {
    return index && (analyzed || nodeScopeIndex);
}
```

— a rule with node aggregates, or one with a property definition that is
indexed and either `analyzed` or `nodeScopeIndex`. **`useInSuggest` and
`useInSpellcheck` are not in it**, and a definition whose only fulltext
intent is one of those two therefore gets `Lucene46` (which froe writes,
`lucene-4-7-codec.md` §3.4).
The patterns count as well as the exact names: `hasAnyFullTextEnabledProperty`
walks `propDefinitions` and then `namePatterns`.

### 1.2 The old-format definition

A definition with no `indexRules` child is a version-1 definition, for
which `IndexDefinition` synthesizes rules from the flat
`includePropertyNames` and friends. froe **refuses it by name**: plan
0008's transport already declines to import one, and a version-1 index
names its analyzed fields without the `full:` prefix (§3.2), which is a
second format rather than a variation on this one.

### 1.3 Setting conversions Oak cannot make

Oak builds `LuceneIndexDefinition` (`oak-lucene`) whenever it needs an
editor: `LuceneIndexEditorProvider.getIndexEditor` for a synchronous or
hybrid commit, the async cycle's reindex, and the index tracker's load.
Every scalar setting goes through `oak-search` `ConfigUtil.getOptionalValue`,
which converts with `SegmentPropertyState.getValue` and `oak-store-spi`
`Conversions.convert(value, baseType)`; a few are read with a direct
`getValue`. Where that conversion throws, the build throws, at the same
point, before anything is indexed. froe runs the same conversions, in the
same order, before it reads anything else
(`index::lucene::documents::definition_settings`, the converters in
`config_util`):

| Variant (`ConfigUtil`) | Conversion | Throws |
| --- | --- | --- |
| `boolean` | `Boolean.parseBoolean` of the stored text | only on a multi-valued property |
| `String` | the stored text | only on a multi-valued property |
| `long` | `Long.parseLong` of the text; `(long)` of a `DOUBLE`; `BigDecimal.longValue` of a `DECIMAL`; epoch millis of a `DATE` | `NumberFormatException("For input string: \"…\"")` |
| `int` | the `long`, then `Math.toIntExact` | that, or `ArithmeticException("integer overflow")` |
| `double` | `Double.parseDouble` of the text (trimmed); widened `LONG`/`DATE` | `NumberFormatException` (`"empty String"` for blank text) |
| `float` | the `double`, `floatValue()` | as `double` |

A multi-valued property fails `Validate.checkState(type.isArray())`, and
`ConfigUtil` rethrows it as `IllegalStateException("Multiple values provided
for property <name> in index definition . Single value was expected")`;
inside `IndexDefinition`'s constructor that is rethrown once more as
`new IllegalStateException(e)`, whose message is the cause's `toString()`.

The settings, in Oak's order (`IndexDefinition.java` lines 416–516,
`PropertyDefinition.java` 139–188, `LuceneIndexDefinition.java` 66–78):

1. **Format version**, before the constructor
   (`determineIndexFormatVersion`): `compatVersion`, else `:version`, as
   `IndexFormatVersion.getVersion(Math.toIntExact(getValue(LONG)))` — a
   direct read, so a multi-valued one is a bare `IllegalStateException`,
   and a version other than 1 or 2 is `IllegalArgumentException("Unknown
   version : N")`; with neither and no `:data`, `fulltextEnabled` by a
   direct `getValue(BOOLEAN)`; otherwise `fulltextEnabled` (`boolean`).
2. **Definition, before the rules**: `selectionPolicy` (String),
   `nodeTypeIndex` (boolean), `blobSize` (int); unless `nodeTypeIndex`,
   each `aggregates/<type>/@reaggregateLimit` (int) and each include's
   `relativeNode` (boolean), in `getChildNodeEntries` order; for an
   old-format definition `fulltextEnabled` and `oak.experimental.storage`
   (boolean); `testMode` (boolean).
3. **Each rule**, in tree order: `boost` (float), `inherited` (boolean);
   under `nodeTypeIndex` its `sync` (boolean), else each `properties` child
   not already claimed (§2.1) as a `PropertyDefinition`: `isRegexp`
   (boolean), `name` (String, **converting** — a `NAME` is read as its
   text), `boost` (float), `weight` (int), `dynamicBoost`, `index`
   (boolean), then, only when `index`, `useInExcerpt`, `nodeScopeIndex`,
   `analyzed` (unless `boost` is set), `ordered`; `type` by `getString`,
   which is null for anything but one `STRING`, so
   `PropertyType.valueFromName(null)` throws `NullPointerException`; when
   indexed `useInSuggest`, `useInSpellcheck`, `useInSimilarity`,
   `similarityRerank`, `similarityTags`, `nullCheckEnabled`,
   `notNullCheckEnabled`, `excludeFromAggregation`;
   `similaritySearchDenseVectorSize` (int); when indexed `facets`;
   `function` (String); when indexed `unique`, then `sync` unless unique,
   then `propertyIndex` unless sync; `validate()`. Then the rule's
   `indexNodeName` (boolean) and `validateRuleDefinition()`.
4. **Definition, after the rules**: `evaluatePathRestrictions` (boolean);
   `valueRegex`, `queryFilterRegex`, `functionName` (String); `entryCount`
   (long); `maxFieldLength` (int); `costPerEntry`, `costPerExecution`
   (double); each `tika/mimeTypes/*/*/@mappedType` by a direct
   `getValue(STRING)`; `tika/@maxExtractLength`,
   `suggestUpdateFrequencyMinutes` (on `suggestion`, else the definition)
   and `reindexCount` (int — its default is the `int` literal `0`);
   `suggestAnalyzed` (boolean); under `facets`, `secure` by a direct
   `getValue(STRING)` unless it is one `BOOLEAN`, `sampleSize` (int) when
   that names `statistical`, and `topChildren` (int); `useIfExists`
   (String); `deprecated`, `dynamicBoostLite` (boolean).
5. **`LuceneIndexDefinition`, after `super(...)`**, outside the
   constructor's `try`: `saveDirectoryListing` (boolean), `maxFieldLength`
   (int), `analyzers/@indexOriginalTerm` (boolean — unless `analyzers`
   has children, whose analyzers froe refuses before modelling what their
   factory throws), `codec` (String).

Where it fails:

- **A commit** (`write-index-lifecycle.md` §8): `IndexUpdate` wraps
  `getIndexEditor` in `catch (IllegalStateException e)`, logs, and skips
  the definition for the commit — so every multi-valued setting, and the
  constructors' own `validate` checks, leave the definition unmaintained
  and its `reindex` flag set, and the commit goes through. Any other
  exception (`NumberFormatException`, `ArithmeticException`,
  `IllegalArgumentException`, `NullPointerException`) fails the commit,
  and froe refuses it naming that exception (F-13).
- **`froe index reindex`**: Oak's cycle builds the definition the same
  way, so it either skips it (leaving `reindex` set) or fails; froe
  refuses the definition at selection (`SelectionRefusal::OakCannotBuild`)
  saying which.

Two build failures that are not conversions keep their own place, after
this pass: a `PatternSyntaxException` from `valueRegex`, `queryFilterRegex`
or a `valuePattern`, and the function parser's. A definition with both a
conversion failure late in Oak's order and one of those earlier is named
by the conversion failure. A binary-valued setting is read by
`SegmentPropertyState.getValue` as a string record: an externally stored
one throws `IllegalStateException` (its blob-identifier header decodes as a
length past `Integer.MAX_VALUE`), which `ConfigUtil` rewords as its
multiple-values message — froe reproduces it; an inline one decodes as
UTF-8 text and is converted — froe reads it the same way (plan 0012).

> **Correction.** froe read these settings leniently: an unconvertible
> value fell back to the default, a multi-valued one used its first value,
> a `DOUBLE` `weight` or a `DECIMAL` `blobSize` fell back rather than
> converting, `boost` parsed with Rust's float grammar rather than
> `Double.parseDouble`'s, `name` was read only as a `STRING`, and the
> settings froe does not use (`costPerEntry`, `entryCount`, `blobSize`,
> `reindexCount`, `topChildren`, …) were not read at all. Each is now
> converted as above. The constructors' `validate` checks were reported
> as commit failures; `IndexUpdate` catches them, so they now skip the
> definition (§8 of `write-index-lifecycle.md`).

---

## 2. Rules, and the property definition a name resolves to

### 2.1 Collecting the rules

`IndexDefinition.collectIndexRules`: the children of `indexRules` are read
through the `Tree` API, which yields them in **`:childOrder`** when that
property is present and in raw child order otherwise. Each child's name is
a node type, and the rule is registered under that type — and, when the
rule sets `inherited`, under **every registered node type that is a subtype
of it**:

```java
List<String> ntNames = allNames;
if (!rule.inherited) {
    ntNames = List.of(rule.getNodeTypeName());
}
for (String ntName : ntNames) {
    if (ntReg.isNodeType(ntName, rule.getNodeTypeName())) { … }
}
```

So `inherited` is not a query-time test: it expands the rule across the
node-type hierarchy when the definition is read.

What is registered under each name is not the declared rule but
`new IndexingRule(rule, ntName)`, which shares its property definitions
and differs in its aggregate:

```java
this.aggregate = combine(propAggregate, nodeTypeName);   // nodeTypeName = ntName
this.fulltextEnabled = aggregate.hasNodeAggregates() || original.fulltextEnabled;
this.nodeFullTextIndexed = aggregate.hasNodeAggregates() || original.nodeFullTextIndexed;
this.indexesAllNodesOfMatchingType = areAlMatchingNodeByTypeIndexed();
```

`combine` looks the node aggregate up under **`ntName`**, so a node takes
the aggregate declared for the type the rule was found under — its primary
type or the mixin — and never the one declared for the rule's own type
unless the two are the same.

> **Correction (plan 0012, `oak-search` 1.90.0 `IndexDefinition.java`,
> `IndexingRule(IndexingRule, String)` and `combine`).** froe formerly gave
> every node the aggregate of the rule's declared type, so an
> `aggregates/nt:base` aggregated the children of every `nt:unstructured`
> node an inherited `nt:base` rule covered. It now applies the rule as
> `documents::rules::AppliedRule`: the found name's aggregate and the three
> flags that follow from it.

`nodeTypeIndex` is a setting of the **definition**, not of a rule:
`IndexDefinition` reads `getOptionalValue(defn, "nodeTypeIndex", false)`,
the inner `IndexingRule.collectPropConfigs` consults that field, and an
index definition with it set has no aggregates at all
(`this.aggregates = nodeTypeIndex ? Map.of() : collectAggregates(defn)`).
Every rule of such a definition holds exactly two property definitions —
`createNodeTypeDefinition` for `jcr:primaryType` and `jcr:mixinTypes`,
`propertyIndex = true` and the rule's own `sync` — and ignores its
`properties`. Any other rule ends `collectPropConfigs` with
`ensureNodeTypeIndexingIsConsistent`: an indexed `jcr:primaryType` with no
`jcr:mixinTypes` definition gains one with the same `sync`.

> **Correction (plan 0012, `IndexDefinition.java` lines 431–434, 1329–1346
> and 1410–1419).** froe formerly read `nodeTypeIndex` from the rule node
> and, for a document, synthesized neither type definition nor the
> `jcr:mixinTypes` one; a rule-level `nodeTypeIndex` is now no setting at
> all, and both syntheses reach the document.

### 2.2 Resolving a rule for a node

`IndexDefinition.getApplicableIndexingRule`:

```java
List<IndexingRule> rules = indexRules.get(getPrimaryTypeName(state));
IndexingRule rule = getApplicableIndexingRule(state, rules);
if (rule != null) return rule;
for (String name : getMixinTypeNames(state)) {
    rules = indexRules.get(name);
    rule = getApplicableIndexingRule(state, rules);
    if (rule != null) return rule;
}
return null;
```

**The primary type first, then the mixins**, and within each the first rule
whose own condition holds. A node no rule applies to contributes no
document at all. `getPrimaryTypeName` here is `IndexDefinition`'s own: a
`NAME`, else a `STRING`, else **`nt:base`** ("In case not a proper JCR
assume nt:base") — so a node without `jcr:primaryType` is covered by an
`nt:base` rule.

The aggregate walk asks a second, narrower question about a matched node —
`getApplicableIndexingRule(ConfigUtil.getPrimaryTypeName(state))`, the
**primary type alone**, no mixin consulted (§4.1.1).

### 2.3 Resolving a property name

`IndexingRule.getConfig`:

```java
PropertyDefinition config = propConfigs.get(propertyName);
if (config != null) {
    return config;
} else if (!namePatterns.isEmpty()) {
    if (NodeStateUtils.isHidden(propertyName)) {
        // hidden properties (eg. ":nodeName") do match the regex,
        // and we should probably ignore them;
        // but doing so would break "bug compatibility"
        // return null;
    }
    for (NamePattern np : namePatterns) {
        if (np.matches(propertyName)) {
            return np.getConfig();
        }
    }
}
return null;
```

Three facts, each load-bearing:

* **The exact map is case-insensitive.** `collectPropConfigs` builds
  `new TreeMap<>(String.CASE_INSENSITIVE_ORDER)`, so a definition naming
  `sling:resourceType` matches a property `sling:resourcetype`. The
  fixture's lower-cased names depend on it.
* **A duplicate leaves one definition, and which one turns on where the
  duplication is.** The loop guards with `!propDefns.containsKey(propName)`
  — the **child's** name — against a map keyed by each definition's
  **`name`**, and then `put`s under that `name`. So two children whose own
  names collide leave the first, because the second is never created; two
  children naming one property through `name` leave the second, because
  its `put` replaces the first; and a child whose name a previous
  definition's `name` already claimed is skipped whole, refusals included.
  The map's values are what `propDefinitions` holds, so an overwritten
  definition is gone from the rule — though it may already have joined one
  of the side lists the constructor fills.
* **A hidden name is tried against the patterns too.** The commented-out
  `return null` is Oak's own note that this is bug compatibility — and it
  is why the synthetic `:nodeName` reaches a catch-all pattern (§3.7).

### 2.4 How a pattern matches

`IndexDefinition.NamePattern`:

```java
if (FulltextIndexConstants.REGEX_ALL_PROPS.equals(pattern)) {
    this.parentPath = "";
    this.pattern = Pattern.compile(pattern);
} else {
    this.parentPath = getParentPath(pattern);
    this.pattern = Pattern.compile(PathUtils.getName(pattern));
}
…
boolean matches(String propertyPath) {
    String parentPath = getParentPath(propertyPath);
    if (!this.parentPath.equals(parentPath)) {
        return false;
    }
    String propertyName = PathUtils.getName(propertyPath);
    return pattern.matcher(propertyName).matches();
}
```

The pattern text is split at its **last `/`** by Oak's own parent-and-name
split, so a leading `/` yields the parent `/` — which never equals a
relative property path's parent, `""` — and matches nothing. That is why
Oak's own catch-all is special-cased:

```java
String REGEX_ALL_PROPS = "^[^\\/]*$";
```

which in the node state is the eight characters `^[^\/]*$`. For it, and
only for it, the parent is `""` and the whole text is the name expression.

The match is then a **parent-path equality** followed by a **whole-string**
regular-expression match — `Matcher.matches`, not `find`.

The name expression is compiled and matched by froe's exact
`java.util.regex` engine (`crate::regex`, [`spec-java-regex.md`](../clean-room/spec-java-regex.md)
site C), so every pattern Java compiles is evaluated as Java evaluates it.

> **Correction (plan 0012).** froe formerly evaluated a bounded subset here
> and refused every other construct (`\d`, `{2,3}`, `(?i)`, look-arounds, a
> quantified group, …) as `UnsupportedNamePattern`. Oak's `NamePattern`
> constructor runs `Pattern.compile` unguarded
> (`oak-search` `IndexDefinition.java`, `NamePattern(String, PropertyDefinition)`),
> so the only patterns Oak cannot use are the ones Java refuses: froe now
> reports exactly those, as `NamePatternFailed` carrying the
> `PatternSyntaxException`, and a match Java would not answer (an
> `IndexOutOfBoundsException`, or one past the engine's stack-dependent
> bounds) the same way, never as a verdict. Task 1005's vectors replay every
> row, the two Java refuses included.

Precedence, stated once: rule order and property-definition order are the
`:childOrder` of `indexRules` and `properties`, raw child order when that
property is absent; rule resolution tries the primary type before the
mixins and takes the first applicable rule; a name lookup takes the exact,
case-insensitive hit before any pattern; the first matching pattern wins.

### 2.5 The property definition's fields

`PropertyDefinition`, every field the document maker or the rule reads:
`index`, `propertyIndex`, `analyzed`, `nodeScopeIndex`, `ordered`,
`useInExcerpt`, `useInSuggest`, `useInSpellcheck`, `facet`,
`nullCheckEnabled`, `notNullCheckEnabled`, `boost`, `weight`, `type`,
`isRegexp`, `name` (with `relative` and its `ancestors`), `valuePattern`,
`excludeFromAggregation`, `sync`, `unique`, `function`, `dynamicBoost`,
`useInSimilarity`.

froe refuses by name a definition that uses `function`, `dynamicBoost`,
`useInSimilarity` or `similarityTags`: each adds a field branch this plan
does not port, and a silently missing field is a query that stops matching.

---

## 3. The fields, branch by branch

`FulltextDocumentMaker.makeDocument` is the whole of it, with
`LuceneDocumentMaker` supplying the Lucene half of each branch.

### 3.1 The field kinds

`FieldFactory` declares exactly two field types of its own:

```java
OAK_TYPE.setIndexed(true);
OAK_TYPE.setOmitNorms(true);
OAK_TYPE.setStored(true);
OAK_TYPE.setIndexOptions(DOCS_AND_FREQS_AND_POSITIONS_AND_OFFSETS);
OAK_TYPE.setTokenized(true);

OAK_TYPE_NOT_STORED.setIndexed(true);
OAK_TYPE_NOT_STORED.setOmitNorms(true);
OAK_TYPE_NOT_STORED.setStored(false);
OAK_TYPE_NOT_STORED.setIndexOptions(DOCS_AND_FREQS_AND_POSITIONS);
OAK_TYPE_NOT_STORED.setTokenized(true);
```

**Both omit norms**, and the stored one carries offsets where the unstored
one does not. Lucene's own `TextField` and `StringField` supply the rest:
`TextField` is tokenized with norms and `DOCS_AND_FREQS_AND_POSITIONS`;
`StringField` is untokenized, `DOCS_ONLY`, norms omitted.

### 3.2 The table

| Field | Built by | Kind | Options | Stored | Norms | Value |
| --- | --- | --- | --- | --- | --- | --- |
| `:path` | `newPathField` | `StringField` | `DOCS_ONLY` | **yes** | no | the node's path |
| `full:<name>` | `newPropertyField(name, value, !skipTokenization(name), useInExcerpt)` | `OakTextField`, or `StringField` for a name §3.3 never tokenizes | offsets when stored, positions when not — `DOCS_ONLY` untokenized | `useInExcerpt`, and never when untokenized | **no** | one analyzed property value |
| `:fulltext` | `newFulltextField` | `TextField` | positions | no | **yes** | a `nodeScopeIndex` value, an aggregate value, or the node name |
| `fullnode:<path>` | `newFulltextField(path, value)` | `TextField` | positions | no | **yes** | a `relativeNode` aggregate's value |
| `:suggest` | `newSuggestField` | `OakTextField` unstored | positions | no | **no** | a `useInSuggest` value |
| `:spellcheck` | `newPropertyField(SPELLCHECK, value, true, false)` | `OakTextField` unstored | positions | no | **no** | a `useInSpellcheck` value |
| `:ancestors` | `newAncestorsField` | `TextField` | positions | no | **yes** | the **parent** path |
| `:depth` | `newDepthField` | `IntField` | `DOCS_ONLY` | no | no | the node's own depth |
| `<name>` (typed) | `indexTypedProperty` | `LongField`/`DoubleField`/`StringField` | `DOCS_ONLY` | no | no | one `propertyIndex` value |
| `:dv<name>` | `indexTypeOrderedFields` | doc values | — | — | — | §3.5 |
| `:nodeName` | `indexNodeName` | `StringField` | `DOCS_ONLY` | no | no | the name after its colon |
| `:nullProps` | `indexNullProperty` | `StringField` | `DOCS_ONLY` | no | no | the property's name |
| `:notNullProps` | `indexNotNullProperty` | `StringField` | `DOCS_ONLY` | no | no | the property's name |
| `<name>_facet` | the facet build pass | §5 | | | | |

**`:suggest` omits norms and carries positions without offsets**, which no
landed document stated: it is `newSuggestField`, and that is
`new OakTextField(FieldNames.SUGGEST, …, false)` — the unstored type.

The `full:` prefix is version-2 only:

```java
private String constructAnalyzedPropertyName(String pname) {
    if (definition.getVersion().isAtLeast(IndexFormatVersion.V2)) {
        return FieldNames.createAnalyzedFieldName(pname);
    }
    return pname;
}
```

with `ANALYZED_FIELD_PREFIX = "full:"` and
`FULLTEXT_RELATIVE_NODE = "fullnode:"`.

### 3.3 The per-property pass

`makeDocument` walks

```java
IterableUtils.chainedIterable(state.getProperties(), List.of(nodeNamePS))
```

— **the node's own properties in the order the node state yields them, and
then a synthetic `:nodeName` string property**. Per property:

```java
if (!isVisible(pname) && !FieldNames.NODE_NAME.equals(pname)) continue;
PropertyDefinition pd = indexingRule.getConfig(pname);
if (pd == null || !pd.index) continue;
if (pd.ordered) dirty |= addTypedOrderedFields(document, property, pname, pd);
var indexed = indexProperty(path, document, ctx, state, property, pname, pd);
…
facet |= pd.facet;
```

`isVisible` is `name.charAt(0) != ':'`, so a hidden property is skipped —
except `:nodeName`, which is the one the maker itself added.

**The ordered doc value comes first**, before the per-property pass. Then
`indexProperty`:

```java
if (pd.propertyIndex && pd.includePropertyType(property.getType().tag())) {
    dirty |= addTypedFields(doc, property, pname, pd);
}
…
if (pd.fulltextEnabled() && includeTypeForFullText) {
    for (String value : property.getValue(Type.STRINGS)) {
        if (definition.getPropertyRegex() != null && !definition.getPropertyRegex().matcher(value).find()) continue;
        if (!includePropertyValue(value, pd)) continue;
        if (pd.analyzed && pd.includePropertyType(property.getType().tag())) indexAnalyzedProperty(doc, pname, value, pd);
        if (pd.useInSuggest)     indexSuggestValue(doc, value);
        if (pd.useInSpellcheck)  indexSpellcheckValue(doc, value);
        if (pd.nodeScopeIndex)   { if (isFulltextValuePersistedAtNode(pd)) indexFulltextValue(doc, value); … }
        dirty = true;
    }
}
if (pd.facet && isFacetingEnabled()) dirty |= indexFacets(doc, property, pname, pd);
```

So per value, in this order: `full:<name>`, `:suggest`, `:spellcheck`,
`:fulltext` — then, once per property, the facet field.

A **binary** property never reaches that loop: it is diverted earlier to
§6's text extraction.

#### The names Oak never tokenizes

`indexAnalyzedProperty` does **not** always write an analyzed field:

```java
protected void indexAnalyzedProperty(Document doc, String pname, String value, PropertyDefinition pd) {
    String analyzedPropName = constructAnalyzedPropertyName(pname);
    doc.add(newPropertyField(analyzedPropName, value, !pd.skipTokenization(pname), pd.stored));
}

public static Field newPropertyField(String name, String value, boolean tokenized, boolean stored) {
    if (tokenized) {
        return new OakTextField(name, value, stored);
    }
    return new StringField(name, value, Field.Store.NO);
}
```

and

```java
public boolean skipTokenization(String propertyName) {
    if (isRegexp && IndexHelper.skipTokenization(propertyName)) {
        return true;
    }
    return !analyzed;
}

// IndexHelper
private static final Set<String> NOT_TOKENIZED = SetUtils.toSet("jcr:uuid");
static {
    NOT_TOKENIZED.addAll(UserConstants.USER_PROPERTY_NAMES);
    NOT_TOKENIZED.addAll(UserConstants.GROUP_PROPERTY_NAMES);
}
public static boolean skipTokenization(String name) { return NOT_TOKENIZED.contains(name); }
```

The set, read out of the pinned image rather than assembled from the
constant declarations by hand, is exactly:

```
jcr:uuid
rep:authorizableId
rep:disabled
rep:impersonators
rep:members
rep:password
rep:principalName
```

Three things follow, and each is observable in the fixture's own default
definition — whose one property definition is the catch-all pattern
`^[^\/]*$`, so **every** `jcr:uuid` in a Sling repository reaches it:

* the exclusion applies to a **regular-expression** definition alone. A
  definition that names `jcr:uuid` outright and marks it `analyzed`
  tokenizes it.
* the field written instead is a plain `StringField`: one untokenized
  `DOCS_ONLY` term of the whole value, norms omitted.
* `newPropertyField`'s `stored` argument is **ignored** on that arm, so
  such a field is unstored whatever `useInExcerpt` said — and carries no
  offsets, since it carries no positions.

The second arm, `!analyzed`, is unreachable from this caller: the call
site is already inside the `pd.analyzed` branch.

**No boost reaches this field.** `indexAnalyzedProperty` passes the value
and the two flags and nothing else, and both of `FieldFactory`'s types omit
norms — where Lucene's own `Field.setBoost` throws:

```java
public void setBoost(float boost) {
    if (boost != 1.0f && (type.indexed() == false || type.omitNorms())) {
        throw new IllegalArgumentException("You cannot set an index-time boost: this field is not indexed or omits norms");
    }
```

The one place a property definition's boost is applied at index time is the
aggregate value of §4, whose `TextField` keeps norms. Oak's own rebuild of
the interop fixture's `boost = 2.0` definition confirms it: it completes,
and a boosted `full:` field would have thrown.

### 3.4 The two inclusion tests

```java
protected boolean includePropertyValue(PropertyState property, int i, PropertyDefinition pd) {
    if (property.getType().tag() == PropertyType.BINARY) return true;
    if (pd.valuePattern.matchesAll()) return true;
    return includePropertyValue(property.getValue(Type.STRING, i), pd);
}

protected boolean includePropertyValue(String value, PropertyDefinition pd) {
    return pd.valuePattern.matches(value);
}
```

The **property form** stands in front of the `:dv` field and inside the
typed fields' per-value loop; the **bare form** stands inside the
per-property pass's per-value loop. They agree there — a binary never
reaches that loop, and a match-all pattern implies a match.

**The facet branch is not gated by either.** `indexFacets` is called after
the loop, on the property rather than per value, and reads nothing of the
value pattern. Oak's own rebuild of the interop fixture pins it: a
`valueExcludedPrefixes` of `beta` on a faceted `variantCategory` leaves the
typed field with the `alpha` values alone and still writes
`variantCategory_facet` — the drill-down terms and the sorted-set ordinal
— for every `beta` value.

The pattern is `valuePattern`, `valueIncludedPrefixes` and
`valueExcludedPrefixes`; the prefix forms are the ones plan 0006 already
supports and therefore the ones this plan reaches.

**The definition-level `valueRegex` is a different gate.** It is
`PROP_VALUE_REGEX` on the definition, read with
`ConfigUtil.getOptionalValue(defn, "valueRegex", "")` — so a single value
of another type is its text (a `LONG` `5` compiles `5`) and a multi-valued
one is the constructor's `IllegalStateException` "Multiple values provided
for property valueRegex in index definition . Single value was expected"
— and compiled once. It is applied with `Matcher.find` — a *substring*
match, not `matches` — inside the per-property fulltext loop, **before**
the property's own inclusion test, and to the node name's `:fulltext`
value (§3.7). It does not gate the `:dv` field, the typed fields or the
facets. And it changes what the writer does with a document that is
`:path` alone (§7.1).

### 3.5 The ordered doc value

`LuceneDocumentMaker.indexTypeOrderedFields`, under `:dv<name>`
(`FieldNames.createDocValFieldName` is `":dv" + name`):

| Declared type | Doc value |
| --- | --- |
| `LONG` | `NumericDocValuesField(name, value)` |
| `DATE` | `NumericDocValuesField(name, FieldFactory.dateToLong(date))` — **the epoch millisecond** |
| `DOUBLE` | `DoubleDocValuesField(name, value)` — **the raw bits of the double** |
| `BOOLEAN` | `SortedDocValuesField(name, "true"/"false")` |
| `STRING` | `SortedDocValuesField(name, truncated bytes)` |

Four rules around them:

* **The type is the rule's declared type, not the property's.**
  `addTypedOrderedFields` overwrites the tag with `pd.getType()` when they
  differ. **So two rules typing one property differently produce one field
  name with two doc-value types**, and Lucene's writer refuses a type
  change — the fulltext editor catches the refusal *per document* and drops
  that document. froe refuses such a definition instead.
* **A multi-valued property is skipped with a warning**, ordered doc values
  being single-valued.
* **A duplicate is dropped, not overwritten**: `if (doc.getField(f.name()) == null)`.
* **A `STRING` doc value is truncated** at `STRING_PROPERTY_MAX_LENGTH`
  (32,766 **bytes**) before it becomes a `BytesRef`, and never inside a
  character — `LuceneDocumentMaker.getTruncatedBytesRef`:

  ```java
  BytesRef ref = new BytesRef(value);
  if (ref.length <= maxLength) return ref;
  int i = maxLength - 1;
  while ((ref.bytes[i] & 0xC0) == 0x80) i--;   // off a continuation byte
  if    ((ref.bytes[i] & 0xC0) == 0xC0) i--;   // and off its lead byte
  byte[] copy = Arrays.copyOf(ref.bytes, i + 1);
  ```

  The second step runs whether or not the character it belongs to would
  have fitted, so a cut that lands inside one keeps a character less than
  the limit allows. Measured against the pinned image with `abcdefg`
  followed by three `é` — thirteen bytes — a limit of 8 keeps 7 bytes, a
  limit of **9** keeps 7 as well, and a limit of 10 keeps 9.

  A `propertyIndex` string
  is **not** truncated: it becomes an unanalyzed term of whatever length,
  and Lucene's own inversion then skips a term above its maximum length
  while keeping the document.

The double is the one to state twice: **the doc value is
`Double.doubleToLongBits` and the indexed term is
`NumericUtils.doubleToSortableLong`**, and the two differ for every
negative double, for `-0.0` and for `NaN`.

### 3.6 The typed fields

`indexTypedProperty`, one per value that passes the property-form test:

```java
if (tag == Type.LONG.tag())         f = new LongField(pname, …, Field.Store.NO);
else if (tag == Type.DATE.tag())    f = new LongField(pname, FieldFactory.dateToLong(date), Field.Store.NO);
else if (tag == Type.DOUBLE.tag())  f = new DoubleField(pname, …, Field.Store.NO);
else if (tag == Type.BOOLEAN.tag()) f = new StringField(pname, "true"/"false", Field.Store.NO);
else if (tag == Type.BINARY.tag())  f = null;   // never call getValue(Type.STRING) on a binary
else                                f = new StringField(pname, …, Field.Store.NO);
```

The field name is the **property's own name**, with no prefix.

### 3.7 The node name, twice

Two different fields carry the node name, and a third path carries it a
third time:

1. **The synthetic `:nodeName` property** goes through the ordinary
   per-property pass (§3.3). Under a catch-all pattern it therefore
   produces a `full::nodeName` field — the `full:` prefix on the name
   `:nodeName` — and, when that definition is `nodeScopeIndex`, a
   `:fulltext` value holding the node name.
2. **`addNodeNameField`**, when the rule sets `nodeNameIndexed`:

   ```java
   int colon = name.indexOf(':');
   String value = colon < 0 ? name : name.substring(colon + 1);
   indexNodeName(doc, value);
   ```

   — the name **after its first colon**, as an untokenized `:nodeName`
   term.
3. **The fulltext node name**, for a fulltext-enabled rule:

   ```java
   Pattern propertyRegex = definition.getPropertyRegex();
   boolean shouldAdd = propertyRegex == null || propertyRegex.matcher(nodeName).find();
   if (shouldAdd) indexFulltextValue(document, nodeName);
   ```

So under the fixture's default definition — whose pattern is the catch-all
of §2.4 — a node named `page` contributes `full::nodeName` holding
`:nodeName`'s value and **two** `:fulltext` values of the node name: one
from the per-property pass and one from this branch.

The third is gated by the definition's `valueRegex` exactly as a property
value is. Measured in the pinned image (its own `LuceneDocumentMaker` over
memory node states): under `valueRegex = hello`, `/content/other` with
`title = hello world` gets `:fulltext` `hello world` alone, and
`/content/say-hello` gets `say-hello` after it.

The name is `PathUtils.getName(path)` of the path the editor hands the
maker, and that path is relative to the **definition's owner**:
`FulltextIndexEditor`'s root editor has the path `/` whichever node owns
the `oak:index` the definition lives in (`write-index-lifecycle.md` §4.1,
invariant 3). A nested definition's `:path`, `:ancestors`, `:depth` and
writer terms are all owner-relative.

### 3.8 The markers, the augmentation and the ancestors

After the aggregates:

```java
dirty |= indexNullCheckEnabledProps(path, document, state);
dirty |= indexFunctionRestrictions(path, document, state);
dirty |= indexNotNullCheckEnabledProps(path, document, state);
…
dirty |= indexTopDynamicBoost(document, ctx.collectedBoosts, maxDynamicBoostCount);
dirty |= augmentCustomFields(path, document, state);
```

* `:nullProps` gets the **name** of every `nullCheckEnabled` property the
  node lacks; `:notNullProps` the name of every `notNullCheckEnabled`
  property it has. A **relative** property is looked up on
  `getPropertyNode`, its ancestors walked from the node, and when that
  node does not exist `isPropertyNull` and `isPropertyNotNull` both return
  `false`: a missing intermediate node is neither null nor present.
  Measured in the pinned image: `jcr:content/foo` adds no `:nullProps` to
  a node without `jcr:content`, and adds one to a node whose
  `jcr:content` lacks `foo`. Both are untokenized `StringField`s. The lists are the
  ones `collectPropConfigs` fills as it **creates** each definition, in
  tree order — a definition a later case-insensitive `put` replaced in
  `propConfigs` stays in them, and `areAlMatchingNodeByTypeIndexed` reads
  the same list. (`getConfig(jcr:primaryType)` there reaches the patterns
  too, so a catch-all pattern makes every node of the type indexed.)
* **`augmentCustomFields` calls a consumer-registered field provider.**
  froe reproduces none: an AEM deployment that registers one gets fields
  froe cannot know about. **This is an AEM safety invariant** — §9 states
  it again — and the reason a froe-built index is equivalent to Oak's only
  for a deployment with no registered augmentor.

Then, last of all:

```java
if (definition.evaluatePathRestrictions()) {
    indexAncestors(document, path);
}
return finalizeDoc(document, dirty, facet);
```

`indexAncestors` adds `:ancestors` over `PathUtils.getParentPath(path)` and
`:depth` over the node's own path.

### 3.9 Finalization

`LuceneDocumentMaker.finalizeDoc`:

```java
if (facet && isFacetingEnabled()) {
    doc = getFacetsConfig().build(doc);
}
…
// because of LUCENE-5833 we have to merge the suggest fields into a single one
Field suggestField = null;
for (IndexableField f : fields) {
    if (FieldNames.SUGGEST.equals(f.name())) { … merge … }
}
doc.removeFields(FieldNames.SUGGEST);
if (suggestField != null) doc.add(suggestField);
```

Two re-orderings, both of which change the field sequence a writer sees:

* **the facet build pass re-emits the whole document** — §5 — putting the
  facet-derived fields first and the rest after, in their original order;
* **every `:suggest` field is removed and one merged field is added at the
  end**, so `:suggest` is always the document's last field.

### 3.10 The order, stated once

The order fixes positions, offsets and the stored-field sequence, so it is
the whole of what a reproduction must match:

1. `:path`;
2. per property, in the node state's own order, then the synthetic
   `:nodeName`: the ordered doc value, then the typed fields, then per
   value `full:<name>`, `:suggest`, `:spellcheck`, `:fulltext`, then the
   facet field;
3. the aggregates, whose values arrive in each aggregated node's property
   order;
4. `:nullProps`, the function restrictions, `:notNullProps`;
5. the dynamic boost and the consumer-registered augmentation;
6. `:nodeName`;
7. the node name's `:fulltext` value;
8. `:ancestors` and `:depth`;
9. the facet build pass re-emits everything, facet fields first;
10. the merged `:suggest`, last.

A `:fulltext` field therefore holds property values, then aggregate values,
then the node name — and same-name fields are inverted in that order, each
continuing from the previous field's end state as `lucene-oak-analysis.md`
§7 describes.

---

## 4. Aggregates

`Aggregate.java`. **Every** child of `aggregates/<type>` is an include,
whatever its name, and one whose `path` is not a single `STRING`
(`NodeState.getString`) is skipped with a warning
(`IndexDefinition.collectAggregates`):

```java
for (ChildNodeEntry include : cne.getNodeState().getChildNodeEntries()) {
    String primaryType = is.getString(AGG_PRIMARY_TYPE);
    String path = is.getString(AGG_PATH);
    boolean relativeNode = getOptionalValue(is, AGG_RELATIVE_NODE, false);
    if (path == null) { log.warn(…); continue; }
    includes.add(new Aggregate.NodeInclude(this, primaryType, path, relativeNode));
}
```

> **Correction (plan 0012).** froe formerly read only children named
> `include*` and kept one without a `path` as an include with no step.

An include declares a `path` of `/`-separated steps:

```java
public static final String MATCH_ALL = "*";
…
String element = elements[depth];
if (MATCH_ALL.equals(element)) { … }
```

* each step is either `*` or a literal child name — **there is no
  double-star step**, and a non-`*` element is compared literally;
* `maxDepth()` is the number of steps;
* `primaryType` is enforced **on the last step only**, and
  `matchingType` accepts the node's primary type **or any of its mixins**:

  ```java
  //As per JR2 the primaryType is enforced on last element
  if (depth == maxDepth() - 1 && primaryType != null && !matchingType(primaryType, nodeState))
  …
  if (nodeTypeName.equals(ConfigUtil.getPrimaryTypeName(nodeState))) return true;
  for (String mixin : ConfigUtil.getMixinNames(nodeState)) if (nodeTypeName.equals(mixin)) return true;
  ```

  > **Correction (plan 0012).** froe formerly compared the primary type
  > alone.

* a `path` with no element (`""`, `/`) leaves `elements` empty, and the
  first document the include is consulted for throws
  `ArrayIndexOutOfBoundsException` from `elements[0]` — froe fails the
  rebuild with that exception;
* `relativeNode` adds the field `fullnode:<rootIncludePath>` beside
  `:fulltext`, where `rootIncludePath` is the **matched** path (the child's
  name for a `*` step), not the include's pattern:

  ```java
  Field field = result.isRelativeNode() ?
      newFulltextField(result.rootIncludePath, value) : newFulltextField(value);
  if (pd != null) field.setBoost(pd.boost);
  ```

* `reaggregateLimit` is read into the per-type aggregate and **bounds
  nothing** (§4.1.2).

The matcher is a small state machine over the include's elements, and an
aggregated property contributes through `Aggregate.PropertyInclude` with
the same property-definition rules as §2.5.

The walk is `Aggregate.collectAggregates`, and froe reproduces it step for
step. One matcher per include of the applied rule's combined aggregate;
at each node, the children visited are every child in stored order when
some live matcher's current element is `*` (`hasPatternMatcher`), and
otherwise the children the matchers name, iterated in the order of the
`HashMap` `collectAggregatesForDirectMatchers` puts them in — Java's hash
order, not stored order. Per child, each matcher is stepped in order; one
that ends its include hands its results to the document **at once**
(a node include: the `fullnode:` result over every property first when the
root include is `relativeNode`, then the `:fulltext` one), and the
survivors — one element deeper, or the matched node's own aggregate — are
the set the child is walked with.

> **Correction (plan 0012, `Aggregate.java` `collectAggregates`,
> `matchChildren`, `Matcher.nextSet`, `NodeInclude.collectResults`).** froe
> formerly walked every child in stored order, wrote both fields per value,
> named the relative field after the include's pattern, and finished a
> matched node's re-aggregation before stepping the next include.

### 4.1 `relativeNode` writes **both** fields

The ternary above reads as an either/or, and it is not one: Oak's own
rebuild of a definition whose aggregate names `jcr:content` twice — once
plainly, once with `relativeNode` — writes that child's values into the
page's `:fulltext` **twice** and into `fullnode:jcr:content` once. A second
relative include over a path no other include names writes its child's
values into `:fulltext` as well as into its own `fullnode:` field. So a
relative include contributes to `:fulltext` *beside* its own field, and a
node named by two includes is aggregated once per include.

This is pinned by the oracle, and the line of Java is
`NodeInclude.collectResults`, which emits a relative result **and** a plain
one for the same node:

```java
if (rootInclude.relativeNode) results.onResult(new NodeIncludeResult(nodePath, rootIncludePath, nodeState));
results.onResult(new NodeIncludeResult(nodePath, nodeState));
```

Each result runs `indexAggregatedNode` over every property, so the node's
`fullnode:` values all precede its `:fulltext` ones. The interop suite's
`lucene_reindex` phase carries both shapes, and froe reproducing only the
`fullnode:` half made Oak's own rebuild differ on the page document's
`:fulltext` positions.

### 4.1.1 The three gates on an aggregated property

`indexAggregatedNode`, read out of the pinned image's bytecode, asks about
each property of a matched node **three times**, and no two of the
questions take the same rule, key or flag:

```java
IndexingRule ruleAggNode = definition.getApplicableIndexingRule(getPrimaryTypeName(result.nodeState));
for (PropertyState property : result.nodeState.getProperties()) {
    String pname = property.getName();
    if (!isVisible(pname)) continue;
    int tag = property.getType().tag();
    if (ruleAggNode != null) { if (!ruleAggNode.includePropertyType(tag)) continue; }
    else if (!indexingRule.includePropertyType(tag)) continue;

    String propertyPath = PathUtils.concat(result.nodePath, pname);
    PropertyDefinition pd = indexingRule.getConfig(propertyPath);
    if (pd != null) { if (!pd.index) continue; if (pd.excludeFromAggregate) continue; }

    if (Type.BINARY == property.getType()) { … }
    else {
        PropertyDefinition pdAgg = ruleAggNode != null ? ruleAggNode.getConfig(pname) : null;
        if (pdAgg != null && !pdAgg.nodeScopeIndex) continue;
        for (String value : property.getValue(Type.STRINGS)) indexAggregateValue(doc, result, value, pdAgg);
    }
}
```

1. **The type.** The rule covering the *aggregated node* when one covers
   it, and the **document's own** rule when none does — an either/or, not
   an and.
2. **`index` and `excludeFromAggregate`.** The **document's own** rule,
   asked with the property's path *relative to the document's node* —
   which is how a `jcr:content/…` definition of that rule, exact or
   patterned, reaches a property of an aggregated child.
3. **`nodeScopeIndex`.** The rule covering the *aggregated node*, asked
   with the property's own name: a definition it has that does not set the
   flag **skips the value**. That definition is also the one whose `boost`
   the value carries.

Oak's own rebuild pins all three. A `meta` child of type `sling:Folder`
loses its `jcr:title` because the `sling:Folder` rule defines it without
`nodeScopeIndex` — gate 3, not gate 2 — and loses its `variantText` when
the `nt:unstructured` rule the page is made under defines
`meta/variantText` as `excludeFromAggregation` — gate 2. With the page's
rule restricted to `includePropertyTypes = [String]`, the `NAME` and
`DATE` properties of its `nt:unstructured` `jcr:content` child stop being
aggregated while the same properties of the `sling:Folder` child, whose
own rule restricts nothing, keep being — gate 1.

A node no rule covers is gated by the document's own rule's types, and by
nothing else.

The binary test is an **identity** comparison with `Type.BINARY`, which a
multi-valued `BINARIES` fails: an aggregated `BINARIES` takes the text
branch, its blobs read as strings by `getValue(Type.STRINGS)` into unstored
`:fulltext` (or `fullnode:`) values carrying the aggregated node's
definition's boost, and only a single binary goes to text extraction. The
list is read whole before the loop, so a blob stored externally — whose
string read throws `IllegalStateException` — fails the commit. Measured in
the pinned image: an aggregated `BINARIES` of `alpha text` and
`beta words` adds those two values.

### 4.1.2 Re-aggregation

An aggregated node whose covering rule declares an aggregate of its own
contributes that aggregate's nodes too — into the **same fields**, a
relative include's `fullnode:<path>` included, and after its own
properties. `Matcher.nextSet` is where it happens:

```java
if (status == Status.MATCH_FOUND) {
    Aggregate nextAgg = currentInclude.getAggregate(matchedNodeState);
    if (nextAgg != null) {
        int recursionLevel = aggregateStack.size() + 1;
        if (recursionLevel >= rootState.rootAggregate.reAggregationLimit) return;
        for (int i = 0; i < nextAgg.includes.size(); i++)
            destination.add(new Matcher(this, nextAgg.includes.get(i), currentPath));
    }
}
```

Three things follow. The aggregate entered is the one the **matched
node's own type declares**, through `Aggregate.NodeInclude.getAggregate`:

```java
Aggregate agg = aggMapper.getAggregate(ConfigUtil.getPrimaryTypeName(state));
if (agg == null) {
    for (String mixin : ConfigUtil.getMixinNames(state)) {
        agg = aggMapper.getAggregate(mixin);
        if (agg != null) break;
    }
}
```

`aggMapper` is the definition's own `aggregates` map and the lookup is by
**name, exactly**: it is not the matched node's applicable indexing rule,
and no type inheritance is applied. Two consequences follow that a
rule-based reading gets backwards, and Oak's own rebuild pins both: an
aggregate declared for a type **no rule covers** is still entered, and a
rule matched *by inheritance* does **not** lend its aggregate. The bound
is the number of aggregates already entered, so a self-recursive
aggregate is stopped by depth alone and not by a "seen this one" test.
And the limit compared is the **root** aggregate's: the rule's combined
aggregate, which `combine` builds with `new Aggregate(nodeTypeName,
includes)` — the constructor that takes the default of **five**. No stored
`reaggregateLimit` is ever compared: a matched node is aggregated at most
five levels down (the top-level match and four re-aggregations).

> **Correction (plan 0012, `Aggregate.java` `Matcher.nextSet` and
> `IndexDefinition.IndexingRule.combine`).** This section formerly said
> the limit was the document's own rule's `reaggregateLimit` and compared
> `aggregateStack.size() < limit`; froe followed it, entering one more
> level than Oak and honouring a stored limit Oak ignores.

Oak's own rebuild pins the field set: the `meta` child above is reached by
a `relativeNode` include, its rule declares `include0 = inner`, and the
grandchild's values appear in the page's `:fulltext` **and** in
`fullnode:meta`.

What is **not** carried up is the re-aggregated rule's own property
includes: `full:inner/jcr:title` appears on the `meta` node's own document
and on no page's.

### 4.2 Property includes: the relative property definitions

A **relative** property definition — a `name` holding a `/`, which is the
shape AEM's own definitions are written in — reaches nothing through
`IndexingRule.getConfig`: that is asked about a node's own property name,
whose parent path is `""`, and §2.4's match begins with a parent-path
equality. Its only path into a document is the aggregate walk:

```java
for (Tree prop : propTree.getChildren()) {                  // tree order
    if (propDefnNode.exists() && !propDefns.containsKey(propName)) {
        PropertyDefinition pd = createPropertyDefinition(this, propName, propDefnNode);
        …
        if (pd.isRegexp) patterns.add(new NamePattern(pd.name, pd)); else propDefns.put(pd.name, pd);
        if (pd.relative) propAggregate.add(new Aggregate.PropertyInclude(pd));
        …
    }
}
…
List<Aggregate.Include> includes = new ArrayList<>(propAggregate.getIncludes());
if (nodeTypeAgg != null) includes.addAll(nodeTypeAgg.getIncludes());
```

The includes are in the **tree order** of `properties`, exact and patterned
interleaved, and a definition a later child's case-insensitive `put`
replaces in `propDefns` keeps its include.

> **Correction (plan 0012, `IndexDefinition.java` `collectPropConfigs`).**
> This section formerly quoted a loop over `propConfigs.values()`; froe
> followed it, emitting the exact definitions in folded-name order, then
> the patterns, and dropping a replaced definition's include.

A `PropertyInclude`'s elements are the definition's **ancestors**; the last
name is the property. At the node its ancestor path ends on, an exact
definition takes the property of that name and a regular-expression one
takes every property whose own name the name expression matches. Each
result is then indexed exactly as a node's own property is, under the
**relative path** as the field name:

```java
public void onResult(PropertyIncludeResult result) {
    if (result.pd.ordered) addTypedOrderedFields(fields, result.propertyState, result.propertyPath, result.pd);
    indexProperty(path, fields, state, result.propertyState, result.propertyPath, result.pd);
}
```

Three things follow, and Oak's own rebuild of the interop fixture pins each
of them — a `jcr:content/jcr:title` definition with `ordered` and a
`jcr:content/.*` pattern over a node carrying a hidden `:childOrder`:

* the fields are `:dv<relative path>`, `<relative path>` and
  `full:<relative path>`, in that order;
* `propertyPath` is the definition's **own** parent path joined with the
  property's **own** name, which differ for a pattern;
* a **hidden** name contributes nothing here, where §2.3's per-property
  pass lets one through to the patterns as bug compatibility;
* the node state `indexProperty` is given is the **document's own** node,
  so a binary reached this way is gated by the root's `jcr:mimeType`
  rather than by its own node's.

Because the combined list puts the property includes first, a child that
ends both kinds at the same step contributes its property-include fields
before its aggregated values.

---

## 5. Facets

### 5.1 What the document maker adds

`LuceneDocumentMaker.indexFacetProperty`:

```java
String facetFieldName = FieldNames.createFacetFieldName(pname);   // pname + "_facet"
getFacetsConfig().setIndexFieldName(pname, facetFieldName);
if (tag == Type.STRINGS.tag() && property.isArray()) {
    getFacetsConfig().setMultiValued(pname, true);
    for (String value : property.getValue(Type.STRINGS)) {
        if (value != null && !value.isEmpty()) doc.add(new SortedSetDocValuesFacetField(pname, value));
    }
} else if (tag == Type.STRING.tag()) {
    String value = property.getValue(Type.STRING);
    if (!value.isEmpty()) doc.add(new SortedSetDocValuesFacetField(pname, value));
}
```

An empty value is skipped rather than refused; the facet field's *index*
field name is `<property>_facet`.

**The tag is the declared one.** `FulltextDocumentMaker.indexFacets`
replaces the property's tag with `pd.getType()` whenever they differ, and
`getType()` is `STRING` when the definition declares no `type`:

```java
int tag = property.getType().tag();
int idxDefinedTag = pd.getType();
if (tag != idxDefinedTag) tag = idxDefinedTag;
return indexFacetProperty(doc, tag, property, pname);
```

`Type.STRINGS.tag()` *is* `Type.STRING.tag()` — an array shares its
scalar's tag — so the pair reads "a declared-string array, else a
declared string". An **undeclared** facet over a `LONG`, `BOOLEAN` or any
other type is therefore its values read as strings (`getValue(STRINGS)` /
`getValue(STRING)`), multi-valued when the property is an array; a facet
**declared** any other type adds no facet field at all, while
`getFacetsConfig()` is still consulted for it, so §5.3's `facets` node
still appears. Oak's own rebuild of the interop fixture's `variantRank`,
declared `Long`, writes no `_facet` field for it.

The whole arm is inside `catch (Throwable e)`: a value whose conversion
throws (an external blob read as a string) adds none of the property's
values, since the list is read whole first, and leaves the document
clean. The array arm sets `fieldAdded = true` after its loop **whatever
the values were**, so an array of empty strings, or an empty array,
makes the document dirty — Oak writes a `:path`-only document for it —
where an empty single value adds nothing.

Measured in the pinned image: undeclared facets over `5L`, `[1L, 2L]` and
`true` add `n␟5`, `m␟1`, `m␟2` and `b␟true`, with `m` multi-valued; one
declared `Long` adds nothing; `["", ""]` and `[]` each yield a document
holding `:path` alone; `""` yields none.

### 5.2 What the build pass turns them into

`FacetsConfig.processSSDVFacetFields`:

```java
FacetLabel cp = new FacetLabel(facetField.dim, facetField.label);
String fullPath = pathToString(cp.components, cp.length);
// For facet counts:
doc.add(new SortedSetDocValuesField(indexFieldName, new BytesRef(fullPath)));
// For drill-down:
doc.add(new StringField(indexFieldName, fullPath, Field.Store.NO));
doc.add(new StringField(indexFieldName, facetField.dim, Field.Store.NO));
```

**Three fields per facet value**, all under `<property>_facet`: one
sorted-set doc value for counting and two unstored drill-down terms — the
escaped full path and the bare dimension.

**The dimensions come out in Java hash order.** `build` collates the
facet fields into a `HashMap<String, List<…>>` keyed by each dimension's
index field name, and `processSSDVFacetFields` walks its entry set: keys
in bucket order of `<dimension>_facet`'s hash, two keys sharing a bucket
in insertion order (the order the document added them), each key's
values in the order added. The order fixes the facet fields' numbers in
`.fnm`. Measured with the pinned image's `FacetsConfig`: dimensions added
as `jcr:title`, `m`, `x1`, `beta`, `tags`, `zeta`, `alpha` come out as
`beta`, `tags`, `x1`, `alpha`, `jcr:title`, `m`, `zeta`; added as `zeta`,
`alpha`, `x1`, `jcr:title`, `m`, `beta`, `tags`, as `beta`, `tags`,
`alpha`, `x1`, `jcr:title`, `zeta`, `m`.

The path encoding, `FacetsConfig.pathToString`. The source declares the two
characters as literals; they are written here as their Java escapes, since
a control character in a specification is a character nobody can review:

```java
private static final char DELIM_CHAR = '\u001F';
private static final char ESCAPE_CHAR = '\u001E';
…
if (s.length() == 0) throw new IllegalArgumentException("each path component must have length > 0 (got: \"\")");
…
if (ch == DELIM_CHAR || ch == ESCAPE_CHAR) sb.append(ESCAPE_CHAR);
sb.append(ch);
…
sb.append(DELIM_CHAR);
…
sb.setLength(sb.length()-1);   // trim the last delimiter
```

Components joined with **U+001F**, a U+001F or U+001E inside a component
escaped with a **U+001E** prefix, and an **empty component refused** with
an `IllegalArgumentException`.

### 5.3 The configuration that persists

Oak's facet configuration is node-state-backed, so it writes into the
**visible** definition — but in two places only, and `setIndexFieldName` is
not one of them.

`NodeStateFacetsConfig`'s **constructor** is the first:

```java
this.nodeBuilder = nodeBuilder.child(FulltextIndexConstants.PROP_FACETS);
if (!nodeBuilder.hasProperty(JCR_PRIMARYTYPE)) {
    nodeBuilder.setProperty(JCR_PRIMARYTYPE, NT_UNSTRUCTURED, Type.NAME);
}
readMVFacets(nodeBuilder, "");
```

So a `facets` child with `jcr:primaryType = nt:unstructured` as a `NAME`
exists as soon as one facet property made the maker consult the
configuration — the configuration is consulted for every facet property,
whatever its arity.

Its `setMultiValued` override is the second, and it writes **only when the
value is true**:

```java
public synchronized void setMultiValued(String dimName, boolean v) {
    super.setMultiValued(dimName, v);
    if (v) {
        NodeBuilder builder = nodeBuilder;
        for (String element : PathUtils.elements(dimName)) {
            NodeBuilder child = builder.child(element);
            if (!child.hasProperty(JCR_PRIMARYTYPE)) {
                child.setProperty(JCR_PRIMARYTYPE, NT_UNSTRUCTURED, Type.NAME);
            }
            child.setProperty(MULTIVALUED, Boolean.valueOf(true));
            builder = child;
        }
    }
}
```

One child per path element of the dimension, from the `facets` node
downward, each with the same primary type when it has none and each —
not the last alone — carrying `multivalued = true` as a `BOOLEAN`.
`setIndexFieldName` is not overridden and persists nothing, so a
**single-valued** dimension leaves a `facets` node with no child under it
at all. Nothing on the query side reads any of it back.

---

## 6. Binaries

A binary property with `includeTypeForFullText` goes to

```java
List<String> binaryValues = newBinary(property, state, path + "@" + pname);
addBinary(doc, null, binaryValues);
```

and `addBinary` adds each extracted string as a **stored** `:fulltext`
value — or `fullnode:<matched path>` for a `relativeNode` aggregate:

```java
if (path != null) doc.add(newFulltextField(path, binaryValue, true));
else              doc.add(newFulltextField(binaryValue, true));
```

**Stored**, unlike a `nodeScopeIndex` property value, which
`indexFulltextValue` adds unstored. Plan 0010's extraction marker takes the
same stored slot.

Oak's own extraction: nothing without `jcr:mimeType`, nothing for a type
outside the Tika-supported set, the `TextExtractionError` marker only from
the exception branches, and an empty extraction stored as the empty string.
The pre-extracted text provider reads a store whose layout, `stripLength`
and `maxExtractLength` are the text store's own.

**An inline segment blob cannot be pre-extracted**: the pre-extracted store
is keyed by the blob's content identity, which an inlined value does not
have.

*Integrated (plan 0012).* `documents/extraction.rs` reproduces
`FulltextBinaryTextExtractor.newBinary` and `ExtractedTextCache` (see
`write-index-lifecycle.md` §6.6), used by the synchronous content-edit
path and by plan 0010's reindex under `--binary-text oak`; the
`TextExtractionError` marker and the pre-extracted store remain the
fallbacks of `marker` and `skip`. Each extracted value is analyzed as
UTF-16 units (so a lone surrogate reaches `WordDelimiterFilter` as Lucene
sees it) and stored as Lucene's UTF-8 conversion stores it (a lone
surrogate as U+FFFD).

---

## 7. Index-time bookkeeping

`FulltextIndexEditorContext` around the writer: the definition it builds
and the `refresh` flag that build consumes; the reindex mode it enters,
which writes the `:index-definition` clone and the `:version` property;
and, when the writer closes, the `:status` node with a fresh `uid`,
`lastUpdated`, `indexedNodes` and `reindexCompletionTimestamp`. The
suggester is rebuilt on its own schedule and not as part of a document.

Plan 0008's import already reproduces the `:status`, `:version` and
`:index-definition` bookkeeping; this plan reuses it rather than restating
it.

### 7.1 A `:path`-only document under a `valueRegex`

`DefaultIndexWriter.updateDocument` looks at the document before writing
it:

```java
Iterator<? extends IndexableField> f = doc.iterator();
String fieldName = f.hasNext() ? f.next().name() : null;
boolean containsOnlyPath = FieldNames.PATH.equals(fieldName) && !f.hasNext();
boolean isPropertyRegexMatchingEnabled = definition.getPropertyRegex() != null;
if (reindex) {
    if (containsOnlyPath && isPropertyRegexMatchingEnabled) return;
    getWriter().addDocument(doc);
} else if (containsOnlyPath && isPropertyRegexMatchingEnabled) {
    getWriter().deleteDocuments(newPathTerm(path));
} else {
    getWriter().updateDocument(newPathTerm(path), doc);
}
indexUpdated = true;
```

Under a definition with a `valueRegex`, a document holding `:path` alone
— a rule that indexes every node of its type over a node none of whose
values, nor whose name, the pattern finds; or an update made dirty only by
`indexIfSinglePropertyRemoved` — is **not added** by a reindex and
**deletes the path's term** on an incremental commit. Either way the
editor has already counted it into `indexedNodes` (`addOrUpdate` returns
`true` once the maker returned a document), and the delete sets
`indexUpdated`.

### 7.2 Paths relative to the definition's owner

The editor the writer is driven by starts at the definition's owner with
the path `/`, so the paths a nested definition's documents carry —
`:path`, the writer's delete terms and prefixes, the node name, the
ancestors — are relative to that owner: a definition at
`/content/scope/oak:index/x` writes `/a` for `/content/scope/a`. froe's
in-commit reindex walks from the owner, and its incremental editor hands
the maker and the writer the same owner-relative paths.

---

## 8. Worked example

One `nt:file` node at `/content/interop/doc` with a `jcr:content` child,
under the fixture's default definition — `indexRules/nt:base` with a
catch-all property definition that is `analyzed` and `nodeScopeIndex`,
`evaluatePathRestrictions` on, and an aggregate for `nt:file` including
`jcr:content`.

The node's own properties, in node-state order, are
`jcr:primaryType = nt:file` and `jcr:created`.

| # | Field | Kind | Value |
| --- | --- | --- | --- |
| 1 | `:path` | `StringField`, stored, `DOCS_ONLY` | `/content/interop/doc` |
| 2 | `full:jcr:primaryType` | `OakTextField` unstored, no norms | `nt:file` |
| 3 | `:fulltext` | `TextField`, norms | `nt:file` |
| 4 | `full:jcr:created` | `OakTextField` unstored, no norms | the date's string form |
| 5 | `:fulltext` | `TextField`, norms | the date's string form |
| 6 | `full::nodeName` | `OakTextField` unstored, no norms | `doc` |
| 7 | `:fulltext` | `TextField`, norms | `doc` |
| 8 | `:fulltext` | `TextField`, **stored**, norms | the extracted text of `jcr:content/jcr:data` |
| 9 | `:fulltext` | `TextField`, norms | `doc` — the node-name branch of §3.7 |
| 10 | `:ancestors` | `TextField`, norms | `/content/interop` |
| 11 | `:depth` | `IntField`, `DOCS_ONLY` | 3 |

Rows 6 and 7 are the synthetic `:nodeName` reaching the catch-all pattern
through §2.3's bug compatibility; row 9 is the separate fulltext node-name
branch. **The node name is in `:fulltext` twice**, at two different
positions, and a reproduction that adds it once writes a different index.

There is no `:nodeName` field: the rule does not set `nodeNameIndexed`.
There is no `:dv` field: nothing is `ordered`. There is no `:suggest` or
`:spellcheck`: nothing sets them. There is no typed field: nothing is
`propertyIndex`.

---

## 9. AEM safety invariants

* **froe reproduces no consumer-registered field provider** (§3.8). A
  deployment that registers one has fields froe cannot write, and its index
  is not equivalent to Oak's.
* **froe writes as though `oak.lucene.compressing-codec` were unset**
  (§1.1), because it is a property of the JVM that will *read* the index.
* **A definition whose codec verdict is not `oakCodec` is refused by
  name**, not approximated with `Lucene46`.
* **Two rules typing one property differently are refused** (§3.5), because
  Oak's own writer drops every document that reaches the second type.
* **A `propertyIndex` string is not truncated** (§3.5): Lucene's inversion
  skips the over-long term and keeps the document, and froe does the same.
* **The node name reaches `:fulltext` twice** under a catch-all pattern
  (§3.7). Both are part of the index.
* **A document left holding nothing but `:path`** — every value excluded by
  a pattern, no aggregate, no marker — is one Oak's own writer drops
  through `makeDocument` returning `null` under
  `!indexingRule.indexesAllNodesOfMatchingType() && !dirty`. Task 1005
  refuses such a definition by name rather than writing a document Oak
  would not have written.
