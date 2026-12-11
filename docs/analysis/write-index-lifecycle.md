# Index-definition lifecycle inside a synchronous commit

Behaviour-exact specification of what Oak's synchronous `IndexUpdate` does, in
the same commit, when a JCR `Session.save()` (or the commit of a
`Workspace.copy`) adds, changes, removes, moves or copies index definitions, or
merely meets a definition whose stored state asks for action — written so that
each `IndexUpdate` refusal plan 0011 still carries (R-reindex, R-disabler,
R-nested-definition, R-index-content, R-sync-counter, R-no-property-names,
R-hybrid, R-mount) can be replaced by a reproduction or confirmed as a commit
Oak itself cannot make.

Every behaviour below is given one disposition:

* **reproduce** — Oak accepts the commit and acts; froe writes the same bytes
  (or, where Oak draws a random number or reads the clock, a value Oak itself
  could have written, stated as such);
* **Oak fails** — Oak's commit throws; the head does not move; froe refuses
  the batch with the same failure class and names Oak's exception;
* **leave to the lane** — the commit writes nothing; an asynchronous lane
  acts later from the checkpoint→head difference, whoever wrote the head;
* **decision** — Oak acts, but reproducing it needs a capability this
  document does not specify; the open choice is listed under "Questions for the
  user" with a recommended default.

## Sources and revisions

Oak Java is cited as `<module>` and a path below
`src/main/java/org/apache/jackrabbit/oak/`. The revision read is the one
[`README.md`](README.md) pins, commit `4984c4cf26a7ca58ae9ce12c63190b7f492bda78`.
The consumer build is Oak 1.90.0 (tag `jackrabbit-oak-1.90.0`, commit
`995c2628c9954e1b2232ac65616471111b336ce4`); **every cited file was diffed
against the tag and the 1.90.0 behaviour is the one specified.** In
`oak-lucene` 1.90.0 the `oak-search` classes are embedded in the bundle (the
jar in the image carries `plugins/index/search/**`), so `oak-search` citations
are to the code the image runs.

| File | Differs between 1.90.0 and trunk in what this document specifies? |
| --- | --- |
| `oak-core` `plugins/index/IndexUpdate.java` | yes — trunk's `diff.index` merge (`DiffIndex.applyDiffIndexChanges`) does not exist in 1.90.0; nothing else in the methods cited differs |
| `oak-core` `plugins/index/property/PropertyIndexEditor.java`, `PropertyIndexEditorProvider.java` | yes — trunk's `FT_OAK-12125` no-op sentinel for a missing `propertyNames`; 1.90.0 throws (§8, F-6) |
| `oak-search` `plugins/index/search/spi/editor/FulltextIndexEditor.java`, `…/FulltextIndexEditorContext.java`; `oak-lucene` `…/lucene/writer/DefaultIndexWriter.java`, `…/writer/MultiplexingIndexWriter.java`, `…/hybrid/LocalIndexWriterFactory.java` | yes — trunk splits `deleteDocuments` into `deleteDocumentTree`/`deleteDocument` and adds the `FT_OAK-12193`/`FT_OAK-12244` type-change tracking. These change only what a *persisted* Lucene writer receives (§6.6); the hybrid callback path (`propertyUpdated`) and `LocalIndexWriter` (deletes dropped, `close` returns `false`) are unchanged |
| `oak-search` `plugins/index/search/IndexDefinition.java`, `PropertyDefinition.java` | trunk adds fields (`maxTagLength`, `weightNull`, …) unrelated to `sync`, `unique`, `valuePattern`, `supportsSyncOrNRTIndexing`, `getIndexDefinitionState`, `updateDefinition` |
| `oak-core` `IndexUpdateProvider.java`, `IndexUtils.java`, `upgrade/IndexDisabler.java`, `property/Multiplexers.java`, `property/OrderedPropertyIndexEditorProvider.java`, `property/ValuePattern.java`, `property/strategy/ContentMirrorStoreStrategy.java`, `property/strategy/UniqueEntryStoreStrategy.java`, `reference/ReferenceEditor.java`, `reference/ReferenceEditorProvider.java`, `counter/NodeCounterEditor.java`, `counter/NodeCounterEditorProvider.java`; `oak-lucene` `LuceneIndexEditorProvider.java`, `LuceneIndexEditorContext.java`, `property/*.java`; `oak-search` `ReindexOperations.java`; `oak-store-spi` `spi/state/ReadOnlyBuilder.java`, `plugins/memory/*`, `spi/commit/EditorDiff.java`, `spi/commit/VisibleEditor.java`; `oak-store-composite` `composite/MountInfoProviderService.java` | identical |

Builds on, and does not repeat:

* [`write-content-edits.md`](write-content-edits.md) — the hook chain, the
  edit shapes as diffs, the incremental property-family maintenance (**CE §n**);
* [`index-definitions.md`](index-definitions.md) — discovery, lanes, the
  reindex bookkeeping, `corrupt`, missing providers, the disabler, stored
  definitions, hybrid detection (**ID §n**);
* [`index-property-storage.md`](index-property-storage.md) — storage layouts,
  key derivation, path filters, type predicates, the reference index, the
  counter's SipHash chain, the approximate counter (**IPS §n**);
* [`index-lucene-storage.md`](index-lucene-storage.md) — Lucene directories in
  the repository (**ILS §n**).

The Sling side was read from the pinned image: the `oak_tar` feature
(`org.apache.sling.starter-14-oak_tar.slingosgifeature`), the `OSGI-INF/*.xml`
descriptors of its 1.90.0 jars, and `bin/launch.sh`. Neither the feature nor
the launcher nor the interop environment sets any of the system properties
read below (`oak.indexUpdate.ignoreReindexFlags`,
`oak.indexUpdate.failOnMissingIndexProvider`, `oak.countHashed`,
`oak.index.useCounterOld`, `oak.multiplexing.readOnlyPrivateUniqueIndex`,
`oak.lucene.disableStoredIndexDefinition`), so all take their defaults.

---

## 1. What a session can do to a definition, and who reacts

### 1.1 The session's reach

A definition is ordinary content: a node of primary type
`oak:QueryIndexDefinition` (`> oak:Unstructured`, `- type (STRING) mandatory`,
`- async (STRING)`, `- reindex (BOOLEAN) IGNORE` —
`oak-core` `src/main/resources/org/apache/jackrabbit/oak/builtin_nodetypes.cnd`)
under a node named `oak:index`. `oak:Unstructured` is not orderable and has no
autocreated items. A session can therefore

* add a definition under any `oak:index` (adding the `oak:index` node itself
  where the parent's type allows it — `nt:unstructured` does; `mix:indexable`
  declares `+ oak:index (nt:base) = nt:unstructured`), with any visible
  properties and children (`TypeEditor` enforcing `type` mandatory, CE §5.1);
* set, change or remove any **visible** property of a definition —
  `type`, `async`, `reindex`, `reindex-async`, `reindexCount`, `corrupt`,
  `supersedes`, `propertyNames`, `seed`, `refresh`, …;
* remove a definition, or any subtree containing one;
* move or rename a definition or a subtree containing one, which carries the
  hidden children along (`MemoryNodeBuilder.moveTo`, CE §5.5);
* copy a subtree containing one with `Workspace.copy`, which **drops every
  hidden child and hidden property** (CE §5.6.1).

It can **never** create, change or remove a hidden item (`:index`,
`:property-index`, `:status`, `:data`, `:index-definition`,
`:disableIndexesOnNextCycle`, `:oak:mount-*`): `AbstractMutableTree.addChild` /
`setProperty` check `!isHidden(…)` (CE §3.12, R-hidden). Hidden state is only
ever written by hooks — for this document, by `IndexUpdate` and the editors it
runs — or carried along by a move.

### 1.2 The index-editor providers in the pinned image

A scan of every jar in the image for classes implementing
`plugins/index/IndexEditorProvider` finds exactly these (besides the
`CompositeIndexEditorProvider` and `WhiteboardIndexEditorProvider`
aggregators), all registered under `oak_tar` (CE §1.4):

| `type` | Provider (1.90.0) | Returns an editor in the synchronous cycle |
| --- | --- | --- |
| `property` | `oak-core` `plugins/index/property/PropertyIndexEditorProvider` | always (`new PropertyIndexEditor(definition, root, callback, mountInfoProvider)`) |
| `reference` | `oak-core` `plugins/index/reference/ReferenceEditorProvider` | always |
| `counter` | `oak-core` `plugins/index/counter/NodeCounterEditorProvider` | always (`COUNT_HASH` is `true` by default, `USE_OLD_COUNTER` `false`, so `NodeCounterEditor`) |
| `ordered` | `oak-core` `plugins/index/property/OrderedPropertyIndexEditorProvider` | never (`null`, after a rate-limited deprecation warning) |
| `lucene` | `oak-lucene` `plugins/index/lucene/LuceneIndexEditorProvider` (hybrid on: `setIndexingQueue(documentQueue)` ran, CE §1.4) | see §6.4–6.6 |

There is **no** provider for `disabled`, `elasticsearch`, `nodetype` (the
node-type index is a `property` definition) or any other value. The mount
information provider is `Mounts.defaultMountInfoProvider()`:
`oak-store-composite` `composite/MountInfoProviderService.registerMountInfoProvider`
takes it when no `MountInfoConfig` has paths, and the feature configures none
(`hasNonDefaultMounts()` is `false`, §7).

### 1.3 Where definitions are consulted

`IndexUpdate.enter(before, after)` runs at the root and at every node the
commit's diff enters through `childNodeAdded` or `childNodeChanged` — never
inside a deleted subtree (`childNodeDeleted` creates no `IndexUpdate`), never at
a hidden node (`VisibleEditor` filters it out first, ID §5.6). At each such
node — the definitions' **owner** — `collectIndexEditors` reads
`builder.getChildNode("oak:index")` and judges every child (CE §3.6.1, ID §1.1).
The **root's** definitions are therefore consulted on every commit; a nested
owner's only when the diff enters that owner.

---

## 2. The per-definition procedure, exactly

`oak-core` `plugins/index/IndexUpdate.collectIndexEditors(definitions, before)`,
for each `name` of `definitions.getChildNodeNames()` (order: §2.6), with
`definition = definitions.getChildNode(name)`, `async = null` (synchronous
cycle) and `indexPath = owner + "/oak:index/" + name` (`getIndexPath`; `/oak:index/name` at the root):

| Step | Test / action | Outcome |
| --- | --- | --- |
| S1 | `isIncluded(null, definition)`: no `async` property, or `async` read **converting** to `STRINGS` contains `nrt` or `sync` | not included → **untouched by the commit** (leave to the lane) |
| S2 | `type = definition.getString("type")` (strict `STRING`) is `null` | skipped, nothing written |
| S3 | `definition.getName("jcr:primaryType")` (strict `NAME`) ≠ `oak:QueryIndexDefinition` | skipped (rate-limited warning), nothing written |
| S4 | `shouldReindex(definition, before, name)` (ID §5.1) | a boolean; may **throw** (§8 F-1) |
| S5 | `corrupt` present **and** not reindexing | `getValue(Type.DATE)` evaluated (may throw, §8 F-2); then skipped (`CorruptIndexHandler.NOOP`), nothing written |
| S6 | `editor = provider.getIndexEditor(type, definition, root, callback)` | provider side effects (§2.3) happen here, before any branch; an `IllegalStateException` is caught → definition skipped for this commit, nothing more written; any other exception fails the commit |
| S7 | `editor == null` | if the definition has an `async` property → only a rate-limited log; else `MissingIndexProviderStrategy.onMissingIndex` (§2.4) |
| S8 | `editor != null && shouldReindex` | §2.5 |
| S9 | `editor != null && !shouldReindex` | `getAsyncLaneName(definition.getNodeState(), indexPath)` evaluated **first** (may throw, §8 F-3); if it is `null` (no `async`), `IndexDisabler.disableOldIndexes` (§5); the editor joins the incremental set |

After the loop, `enter` runs **one** traversal
`EditorDiff.process(VisibleEditor.wrap(CompositeEditor(reindex editors)), MISSING_NODE, after)`
over the owner's subtree, rethrowing its `CommitFailedException`, and only then
calls `enter(before, after)` on the incremental editors.

### 2.1 Who reaches which branch

`shouldReindex` returns `false` whenever `isMatchingIndexMode` fails — i.e.
whenever the definition has an `async` property, whatever its values (ID §2.2,
§5.1; the `elasticsearch` exemption is moot, no provider exists). Hence in the
synchronous cycle:

| Definition | Reindex branch reachable? | Incremental branch |
| --- | --- | --- |
| no `async` | yes | yes, disabler runs |
| `async` containing `nrt`/`sync` | **never** — a new definition or `reindex = true` is ignored by the sync cycle; the lane reindexes it | yes, disabler **not** run (lane name non-null) |
| `async` without `nrt`/`sync` | not selected (S1) | — |

### 2.2 The commit's state, as seen by the editors

`IndexUpdateProvider.getRootEditor(before, after, builder, info)`
(`oak-core` `plugins/index/IndexUpdateProvider.java`) receives the state the
earlier hooks produced as `after` and `builder = after.builder()`. Every reindex
traversal and every incremental diff reads **`after`**, an immutable state;
every write `IndexUpdate` and its editors make goes to `builder`. Consequences
froe must keep:

* **No editor sees another index's writes, or `IndexUpdate`'s own definition
  rewrites.** A property index whose `propertyNames` contains `reindex`, `type`
  or `reindexCount` indexes the values the session committed, not the values
  `IndexUpdate` writes back (`reindex = false`, `type = disabled`, …). froe
  must index the post-earlier-hooks state, never its own post-`IndexUpdate`
  state.
* **`IndexDisabler` reads the superseded indexes from `builder.getBaseState()`**
  (= `after`) and writes through `builder` (§5).
* The definition's base state (`definition.getBaseState()`) is its state in
  `after`; that is what `ReindexOperations` clones (§6.6) and what
  `disableOldIndexes` compares against.

### 2.3 Side effects of `getIndexEditor` (step S6)

These happen for every definition reaching S6, **whichever branch follows**
(including the `reindex-async` switch, which discards the editor):

| `type` | Writes at S6 |
| --- | --- |
| `property` | none. The constructor reads `propertyNames` unguarded (§8 F-6), builds `PathFilter.from(definition)` (its `IllegalStateException` for an empty or relative include set — ID §4 — is caught at S6: **the definition is silently not maintained in this commit**) and `new ValuePattern(definition)` (`Pattern.compile`, whose `PatternSyntaxException` is **not** caught: §8 F-7) |
| `reference` | none |
| `counter` | if `seed` is absent: `seed = UUID.randomUUID().getMostSignificantBits()` as a `LONG`, and **this commit** hashes with the full 64-bit value; if present, `seed.getValue(LONG).intValue()` (IPS §9.1). `resolution`/`seed` multi-valued → `IllegalStateException` → caught → skipped |
| `ordered` | none (returns `null`) |
| `lucene`, no `async` | `LuceneIndexEditorContext` → `FulltextIndexEditorContext.createIndexDefinition(…, asyncIndexing = true)`: `seed` (random `LONG`) if absent; `:index-definition` clone + `creationTimestamp` (`DATE`, now) if absent or `refresh = true` (then `refresh` removed); clone's `seed` corrected otherwise (ID §6.2); and, for a definition of the old format, `IndexDefinition.updateDefinition` rewrites it (§6.6) |
| `lucene`, `async` with `nrt`/`sync` | none to the repository except through the property callback later (§6.5); but an old-format definition makes the constructor call `updateDefinition` on a `ReadOnlyBuilder` → §8 F-9 |

### 2.4 Missing provider (S7)

Reached for a definition **without** `async` whose type has no provider:
anything but the five of §1.2. `IndexUpdate.MissingIndexProviderStrategy.onMissingIndex`:

* `disabled` and `ordered` → return (nothing written);
* `reindex` reads (converting) `true` → return;
* otherwise, because `IndexUpdateProvider`'s constructor calls
  `setFailOnMissingIndexProvider(false)` explicitly (the system property is
  overridden), **`reindex` is set to the `BOOLEAN` `true`** and a warning logged.

The commit writes that one property and nothing else for the definition; every
later commit finds the flag set and writes nothing. **Disposition: reproduce**
(replaces the "type with no provider" half of R-reindex). Note that the
`reindex = true` is the *only* outcome — no `reindexCount`, no hidden-child
removal, no disabler flag (those need a non-null editor).

### 2.5 The reindex branch (S8)

Exactly ID §5.2, restated as froe's obligations:

1. **The `reindex-async` switch.** If `definition.getBoolean("reindex-async")`
   (strict `BOOLEAN` `true`) and `definition.getString("async")` is `null` —
   always the case here, §2.1 — write `async = "async-reindex"` (`STRING`) and
   nothing else: `reindex`, `reindex-async`, `reindexCount`, hidden children
   and `corrupt` stay as they are, and no rebuild runs. From the next commit
   on the definition is not selected by the synchronous cycle (S1); its rebuild
   belongs to the `async-reindex` lane, which under Sling runs only when the
   `PropertyIndexAsyncReindexMBean` is invoked (`oak-core` `Oak.java`
   registers `PropertyIndexAsyncReindex` over
   `new AsyncIndexUpdate(ASYNC_REINDEX_VALUE, …)`). **Reproduce.**
2. Otherwise, in this order on the definition builder:
   `reindex = false` (`BOOLEAN`); `reindexCount = old + 1` (`LONG`; old read
   converting, default 0 — may throw, §8 F-1); remove every hidden child whose
   strict `BOOLEAN` `retainNodeInReindex` is not `true` (`removeIndexState`);
   remove `corrupt` (its `getValue(DATE)` is evaluated for the log line — §8
   F-2); register the editor for the reindex traversal.
3. In both cases `IndexDisabler.markDisableFlagIfRequired(indexPath, definition)`
   (§5.1).
4. The reindex traversal (once per owner, all reindexed definitions together):
   `EditorDiff.process(VisibleEditor.wrap(composite), MISSING_NODE, after)` —
   every visible property of every visible node of the **owner's** subtree in
   `after` reported as added, every visible child as `childNodeAdded`, hidden
   items invisible. Because the traversal starts at `MISSING_NODE`, each
   provider's root editor sees `enter(MISSING_NODE, after)`, which switches the
   reference editor to `isReindex` (no `newIds` tracking) and the fulltext editor
   to reindex mode (§6.6).

**What the rebuild leaves, per provider** (scoped to the owner, paths
owner-relative — §4):

| `type` | Result | froe |
| --- | --- | --- |
| `property` (mirror) | `:index` recreated, holding exactly plan 0007's rebuild of this definition over the owner's subtree; an empty `:index` if nothing matched (`checkUniquenessConstraints` on the root editor's `leave` calls `definition.child(":index")`) | reproduce with the rebuild |
| `property`, `unique = true` | the same with the unique strategy; a key reached twice during the traversal is caught (`getExistingKeys` sees the first insert) and the commit **fails**: `CommitFailedException(CONSTRAINT, 30, "Uniqueness constraint violated property <propertyNames as a Java Set> having value <key>: <paths>")` | reproduce; Oak fails on a duplicate (see the note below) |
| `reference` | `:references` / `:weakreferences` created lazily for every `REFERENCE` / `WEAKREFERENCE` value (strong ones under the owner-relative path `/jcr:system/jcr:versionStorage…` excluded); no integrity check (no removals) | reproduce (IPS §8.3) |
| `counter` | `:index` rebuilt by `NodeCounterEditor` over the owner's subtree with this commit's seed (§2.3), resolution and bit mask (IPS §9) — possibly **no `:index` at all** (IPS §9.5) | reproduce (§6.3) |
| `lucene`, no `async` | a full persisted Lucene index under `:data` plus `:status`, `:index-definition`, `:version` | **decision** (§6.6, Q1) |

*Correction (plan 0012), the duplicate a rebuild reports*
(`PropertyIndexEditor`, `UniqueEntryStoreStrategy`, 1.90.0): the editor
inserts a node's keys at its `leave` — post-order, children in stored
order, hidden names skipped — and adds a key already present to
`keysToCheckForUniqueness`, a `HashSet`. At the root's `leave`
`getFirstDuplicate` iterates that set and reports the first key with more
than one entry, followed by `": "` and **every** entry of the key joined by
`", "`; `UniqueEntryStoreStrategy.insert` prepends, so the paths come newest
first. froe's rebuild walks in that order and orders the duplicate keys as
the Java `HashSet` iterates them (`index_maintenance/rebuild.rs`).

The output of a successful property or reference rebuild is independent of the
traversal order: a mirror tree is a function of its `(key, path)` set, a valid
unique index has one value per key, and the reference strategy is the mirror.
Only the approximate counter's `:count_*` draws (IPS §11) depend on order and
chance, and they are excluded from every comparison with Oak. Within froe
they follow from the batch's generated `counter-seed`
(`write-content-edits.md` §4.4), so a plan, its apply and a replay agree.

A Lucene rebuild is the exception the other way: Lucene numbers documents
in the order they are added, a reader observes that number (hits of equal
score come back by it), and `FulltextIndexEditor` adds a node's document
at its `leave`. The reindex inside a commit, the async lane's and
oak-run's over a segment store all run that editor over the state against
an empty one. So every froe rebuild — the commit's and the offline
`froe index reindex` alike — walks post-order, children in stored order,
hidden names skipped (`property_collector::walk_visible_post_order`). An
incremental commit already followed the editor's diff (`indexed_nodes.rs`,
`EventKey`). The `content_edit` phase's `LO-*` cases and the
`lucene_reindex` phase compare the documents in document-number order.

### 2.6 Iteration order of the definitions, and why it matters once

`definitions.getChildNodeNames()` on a builder nobody has modified yet is the
child order of the owner's `oak:index` node in `after` — a `SegmentNodeState`,
since every earlier `EditorHook` returns `builder.getNodeState()`, which a
`SegmentNodeBuilder` writes to segments. That order is the template's single
child, or the map record's order (record-layer §7: by hash, ties by name).
`ModifiedNodeState.getChildNodeNames` (`oak-store-spi`) shortcuts to the base
order while no child is modified, and the iterable is taken before the loop
writes anything.

The order is observable in exactly one place: when `disableOldIndexes` (S9)
sets a sibling's `type` to `disabled` or rewrites its `declaringNodeTypes`, a
sibling **already judged** earlier in the loop keeps its editor (built from the
old values) for this commit, while one judged later reads the new values (a
`disabled` one is skipped). froe must walk definitions in this order.

### 2.7 The order of writes within one owner

At an owner: S1–S9 for every definition in order (S6 side effects, S7 flags,
§2.5 rewrites, §5 disabler writes); then the reindex traversal; then the
incremental editors' `enter`, the diff below the owner, and on the way out each
incremental editor's `leave` (`:index` creation, uniqueness check, reference
updates, counter `:cnt` updates, hybrid uniqueness validation). Owners are
visited in diff order, the root first. As with CE §4.7, the bytes depend only
on the final entry sets, so froe may compute everything first and write each
definition's storage once — provided the §2.6 order is honoured and the
failures of §8 are detected before the head moves.

---

## 3. What each session action causes in the same commit

All for a definition **selected** by S1–S3 at an owner the diff enters.
"Rebuild" means §2.5 step 2–4.

| Session action | `IndexUpdate` in the same commit | Disposition |
| --- | --- | --- |
| add a definition (no `async`) whose owner existed before, under its `oak:index` | `before.getChildNode("oak:index").hasChildNode(name)` is false and the new node has no hidden child → **rebuild** even if the session set `reindex = false` | reproduce |
| add a definition inside an added subtree (owner new) | `before` is `MISSING_NODE` at the owner → the same: rebuild | reproduce |
| add an `nrt`/`sync` definition | never rebuilt by the sync cycle (§2.1); incremental from this commit on; the lane builds it | reproduce the incremental part (property, reference, counter types); Lucene: §6.5 |
| add an async-only definition | untouched | leave to the lane |
| set `reindex = true` (or it is already pending in the head) | rebuild (or the `async-reindex` switch if `reindex-async = true`) | reproduce |
| set `reindex-async = true` without `reindex` | nothing until a reindex is triggered | reproduce |
| change other properties (`propertyNames`, `declaringNodeTypes`, `unique`, path filters, `valuePattern`, `entryCount`, …) without `reindex` | **no rebuild**; the definition as it stands in `after` drives this commit's incremental maintenance (S6 reads `builder`, i.e. `after`); entries made under the old configuration stay | reproduce |
| change `type` | judged by the new type: `disabled`/`ordered` → inert; another provider's type → its editor from now on, existing hidden storage reused as is, no rebuild unless new by name; unknown type → `reindex = true` (§2.4) | reproduce |
| add or remove `async` | changes selection (S1) from this commit on; no rebuild in the sync cycle | reproduce |
| set `corrupt` | definition skipped (S5) unless reindexing; a rebuild removes it | reproduce |
| remove a definition | no `IndexUpdate` action: it is no longer among the children; its hidden storage goes with the node. Other editors see the removal of its visible nodes (e.g. a node-type index declaring `oak:QueryIndexDefinition`) | reproduce |
| remove, then re-add under the same name in one save | **not new** (the name is in `before`), and the re-added node has no hidden child → **no rebuild**; maintained incrementally from an empty storage (`:index` created empty on the root editor's `leave`) | reproduce |
| rename or move a definition within the same `oak:index` (or to another owner) | new by name at its destination; its hidden storage moved along → `hasAnyHiddenNodes` → **no rebuild**; maintained incrementally with the moved storage. A definition whose storage had no hidden child (a `reference` index with no references yet, a counter with no hits, a property index… never — `:index` always exists) **is** rebuilt | reproduce |
| move a subtree containing nested definitions | see §4.4 | reproduce / Oak fails (§8 F-8) |
| `Workspace.copy` of a subtree containing definitions | the copy drops hidden children and properties (CE §5.6.1) → every copied definition is new and hidden-free → **rebuilt in the copy's own commit**, `reindexCount` = copied value + 1; `reindex`, `seed`, `supersedes` copied as visible properties; `:disableIndexesOnNextCycle` dropped | reproduce |
| remove a subtree containing nested definitions | no `IndexUpdate` is created inside a deleted subtree; only the enclosing owners' editors remove their entries for the subtree (including the definitions' visible nodes) | reproduce |

**R-index-content** (any edit at or below an `oak:index`, or a subtree
operation carrying one) is therefore replaced by these rows. What remains
refused is only what §8 lists as Oak failures and what §6.6 leaves to Q1.

---

## 4. Nested definitions

### 4.1 Scoping

A definition under `/a/b/oak:index/x` has owner `/a/b`. Its editors are created
at the owner's `IndexUpdate` and entered with the owner's `(before, after)`;
the diff then feeds them the owner's children by name. Every provider's root
editor starts its path at `"/"` (`PropertyIndexEditor`, `ReferenceEditor`,
`NodeCounterEditor`, `FulltextIndexEditor` constructors all set `path = "/"` or
`name = "/"`), so **every path these editors compute is relative to the owner,
written with a leading `/`**. Concretely:

| What | Nested at owner `/a/b`, node `/a/b/c/d` |
| --- | --- |
| path filter (`includedPaths`, `excludedPaths`) | evaluated on `/c/d`; `includedPaths = ["/c"]` means `/a/b/c` |
| mirror entry | `:index/<key>/c/d` with `match = true` |
| unique entry | `:index/<key>` with `entry = ["/c/d"]` |
| reference entry | `:references/<uuid>/c/d/<property>` (stored without the leading `/`, `ReferenceEditor.put`) |
| reference version-store exclusion | `isVersionStorePath("/c/d")` — the owner-relative path is compared with `/jcr:system/jcr:versionStorage`, so the exclusion only ever bites for root-owned definitions |
| counter tree | `:index/c/d` with `:cnt` (IPS §9.4), hashed from the owner (`SipHash(seed)` at the owner, then child names) |
| hybrid `:property-index` paths | `/c/d` (§6.5) |
| node-type predicate (`declaringNodeTypes`) | `TypePredicate(root, …)` over the **repository** root `after` — not scoped |
| `indexPath` (logs, Lucene, disabler) | `/a/b/oak:index/x` |

`IndexDisabler` paths in `supersedes` are resolved from the **repository
root** (`IndexDisabler.child(rootBuilder, path)`), whatever the owner.

### 4.2 Several definitions

Each selected definition is independent: its own storage, its own uniqueness
set, its own reference maps and integrity check. A node under several owners is
indexed once per covering definition, each with its own relative path. A
reference integrity check (`ReferenceEditor.checkReferentialIntegrity`) runs
per reference definition over its own storage: removing a referenced node fails
(`OakIntegrity0001`) if **any** selected reference definition whose owner the
diff enters holds a strong reference to it — so a nested reference index can
fail a commit the root one would not, and vice versa (only definitions whose
owner the diff enters are consulted, CE §5.2).

### 4.3 When a nested definition is consulted

Only when the diff enters its owner: a change at or below the owner, an added
subtree containing it, or a move/copy destination containing it. A change
outside the owner never reaches it; a deletion of the owner never consults it.
**R-nested-definition** is therefore replaced by: maintain every selected
nested definition whose owner the batch's diff enters, scoped as §4.1.

### 4.4 Moves: the owner enters with `before = MISSING_NODE`

When a moved (or added) subtree contains an owner whose definition has hidden
storage (so §2.5 does not rebuild it), the owner's `IndexUpdate` and its
incremental editors are entered with `enter(MISSING_NODE, after)` and the whole
owner subtree is diffed as additions. Per provider:

| `type` | Effect in that commit | Disposition |
| --- | --- | --- |
| `property` mirror | every `(key, relative path)` re-inserted into the moved `:index`: structurally unchanged (counter draws aside) | reproduce |
| `property` unique | each key re-inserted: `entry` becomes `[path]` followed by the old values ≠ `path` — unchanged for a clean index; each re-inserted key is checked and passes | reproduce |
| `reference` | the root editor sees `MISSING_NODE` → `isReindex = true`; every reference re-inserted; no ids tracked, no integrity check fires | reproduce |
| `counter` | every `childNodeAdded` hit is counted **again** on top of the moved `:cnt` values — the moved counter doubles | reproduce (Oak's arithmetic, deterministic) |
| `lucene` no `async` | the fulltext editor enters reindex mode on the moved directory | decision (Q1) |
| `lucene` with `nrt`/`sync` | `FulltextIndexEditor.enter` sees `MISSING_NODE` at its root → `enableReindexMode()` → `ReindexOperations.apply` → `setProperty` on the `ReadOnlyBuilder` → **`ReadyOnlyBuilderException`** (sic; an `UnsupportedOperationException`) | **Oak fails** (§8 F-8) |

At the move source nothing of the nested definition is consulted (§3, remove).

---

## 5. `supersedes` and the disabler in a synchronous commit

`oak-core` `plugins/index/upgrade/IndexDisabler.java`, `rootBuilder` being the
`IndexUpdate` root builder. ID §5.5 gives the reads; here is when each phase
writes in a synchronous commit.

### 5.1 Raising the flag (reindex branch, §2.5 step 3)

For a definition rebuilt in this commit — or switched to `async-reindex` — with
`supersedes` (read converting to `STRINGS`): if any entry names an index that
exists in `after` (`rootBuilder.getBaseState()`) and whose `type` does not read
strictly as the `STRING` `disabled`, or a `/path/@type` entry whose type is in
that index's `declaringNodeTypes` (converting to `NAMES`), write the hidden
`:disableIndexesOnNextCycle = true` (`BOOLEAN`) on the definition. Nothing is
disabled in this commit. **Reproduce.**

### 5.2 Acting on it (incremental branch, S9; no `async` only)

On a later commit in which the definition reaches S9 — for a root-owned
definition **any** later synchronous commit, whoever makes it — if `supersedes`
exists, the builder's flag reads strictly `true` **and** the flag also reads
true in `definition.getBaseState()` (i.e. it was stored before this commit),
then for each `supersedes` entry, in its stored order:

* plain path: if `child(rootBuilder, path).exists()` (walked from the
  repository root on the builder) → set `type = "disabled"` (`STRING`);
* `/path/@type`: if the index exists and has `declaringNodeTypes`, and the type
  is in it → rewrite `declaringNodeTypes` as `NAMES` holding the remaining
  names in **Java `HashSet` iteration order** (`SetUtils.toSet` → `new HashSet<>()`,
  elements added in stored order; iteration by bucket index
  `(h ^ (h >>> 16)) & (capacity − 1)` over `String.hashCode()`, capacity 16
  doubling when the size exceeds 0.75 × capacity, chain order within a bucket
  being insertion order).

If at least one entry was acted on, remove `:disableIndexesOnNextCycle`;
otherwise it stays and the same test runs on every later commit, writing
nothing. The written `type`/`declaringNodeTypes` take effect immediately for
siblings judged later in the same loop (§2.6). The disabled index's storage is
left as it is. **Reproduce** — this replaces R-disabler.

Two consequences froe must state to its users and its tests:

* the flag Oak raises in commit *n* is acted on by commit *n + 1* whatever that
  commit is — under a running Sling, usually a background write, not the next
  operator save;
* an `nrt`/`sync` definition never runs the disabler in the sync cycle (S9's
  lane test), and an async definition never in the sync cycle at all; their
  flags are acted on by their lane.

---

## 6. Per provider

### 6.1 `property` (mirror and unique)

Incremental: CE §4.1–4.4 and 4.6–4.7, unchanged, applied per selected
definition at its owner with owner-relative paths (§4.1). Rebuild: plan 0007's
builder applied to the owner's subtree with relative paths and the relative path
filter. Mount-decorated children: §7.

### 6.2 `reference`

Incremental: CE §4.5 and §5.2 per definition and owner. Rebuild: §2.5 table.

### 6.3 `counter`, when selected (no `async`, or `async` with `nrt`/`sync`)

`NodeCounterEditor` (`oak-core` `plugins/index/counter/NodeCounterEditor.java`),
`COUNT_HASH` on:

* `childNodeAdded(name)` / `childNodeDeleted(name)`: `h = SipHash(parentHash, name.hashCode())`,
  the root's hash being `SipHash(seed)`; if `(h.hashCode() & bitMask) == 0`,
  `countOffsets[defaultMount] += ±(bitMask + 1)`; the child editor descends
  (deleted subtrees included, each deleted descendant tested the same way);
  `childNodeChanged` descends without counting; properties are ignored;
* `leave` (every node with a non-empty offset map): read `:cnt` (`LONG`, default
  0) on the mirrored builder `:index/<relative path>` (created through `child`
  on the way), add the offset; if the result is ≤ 0 remove `:cnt` — the node is
  **never** removed, because `getChildNodeCount(1) >= 0` is always true — else
  set `:cnt`. IPS §9.2–9.4 give the SipHash chain and the layout;
* `getIndexEditor` writes a random `seed` when absent (§2.3; Q2).

The incremental counter is deterministic given the seed actually used in that
commit. **Reproduce** (replaces R-sync-counter). A definition with `async`
containing `nrt`/`sync` is counted by the sync cycle too (the provider ignores
`async`), and additionally by its lane.

### 6.4 `ordered`, `disabled`, unknown types

`ordered`: editor `null`; `onMissingIndex` ignores it; a `reindex = true` on it
stays forever; nothing written — **inert**. `disabled`: `shouldReindex` false,
no provider, ignored — **inert**. Any other type without `async`: §2.4
(**reproduce** the flag); with `nrt`/`sync`: log only — **inert**.

### 6.5 `lucene` with `async` containing `nrt` or `sync` (hybrid / NRT)

`LuceneIndexEditorProvider.getIndexEditor` (1.90.0), synchronous cycle,
`nrtIndexingEnabled` true, `supportsSyncOrNRTIndexing(definition)` true:

1. `isReindexing()` is always false here (§2.1).
2. `commitContext` — present for every session commit (`oak-core`
   `core/MutableRoot.commit` puts a `SimpleCommitContext` into the info map).
3. writer factory `LocalIndexWriterFactory`: `updateDocument` queues a
   `LuceneDoc` in the commit's `LuceneDocumentHolder`; `deleteDocuments` drops
   the delete; `close` returns **`false`** — so `closeWriter` writes no
   `:status`. The queued documents reach `NRTIndex` (a local, non-repository
   directory) through `LocalIndexObserver` after the commit. **Nothing of the
   NRT/sync document path is persisted in the repository**, whether `async`
   holds `nrt` or `sync` (`isSyncIndexingEnabled` only selects how the queue is
   drained).
4. the `IndexDefinition` used: the `IndexTracker`'s for `indexPath` if it has
   one with a matching node-type registry, else
   `LuceneIndexDefinition.newLuceneBuilder(root, definition.getNodeState(), indexPath).build()` —
   which, not being in reindex mode, uses the **stored `:index-definition`**
   when present (`IndexDefinition.getIndexDefinitionState`). For froe, which
   runs where no tracker exists, the equivalent is the stored definition if
   present, else the definition node, evaluated against `after`'s node types.
   A tracker holding an older *unstored* definition is the one residual way a
   running Oak can differ; it requires `:index-definition` to be absent.
5. if that definition `hasSyncPropertyDefinitions()` (a rule with a property
   definition whose `sync` or `unique` is true, or a rule with `sync` under a
   definition-level `nodeTypeIndex` — ID §6.3; `IndexDefinition.IndexingRule`
   adds synthetic `jcr:primaryType`/`jcr:mixinTypes` definitions with `sync`
   for the latter),
   a `PropertyIndexUpdateCallback(indexPath, definition, root)` is created over
   the **original, writable** builder;
6. the definition builder handed to the editor context is replaced by
   `new ReadOnlyBuilder(definition.getNodeState())`.

So the only repository writes are the hybrid callback's. **This replaces R-hybrid
with: reproduce `:property-index`**, plus the Oak failures F-8, F-9, F-10.

#### 6.5.1 When the callback fires

`FulltextIndexEditor.propertyAdded/Changed/Deleted` → `propertyUpdated(before,
after)` (`oak-search` `plugins/index/search/spi/editor/FulltextIndexEditor.java`):
only at a node whose path the definition's path filter returns `INCLUDE` for and
that has an applicable indexing rule (`getApplicableIndexingRule(current)`,
`current` = after, or before inside a deleted subtree); `pd =
indexingRule.getConfig(propertyName)`; if non-null,
`callback.propertyUpdated(path, propertyName, pd, before, after)`. Additionally,
for each aggregate matcher that aggregates the property through a
`PropertyInclude`, `propertyUpdated(matcherRootPath, matchedPath + "/" + name, pd, …)`.
A deleted node fires nothing unless an aggregate matcher keeps the editor
descending (`childNodeDeleted` returns `null` when the matcher state is empty).
`path` is the editor's owner-relative path (§4.1). froe needs plan 0010's rule
and aggregate evaluation to decide this.

*Correction (plan 0012):* the matchers are reproduced rather than refused
(`R-hybrid-aggregate` and `R-hybrid-definition` are gone), from `oak-search`
1.90.0 `FulltextIndexEditor.getMatcherState`/`propertyUpdated`,
`Aggregate.Matcher` and `IndexDefinition.IndexingRule.collectPropConfigs`:

* `enter` at a node the path filter `INCLUDE`s with an applicable rule creates
  one matcher per include of the rule's combined aggregate — a
  `PropertyInclude` for **every** relative definition in `properties` tree order
  (including one a later case-insensitive `put` drops from `propDefns`), a
  `FunctionInclude` per function argument deeper than one element (built from
  the function definition's own node with the argument as node name, so its
  `sync` is that node's), then the node aggregate declared for the type the
  rule was **found under** (`new IndexingRule(rule, ntName)` combines with
  `ntName`'s aggregate, not the declared rule type's); the combined
  aggregate's recursion limit is always the default five. Every child of
  `aggregates/<type>` with a `STRING` `path` is a node include; one whose path
  has no element throws `ArrayIndexOutOfBoundsException` on its first step,
  which fails the commit as Oak's.
* A child steps its parent's inherited and current matchers: `*` or the exact
  name per element, a node include's `primaryType` matched against the last
  node's primary type **or mixins**; a finished node include hands down the
  matched node's own type's aggregate. A removed child gets an editor only
  while a matcher survives; inside it `enter` reads the rule from `before`, so
  that node's own `sync` properties fire too (with `after` null).
* At an editor, each `MATCH_FOUND` matcher whose include is a `PropertyInclude`
  and `aggregatesProperty(name)` (the name, or `Pattern.compile(getName(name))`
  for `isRegexp`) calls the callback with the matcher's root as the node path
  and `matchedPath + "/" + name` as the property path.
* Under a definition-level `nodeTypeIndex` (`IndexDefinition.nodeTypeIndex`,
  read from the definition node — a rule-level one is no setting), every
  rule contributes `jcr:primaryType`/`jcr:mixinTypes` definitions
  (`createNodeTypeDefinition`, `sync` the rule's) and the definition has no
  aggregates; otherwise a
  `jcr:primaryType` definition with `propertyIndex` adds `jcr:mixinTypes`
  (`ensureNodeTypeIndexingIsConsistent`). `function`, `dynamicBoost`,
  `useInSimilarity` and `similarityTags` no longer refuse the hybrid path.
* What `IndexDefinition` throws on fails the commit with Oak's exception:
  `nullCheckEnabled` on an `isRegexp` definition or on an `nt:base` rule
  (`IllegalStateException`), an unclosed `[` in a function
  (`StringIndexOutOfBoundsException`), a pattern Java cannot compile
  (`PatternSyntaxException`). The one refusal left is a function nested more
  than 1000 deep, where Java's recursive parser depends on its stack.

#### 6.5.2 What the callback writes

`oak-lucene` `plugins/index/lucene/property/PropertyIndexUpdateCallback.propertyUpdated`,
for `pd.sync` true only:

* `beforeKeys`/`afterKeys` = `PropertyIndexUtil.encode(PropertyValues.create(p), pd.valuePattern)`
  of each side (nothing for `BINARY` or an empty array) — the property family's
  key derivation, IPS §4–§5 — then the shared keys removed from both; if both are
  empty, nothing.
* `getIndexNode(propertyRelativePath, unique)`:
  `:property-index` (created; **if new in this commit**, `retainNodeInReindex = true`
  `BOOLEAN`) → child `name = propertyRelativePath.replace('/', '_')`.
  * non-unique: that child, if new, gets `head = "1"` and
    `storageType = "contentMirror"` (`STRING`s); the target is its child named
    by `head` (read strictly; a missing `head` → `NullPointerException` from
    `requireNonNull`, §8 F-11);
  * unique: that child, if new, gets `storageType = "unique"`; the target is the
    child itself.
* non-unique: `ContentMirrorStoreStrategy.update(target, path, …, Set.of(), afterKeys)` —
  **insertions only, before-keys ignored** (no pruning, ever, in the commit):
  `<head bucket>/<key>/<path elements…>` with `match = true`, plus counter draws
  on the bucket and key nodes;
* unique: `UniqueEntryStoreStrategy(":index", nb -> nb.setProperty("jcr:created", updateTime))`
  `.update(target, path, …, beforeKeys, afterKeys)` — CE §4.3's remove-then-insert
  (`remove` drops the key node whenever `entry` has ≤ 1 value, whatever it is),
  and after **every insert** `jcr:created = updateTime` as a `LONG` on the key
  node, `updateTime = Clock.SIMPLE.getTime()` (`System.currentTimeMillis()`,
  no noise by default) taken **once when the callback is constructed**, i.e.
  once per definition per commit. Counter draws on the property node. The keys
  are recorded for validation.

Bucket switching (`BucketSwitcher`), stale-bucket removal and unique-entry
expiry (`PropertyIndexCleaner`, `UniqueIndexCleaner`) run only in the async
lane: **leave to the lane**.

#### 6.5.3 Uniqueness validation

On the root fulltext editor's `leave`, `callback.done()` →
`UniquenessConstraintValidator.validate()`: for every recorded
`(propertyRelativePath, key)`:

1. paths = `PropertyIndexQuery` (the builder's `:property-index/<name>/<key>`
   `entry` values; it asserts `storageType = "unique"` and **creates** the key
   node through `child` if absent — and if that node has no `entry`,
   `getProperty("entry").getValue(…)` throws `NullPointerException`, F-11)
   chained with `LuceneIndexPropertyQuery` — a `TermQuery(propertyRelativePath, key)`
   against the tracker's searcher for `indexPath`, top 10 hits, each hit's
   stored path; empty when the tracker has no index node;
2. de-duplicated (`toLinkedSet`); if more than one, filtered to paths that
   exist in `after` **resolved from the repository root** and carry the value at
   `propertyRelativePath` (for a nested definition the owner-relative paths are
   resolved from the root — a quirk froe reproduces);
   *correction (plan 0012):* "carry the value" is `getValidPaths`'s
   `uniqueProp.getValue(Type.STRINGS)` element **equal to the key** — the stored
   string against the *encoded* key, with no value pattern — so a value the key
   encoding changes (`a b` → `a%20b`) never makes a path valid, and the
   surviving paths are listed in `HashSet` order;
3. more than one left → `CommitFailedException(CONSTRAINT, 30, "Uniqueness constraint violated for property [<rel>] with value [<key>] for index [<indexPath>]. Indexed paths [<paths>]")`.

   *Correction (plan 0012):* `validate` walks the keys in the order of
   `UniquenessConstraintValidator.uniqueKeys`, a commons-collections4
   `HashSetValuedHashMap` (an outer `HashMap` of 16, each property's
   `HashSet` of 3): `add` does `putAll(propertyRelativePath, afterKeys)`,
   and `afterKeys` is `getValueKeys`'s `HashSet` (built from
   `ValuePatternUtil.read`'s and `encode`'s hash sets, the keys kept in
   `before` removed). The first violated key in that order is the one
   named: for the keys `only, other, b, Ab, BB, ab, Aa` of one value it is
   `BB` (the pinned image, `F5Probe`). froe iterates the same sets
   (`java_hash`); interop case `L18b`.

The second store needs a term lookup over the persisted Lucene index in the
head (the state a freshly started Oak's tracker opens): see Q3.

### 6.6 `lucene` without `async` (persisted synchronous Lucene)

With no `async`, `supportsSyncOrNRTIndexing` is false, so the provider takes
the `DefaultIndexWriterFactory` branch (`MultiplexingIndexWriter` over the
default mount → `DefaultIndexWriter` on `:data`, suggester `:suggest-data`) and
the context is created with `asyncIndexing = true`. In the synchronous commit
this means:

* §2.3's definition bookkeeping on every commit that selects it (random
  `seed`, `:index-definition` + `creationTimestamp`, `refresh` handling,
  old-format rewrite by `updateDefinition`, whose new `indexRules` are built from
  `HashSet`s);
* a rebuild (§2.5): `removeIndexState` (after S6 wrote `:index-definition`, so
  that clone is removed again), then `enableReindexMode` →
  `ReindexOperations.apply(indexDefnRewritten)` → `:version`, a fresh
  `:index-definition` cloned from the definition's **base** state (`after`,
  without an S6-injected `seed`), `:status/uid` (time-increasing epoch ms); the
  writer is opened even with no documents (ILS §7.3); on close `:status`
  `lastUpdated` (`DATE`, now), `indexedNodes`, `reindexCompletionTimestamp`
  (ID §6.1);
* incrementally: a writer opens — and a new Lucene commit is persisted, with
  `:status` rewritten — as soon as the editor updates a document (a node with
  an applicable rule whose indexed property changed, or an added one), deletes
  one (**every** `childNodeDeleted` outside a deleted parent and not excluded
  by the path filter calls `deleteDocuments`, rule or no rule), marks an
  aggregate root dirty, or the suggester is due (see the `useInSuggest`
  correction below).

Reproducing the incremental case needs Lucene's incremental `IndexWriter`
semantics (segment generations, buffered deletes and `.del` files, the
merge policies, OakDirectory file naming); the rebuild case is plan 0010's
offline reindex with the in-commit bookkeeping above (its writer since
replaced by the session, see "The reindex's writer" below). **Decision: Q1**,
superseded by the incremental-writer correction below. Neither the fixture nor
Sling's `LuceneIndexRepositoryInitializer` creates such a definition.

*Correction (plan 0012) — binaries on this path.* `FulltextBinaryTextExtractor`
(`oak-search` 1.90.0) is enabled on the synchronous path as on every other: the
gating node's strict `STRING` `jcr:mimeType`, mapped through `tika/mimeTypes`,
must be `MediaType.parse`-equal to a type the `AutoDetectParser` over Oak's
`tika-config.xml` supports and not one of that file's `EmptyParser` `<mime>`
strings (compared as written). Replaying Tika 1.28.5 over the image's
`oak_tar` bundle set (`tika-core`, `tika-parsers`, `pdfbox`; no POI, no
`juniversalchardet`, no TagSoup) gives 108 supported types — no HTML or Office
parser. *Corrected by the interop phase (plan 0012, task 1210):* asked in the
image's own JVM through `oak-lucene`'s OSGi wiring, `getSupportedTypes` answers
223 types — the external `GDALParser`'s 114, `GeoParser`, `TSDParser` and
`image/x-jbig2` besides, and not the two video types of the external
`ExternalParser`, whose command the image lacks. froe now reproduces, rather than refuses: no value for any other type
or a missing/non-`STRING` `jcr:mimeType`; `TextExtractionError` for an empty
blob (`ZeroByteFileException`) and for `text/plain`, `text/csv`, `text/tsv`
whose first 8 KiB name no HTML `meta … charset` (`TextAndCSVParser`'s encoding
detection fails: the ICU detector needs POI's `IOUtils`, the universal one
`juniversalchardet`); and seven newlines (eight with a `jcr:encoding` on
`jcr:data`) for `application/gzip` and `image/vnd.microsoft.icon`, which reach
`EmptyParser` because the configuration lists their aliases. Everything else —
a supported type whose parser would run (`pdf.PDFParser`, `odf.OpenDocumentParser`,
…), a text binary naming its charset, a non-simple media type string, a
custom `tika/config.xml`, unreadable content — stays `R-sync-lucene`, naming
the parser (`image_tika.rs` holds the table). *Since decided:* a supported
type whose own parser would run is `R-tika-parser`, naming the parser:
matching Oak means reproducing PDFBox's, the RTF parser's or GDAL's text
exactly, and an approximation would index text Oak never wrote. *Since built:* see the correction on binary text and analyzers below; both refusals are withdrawn.

*Correction (plan 0012) — definitions on this path.* `IndexingRules::read`
refused, for this path as for plan 0010's offline reindex, every construct
that reindex does not build, and `fulltext.rs` reported each as
`R-sync-lucene`; several are ones Oak's synchronous editor indexes without
ceremony, and froe now reads them with `IndexingRules::read_for_synchronous_editor`:

* **`sync` / `unique` property definitions, and a synchronous
  `nodeTypeIndex` rule.** `LuceneIndexEditorProvider.getIndexEditor` creates
  a `PropertyIndexUpdateCallback` only on its `nrt`/`sync` branch; without
  `async` the flags only force `propertyIndex` (`PropertyDefinition`), no
  `:property-index` is written and no uniqueness is checked. Reproduced.
* **`compatVersion` 1.** `LuceneDocumentMaker.constructAnalyzedPropertyName`
  names an analyzed field by the bare property name below V2; nothing else
  in the document depends on the version. The editor's version is
  `determineIndexFormatVersion` (`compatVersion`, `:version`, then the
  fresh-index default or `fulltextEnabled ? V1 : V2`) incrementally, and
  `determineVersionForFreshIndex` (`compatVersion`, else V2) on a rebuild,
  which `ReindexOperations.apply` also writes as `:version`. Reproduced;
  `fulltext.rs` writes that `:version` itself. (`definition_update::
  fresh_index_format_version` had read a `compatMode` property, where Oak's
  `COMPAT_MODE` constant is `"compatVersion"`; it now reads
  `compatVersion`, which corrects plan 0008's import and plan 0010's
  reindex as well.)
* **Two rules typing one ordered property differently.** Only content can
  conflict: the `:dv` field's type is NUMERIC for `Long`, `Date`, `Double`
  and SORTED for `String`, `Boolean`, and Lucene's
  `FieldInfos.FieldNumbers.addOrGet` throws
  `IllegalArgumentException("cannot change DocValues type …")` on the
  first document that gives the field the other type. That exception is
  non-aborting: the document keeps its number and is marked deleted, and
  `FulltextIndexEditor.addOrUpdate` catches it, so Oak's commit goes
  through. *Corrected (plan 0012):* froe had refused such content as
  `R-sync-lucene-dropped-document`; its writer now leaves the same deleted
  document (`index::lucene::writer::dropped`). Lucene 4.7.2's
  `DocFieldProcessor.processDocument` walks the fields once before
  inverting any, so the dropped document keeps the field numbers and the
  doc values (`DocValuesProcessor.addField`) of the fields before the
  failing one, no posting and no norm; its stored record is the empty one
  `StoredFieldsProcessor.fill` writes; a field met only there is indexed
  with no norms; and `_0_1.del` (`Lucene40LiveDocsFormat`'s `BitVector`,
  dense or cleared d-gaps by `isSparse`) is written beside the compound
  file, with deletion generation 1 and the count in `segments_1`. A probe
  over 1.90.0's own `IndexWriter` gave the bytes the writer and codec tests
  compare against (`tests/fixtures/lucene-4-7-dropped-document`, and the
  `BitVector` at six sizes); even a segment whose every document is
  dropped is kept. froe's reader of the `BitVector` header lacked the codec
  magic and is corrected.
* **A setting stored as a binary.** `SegmentPropertyState.getValue` reads
  any binary as a string record. An external one's blob-identifier header
  decodes as a length past `Integer.MAX_VALUE`, so `SegmentData.readString`
  throws `IllegalStateException`, which `IndexUpdate` catches — the
  definition is skipped, as for a multi-valued setting. Reproduced. An
  inline one decodes as UTF-8 text and converts; `config_util`'s reader
  now reads its bytes through the node's segment provider. Reproduced.
* **A `function` nested past 1000 levels**, on either path. Java's
  recursive parser completes or throws `StackOverflowError` depending on
  the consumer JVM's stack, which froe cannot know: its own rule,
  `R-java-stack-depth`. froe parses a deeply nested function on a thread
  sized for it.

*Correction (plan 0012) — what `FulltextDocumentMaker` 1.90.0 builds.*
Reproduced rather than refused (`document_maker::function`,
`::dynamic_boost`, `::conversions`, `::ordered`):

* **`function`.** A property definition with `function` is a function
  restriction: its value is `FunctionIndexProcessor.tryCalculateValue` over
  the Polish notation (`convertToPolishNotation`) on Oak's stack — `lower`,
  `upper`, `coalesce`, `first`, `length` (the value's `size`, for a segment
  property its record's UTF-8 length, `LONG`), `:localname`, `:name`,
  `:path` and relative `@a/b` arguments — written by
  `indexFunctionRestrictions` between the null-check and not-null-check
  markers: `:dv` then the typed field under the Polish name
  (`function*lower*@jcr:title`). A stack that empties throws
  `NoSuchElementException`, which fails the commit. The function's
  `FunctionInclude`s take part in the aggregate walk and add no field.
* **`dynamicBoost`** (unless `dynamicBoostLite`). Every child of the
  property's parent with a `name` and a `confidence`: the name split on
  `[:/]` as `String.split` splits, the whole name too when it splits, each
  token lower-cased into an `AugmentedField` `<parent>/<token>` of value
  `1`, docs only, norms kept, boost the confidence as a `float`, the first
  of a name winning; a `NumberFormatException` skips that child, any other
  exception ends the walk.
* **`similarityTags`.** The value as a stored, analyzed `simtags` field;
  a multi-valued property throws `IllegalStateException` (the commit
  fails).
* **A `maxFieldLength` of zero.** `LimitTokenCountAnalyzer(…, 0)` pulls
  no token, which the analysis chain already reproduced: every analyzed
  field is written with no term. Plan 0010's reindex keeps its refusal.
* **1.90.0's own branches**, which `docs/analysis/lucene-oak-documents.md`
  §3 had taken from a later Oak: the binary branch is `BINARY &&
  includeTypeForFullText` with no `fulltextEnabled` gate (a binary the
  rule's type list leaves out takes the typed branch and is read as a
  string; an external one there throws `IllegalStateException`); an
  ordered field's declared type defaults to `STRING`, and a value that does
  not convert to it adds nothing (every exception is caught).

Java probes over 1.90.0's `LuceneDocumentMaker` gave the field kinds,
options, boosts and values `tests/lucene_documents/synchronous.rs` asserts
(their order there is the segment store's property and child order, where
the probe's memory nodes order differently, and a memory property's
`size` is its UTF-16 length).

Also built since (plan 0012):

* **`useInSimilarity`.** `FulltextDocumentMaker` takes a binary
  `useInSimilarity` property before every other branch: with
  `indexSimilarityBinaries` (true when absent, else whether its values name
  the definition's `type`) it stores `sim:<name>` — the blob's big-endian
  doubles in `Double.toString`, joined by spaces — and, with
  `similarityRerank` (default true), `simbin:<name>` of the bytes; an array
  throws inside the branch's `catch` and adds nothing. A string value
  reaches `indexSimilarityStrings` in the per-value loop under
  `nodeScopeIndex`, after `:fulltext`: `sim:<name>` of the value and
  `simbin:<name>` of `Double.parseDouble` over its comma-split parts, which
  a part that does not parse drops alone. `IndexWriterUtils` analyzes
  every rule's `sim:` fields with `LSHAnalyzer`, uncapped
  (`lucene-oak-analysis.md`). A 1.90.0 `LuceneDocumentMaker` probe gave the
  fields `tests/lucene_documents/synchronous.rs` asserts.
* **The `Lucene46` codec**, for a definition that is not fulltext-enabled
  or names it, and **`compressingCodec`** (Deflate stored-field chunks of
  1 KiB, `zlib-deflate.md`), for one that names it
  (`lucene-4-7-codec.md` §3.4). A read-only 4.x codec fails the commit
  with Lucene's `UnsupportedOperationException` once a document reaches
  the writer, and a name nothing registers with `Codec.forName`'s
  `IllegalArgumentException`: no codec is a refusal.

*Correction (plan 0012) — binary text and analyzers.* Both are now built,
and `R-sync-lucene` and `R-tika-parser` are withdrawn. A binary's text is
`FulltextBinaryTextExtractor.newBinary` reproduced
(`documents/extraction.rs`): `getString(jcr:mimeType)`, the `tika`
child's `mimeTypes` mapping and `isSupportedMediaType`, one `Metadata`
per property (raw `Content-Type`, `Content-Encoding` for `jcr:data`
alone) reused across its values, `ExtractedTextCache` (pre-extracted
text in reindex mode, then Guava's 20 MB, 4-segment LRU cache keyed by
the blob id — an inline segment blob has none and is parsed every time —
then the timeout map), `WriteOutContentHandler(maxExtractLength)` with
Oak's `determineMaxExtractLength`, `text/plain|csv|tsv` through
`tika_text` and every other type through `crate::tika`, and
`TextExtractionError` for every throwable. The cache is the session's,
empty at the batch's start: a booted Oak's cache may already hold a
data-store blob's text from before the batch, which froe cannot know;
its 300 s expiry is assumed not reached, as is the 60 s extraction
timeout — froe cannot tell how long the image's parse takes. A parse
whose outcome depends on the JVM is `R-tika-undecidable`, naming which;
a custom `tika/config.xml`, `R-tika-config`. The `analyzers` node builds the
default analyzer through the custom-analysis port
(`lucene-custom-analysis.md`), wrapped as Oak wraps it
(`PerFieldAnalyzerWrapper` for `:ancestors`, `LimitTokenCountAnalyzer`
at `maxFieldLength`); a node Oak fails to build fails the commit with
Oak's exception, an `IOException` mid-document as
`OakFulltext0003`. An `IllegalArgumentException` while the writer inverts
a document — a negative position increment, offsets going backwards on a
field indexing them, a position overflow, a stream's own, such as a
payload encoder's `NumberFormatException` — is Lucene 4.7.2's
`DocInverterPerField` check or the stream's throw: `DocumentsWriterPerThread`
keeps the document, marked deleted, with the postings and doc values of
what it had inverted, no norms for the unfinished field and an empty
stored-fields record, and `FulltextIndexEditor.addOrUpdate` logs it and
does not count it in `indexedNodes`. froe writes the same segment
(`lucene_writer_gap_tests.rs` compares the image's bytes). On an
incremental commit Lucene's `updateDocument` never applies that
document's delete term, so the path's earlier document stays live; froe's
incremental writer (below) replays exactly that. What
depends on the consumer JVM or deployment is `R-analysis-undecidable`,
and a hyphenation grammar's XML the parser port refuses is
`R-hyphenation-xml`.

*Correction (plan 0012) — a doc-value type change on an incremental
commit.* The writer reproduces Lucene's `cannot change DocValues type
from X to Y for field "f"`: a document whose field takes a second
doc-value type is kept deleted with the doc values of the fields before
it (`writer/dropped.rs`). Oak's `IndexWriter` checks the type against
`FieldInfos.FieldNumbers`, built at open from the `.fnm` of every segment
already in `:data`, so the type that wins is the first the index ever
recorded for the name. froe's incremental session seeds its
`GlobalFieldNumbers` the same way (each persisted segment's numbers and
doc-value types), so a later commit's document of another type throws
there as in Oak; the update's delete term is never buffered, so the
path's earlier document stays live, and `indexedNodes` leaves the failed
update out. `incremental/tests.rs` replays the image's `dvtype` script
(an update and a new node with a `NUMERIC` value for a field the index
holds as `SORTED`) byte for byte.

*Correction (plan 0012) — when the index and `:status` change.* Oak's
`FulltextIndexEditor` computes an indexing rule only for a path its filter
`INCLUDE`s, and deletes documents in `childNodeDeleted` for any path it
does not `EXCLUDE`; `closeWriter` writes `:status` only when a writer was
opened. froe rebuilt on any non-excluded change, a traversed ancestor
included, rewriting `:data` and `:status` where Oak leaves both alone; it
now rebuilds for an included change or a non-excluded removal only. Its
`:status` is `FulltextIndexEditorContext`'s: `configureUniqueId` keeps an
existing `uid` and otherwise draws one, `lastUpdated` is the commit's
time, and `reindexCompletionTimestamp` is written on a reindex alone —
an incremental commit keeps the one it found. Each is a generated value
(`:status/<name>` at the definition).

*Correction (plan 0012) — `indexedNodes` and when the writer opens.*
`indexedNodes` is `FulltextIndexEditor`'s per-commit counter, not the
index's size: `leave` counts a node when it is new or a property its rule
indexes changed (or a descendant an aggregate reaches changed), and
`makeDocument` returns a document — on an update, only one whose fields
went dirty, after `indexIfSinglePropertyRemoved`. froe counts exactly
that (`index_maintenance::indexed_nodes`, walking the aggregates as the
hybrid maintenance does and asking the document maker the same
question), and writes it in place of the rebuilt index's document count.
A commit that makes no document and removes nothing opens no writer in
Oak, so `:data` and `:status` are left alone; froe now leaves them alone
too. (froe then rebuilt the whole index where it wrote at all; the next
correction replaces that with Oak's incremental writer.)

*Correction (plan 0012) — the incremental writer.* Outside a rebuild, froe
now replays the editor's calls on `DefaultIndexWriter` over the index
`:data` holds, as Lucene 4.7's `IndexWriter` (oak-lucene 1.90.0's inlined
copy, `IndexWriterUtils.getIndexWriterConfig`) runs them in one session
(`index::lucene::incremental`, driven by
`index_maintenance::fulltext_incremental`):

* **The calls, in the editor's order.** `leave` calls `updateDocument`
  (`:path` term) for a node whose `makeDocument` returns a document
  (`DocumentMaker::make_for_editor`, Oak's order with the update check);
  `childNodeDeleted` calls `deleteDocuments` with the `:path` term and a
  `PrefixQuery` on `path/` for a removed subtree's root whose parent still
  has an editor and whose path the filter does not exclude. Sibling order
  is the segment store's map order (the diff's), a node's deletes before
  its children's events and its own `leave`. Every path — the maker's,
  the `:path` term, the prefix — is relative to the definition's owner
  (§4.1): a definition at `/content/scope/oak:index/x` updates `/a` for an
  edit of `/content/scope/a`, matching the reindex, which walks from the
  owner. Under a definition with a `valueRegex`, a document that is
  `:path` alone is not written: `DefaultIndexWriter.updateDocument` calls
  `deleteDocuments(:path term)` instead, still counted into `indexedNodes`
  and still setting `indexUpdated`; the reindex's `addDocument` skips such
  a document the same way (`lucene-oak-documents.md` §7.1).
* **The session.** The writer opens lazily (no call, no write). Documents
  go to one `DocumentsWriterPerThread` flushed at close into the next
  segment `_<counter>` (compound, `source=flush` diagnostics). A delete
  issued after the segment's first document is its private packet,
  applied to the documents numbered before it; global deletes apply to
  older segments, read through their `:path` postings and `.del` files,
  and are written as `_<seg>_<delGen+1>.del`; a segment left with no live
  document is dropped. A document whose inversion throws (a doc-value
  type change included) is numbered, kept deleted, and its delete term is
  never buffered, so the path's earlier document stays live.
* **Merges.** `maybeMerge` after the flush runs the definition's
  `mergePolicy`: `tiered` (default; floor 2 MB, 10 per tier, at most 10 at
  once, 5 GB, `reclaimDeletesWeight` 2), `logbyte`, `logdoc`, `no`. Each
  merge takes the next segment name, writes the live documents of its
  segments in the policy's order (size descending, name), compound when
  the merged size is at most 10% of the index (`noCFSRatio`), with
  `source=merge` diagnostics, and takes the place of its first segment.
  `mitigated` (`CommitMitigatingTieredMergePolicy`, a fresh instance
  per writer) is `TieredMergePolicy`'s selection with
  `reclaimDeletesWeight` 1.5, which returns no merge while the index has
  fewer than 20 segments and the documents per second (since the policy
  was built) exceed 1 000 or the eligible megabytes per second exceed 5 —
  both measured on the wall clock. froe writes the selection's outcome
  when it finds no merge or there are 20 segments or more, and refuses
  the rest (`R-merge-mitigated`): the image, given one script, merged at
  the tenth close when each commit took three seconds and did not when it
  ran at once (`tests/fixtures/lucene-incremental/mitigated`). The
  `oak.lucene.cmmp` system property, which makes every definition
  `mitigated`, is the deployment's.
* **The commit.** The version counts each `changed()` Lucene makes (new
  segment name, flush, applied deletes, dropped segments, each merge); a
  session whose version did not move writes no commit. Otherwise
  `segments_<gen+1>` and `segments.gen` are written, and the files no
  commit references are deleted as `IndexFileDeleter` deletes them.
  `:status` is written only when `indexUpdated` holds (an
  `updateDocument` that returned, or a new generation): `lastUpdated`,
  `indexedNodes` (less the updates that threw); `uid` and
  `reindexCompletionTimestamp` stay as the reindex wrote them.

`incremental/tests.rs` replays scripts run through the image's Lucene
(`tests/fixtures/lucene-incremental`, `IncProbe.java`): every close's
file names and lengths match, and `segments_N`, `segments.gen`, `.si`
and `.del` files are byte-identical, across updates, deletes, dropped
segments, and two tiered merges, one written compound and one not; a
loose segment's postings, norms and stored files are byte-identical too.
Postings are written in field-**name** order, as `FreqProxTermsWriter` and
`SegmentMerger` write them, even where the global field numbers are not in
name order (found by the `content_edit` interop phase, pinned by the
`fieldorder` script). A compound segment's `.cfs` data and `.cfe` table
list its files in `SegmentInfo.files()` order — the `HashSet<String>`
Lucene builds from the files the segment's writers created, in creation
order (flush: stored fields, doc values, postings, norms, field infos;
merge: stored fields, postings, doc values, norms, field infos), sized as
the image's JDK 21 sizes `new HashSet<>(c)` — `HashMap.newHashMap(max(n,
12))`, sixteen buckets up to twelve files, where JDK 8's `n / .75 + 1`
made thirty-two at twelve (found by the `ram/flushes` script, whose
segments carry `.pay`) — so `.cfs` and `.cfe` are byte-identical too. Each
descriptor's `timestamp` diagnostic (`System.currentTimeMillis()` when
`setDiagnostics` runs) is the batch's instant, a generated `time` listed
as `:data/timestamp` — the flush's, then each merge's that writes a
segment — so `--now` or a `--generated` replay writes the descriptor byte
for byte; the suggester's is `:suggest-data/timestamp`. Each file a commit
adds gets `OakDirectory`'s `uniqueKey` — 16 bytes from its `SecureRandom`,
a generated `unique-key` listed as `<directory>/<file>/uniqueKey` — and the
`jcr:lastModified` its flush stamps from `System.currentTimeMillis()`
(`OakStreamingIndexFile`, `OakBufferedIndexFile`): the batch's clock, a
generated `time` in epoch milliseconds listed as
`<directory>/<file>/jcr:lastModified`. The node of a file a commit leaves
untouched is kept as it was. What stays the
deployment's: the diagnostics' `os`, `os.arch`, `os.version`,
`java.vendor` and `java.version` are the image's.

*The RAM-buffer flush.* Within one session Lucene flushes the
`DocumentsWriterPerThread` once its `bytesUsed`, its pending deletes, the
delete queue's global buffer and the frozen packets the
`BufferedUpdatesStream` holds reach `ramBufferSizeMB` — 16, fixed:
`LuceneIndexEditorProvider` builds `new LuceneIndexWriterConfig()`, whose
default neither the definition nor an OSGi setting changes
(`maxBufferedDeleteTerms`, from `oak.index.lucene.maxBufferedDeleteTerms`,
is unset). froe counts what Lucene 4.7 counts, document by document
(`index::lucene::writer::ram` for the per-thread writer,
`index::lucene::incremental::ram_flush` for the deletes): the term byte
pool and int pool in 32 KiB blocks, each field's `BytesRefHash` table and
posting arrays (sized by its first value's index options, every flag on
for a field first met unindexed), each token's slice writes (doc codes,
frequencies, positions, payloads, offsets), the norms' and doc values'
`AppendingDeltaPackedLongBuffer`/`AppendingPackedLongBuffer` pages,
`FixedBitSet`s and sorted dictionaries, a dropped document's
`BYTES_PER_DEL_DOCID`, and the deletes — `BYTES_PER_DEL_TERM` per new
term, `BYTES_PER_DEL_QUERY` per new query, the first document's own term
left out of its writer's slice, the frozen packets sized as
`PrefixCodedTerms` (1 KiB `RAMFile` buffers) plus the frozen packet's own
`BYTES_PER_DEL_QUERY`. The buffer is checked after each document that
reached `finishDocument`; at or past it the writer flushes that segment
(a new name, a descriptor with its own clock reading, its term deletes
applied, its prefix deletes kept as its private packet), and a later
segment's deletes reach every document of an older one, as the global
packets do. Lucene's constants come from `RamUsageEstimator`, which sizes
an object reference by the consumer JVM: 4 bytes with compressed oops
(the image's default; a delete term costs 160 bytes, a query 76), 8
without (`-XX:-UseCompressedOops`, or a heap past 32 GiB: 196 and 96).
froe evaluates every decision under both and reproduces it where they
agree; where they part — the flush, or the apply-all of the deletes
(past the buffer on a delete, or the frozen packets past half of it after
a flush), falls on one call under one size and not under the other —
the commit is refused (`R-lucene-ram-flush`). Many small documents
usually part (each `updateDocument` costs 72 bytes more under 8-byte
references); few large ones agree. A flush before `close` after which
the merge policy finds a merge starts it on `ConcurrentMergeScheduler`'s
thread while Oak's goes on, and what the commit holds then depends on
which thread gets ahead (the merged segment's name against the next
flush's, the deletes `_mergeInit` applies and the packets it prunes —
which the next flush weighs). froe writes the merge thread running ahead
(the "merge thread's schedule" below): `_mergeInit` applies the buffered
deletes to the merge's segments, sets their buffered-deletes generation
and prunes every packet all segments have seen
(`BufferedUpdatesStream.prune`, modelled packet by packet with their
generations), the merge commits, every merge its completion finds runs,
and only then does Oak's thread go on; later deletes reach the merged
segment whole. `ram/ahead` pins it: nine one-document sessions, then a
session that flushes a tenth segment at call 38 and merges the ten. The
image wrote it with Oak's thread waiting for the merge thread after each
`merge` call (`IncProbe`'s `scheduler cmssync`) and identically with
`SerialMergeScheduler`; froe matches its files (`_a` merged, loose, its
later deletes in `_a_1.del`; `_b`, `_c`; `segments_a` at version 28) and
its delete bytes after every call (zero at call 39, the packets pruned).
The plain scheduler's run of the same script wrote the other order (the
merged segment `_b`, after the flushed `_a`; 1 088 delete bytes left at
call 39): both are Oak's. `ram_tests.rs` replays `IncProbe`'s `trace` — the flush control's
`activeBytes`, `getDeleteBytesUsed` and flush count after every call,
under both JVM settings — for 48 000 mixed updates (`ram/mixed`: every
field kind, offsets, frequencies-only postings, payloads, sorted sets, a
throwing document, deletes; the sizes flush at calls 18917 and 17452, and
a whole session refuses at 17452) and for two sessions of large
documents that flush at the same calls under both (`ram/flushes`, whose
files are then compared as above, `.cfs` by length). The apply-all is
pinned twice: fifteen thousand thousand-character subtree deletes pass
16 MiB at call 13467 with compressed oops and 12888 without
(`ram/applyall`, traced; a whole session refuses at 12888), and
1.2-million-character deletes pass it at the same call under both
(`ram/applied`): every buffered delete is applied there and the older
segment's deletions written at once (each apply advances its `.del`
generation; the commit holds `_0_3.del`; an
`applyDeletesAndPurge` counts in `flushCount` too), the next document
flushes on its own slice's deletes, and a later flush finds the frozen
packets past 8 MiB and applies them all again — files as Lucene writes
them. `ram/binary` traces 3 000 updates with binary doc values
(`BinaryDocValuesWriter`: `PagedBytes` in 32 KiB blocks, an
`AppendingDeltaPackedLongBuffer` of lengths, the documents-with-field
bits), the type the suggester's `text` field and `simbin:` use.

*The reindex's writer.* A rebuild in the commit (§2.5) runs the same
session: `removeIndexState` left `:data` empty, and `DefaultIndexWriter`
with `reindex` set calls `addDocument` — no delete term, so `onInsert`
alone and never an apply-all from a document — for each document the
traversal makes, under the same `LuceneIndexWriterConfig`. froe feeds
plan 0010's walk into that session document by document
(`index_maintenance::fulltext_reindex`): a segment flushed each time the
buffer fills, Lucene's descriptors with their clock readings drawn as
`:data/timestamp` values, the merge policy's merges at `close`, and the
refusal above — `R-lucene-ram-flush` where the two reference sizes
flush at different documents — and, where a merge is found after a flush
before `close` (ten flushed segments under the tiered policy), the merge
thread running ahead as above. `ram/reindex` pins it: 120 `addDocument` calls of some 350 KiB
of text flush after documents 38, 76 and 114 under both sizes, and froe
writes the four segments and the commit as the image does. (Before, the
rebuild wrote plan 0010's single segment with froe's own diagnostics.)

*Plan 0010's offline reindex (`froe index reindex`).* Oak's own reindex —
the async lane's, or `oak-run`'s through `LuceneIndexEditorProvider` —
uses the same 16 MiB `LuceneIndexWriterConfig` and so flushes mid-run as
above; froe's offline reindex writes one segment, as plan 0010 decided:
its standard is enumeration equality, and segment layout is not compared
(`docs/plans/0010-lucene-offline-reindex/ARCHITECTURE.md`). Matching the
layout there would mean refusing every reindex past ten flushes — about
160 MiB of writer RAM — whose mid-run merge Oak's concurrent merge thread
runs beside the indexing thread, i.e. nearly every reindex the offline
path exists for; the layout difference stays plan 0010's accepted one.

*Correction (plan 0012) — `useInSuggest` on this path.* A definition with
a property (named or a pattern) that has `useInSuggest` has its suggester
kept at commit as `DefaultIndexWriter.close(now)` keeps it (oak-lucene
1.90.0, `SuggestHelper`), reproduced rather than refused
(`index::lucene::incremental::suggester`, driven by
`index_maintenance::suggest_maintenance`):

* **When.** `shouldUpdateSuggestions(now)`: always when `:suggest-data` has
  no `lastUpdated` — a reindex, whose `removeIndexState` took it away,
  always builds; otherwise when `now` is after `lastUpdated` plus
  `suggestUpdateFrequencyMinutes` (`suggestion/` when present, else the
  definition, default 10) and either the writer opened this commit or
  `:status/lastUpdated` is after the suggester's (or absent). A due update
  opens the writer if the editor did not. `now` is the commit's time, the
  generated value `:suggest-data/lastUpdated`; `:status/lastUpdated` takes
  the same instant. A `lastUpdated` an earlier commit of the same batch
  wrote counts as a millisecond or more before `now` even when the batch's
  draws read one instant (froe's single batch clock, or a replay pinning
  Oak's last reading): Oak's clock moves between the commits of a batch,
  so with `suggestUpdateFrequencyMinutes` 0 each commit rebuilds
  (`LI-large-segment`).
* **The reader.** `updateSuggester` opens `DirectoryReader.open(writer,
  false)`: the session flushes, `maybeMerge` chooses merges **before** the
  session's deletes are applied, and each merge's `_mergeInit` applies
  them to its own segments and drops a segment they empty; `close` applies
  the rest. The dictionary is the reader's distinct `:suggest` terms
  (deleted documents' terms included, weight 1); none at all leaves the
  directory untouched.
* **The build.** `AnalyzingInfixSuggester(LUCENE_47, …, minPrefixChars 3)`
  writes one document per term into a fresh in-memory index — `text`
  (docs only, no norms, and a `BINARY` doc value of the term), `textgrams`
  (edge n-grams of 1 to 3 code points), `weight` (`NUMERIC` 1), analyzed by
  the definition's analyzer — and `addIndexes` copies it into
  `:suggest-data` in `CREATE` mode: segment `_<previous counter>`,
  Lucene46 codec, not compound, `source=addIndexes(IndexReader...)`, the
  version three past the previous commit's, the previous build's files
  deleted. An analyzer's `RuntimeException` aborts the build before the
  directory changes but still records `lastUpdated`; a checked exception
  records nothing. `:suggest-data/lastUpdated` is written (and counts as
  `indexUpdated`) after a build.

* **The merge scheduler.** `IndexWriterUtils.getIndexWriterConfig` gives
  the writer a `SerialMergeScheduler` when the directory is remote
  (`DefaultDirectoryFactory` without an `IndexCopier`) and otherwise a
  `ConcurrentMergeScheduler` with `setMaxMergesAndThreads(1, 1)`
  (`oak.indexer.writerMaxMerges`/`writerMaxThreads`); Sling's
  `LuceneIndexProviderService` enables copy-on-write by default, so the
  synchronous writer merges on one thread of its own. Without a
  near-real-time reader the session's deletes are applied before
  `maybeMerge` and `close` waits for the merges: the result is the serial
  one. With the reader, a chosen merge starts while the committing thread
  builds the suggester and closes. `getReader` stalls until the merge
  thread has taken the last pending merge, so every merge but the last —
  and the further merges each one's commit finds
  (`updatePendingMerges(MERGE_FINISHED)`, which runs while `closing` is
  still false) — runs before `close` can interfere; froe replays that
  cascade, with the merging segments left out of the policy's view as
  `TieredMergePolicy` and `LogMergePolicy` leave them and the reader's
  unwritten deletes not yet in `sizeInBytes`. The last merge races
  `close`, and `Race.java` (`tests/fixtures/lucene-incremental/race`, a
  merge scheduler slowed to force each order in the image) shows where the
  bytes differ — `_mergeInit` empties a merge segment (merged rather than
  dropped: `version` 33 against 31, `mergeFactor` 9 against 10), the
  deletes reach both the merge's segments and others (`version` 31 against
  30), the compound decision differs over the two views, or a further
  merge follows (run only when the last merge committed before `close`
  set `closing`); deletes that reach only the merge's segments
  (`pairmerge`) or only the rest (`mergeonly`) leave both orders
  identical. froe writes one interleaving, **the merge thread's schedule**
  (`index::lucene::incremental::merge`): the merge thread runs ahead —
  the last merge, and every merge its completion finds, commits before
  Oak's thread reaches `close` — the `delay=0` order, and exactly what
  `SerialMergeScheduler` (the probes below) writes.

`incremental/suggester/tests.rs` replays scripts run through Oak's own
`DefaultIndexWriterFactory` in the image (`SugProbe.java`, a serial
scheduler; `open … <policy>` sets the session's `mergePolicy`): `:data`
as above and every `:suggest-data` file byte for byte, across a first
build, rebuilds over a previous build, a reindex, a merge the reader chose
before the deletes, a segment the merge's deletes emptied, a merge whose
ten segments the deletes all emptied (`s4`: dropped at `_mergeInit`, it
writes nothing but takes a segment name), and two merges one reader chose
(`s5`), deletes reaching the merge's segments and the rest (`s6`, the
merge thread's order: two checkpoints) or only the rest (`s7`), and a
merge the last one's completion finds (`s8`: nineteen one-document
segments, a merge of ten, then the merged segment and the other nine —
`_j`, then `_k`, the cascade the merge thread runs ahead of `close`).
Being serial, the probes write the schedule froe writes.

The session's settings read as Oak reads them. `mergePolicy` is
`ConfigUtil.getOptionalValue(definition, "mergePolicy", null)` — any
single value as its string, a multi-valued one failing with Oak's
`IllegalStateException` — matched with `String.equalsIgnoreCase` (per
UTF-16 unit, upper then lower case: `Mıtigated` is `mitigated`) in Oak's
order: `no`, `mitigated`, `logbyte`, `logdoc`, anything else tiered.
`suggestUpdateFrequencyMinutes` is `Math.toIntExact(getValue(LONG))`: a
string converts, a double truncates, past `int` it fails with
`ArithmeticException` "integer overflow". The suggester's
`EdgeNGramTokenFilter` gives an empty token no gram and carries its
position increment on to the next gram, as Lucene 4.7.2's does.

*Correction (plan 0012) — a definition without `indexRules` on this path.*
Reproduced rather than refused, from `oak-search` 1.90.0:

* **The rules.** `IndexDefinition`'s constructor reads a state without
  `indexRules` through `createIndexRules`, which froe ports in
  `index::lucene::documents::old_format`: `declaringNodeTypes` (default
  `nt:base`), `includePropertyNames`, `excludePropertyNames` (lower-cased),
  `orderedProps`, `fulltextEnabled` and `oak.experimental.storage`, each list
  read as `Set.copyOf(SetUtils.toSet(…))`; the names gathered in a `HashSet`
  (includes, excludes, ordered, then every leaf child of `properties` not
  already named), the catch-all `^[^\/]*$` appended for a fulltext
  definition without includes; a relative name and the catch-all named
  `prop<i>`; the flags per kind; every property of `properties/<name>` (each
  element of a relative name walked) copied over them; `includePropertyTypes`
  copied or `all`; `inherited = false` below `nt:base`; every node
  `nt:unstructured`, `:childOrder` on `indexRules` and `properties`. The
  `HashSet` and `Set.copyOf` orders are JDK 21's (`java_hash`,
  `java_hash::immutable_set`); `Set.copyOf` is salted per JVM, and froe
  emulates the salt `SALT32L = 0`, one of the orders Oak produces, which a
  probe confirmed for random salts against the JDK's own model.
* **The rewrite.** The `FulltextIndexEditorContext` constructor calls
  `updateDefinition` on the definition's builder when the definition it
  built (from the effective state, §6.5 item 4) is of the old format; that
  writes only when the builder's **base** state has no `indexRules` either:
  `indexRules` (`createIndexRules` of the base), `:version` =
  `determineIndexFormatVersion(base)` (`LONG`), `declaringNodeTypes`,
  `includePropertyNames`, `excludePropertyNames`, `orderedProps`,
  `fulltextEnabled` and the `properties` child removed. A probe running
  1.90.0's `updateDefinition` over four definitions (property, fulltext with
  excludes and copied settings, relative names with storage off and a
  definition-level `includePropertyTypes`, clashing node names) gives the
  listings `old_format_tests.rs` asserts.
* **The rebuild.** `indexDefnRewritten` makes `ReindexOperations.apply(true)`
  clone `definitionBuilder.getNodeState()` — the rewrite, the S6 `seed` and
  `IndexUpdate`'s `reindex = false` / `reindexCount` included — into
  `:index-definition`, and build the rebuild's definition from that state.
  An incremental commit keeps S6's clone of the base state, still in the old
  format, and the next commit's editor reads it with the rules synthesized
  in memory again (`updateDefinition` is then a no-op).
* **S6 corrections found on the way.** `createIndexDefinition` writes before
  it builds, so a definition the build skips (`IllegalStateException`) still
  gets its `seed` and clone; the seed is `getLongPropertyOrNull` (a
  converting single value); `refresh` is `NodeBuilder.getBoolean`, strict
  `BOOLEAN`; and with a clone present and no refresh the definition's seed is
  written into the clone when the clone's is missing or differs. froe had
  cloned only for built definitions, read `refresh` converting and never
  synchronized the seed; all four now follow Oak.
* **`includePropertyTypes = all`.** `getSupportedTypes` returns
  `TYPES_ALLOW_ALL` for a list naming `all`, and `0` (no type) for a present
  empty list; froe's rules had read `all` as an unknown type, indexing
  nothing. Corrected for the rule's list and a property's
  `oak.experimental.includePropertyTypes`.

---

## 7. Composite-mount storage children (`:oak:mount-*`) on a non-composite store

With the default mount information provider, `Multiplexers.getStrategies`
(`oak-core` `plugins/index/property/Multiplexers.java`) returns the single
`:index` strategy without looking at the definition's children; the reference
editor, the uniqueness count (`getFirstDuplicate`) and the counter
(`getBuilder(defaultMount)` → `:index`) likewise touch only the default node;
`MultiplexingIndexWriter` opens only `:data` (and `:suggest-data`).
Consequently a definition carrying `:oak:<mount>-index`, `:oak:<mount>-data` or
similar children:

* incrementally — **those children are never read or written**; maintenance is
  exactly as without them;
* on a rebuild — `removeIndexState` **removes** them (hidden, not flagged
  `retainNodeInReindex`);
* they count as hidden children for `hasAnyHiddenNodes`, so a definition that
  is new by name but carries one (moved in) is not rebuilt.

**Reproduce** — this replaces R-mount. (On a composite store the strategies
differ; froe does not write composite stores.) No JCR call can create these
children, so only unit tests and stores written elsewhere exercise this.

---

## 8. What Oak cannot commit

Each is a commit Oak 1.90.0 rejects in the pinned image; froe refuses the batch
before the head moves, naming the exception. "Every commit" means every commit
whose diff enters the owner — for a root-owned definition, literally every
commit, so the repository cannot be written through JCR at all until the
definition is fixed by a means that bypasses the hook (froe is not one: it must
refuse too).

| # | Condition (selected definition, owner entered) | Oak's failure |
| --- | --- | --- |
| F-1 | a definition without `async` whose `reindex` is multi-valued (read after the mode gate), or (rebuild branch) whose `reindexCount` is multi-valued or not convertible to `LONG` | `IllegalStateException` ("Type must be an array type" — `SegmentPropertyState.getValue`) or `NumberFormatException`, unchecked, out of `shouldReindex` / `incrementReIndexCount` |
| F-2 | `corrupt` multi-valued or a `STRING` not parseable as ISO 8601, when skipped (S5) or cleared (§2.5) | `IllegalStateException` / `IllegalArgumentException("Not a date string: …")` (`oak-store-spi` `plugins/value/Conversions`) |
| F-3 | an editor is returned, no rebuild, and `async` holds no lane name (only `nrt`/`sync`) or two lane names | `IllegalArgumentException("No valid async name found for index [<path>], definition <state>" / "Multiple async names found for index [<path>], definition <state>")` from `IndexUtils.getAsyncLaneName` at S9 (ID §2.1). *Plan 0012:* `<state>` is `AbstractNodeState.toString` of the stored definition: `{ `, its properties in the template's order as `name = value` (`[a, b]` for an array, `Double.toString`, `BigDecimal.toString`, `{n bytes}` for a binary, `[n binaries]` for binaries), then its children in the map's order — `name = { ... }` for one with children, `name : { … }` for a leaf — at most `oak.children.cap` (100, its default) of them before `...`, separated by `, `, then ` }` (the pinned image, `F5Probe`; interop case `L18c`) |
| F-4 | a `property` definition rebuilt with a key reached twice, or incrementally a touched key left with two `entry` values | `OakConstraint0030` (CE §4.3, §2.5) |
| F-5 | removal of a node still strongly referenced per a consulted reference definition | `OakIntegrity0001` (CE §5.2, §4.2) |
| F-6 | 1.90.0: a `property` definition without `propertyNames` | `NullPointerException` from the `PropertyIndexEditor` constructor (S6, not caught) — R-no-property-names, now classified as an Oak failure |
| F-7 | `valuePattern` (property definition, or any Lucene property definition of an NRT definition) not a valid Java regex | `PatternSyntaxException` from `ValuePattern` at S6, not caught (the regex dialect is the separate regex specification's subject; that document decides validity) |
| F-8 | an `nrt`/`sync` Lucene definition at an owner entered with `before = MISSING_NODE` (inside an added, moved or copied subtree) | `ReadyOnlyBuilderException: This builder is read-only.` (`ReadOnlyBuilder.unsupported()`, `oak-store-spi`; Oak's spelling, a subclass of `UnsupportedOperationException`) from `ReindexOperations.apply` via `FulltextIndexEditor.enter` |
| F-9 | an `nrt`/`sync` Lucene definition whose effective (§6.5 item 4) state has no `indexRules` (old format) and whose own state has none either | `ReadyOnlyBuilderException: This builder is read-only.` from `IndexDefinition.updateDefinition` on the `ReadOnlyBuilder` in the `FulltextIndexEditorContext` constructor (*plan 0012:* `updateDefinition` reads the builder's base state — the definition's own — and writes nothing when that has `indexRules`; an old-format `:index-definition` under such a definition is read with the rules `createIndexRules` synthesizes) |
| F-10 | hybrid unique validation finds two valid paths | `OakConstraint0030` (§6.5.3) |
| F-11 | hybrid: a mirror property node without `head`; or a recorded unique key whose node has no `entry` at validation (e.g. a key inserted by one node and removed, in a later diff position, by another node whose value had never been indexed) | `NullPointerException` |
| F-12 | an `IllegalArgumentException` or other unchecked exception building an NRT Lucene definition (`LuceneIndexDefinition…build()`, e.g. a malformed property definition), or from `getIndexEditor` of any provider other than an `IllegalStateException` | the exception, unchecked |
| F-13 | a selected `lucene` definition (synchronous or hybrid) one of whose settings `ConfigUtil.getOptionalValue` or a direct `getValue` cannot convert while `getIndexEditor` builds `LuceneIndexDefinition` — a non-numeric text where a number is read, an `int` setting past `int`, a `compatVersion`/`:version` other than 1 or 2, a property definition's `type` that is not one `STRING` (`lucene-oak-documents.md` §1.3) | `NumberFormatException`, `ArithmeticException("integer overflow")`, `IllegalArgumentException("Unknown version : N")` or `NullPointerException`, unchecked |

An unchecked exception propagates out of `CommitHook.processCommit` through
`SegmentNodeStore.merge` (`LockBasedScheduler.schedule` wraps only
`InterruptedException` and `SegmentOverflowException`) and `Session.save()`;
`revisions.setHead` is never reached.

Not failures, and therefore **not** to be refused: an `IllegalStateException`
inside `getIndexEditor` (definition skipped for the commit, S6) — including
every multi-valued Lucene setting `ConfigUtil` rejects and the
`PropertyDefinition.validate` / `IndexingRule.validateRuleDefinition`
checks, which froe had reported as F-12 failures (corrected: the
definition is skipped and keeps its `reindex` flag); a missing or
non-`STRING` `type`, or a wrong `jcr:primaryType` (S2, S3); `reindex` as a
`STRING` other than `"true"` (converts to `false`).

---

## 9. What froe must compute, refusal by refusal

| Current refusal | Replacement |
| --- | --- |
| R-reindex — `reindex` pending | rebuild per §2.5 (property, unique, reference, counter) with the definition rewrite and the disabler flag; `async-reindex` switch when `reindex-async`; for `nrt`/`sync` definitions: **no** sync action (§2.1); Lucene without `async`: Q1 |
| R-reindex — no provider | write `reindex = true` (§2.4); inert once set |
| R-disabler | §5.2, honouring §2.6 order |
| R-nested-definition | scoped maintenance and rebuild (§4) |
| R-index-content | §3; rebuilds for new definitions (whole owner subtree — at the root, the whole repository); §4.4 for moves |
| R-sync-counter | §6.3 incremental counter; rebuild via the counter builder; `seed` per Q2 |
| R-no-property-names | keep, reclassified as F-6 |
| R-hybrid | §6.5 `:property-index` maintenance; uniqueness per Q3 |
| R-mount | §7 |
| R-value-pattern | valid patterns: reproduce under the regex specification; invalid: F-7 |

New capabilities this needs, beyond plan 0011's current incremental path:

1. **An owner-scoped rebuild** of property, unique, reference and counter
   definitions: plan 0007's builders run over the owner's subtree of the
   post-earlier-hooks state, with owner-relative paths and path filters, the
   global node-type registry, and the uniqueness failure of §2.5.
2. **Owner-scoped incremental maintenance**: CE §4 parameterised by owner.
3. **The incremental counter** of §6.3.
4. **The definition rewrites**: `reindex`, `reindexCount`, hidden-child removal
   (retain flag read strictly), `corrupt` removal, `async = "async-reindex"`,
   `:disableIndexesOnNextCycle`, the disabler's writes (with Java `HashSet`
   order), the missing-provider flag.
5. **Lucene rule and aggregate evaluation** for hybrid definitions (from plan
   0010), over the stored definition, and the `:property-index` writes.
6. **The §8 predicates**, evaluated before the head moves.
7. A **rebuild cost report**: a new root-owned definition makes froe's commit
   traverse the whole repository, as Oak's does.

---

## 10. Interop cases

The `content_edit` phase (`crates/froe-cli/tests/interop/phase_content_edit.rs`)
applies one batch through the JSP probe (JCR calls, one `save()`, `Workspace.copy`
as its own commit) and through `froe apply` to copies of the same stopped store,
then compares digest lines naming the edited subtree. Two adjustments make it
cover lifecycle cases:

* **Names.** Put nested definitions under `/content/froe-edits/…/oak:index/…`
  (already inside the filter) and name root definitions `/oak:index/froe-edits-*`;
  widen the line filter's needle from `content/froe-edits` to `froe-edits`.
  Index on property names used nowhere else (`froeLifecycleMarker`, …) so a
  root-level rebuild's lines for content Sling wrote while booting carry no
  marker and do not appear. Entry lines `…/:index/<key>/content/froe-edits/…`
  match; key-node lines do not, which is fine (their only content is
  `:count_*`).
* **Volatile values** — compare presence and type, not value: `seed` when the
  batch does not set it, `jcr:created` under `:property-index`, `:count_*`
  (already removed). Lucene `:status`/`:data` stay out of scope with Q1.
* **Sling's own commits.** On the Oak side, background commits after the probe's
  save also run `IndexUpdate` on root-owned definitions. A case whose outcome
  differs between "the batch" and "the batch plus any later commit" (only the
  disabler, §5.2) must run a second batch on both sides and compare after it.

| # | Batch (both sides) | Expected (both sides) |
| --- | --- | --- |
| L1 | add `/oak:index/froe-edits-marker` (`property`, `propertyNames = [froeLifecycleMarker]` as `NAME[]`) and nodes under `/content/froe-edits` carrying the marker, some pre-existing | rebuild: `reindex = false`, `reindexCount = 1`, `:index` entries for every marked node |
| L2 | same definition nested at `/content/froe-edits/scope/oak:index/marker`, `includedPaths = ["/in"]`, marked nodes inside and outside `scope/in` | owner-relative entries for `scope/in/**` only |
| L3 | on L1's store: `reindex = true` plus a content change | full rebuild, `reindexCount = 2` |
| L4 | L1 with `unique = true` and two nodes sharing a value; then a variant without the duplicate | first: both fail `OakConstraint0030`, head unmoved; second: unique entries |
| L5 | on L1's store: change `propertyNames` to `[froeOtherMarker]`, change content carrying both markers | no rebuild; only new-name keys added for changed nodes; old entries kept |
| L6 | remove the root and the nested definition | storage gone; nothing else changes |
| L7 | remove then re-add `/oak:index/froe-edits-marker` in one save | no rebuild; empty `:index` plus this batch's changes; `reindexCount` as the batch sets it |
| L8 | rename `/oak:index/froe-edits-marker` → `froe-edits-renamed`; move `/content/froe-edits/scope` (L2) to `/content/froe-edits/scope2` | no rebuild of either; entries unchanged (owner-relative); `reindexCount` unchanged |
| L9 | `Workspace.copy` of `/content/froe-edits/scope` | the copy's definition rebuilt in the copy commit; `reindexCount` = source + 1 |
| L10 | add-node of a subtree containing a nested definition with `reindex = false` | rebuilt anyway, `reindex = false`, `reindexCount = 1` |
| L11 | add `/oak:index/froe-edits-unknown` with `type = froeNoSuchType` | `reindex = true` written; a second batch writes nothing more |
| L12 | add a property definition with `reindex = true`, `reindex-async = true` | `async = "async-reindex"`; no `:index`; flags unchanged |
| L13 | add `froe-edits-new` with `supersedes = ["/oak:index/froe-edits-marker"]`; second batch: any content edit | after batch 1: rebuilt, `:disableIndexesOnNextCycle = true`; after batch 2: `froe-edits-marker/type = "disabled"`, flag removed |
| L14 | nested `counter` definition with `seed` and `resolution = 1` set by the batch, then a second batch adding and removing nodes under the owner | identical `:index`/`:cnt` trees after each batch |
| L15 | nested sync `counter` subtree moved (after L14) | `:cnt` values doubled as §4.4 |
| L16 | nested reference definition; a reference inside the owner to a node; remove the target | the nested definition's entry; `OakIntegrity0001` both sides |
| L17 | Lucene definition with `async = ["async","nrt"]`, an `nt:unstructured` rule with property definitions `froeSync` (`propertyIndex`, `sync`) and `froeUnique` (`propertyIndex`, `unique`); then set those properties on nodes | `:property-index` with `retainNodeInReindex`, `froeSync/head = "1"`, bucket entries, `froeUnique/<key>/entry`; `jcr:created` present as `LONG` |
| L18 | L17's definition, a second node taking an existing `froeUnique` value | `OakConstraint0030` both sides |
| L18b | six more `froeUnique` holders (`other`, `b`, `Ab`, `BB`, `ab`, `Aa`), then one node holding all seven values | `OakConstraint0030` both sides, naming `[BB]` (§6.5.3, the `HashSetValuedHashMap` order) |
| L18c | L17's `async` set to `[nrt]` alone | F-3 both sides: `No valid async name found for index […], definition { …` |
| L19 | add-node of a subtree containing an `nrt` Lucene definition | `ReadyOnlyBuilderException` both sides (F-8; Oak wraps it in a `ConstraintViolationException`) |
| L20 | add a property definition with `async = ["nrt"]` | `IllegalArgumentException` both sides (F-3) |
| L21 | add a property definition without `propertyNames` | `NullPointerException` both sides (F-6) |
| L22 | set `corrupt` (a valid date) on L1's definition plus a marked node | the node not indexed, `corrupt` kept; then `reindex = true`: `corrupt` removed, rebuilt |

Cases needing a hidden child the probe cannot create (`:oak:mount-*` for §7,
a pending `:disableIndexesOnNextCycle` with no `supersedes` match) are unit
tests against stores froe writes directly.

---

## 11. Invariants

1. froe judges definitions at exactly the owners Oak's diff enters, in the
   §2.6 order, with the §2 procedure; selection, newness and hidden-child tests
   read `before` and `after` exactly as cited.
2. Every editor reads the post-earlier-hooks state; no editor sees another
   definition's or `IndexUpdate`'s writes.
3. Every path an owner-scoped editor writes is relative to the owner; the node-type
   registry and the disabler's paths are global.
4. A rebuild of a selected property, unique, reference or counter definition is
   byte-identical (counter draws aside) to Oak's in-commit rebuild over the
   same owner subtree; a duplicate unique key fails it.
5. Nothing hidden that Oak preserves is touched: incremental maintenance never
   removes `:oak:mount-*`, `:property-index` or any other hidden child; a rebuild
   removes exactly the hidden children without a strict `retainNodeInReindex = true`.
6. A batch that would make Oak throw (§8) is refused before the head moves.
7. Random and clock-derived values (`seed` when absent, `jcr:created` on hybrid
   unique entries, `:count_*`, Lucene `:status`) are values Oak could have
   written, never copies of an unrelated store's values.

---

## Questions for the user

1. **Persisted synchronous Lucene (a `lucene` definition with no `async`).**
   Oak writes a full Lucene commit into `:data` inside the JCR commit, both when
   the definition is created or reindexed and on every later commit that touches
   a document it covers (§6.6). Reproducing the later commits needs an
   incremental Lucene writer specification that does not exist. *Recommended
   default:* keep refusing, under a renamed **R-sync-lucene**, every batch in
   which such a definition would write (creation, reindex, §2.3 bookkeeping, or
   any §6.6 incremental trigger), and commission a separate incremental-writer
   specification only if real stores carry such definitions — neither the
   fixture nor Sling creates one.
2. **Values Oak draws or reads from the clock in the commit**: a counter
   definition's `seed` when absent, and `jcr:created` on hybrid unique entries.
   *Recommended default:* draw the seed from a cryptographic random source as
   the most significant 64 bits of a version-4 UUID (Oak's distribution), use
   froe's wall-clock epoch milliseconds once per definition per commit for
   `jcr:created`, and print both in `froe apply`'s report so an operator can see
   them.
3. **Hybrid uniqueness second store.** Exact validation (§6.5.3) needs a term
   lookup in the persisted Lucene index (block-tree terms, postings, live docs,
   the stored path field); froe's Lucene code is writer-side. *Recommended
   default:* implement that read-only lookup and reproduce; until it exists,
   refuse batches that insert a key into a hybrid unique property while the
   definition's `:data` holds any document. A repository scan is not an
   equivalent: Oak accepts duplicates its Lucene index has not seen yet.
4. **Whole-repository rebuilds inside `froe apply`.** A new root-owned
   definition, a pending `reindex = true` on one, or a copied definition makes
   the commit traverse the whole repository (or owner subtree), exactly as Oak
   does. *Recommended default:* reproduce it, show "rebuilds `<indexPath>` over
   `<owner>`" in the dry-run plan, and require no flag beyond the existing
   `--yes`.
