# Content edits: the commit-hook chain a JCR save runs, and what froe does about each hook

Behaviour-exact specification of what Oak does to a JCR `Session.save()` on a
segment-tar store under the Sling launcher the interoperability suite runs,
written so that plan 0011 implements its content edits against cited source,
not memory. For every hook in the chain it says what the hook does to a diff of
the shapes froe's edit model produces, and assigns one of three dispositions:

* **reproduce** — froe performs the same check or writes the same bytes for the
  changed nodes, and this document specifies that check or those bytes;
* **leave to the lane** — the effect lives only in asynchronous index state,
  which `AsyncIndexUpdate` derives later from the checkpoint→head difference,
  whoever wrote the head;
* **refuse by name** — froe cannot produce the hook's effect exactly, so a batch
  that would make the hook act is refused before the head moves, naming the
  hook and the path. The predicate that triggers each refusal is stated
  precisely.

A hook that provably does nothing for every shape froe can produce is called
**inert** and says why.

## Sources and revisions

Oak Java is cited as `<module>` and a path below
`src/main/java/org/apache/jackrabbit/oak/`, so `oak-core`
`plugins/index/IndexUpdate.java` is
`oak-core/src/main/java/org/apache/jackrabbit/oak/plugins/index/IndexUpdate.java`.
The revision read is the one [`README.md`](README.md) pins, Apache Jackrabbit
Oak commit `4984c4cf26a7ca58ae9ce12c63190b7f492bda78`.

The consumer build is Oak 1.90.0. Tag `jackrabbit-oak-1.90.0` (commit
`995c2628c9954e1b2232ac65616471111b336ce4`) was fetched and every file this
document cites was diffed against the pinned commit. Only four differ in
anything specified here; each difference is restated at the point of use and
**the 1.90.0 behaviour is the one specified**:

| File | Trunk (pinned) | 1.90.0 (specified) |
| --- | --- | --- |
| `oak-core` `plugins/index/IndexUpdate.java` | `collectIndexEditors` first applies `DiffIndex.applyDiffIndexChanges` when a `diff.index` child of type `disabled` exists, and skips `diff.index`/`diff.index.optimizer` children whose primary type is wrong without the usual warning | neither branch exists |
| `oak-core` `plugins/index/property/PropertyIndexEditor.java` | a definition with no `propertyNames` becomes a no-op sentinel when feature `FT_OAK-12125` is on | `names.count()` on the absent property throws `NullPointerException` (§3.6.4) |
| `oak-core` `plugins/name/NameValidator.java` | longer `checkPrefix` message | shorter message; rules identical |
| `oak-core` `plugins/version/VersionEditor.java` | messages carry the node path | messages without the path; rules identical |

The Sling side was read from the pinned image itself
(`docker.io/apache/sling@sha256:8722cd66…`, `crates/froe-cli/tests/interop/environment.rs`):

* the launcher is `bin/launch.sh oak_tar`, which runs the feature
  `artifacts/org/apache/sling/org.apache.sling.starter/14/org.apache.sling.starter-14-oak_tar.slingosgifeature`
  (bundles and OSGi configurations quoted below come from that file);
* the bundle that builds the repository is
  `org.apache.sling.jcr.oak.server` **1.4.4**, read at its tag
  `org.apache.sling.jcr.oak.server-1.4.4` (commit
  `989857c96eb4dc0831304e6c98962210e4db87db` of
  `apache/sling-org-apache-sling-jcr-oak-server`); the jar in the image was
  checked to contain the classes that source declares;
* which Oak components are active was read from the `OSGI-INF/*.xml`
  declarative-services descriptors inside the image's 1.90.0 jars.

Builds on (does not repeat):

* [`write-commit-path.md`](write-commit-path.md) — node builders, `merge`, the
  scheduler's compare-and-set.
* [`index-property-storage.md`](index-property-storage.md) — the property
  family's storage structures, key derivation, path filters, type predicates,
  the reference index and the approximate counter. Cited below as **IPS §n**.
* [`index-definitions.md`](index-definitions.md) — definition discovery, lanes,
  the reindex protocol, the disabler, hybrid Lucene definitions. Cited as
  **ID §n**.

---

## 1. The chain

### 1.1 From `Session.save()` to the hooks

1. `oak-jcr` `jcr/session/SessionImpl.save` calls `SessionDelegate.save(null)`.
2. `oak-jcr` `jcr/delegate/SessionDelegate.save(String)` calls the private
   `commit(root, path)`, which puts `Root.COMMIT_PATH` into the commit info
   **only** when the path is non-null and not `/`. For `Session.save()` it is
   absent, so `CommitInfo.getPath()` (`oak-store-spi`
   `spi/commit/CommitInfo.java`) answers `/`.
3. `oak-core` `core/MutableRoot.commit(Map)` calls
   `store.merge(builder, getCommitHook(), commitInfo)` and then
   `moveTracker.clear()`.
4. `oak-segment-tar` `segment/SegmentNodeStore.merge` wraps the hook in a
   `CompositeHook` with a `LoggingHook` only when one was configured (§3.11)
   and schedules a `scheduler/Commit`.
5. `scheduler/LockBasedScheduler.execute` runs `Commit.apply(head)`, which —
   when the session's base is still the head — calls
   `hook.processCommit(before, after, info)` once with the session's base root
   and its edited root, then `revisions.setHead(before, after)`.

Every hook therefore sees one `(before, after)` pair of `/root` states, and
each later hook sees the `after` the previous hooks produced
(`oak-store-spi` `spi/commit/CompositeHook`).

### 1.2 How the commit hook is composed

`MutableRoot.getCommitHook` builds, in this order:

1. `ResetCommitAttributeHook.INSTANCE` (`oak-store-spi`);
2. `hook` — the repository's composite hook (§1.3);
3. every security configuration's `getCommitHooks(workspace)` result **that is
   not a `PostValidationHook`** (and is not `EmptyHook.INSTANCE`);
4. one `EditorHook` over `CompositeEditorProvider.compose(validators)`, the
   concatenation of every security configuration's
   `getValidators(workspace, subject principals, moveTracker)`;
5. the `PostValidationHook`s collected in step 3.

Security configurations are visited in
`securityProvider.getConfigurations()` order (§1.5).

### 1.3 The repository hook under Sling

`OakSlingRepositoryManager.acquireRepository`
(`org.apache.sling.jcr.oak.server` 1.4.4, `internal/OakSlingRepositoryManager.java`)
builds:

```java
final Oak oak = new Oak(nodeStore).withAsyncIndexing("async", 5);
final Jcr jcr = new Jcr(oak, false)
    .with(new InitialContent())
    .with(new ExtraSlingContent())
    .with(JcrConflictHandler.createJcrConflictHandler())
    .with(new VersionHook())
    .with(whiteboard)
    .with(securityProvider)
    .with(editorProvider)          // WhiteboardEditorProvider
    .with(indexProvider)           // WhiteboardIndexProvider (query side only)
    .with(indexEditorProvider)     // WhiteboardIndexEditorProvider
    ...
```

`new Jcr(oak, false)` — the `false` matters: `oak-jcr` `jcr/Jcr.java`'s
constructor adds `OakDefaultComponents` only when `initialize` is true, so
**none of Oak's default editor or index-editor providers are added by name**;
they arrive through the two whiteboard trackers instead (§1.4).

`Jcr.setUpOak` hands the components to `Oak` in a fixed order — commit hooks,
then the conflict handler, then index editor providers, editors, editor
providers, the security provider. `Oak.with(CommitHook)` and
`Oak.with(ThreeWayConflictHandler)` both call `withEditorHook()` first, which
turns all editor providers collected so far into one `EditorHook` and appends
it (`oak-core` `Oak.java`). `Oak.createNewContentRepository` then

* adds each security configuration's conflict handlers (`with(tch)`, which
  flushes the pending editor providers into an `EditorHook` before them);
* calls `withEditorHook()` and appends a `RepoStateCheckHook`;
* runs the repository initializers;
* appends `new EditorHook(new IndexUpdateProvider(indexEditors, failOnMissingIndexProvider))`
  with the comment "add index hooks later to prevent the OakInitializer to do
  excessive indexing" — `failOnMissingIndexProvider` is `false`, Sling never
  calling `withFailOnMissingIndexProvider`;
* composes everything with `CompositeHook.compose(commitHooks)`.

`Oak`'s `conflictHandler` field starts `null`, so the JCR conflict handler
installs a `ConflictHook` (`Oak.with(ThreeWayConflictHandler)`); the security
configurations' handlers are later merely added to that composite.

The repository hook is therefore, in order:

1. `VersionHook` (`oak-core` `plugins/version/VersionHook.java`);
2. `ConflictHook` (`oak-core` `plugins/commit/ConflictHook.java`);
3. `EditorHook(CompositeEditorProvider([WhiteboardEditorProvider]))`;
4. `RepoStateCheckHook` (private class in `oak-core` `Oak.java`);
5. `EditorHook(IndexUpdateProvider(CompositeIndexEditorProvider([WhiteboardIndexEditorProvider]), false))`.

The OSGi `CommitHook` service `VersionHook` also declares
(`OSGI-INF/org.apache.jackrabbit.oak.plugins.version.VersionHook.xml`) is
**not** picked up a second time: neither Sling nor `Oak` tracks `CommitHook`
services (`Oak.java` tracks only `Descriptors`).

### 1.4 What the two whiteboards hold in the pinned image

`WhiteboardEditorProvider` (`oak-store-spi` `spi/commit/WhiteboardEditorProvider.java`)
and `WhiteboardIndexEditorProvider` (`oak-core`
`plugins/index/WhiteboardIndexEditorProvider.java`) compose, on every commit,
every service of their type currently registered. A scan of every jar in the
image for references to `EditorProvider`, `ValidatorProvider`, `CommitHook` and
`IndexEditorProvider` finds them only in Oak jars and in
`org.apache.sling.jcr.oak.server`; the Oak descriptors and programmatic
registrations give:

| Whiteboard | Service | Active under `oak_tar`? |
| --- | --- | --- |
| `EditorProvider` | `plugins/itemsave/ItemSaveValidatorProvider` | yes |
| | `plugins/name/NameValidatorProvider` | yes |
| | `plugins/name/NamespaceEditorProvider` | yes |
| | `plugins/nodetype/TypeEditorProvider` (no-argument constructor: `strict = true`) | yes |
| | `plugins/commit/ConflictValidatorProvider` | yes |
| | `plugins/observation/ChangeCollectorProvider` | yes (`enabled` defaults to `true`) |
| | `plugins/atomic/AtomicCounterEditorProvider` | yes |
| | `oak-store-composite` `composite/CrossMountReferenceValidatorProvider` | **no**: `configuration-policy="require"` and the feature supplies no configuration |
| | `oak-store-composite` `composite/PrivateStoreValidatorProvider` | **no**: `activate` registers the service only `if (mountInfoProvider.hasNonDefaultMounts())`, and no `MountInfoConfig` is configured |
| `IndexEditorProvider` | `plugins/index/property/PropertyIndexEditorProvider` (`property`) | yes |
| | `plugins/index/reference/ReferenceEditorProvider` (`reference`) | yes |
| | `plugins/index/counter/NodeCounterEditorProvider` (`counter`) | yes |
| | `plugins/index/property/OrderedPropertyIndexEditorProvider` (`ordered`; always returns `null`) | yes |
| | `oak-lucene` `plugins/index/lucene/LuceneIndexEditorProvider` (`lucene`), registered by `LuceneIndexProviderService.registerIndexEditor` | yes, with hybrid indexing **on**: `PROP_ENABLE_HYBRID_INDEXING_DEFAULT = true` and the feature does not configure the service, so `setIndexingQueue(documentQueue)` runs |

**Order inside a whiteboard is not fixed by source.**
`oak-core-spi` `osgi/OsgiWhiteboard.getServiceList` sorts the services in a
`TreeMap` keyed by `ServiceReference`, whose OSGi ordering is service ranking
and then service id — and none of these services declares a ranking, so the
order is the run-time registration order. This is harmless for froe because
every whiteboard editor either only validates, or writes only under a
predicate froe refuses (§3.4): no reproduced effect depends on the order.

### 1.5 The security configurations

`SecurityProviderRegistration.createSecurityProvider` (`oak-core`
`security/internal/SecurityProviderRegistration.java`) builds an
`InternalSecurityProvider` from the bound authentication, privilege, user,
authorization (a `CompositeAuthorizationConfiguration`), principal (a
`CompositePrincipalConfiguration`) and token (a `CompositeTokenConfiguration`)
configurations. Under `oak_tar` the feature's `requiredServicePids` add
`PrincipalBasedAuthorizationConfiguration` (bundle
`oak-authorization-principalbased`) to the authorization composite, and
`ExternalPrincipalConfiguration` (bundle `oak-auth-external`; immediate, no
required references, so always active) binds dynamically into the principal
composite. `oak-authorization-cug` is **not in the feature**, so there is no
CUG hook or validator.

`InternalSecurityProvider.getConfigurations` returns
`SetUtils.toSet(authentication, authorization, user, privilege, principal, token)`
— a `HashSet` (`oak-commons` `commons/collections/SetUtils.toSet(T...)`) —
**so the order in which configurations contribute hooks and validators is
unspecified.** Within a composite, `CompositeConfiguration.getCommitHooks` and
`getValidators` concatenate in configuration order (`oak-security-spi`
`spi/security/CompositeConfiguration.java`). Again harmless: every security
hook froe could trigger is refused (§3.7–3.8), and validators only fail.

| Configuration | `getCommitHooks` | `getValidators` |
| --- | --- | --- |
| `security/authentication/AuthenticationConfigurationImpl` | none | none |
| `security/privilege/PrivilegeConfigurationImpl` | `JcrAllCommitHook` (a `PostValidationHook`) | `PrivilegeValidatorProvider` |
| `security/user/UserConfigurationImpl` | none | `UserValidatorProvider`, `CacheValidatorProvider` |
| `security/authorization/AuthorizationConfigurationImpl` | `VersionablePathHook`, `PermissionHook` (a `PostValidationHook`) | `PermissionStoreValidatorProvider`, `PermissionValidatorProvider`, `AccessControlValidatorProvider` |
| `PrincipalBasedAuthorizationConfiguration` | none (`emptyList()`) | `PrincipalPolicyValidatorProvider` |
| `security/principal/PrincipalConfigurationImpl` | none | none |
| `ExternalPrincipalConfiguration` | none | `ExternalIdentityValidatorProvider`; `DynamicGroupValidatorProvider` only if an identity provider has dynamic groups (no sync-handler configuration exists in the feature); `ExternalUserValidatorProvider` only if the identity protection type is not `None` (default `VALUE_PROTECT_EXTERNAL_IDENTITIES_NONE = "None"`) |
| `security/authentication/token/TokenConfigurationImpl` | none | `TokenValidatorProvider` |

`DefaultAuthorizableActionProvider` (configured in the feature with
`AccessControlAction`) is **not** in the commit chain: authorizable actions are
run by `UserManagerImpl` when the user API creates or changes an authorizable,
which froe never does.

### 1.6 The resulting chain, in execution order

| # | Hook | Source | Writes? |
| --- | --- | --- | --- |
| 1 | `ResetCommitAttributeHook` | `oak-store-spi` `spi/commit/ResetCommitAttributeHook.java` | no |
| 2 | `VersionHook`: `EditorHook(VersionEditorProvider)` → `EditorHook(VersionableCollector.Provider)` → `EditorHook(OrphanedVersionCleaner.Provider)` | `oak-core` `plugins/version/` | yes |
| 3 | `ConflictHook` | `oak-core` `plugins/commit/ConflictHook.java` | yes |
| 4 | whiteboard editors (one composite pass): `ItemSaveValidator`, `NameValidator`, `NamespaceEditor`, `TypeEditor`, `ConflictValidator`, change collector, `AtomicCounterEditor` | §1.4 | `NamespaceEditor`, `TypeEditor`, `AtomicCounterEditor` can |
| 5 | `RepoStateCheckHook` | `oak-core` `Oak.java` | no |
| 6 | `IndexUpdate` (synchronous) over property, reference, counter, ordered, lucene providers | `oak-core` `plugins/index/IndexUpdateProvider.java`, `IndexUpdate.java` | yes |
| 7 | `VersionablePathHook` | `oak-core` `security/authorization/permission/VersionablePathHook.java` | yes |
| 8 | security validators (one composite pass): `PermissionStoreValidator`, `PermissionValidator`/`MoveAwarePermissionValidator`, `AccessControlValidator`, `PolicyValidator` (principal-based), `UserValidator`, `CacheValidator`, `PrivilegeValidator`, `ExternalIdentityValidator`, `TokenValidator` | §1.5 | no |
| 9 | `JcrAllCommitHook`, `PermissionHook` (post-validation, configuration order) | `oak-core` `security/privilege/JcrAllCommitHook.java`, `security/authorization/permission/PermissionHook.java` | yes |
| 10 | `LoggingHook`, only if configured | `oak-segment-tar` `segment/LoggingHook.java` | no |

Validators (`ValidatorProvider` subclasses) cannot write:
`ValidatorProvider.getRootEditor` is `final` and passes no builder to
`getRootValidator` (`oak-store-spi` `spi/commit/ValidatorProvider.java`).

### 1.7 How the chain differs from a plain `new Jcr(oak)`

An oracle built as `new Jcr(new Oak(store))` instead of through Sling gets
`OakDefaultComponents` (`oak-core` `Oak.java`): `VersionHook`; editor providers
`ItemSaveValidatorProvider`, `NameValidatorProvider`, `NamespaceEditorProvider`,
`TypeEditorProvider`, `ConflictValidatorProvider`, `ChangeCollectorProvider` —
in that fixed order, and **without** `AtomicCounterEditorProvider`; index editor
providers `Reference`, `Property`, `NodeCounter`, `OrderedProperty` —
**without** Lucene; and `SecurityProviderBuilder.newBuilder().build()`, which
has no principal-based or external configuration. Everything this document
reproduces is common to both; the differences are confined to hooks froe
refuses or leaves to the lane. An oracle must still be built the Sling way if
it is to judge refusals involving the atomic counter, hybrid Lucene or external
identities.

---

## 2. The edit shapes as hooks see them

Hooks see a diff, not operations. `EditorDiff` (`oak-store-spi`
`spi/commit/EditorDiff.java`) calls `enter`, the property callbacks, the child
callbacks and `leave`; for an added child it diffs the whole new subtree against
`MISSING_NODE` (every property and descendant reported as added), and for a
deleted child it diffs `MISSING_NODE` against the old subtree **if** the editor
returned a child editor from `childNodeDeleted`. Every changed node's ancestors
up to the root are themselves reported as changed.

| Edit | Diff |
| --- | --- |
| `set` (new property) | `propertyAdded` on the node; the node and its ancestors `childNodeChanged` |
| `set` (existing property) | `propertyChanged` |
| `remove-property` | `propertyDeleted` |
| `add-node` | `childNodeAdded` on the parent, the new subtree entirely as additions; plus, on an orderable parent, `propertyChanged`/`propertyAdded` of `:childOrder` (§5.4) |
| `remove-node` | `childNodeDeleted`, the old subtree as deletions for editors that descend; plus `:childOrder` on the parent |
| `move` | `childNodeDeleted` at the source parent **and** `childNodeAdded` at the destination parent — there is no move callback for editors (§5.5); the moved node additionally gains the hidden property `:source-path` |
| `rename` | a `move` within the parent, then on an orderable parent an `orderBefore` (§5.4) |
| `order-before` | `propertyChanged` of `:childOrder` on the parent only |
| `copy` | `childNodeAdded` of a **rebuilt** subtree (§5.6) |
| `set-mixins` | `propertyAdded`/`Changed`/`Deleted` of `jcr:mixinTypes`, plus the session layer's autocreated and cleaned-up items (§5.7) |

Two properties of this table carry through the whole document:

* **A subtree operation is subtree-sized for the hooks.** `remove-node`,
  `move` and `copy` hand every node of the subtree to every editor that
  descends — `NameValidator`, `TypeEditor`, the reference index, the
  `nodetype` index, `PermissionHook`, `VersionablePathHook`. froe's refusal
  predicates (§3.12) and reproduced checks must therefore walk the subtree, not
  only when a synchronous index definition can index a node in it.
* **Hidden items are mostly invisible.** `VisibleEditor` (IPS §6.3) hides hidden
  (`:`-prefixed) properties and children from `TypeEditor` and every index
  editor; `PermissionHook`, `VersionablePathHook` and `JcrAllCommitHook` skip
  hidden children themselves. `NameValidator` is **not** wrapped (§5.3).

---

## 3. Disposition of each hook

### 3.1 `ResetCommitAttributeHook` — inert

`processCommit` resets the `CommitContext` attributes in the commit info and
returns `after` unchanged. No bytes, no check.

### 3.2 `VersionHook` — refuse by name

`VersionHook.processCommit` runs three `EditorHook`s in sequence:

* `VersionEditorProvider` — `null` unless `/jcr:system/jcr:versionStorage`
  exists (it does in every repository `InitialContent` set up); otherwise a
  `VisibleEditor` over `VersionEditor` plus a
  `SubtreeEditor(VersionStorageEditor, jcr:system, jcr:versionStorage)`.
* `VersionableCollector.Provider` and `OrphanedVersionCleaner.Provider` — the
  latter, in `leave`, calls `vMgr.removeEmptyHistory(before)` for a node that
  was versionable before and is not after (deleted, or its mixin removed),
  unless the collector saw the same versionable identifier elsewhere in the
  after state.

`VersionEditor` (`plugins/version/VersionEditor.java`) acts on content outside
version storage as follows:

* `enter`: if the node is versionable (`ReadOnlyVersionManager.isVersionable`:
  the node type manager's `isNodeType(tree, "mix:versionable")`, so subtypes
  count), `vMgr.getOrCreateVersionHistory(node, info)` — **creating a version
  history under `/jcr:system/jcr:versionStorage`** when none exists for its
  identifier.
* `isReadOnly` is true for a node that `wasCheckedIn()` — its own
  `jcr:isCheckedOut` reads `false` on a versionable node, or, lacking the
  property, an ancestor's does — unless it has a new identifier or its
  definition's on-parent-version action is `IGNORE`. On a read-only node,
  adding, changing or deleting any property whose on-parent-version action is
  not `IGNORE` throws `CommitFailedException(VERSION, NODE_CHECKED_IN)`
  (lock properties `jcr:lockOwner`/`jcr:lockIsDeep` excepted on add and
  delete).
* On a versionable node, changing `jcr:isCheckedOut` performs a check-in or
  check-out, changing `jcr:baseVersion` performs a restore, and changing any
  other name in `VersionConstants.VERSION_PROPERTY_NAMES` (`oak-core-spi`
  `spi/version/VersionConstants.java`: `jcr:activity`, `jcr:activityTitle`,
  `jcr:baseVersion`, `jcr:childVersionHistory`, `jcr:configuration`,
  `jcr:copiedFrom`, `jcr:frozenMixinTypes`, `jcr:frozenPrimaryType`,
  `jcr:frozenUuid`, `jcr:isCheckedOut`, `jcr:mergeFailed`,
  `jcr:predecessors`, `jcr:root`, `jcr:successors`, `jcr:versionableUuid`,
  `jcr:versionHistory`) throws `CONSTRAINT 100` unless the node was moved
  (`nodeWasMoved`: `:source-path` absent before and present after).

froe cannot write version storage, so the disposition is **refuse**, with this
predicate — evaluated on the before and after state of every node the diff
reports (for subtree operations, every node of the subtree):

> **R-version.** Refuse when any reported node, in its before or after state,
> is of type `mix:versionable` (its primary type or a mixin, or a supertype of
> either, includes `mix:versionable` per `rep:supertypes` in
> `/jcr:system/jcr:nodeTypes`); or when any edited property, or any property
> of an added node, is named in `VERSION_PROPERTY_NAMES`; or when the edited
> node or any ancestor is versionable with `jcr:isCheckedOut` reading `false`.

The last clause is wider than Oak (which exempts `IGNORE` on-parent-version
items); refusing more than Oak would is safe, accepting more is not.

### 3.3 `ConflictHook` — inert

`ConflictHook.processCommit` is `MergingNodeStateDiff.merge(before, after, handler)`,
which acts only on a changed node carrying the hidden child `:conflict`
(`ConflictAnnotatingRebaseDiff.CONFLICT`) left by a rebase. froe never rebases
and never writes hidden items, and nodes it does not change are not visited.
Inert, provided froe keeps refusing hidden items (§3.12, R-hidden).

### 3.4 The whiteboard editors

#### 3.4.1 `ItemSaveValidator` — inert

`ItemSaveValidatorProvider.getRootValidator` returns `null` when
`info.getPath()` denotes the root, which it does for `Session.save()` (§1.1).
froe models a whole-session save; there is no `Item.save` shape.

#### 3.4.2 `NameValidator` — reproduce

Specified in §5.3. Reproduced as a check over every added property name, every
added `NAME`/`NAMES`/`PATH`/`PATHS` value and every added child name,
including all of an added, moved or copied subtree. A failure refuses the
batch with `NameValidator` and the path named.

#### 3.4.3 `NamespaceEditor` — refuse by name

`NamespaceEditorProvider` wraps `NamespaceEditor` in
`SubtreeEditor(…, jcr:system, rep:namespaces)`, so it sees only changes under
`/jcr:system/rep:namespaces`, which it validates and re-indexes into
`rep:nsdata`. Reproduced, with its `NAMESPACE` codes and the byte-exact
`rep:nsdata` rebuild, by [`write-registration-and-blobs.md`](write-registration-and-blobs.md) §2.

#### 3.4.4 `TypeEditor` — reproduce, with refusals for what froe will not evaluate

Specified in §5.1. Two of its effects are writes and both are excluded rather
than reproduced:

* `TypeEditorProvider.getRootEditor` re-validates the whole repository when
  the compiled registry under `/jcr:system/jcr:nodeTypes` changed in a way
  that is not trivial — reproduced by [`write-registration-and-blobs.md`](write-registration-and-blobs.md) §3.3–§3.4.
* `TypeEditor.childNodeChanged` writes a default `jcr:primaryType`
  (`effective.getDefaultType(name)`) onto a child that has none. froe's edit
  model requires `primaryType` on every `add-node`, and a stored node without
  `jcr:primaryType` would be reached only by editing it — so **R-no-primary**:
  refuse an edit to, or a move/copy of a subtree containing, a node whose
  `jcr:primaryType` is absent or not a single `NAME`.
  **Correction (plan 0012):** the session edits reproduce the default
  write (`write-session-semantics.md` §8), and a typeless node `TypeEditor`
  validates in full fails with code 1; the repository scan after a
  node-type registration takes the first default in the in-memory registry's
  hash order (`write-registration-and-blobs.md` §3.4), so R-no-primary is
  withdrawn.

#### 3.4.5 `ConflictValidator` — reproduce

`ConflictValidator.failOnMergeConflict` throws `CommitFailedException(STATE, 1)`
when an added or changed `jcr:mixinTypes` contains `rep:MergeConflict`. froe
reproduces it as **R-merge-conflict**: refuse any `set-mixins` or added node
whose `jcr:mixinTypes` contains `rep:MergeConflict`.

#### 3.4.6 Change collector — inert

`ChangeCollectorProvider` is a `ValidatorProvider` (§1.6): it fills the
observation `CommitContext` and writes nothing. Observation is out of scope.

#### 3.4.7 `AtomicCounterEditor` — refuse by name

`AtomicCounterEditor.propertyAdded` processes a property only when
`shallWeProcessProperty` holds: the name is `oak:increment`, its type is
`LONG`, and the node's `jcr:mixinTypes` contains `mix:atomicCounter`. It then
writes hidden `:oak-counter-<instance>`/`:rev-<instance>` properties, removes
`oak:increment`, and consolidates `oak:counter` synchronously or schedules a
consolidation commit. froe will not reproduce a counter that may be finished by
a later background commit:

> **R-atomic-counter.** Refuse setting `oak:increment` on a node whose after
> state has `mix:atomicCounter` in `jcr:mixinTypes`, and refuse adding
> `mix:atomicCounter` to, or copying, a node that carries `oak:increment`.

### 3.5 `RepoStateCheckHook` — inert

Throws only if the repository was closed; returns `after` otherwise.

### 3.6 `IndexUpdate` — reproduce the property family, leave the rest to the lane or refuse

`IndexUpdateProvider.getRootEditor` returns
`VisibleEditor.wrap(new IndexUpdate(provider, null, after, builder, …))`: the
synchronous cycle (`async == null`) rooted at the commit's after state.

#### 3.6.1 Which definitions the synchronous cycle selects, and where

`IndexUpdate.enter` runs at **every** node the diff enters (the root, every
changed node, every node of an added subtree — `childNodeAdded` and
`childNodeChanged` both create a child `IndexUpdate`; `childNodeDeleted` does
not). At each, `collectIndexEditors(builder.getChildNode("oak:index"), before)`
inspects that node's `oak:index` children:

1. `isIncluded(null, definition)`: a definition **without** an `async`
   property is included; one **with** it is included only if its values, read
   converting as `STRINGS`, contain `nrt` or `sync`.
2. A definition without a `type` (strict `getString`) is skipped; one whose
   `jcr:primaryType` (strict `getName`) is not `oak:QueryIndexDefinition` is
   skipped with a rate-limited warning.
3. `shouldReindex`: true when `reindex` (read converting as `BOOLEAN`) is
   true, or when the definition did not exist in the commit's base state and
   has no hidden child (except one flagged `:retainNodeInReindex`); never for
   `type = disabled` or a definition whose `async` presence does not match the
   cycle (ID §5.1).
4. A definition with `corrupt` and no reindex is skipped (the synchronous
   cycle's `CorruptIndexHandler` is `NOOP`, so nothing is written).
5. The provider's editor is requested. `null` with an `async` property only
   logs; `null` without one goes to `MissingIndexProviderStrategy.onMissingIndex`,
   which **sets `reindex = true`** unless the type is `disabled` or `ordered`
   (ID §5.4).
6. On reindex the definition is rewritten (`reindex = false`,
   `reindexCount + 1`, hidden children removed) and the subtree is re-indexed
   from `MISSING_NODE`; otherwise `indexDisabler.disableOldIndexes` runs for a
   synchronous definition (ID §5.5) and the editor joins the incremental set.

From this the dispositions and refusals:

* **Asynchronous definitions** — `async` present without `nrt`/`sync` — are not
  in the chain: **leave to the lane.** This covers the counter index and every
  Lucene definition in the fixture.
* **A property-family definition whose `async` contains `nrt` or `sync` is
  synchronous.** `PropertyIndexEditorProvider` and `ReferenceEditorProvider`
  return their editors regardless of `async`, so Oak maintains such a
  definition in the commit as well. **Correction to SCOPE.md**, which equates
  "synchronous" with "no `async` property": the selection rule is item 1.
  froe must maintain those definitions too, or refuse them; this document
  specifies maintaining them.
* **R-reindex.** Refuse when any definition the cycle selects at a node the
  batch enters has `reindex` reading true (with or without `reindex-async`,
  which only redirects the reindex to a lane), or would reach `onMissingIndex` (a type other than `property`, `reference`,
  `counter`, `lucene`, `disabled`, `ordered`). A froe commit would otherwise
  owe Oak's reindex or flag write.
* **R-disabler.** Refuse when a selected synchronous definition has
  `supersedes` and `:disableIndexesOnNextCycle` reads `true`
  (`IndexDisabler.disableOldIndexes` acts on the next commit, ID §5.5).
* **R-nested-definition.** Refuse when any node the batch enters other than
  the root — every ancestor of an edited path, every node of an added, moved or
  copied subtree — has an `oak:index` child with a definition the cycle would
  select. Oak scopes such a definition to its owner and stores paths relative
  to it; plan 0007 already refuses nested definitions.
* **R-index-content.** Refuse any edit whose path is at or below an
  `oak:index` node, or whose added, moved or copied subtree contains a node
  named `oak:index`. Editing a definition changes what the editors index;
  adding one triggers the step-3 reindex.
* **Corrupt definitions: reproduce** step 4 — a selected definition carrying
  `corrupt` (and no reindex) is not maintained.
* **1.90.0 only — R-no-property-names.** In 1.90.0 the
  `PropertyIndexEditor` constructor dereferences `propertyNames` unguarded, so
  a selected `property` definition without it throws `NullPointerException`
  out of the commit (`collectIndexEditors` catches only
  `IllegalStateException`). Oak 1.90.0 cannot commit at all in that state; froe
  refuses. (Trunk substitutes a no-op sentinel behind `FT_OAK-12125`.)
* **Trunk only.** The `diff.index` merge step does not exist in 1.90.0 and is
  not reproduced.

#### 3.6.2 Per provider

| `type` | Synchronous editor | Disposition |
| --- | --- | --- |
| `property` | `PropertyIndexEditor` | **reproduce** (§4.1–4.4, 4.6–4.7) |
| `reference` | `ReferenceEditor` | **reproduce** (§4.5, §5.2) |
| `counter` | `NodeCounterEditor`, only if a counter definition is synchronous | **R-sync-counter**: refuse when any selected `counter` definition exists. Oak's counter is asynchronous (`InitialContent`: `async = "async"`) |
| `ordered` | none (`OrderedPropertyIndexEditorProvider` returns `null`) | inert (`onMissingIndex` ignores `ordered`) |
| `disabled` | none | inert |
| `lucene`, `async` containing `nrt`/`sync`, no synchronous property | `LuceneIndexEditor` over a `LocalIndexWriterFactory`, with the definition builder replaced by `new ReadOnlyBuilder(definition.getNodeState())` (`LuceneIndexEditorProvider.getIndexEditor`) | **leave to the lane**: the documents go to the in-memory NRT queue and nothing reaches the repository; the async lane persists them |
| `lucene`, hybrid (a property definition with `sync` or `unique`, or a `sync` node-type rule — ID §6.3) | the same, plus a `PropertyIndexUpdateCallback` writing `:property-index` through the original builder | **refuse** (R-hybrid, matching plan 0010) when a batch changes a node the definition covers |

### 3.7 Security commit hooks

#### 3.7.1 `VersionablePathHook` — refuse by name

The diff descends into every non-hidden changed or added child. On an added or
changed `jcr:versionHistory` of a versionable node it calls
`getOrCreateVersionHistory` and writes the node's path into the version
history (`vhBuilder.setProperty(workspaceName, path, PATH)`, plus mixin
`rep:VersionablePaths`). A **move** of a versionable node re-adds its
`jcr:versionHistory` at the destination, so a move rewrites version storage.
Covered by **R-version**.

#### 3.7.2 `JcrAllCommitHook` — refuse by name

Diffs privileges and rewrites the `jcr:all` aggregate under
`/jcr:system/rep:privileges`. Reproduced by [`write-registration-and-blobs.md`](write-registration-and-blobs.md) §4.4.

#### 3.7.3 `PermissionHook` — refuse by name

`PermissionHook.processCommit` diffs the whole commit, skipping hidden
children, and for every node matching `TypePredicate(after, "rep:ACL")` that
is added, changed or deleted — **including any such node inside an added or
deleted subtree**, which the diff recurses into — rewrites entries under
`/jcr:system/rep:permissionStore/<workspace>`. A `move`, `copy` or
`remove-node` of a subtree containing a policy therefore rewrites the
permission store even though no policy node was named.

> **R-access-control.** Refuse when any reported node, before or after —
> for subtree operations every node of the subtree — has primary type
> `rep:Policy`, `rep:ACL`, `rep:ACE`, `rep:GrantACE`, `rep:DenyACE`,
> `rep:Restrictions` (`AccessControlConstants.AC_NODETYPE_NAMES`, plus
> subtypes), `rep:PrincipalPolicy` or `rep:PrincipalEntry`
> (`oak-authorization-principalbased` `impl/Constants.java`); or is named
> `rep:policy`, `rep:repoPolicy` or `rep:principalPolicy`; or when a
> `set-mixins` adds or removes `rep:AccessControllable`,
> `rep:RepoAccessControllable` or `rep:PrincipalBasedMixin`.

**Correction to SCOPE.md**: its refusal names the access-control nodes; the
predicate must also cover subtree operations that merely *contain* them.

### 3.8 Security validators

| Validator | Acts on | Disposition |
| --- | --- | --- |
| `PermissionStoreValidatorProvider` | a `FailingValidator` under `SubtreeValidator(jcr:system, rep:permissionStore)` | covered by **R-permission-store** |
| `PermissionValidatorProvider` → `PermissionValidator`, or `MoveAwarePermissionValidator` when the `MoveTracker` is non-empty | the committing subject's permissions for every change; additionally `ACCESS 21`/`22` for version-storage nodes | **not applicable offline**: froe runs with file-system authority over a stopped store and has no subject; for an administrative principal `AuthorizationConfigurationImpl.getPermissionProvider` returns `AllPermissionProviderImpl` (`PermissionUtil.isAdminOrSystem`). The version-storage checks are covered by **R-system-protected** |
| `AccessControlValidatorProvider` → `AccessControlValidator` | nodes of the AC types, and `rep:RepoAccessControllable` on a non-root node (`checkMixinTypes`) | covered by **R-access-control** |
| `PrincipalPolicyValidatorProvider` | `rep:PrincipalPolicy`/`rep:PrincipalEntry`/`rep:PrincipalBasedMixin` | covered by **R-access-control** |
| `UserValidatorProvider` → `UserValidator` | nodes whose primary type makes `UserUtil.getType` answer user or group, and their properties: `rep:principalName`/`rep:authorizableId` immutable, `rep:password` not plain text, `jcr:uuid` must equal the content id derived from the authorizable id, hierarchy under configured roots of `rep:AuthorizableFolder`, admin not removable or disabled | **R-authorizable** below |
| `CacheValidatorProvider` | nodes named `rep:cache` or of type `rep:Cache` | **R-authorizable** |
| `TokenValidatorProvider` | properties `rep:token.key`/`rep:token.exp` anywhere, nodes of type `rep:Token`, `.tokens` nodes (`oak-security-spi` `spi/security/authentication/token/TokenConstants.java`) | **R-authorizable**, plus the property names anywhere |
| `PrivilegeValidatorProvider` | `SubtreeValidator(jcr:system, rep:privileges)` | reproduced ([`write-registration-and-blobs.md`](write-registration-and-blobs.md) §4.3) |
| `ExternalIdentityValidatorProvider` | properties `rep:externalId` and `rep:externalPrincipalNames` anywhere (`ExternalIdentityConstants.RESERVED_PROPERTY_NAMES`); the latter only by a system session, `rep:externalId` immutable for non-system sessions (`protectExternalId` defaults `true`) | **R-external-identity** below |

> **R-authorizable.** Refuse when any reported node, before or after — for
> subtree operations every node of the subtree — or any ancestor of an edited
> node has a primary type that is `rep:Authorizable` or a subtype
> (`rep:User`, `rep:SystemUser`, `rep:Group`), or is `rep:AuthorizableFolder`,
> `rep:Cache`, `rep:Token`; or is named `rep:cache` or `.tokens`; or when an
> edited property is named `rep:token.key` or `rep:token.exp`.

> **R-external-identity.** Refuse setting or removing a property named
> `rep:externalId` or `rep:externalPrincipalNames`, and any subtree operation
> whose subtree carries either.

### 3.9 Locks — no hook

No commit hook acts on `jcr:lockOwner` or `jcr:lockIsDeep`: `VersionEditor`
only exempts them (after asking their on-parent-version action), and the Sling
`ExtraSlingContent` initializer merely indexes `jcr:lockOwner` (`jcrLockOwner`,
a synchronous property index). Their protection is a JCR session-layer rule,
not a commit check.

> **Correction (plan 0012).** The policy refusal R-lock is withdrawn. froe
> offers `lock`/`unlock` and applies the session's protection rule to the lock
> properties (protected on a `mix:lockable` node, ordinary properties
> elsewhere; `write-session-semantics.md` §6, §10.1). The only place Oak's
> lock manager refuses anything else is the version manager:
> `VersionManagerImpl.checkNotLocked` fails `checkout` and `restore` of a node
> locked without the session's token with `LockException("Node at <path> is
> locked")`, which froe reproduces (`write-versioning.md` §5.7).

### 3.10 `RepoStateCheckHook`, `ChangeCollector` and friends

Already covered: inert (§3.4.6, §3.5).

### 3.11 `LoggingHook` — inert

`SegmentNodeStoreRegistrar` installs it only when the logger
`org.apache.jackrabbit.oak.segment.LoggingHook.writer` is at trace level;
`LoggingHook.processCommit` returns `after` unchanged.

### 3.12 The refusal predicates, collected

| Name | Predicate | Hook(s) |
| --- | --- | --- |
| **R-system-protected** | an item edit at or below `/jcr:system/{jcr:versionStorage, jcr:activities, jcr:configurations, jcr:nodeTypes, rep:privileges}` — for `add-node` its parent, for `move` its source or its destination's parent, for `copy` its destination's parent (replaces **R-system**, [`write-registration-and-blobs.md`](write-registration-and-blobs.md) §1.4) | session protection; `VersionStorageEditor` |
| **R-permission-store** | a change the session lets through at `/jcr:system/rep:permissionStore`: removing it, or changing its own type or mixins (every item below it is protected, so the session refuses those first) | `PermissionStoreValidator` (`Constraint 41`) |
| **R-hidden** | any operation naming a hidden (`:`-prefixed) property or node, at any path segment | `ConflictHook`; the session layer refuses them too (`AbstractMutableTree.addChild`/`setProperty`: `checkArgument(!isHidden(…))`) |
| ~~R-no-primary~~ | §3.4.4 — removed: reproduced (plan 0012) | `TypeEditor` default-type write |
| **R-merge-conflict** | §3.4.5 | `ConflictValidator` |
| **R-atomic-counter** | §3.4.7 | `AtomicCounterEditor` |
| **R-version** | §3.2 | `VersionHook`, `VersionablePathHook` |
| **R-access-control** | §3.7.3 | `PermissionHook`, `AccessControlValidator`, `PrincipalPolicyValidator` |
| **R-authorizable** | §3.8 | `UserValidator`, `CacheValidator`, `TokenValidator` |
| **R-external-identity** | §3.8 | `ExternalIdentityValidator` |
| **R-reindex**, **R-disabler**, **R-nested-definition**, **R-index-content**, **R-sync-counter**, **R-no-property-names** | §3.6 | `IndexUpdate` |
| **R-hybrid** | ID §6.3, plan 0010 | `LuceneIndexEditor` synchronous half |
| **R-type-constraint** | §5.1.5 | `TypeEditor` value constraints froe does not evaluate |
| **R-copy** | §5.6.3 | `Workspace.copy` effects froe does not reproduce |
| **R-identity-properties** | `set`/`remove-property` of `jcr:primaryType`, `jcr:mixinTypes` or `jcr:uuid` | session-layer semantics (§5.7) |
| ~~**R-lock**~~ | withdrawn: `lock`/`unlock`, the session's protection rule, and `checkNotLocked`'s `LockException` for `checkout`/`restore` (§3.9) | — |

---

## 4. Incremental property-family maintenance

Everything here is per selected synchronous definition (§3.6.1) of type
`property` or `reference`, rooted at `/` (nested ones are refused). Key
derivation, value strings, path filters and type predicates are those of IPS
§4–§6 — **one derivation is shared by plan 0007's rebuild and this incremental
path**, so a rebuild and an edit cannot disagree about what a node
contributes.

### 4.1 Before and after keys of one node

`PropertyIndexEditor` (`oak-core` `plugins/index/property/PropertyIndexEditor.java`)
accumulates, per node:

* `enter`: `typeChanged = (typePredicate == null)`; `beforeKeys = afterKeys = null`.
* `propertyAdded(p)`: if `p` is `jcr:primaryType`/`jcr:mixinTypes`, set
  `typeChanged`; if `p`'s name is in `propertyNames`, add its keys to
  `afterKeys` (`addValueKeys`: nothing for `BINARY` or an empty array, IPS §5.1).
* `propertyChanged(b, a)`: same flag; if indexed, add `b`'s keys to
  `beforeKeys` and `a`'s to `afterKeys`.
* `propertyDeleted(b)`: same flag; if indexed, add `b`'s keys to `beforeKeys`.
* `leave`: only when the node's path-filter verdict is `INCLUDE` (IPS §6.2),
  `applyTypeRestrictions` then `updateIndex`; then `checkUniquenessConstraints`.

`applyTypeRestrictions` (only with a `declaringNodeTypes` predicate): if
`typeChanged`, **discard the diff-derived sets** and recompute both from the
full states with `getMatchingKeys(before|after, propertyNames, valuePattern)`;
then null out `beforeKeys` if `before` fails the predicate and `afterKeys` if
`after` fails it.

`updateIndex`, when either set is non-null:

1. if `beforeKeys` is null (or the predicate fails `before`), it becomes empty;
   else if `afterKeys` is null it becomes empty; else the **intersection is
   removed from both** — a key present before and after is not touched;
2. if either is now non-empty: `updateCallback.indexUpdate()`, then for each
   strategy (one, with the default mount provider — `Multiplexers.getStrategies`)
   `strategy.update(index, path, …, beforeKeys, afterKeys)`, where `index` is a
   memoized `definition.child(":index")`.

For froe's shapes:

| Edit at node *n* | `beforeKeys` / `afterKeys` |
| --- | --- |
| `set` new indexed property | ∅ / keys(new) |
| `set` existing indexed property | keys(old) ∖ keys(new) / keys(new) ∖ keys(old) |
| `remove-property` | keys(old) / ∅ |
| `add-node` (each node of the subtree) | ∅ / keys of every indexed property |
| `remove-node` (each node of the subtree) | keys of every indexed property / ∅ |
| `move` | a `remove-node` at the source and an `add-node` at the destination, keys recomputed at each path |
| `set-mixins` on a definition with `declaringNodeTypes` | full recompute of both states, each kept only if its state passes the predicate |

The path filter is evaluated on the node's own absolute path; for a move the
source path and the destination path are judged separately, so a move across
an `excludedPaths` boundary is a pure removal or a pure addition.

### 4.2 Mirror update

`ContentMirrorStoreStrategy.update` removes **every before key first, then
inserts every after key** (`for (String key : beforeKeys) remove(…)`, then the
same for `afterKeys`). `insert` and `remove`/`prune` are IPS §2.1–§2.2:
`:index/<key>/<path elements…>` with `match = true`; removal drops `match` and
prunes upwards to the first node that still has `match` or a child, the key node
included. The `:index` node itself is never pruned.

The bytes are therefore exactly plan 0007's rebuild applied to the changed
entries: the set of `(key, path)` pairs after the batch is the before set minus
the removals plus the insertions, and the tree shape is a function of that set.

### 4.3 Unique update and the uniqueness check

`UniqueEntryStoreStrategy` (`plugins/index/property/strategy/UniqueEntryStoreStrategy.java`),
same remove-then-insert order:

* `insert(index, key, path)` writes `entry`, a multi-valued `STRING`, as
  **`[path]` followed by any existing values not equal to `path`**.
* `remove(index, key, path)`: if `:index/<key>` exists and its `entry` is
  absent or has one value, **the key node is removed whatever that value is**;
  otherwise `entry` is rewritten without `path`, order preserved.

Before each `update` on a unique definition, `getExistingKeys(afterKeys, …)`
adds to `keysToCheckForUniqueness` every after key that **already exists** in
`:index` at that moment. When the root editor leaves,
`checkUniquenessConstraints` counts each such key's entries
(`UniqueEntryStoreStrategy.count`: the `entry` value count) and throws
`CommitFailedException(CONSTRAINT, 30, "Uniqueness constraint violated property … having value …")`
if any count exceeds 1.

Which keys fail does not depend on the diff order: a key inserted twice in one
commit is caught at the second insert (the first made it exist), a key moved
from one path to another ends with one value whichever of removal and insertion
the diff reports first, and a key not touched by the batch is never checked —
so a pre-existing duplicate elsewhere does not fail the batch. **Which key is
reported** does: `getFirstDuplicate` returns the first key of
`keysToCheckForUniqueness`, a `HashSet<String>`, in its iteration order, as
`key + ": " + query(key)` — the key's `entry` values joined by `", "`, newest
first. froe replays the check (plan 0012): the per-node key sets are the
`HashSet`s Oak builds (`ValuePatternUtil.read`, then `PropertyIndexUtil.encode`,
added in the diff's property order — the type properties, then the after
state's template order, then the deleted ones; `getMatchingKeys` in
`propertyNames` order on a type change), each node's update is taken in the
order its editor `leave`s (`MapRecord.compare` order of the path's names,
children before parents), starting from the key nodes' `entry` values before
the batch; `getExistingKeys` collects the after keys that exist at that moment
into a `HashSet`, whose iteration adds them to `keysToCheckForUniqueness`; the
first key there with two or more values is reported. Two keys duplicated in one
batch, "b0" and "c", report "c" (bucket 3 of 16, before "b0" in bucket 14) —
interop case L4c. A reindex (§4.1 rebuild) replays the same check from an empty
`:index`: each node is an addition, so its `afterKeys` are its indexed
properties' keys in `getProperties` order (`getMatchingKeys` under a node-type
predicate, the added `jcr:primaryType` being a type change); "BB" and "Aa",
which share a hash code, report "BB" — interop case L4d.

### 4.4 Counters on the property family

`ApproximateCounter.adjustCountSync(builder, offset)` (IPS §11) is called
`|offset|` times with a ±1 draw each. The call sites, and therefore the nodes
whose `:count_*` properties an Oak commit may change, are exactly:

| Operation | `:index` (or `:references`/`:weakreferences`) | key node |
| --- | --- | --- |
| mirror `insert` | +1 | +1 (`index.child(key)`, created if absent) |
| mirror `remove` | −1, **even when the key node does not exist** | −1 only if it exists |
| unique `insert` | +1 | never |
| unique `remove` | −1, even when the key node does not exist | never |

Each draw writes nothing with probability ≥ 99/100 and otherwise a property
whose name contains a random UUID, so no byte-exact reproduction exists and an
Oak run of the same batch twice differs. Two outcomes are both within what Oak
itself can produce:

* **write none** — the outcome of every draw failing, which is Oak's most
  likely outcome for a small batch; or
* **draw with froe's own random source** over the same call sites with the same
  `getMaxCount` arithmetic, which keeps the estimate (IPS §10) unbiased over many
  batches.

SCOPE.md asks for the second, and this document specifies it as the call-site
table above. *Settled (plan 0012 review):* the draws come from one
`java.util.Random` per batch — Oak's `RANDOM` is one static generator too —
seeded by a generated `counter-seed` (pinned on a replay, drawn from the
operating system otherwise); the gates are its `nextInt` and each
`:count_<uuid>` name its next two `nextLong`s as a version 4 UUID. The
apply replays its plan's seed, so plan, apply and a `--generated` replay
write the same counters, byte for byte. A rebuild's builders draw from the
same generator. It sits in tension with IPS §13 invariant 1 ("a rebuild writes
none"), which was written for rebuilds; the choice for incremental edits is
recorded as an open question (§7) for the safety case to settle. Either way the
interop comparison excludes `:count_*` by prefix (IPS §11).

### 4.5 The reference index, incrementally

`ReferenceEditor` (`plugins/index/reference/ReferenceEditor.java`) keeps four
maps from identifier to a set of relative property paths and two identifier
sets, shared by the whole diff:

* `propertyChanged(before, after)` (also reached from `propertyAdded`/`Deleted`
  with one side `null`): a `before` of tag `REFERENCE` outside the version
  store adds `(value → path/name)` to `rmRefs`; `WEAKREFERENCE` to
  `rmWeakRefs`; a `before` named `jcr:uuid` adds its value to `rmIds`. The
  `after` side fills `newRefs`, `newWeakRefs`, `newIds` the same way. The path
  is stored without its leading `/` (IPS §8.1).
* `childNodeAdded`: the child's strict-`STRING` `jcr:uuid`, if any, joins
  `newIds`. `childNodeDeleted`: it joins `rmIds`, and the editor descends into
  the deleted subtree.

At the root's `leave`, in this order:

1. for each `uuid` in `rmRefs`: `add = newRefs.remove(uuid)` (or ∅), then
   `update(…, uuid, add, rm)` — every removed path, then every added path;
2. for each remaining `uuid` in `newRefs`: **skipped if `rmIds` contains it**,
   else every path added;
3. the integrity check (§5.2) over `rmIds ∖ newIds`;
4. weak references as steps 1–2, **without** the skip.

`update` calls the mirror strategy once per path with `Set.of(key)`, so each
path costs one `insert` or `remove` with its counter draws (§4.4) on
`:references`/`:weakreferences` and the identifier's key node. Children are
created lazily (IPS §8.4).

The step-2 skip is a quirk froe reproduces: **a strong reference added in the
same commit that removes the node it points to is not indexed**, and because
the integrity check reads the index, the commit succeeds with an unindexed
dangling reference. Weak references are always indexed.

### 4.6 `:index` exists after every commit

`checkUniquenessConstraints`, on the root editor's `leave`, begins with
`definition.child(":index")` for every selected `property` definition — on
every commit, whether or not the batch touched it (IPS §2.3). froe reproduces
it: **every selected root-level `property` definition lacking `:index` gains an
empty `:index` child** (no properties, no children) in the batch's
`/oak:index` rewrite. In a store Oak wrote this is never needed; in one that
lacks it, omitting it would publish bytes Oak would not.

### 4.7 Order of index writes

Index writes come after the whiteboard editors and before the security hooks
(§1.6), and within `IndexUpdate` follow the diff. The tree written depends only
on the final entry sets, so froe may compute all deltas first and write each
definition's storage once, bottom-up — with one exception: the counter draws of
§4.4, whose expected values depend on how many `:count_*` already exist, should
be drawn in a deterministic order (removals before insertions, per node) so that
a seeded test can pin them.

---

## 5. Structural semantics

### 5.1 `TypeEditor`

`TypeEditorProvider.getRootEditor` (`plugins/nodetype/TypeEditorProvider.java`)
returns `new VisibleEditor(new TypeEditor(callback, null, afterTypes, primary,
mixins, builder))` with `callback = THROW_ON_CONSTRAINT_VIOLATION` (strict),
`afterTypes = after/jcr:system/jcr:nodeTypes` and `typesToCheck = null`, so
`checkThisNode` starts true for every node. Violations throw
`CommitFailedException(CONSTRAINT, code, "<path>[<direct types>]: <message>")`.

#### 5.1.1 The registry froe reads

TypeEditor reads the **compiled** registry `TypeRegistration` maintains under
`/jcr:system/jcr:nodeTypes/<type>`, not the CND. Per type node
(`plugins/nodetype/TypeRegistration.validateAndCompilePropertyDefinition`,
`…ChildNodeDefinition`, `mergeSupertypes`):

* `jcr:isMixin`, `jcr:isAbstract` (strict `BOOLEAN`), `jcr:nodeTypeName`,
  `rep:supertypes` (`NAMES`, transitive), `rep:primarySubtypes`,
  `rep:mixinSubtypes`;
* `rep:mandatoryProperties`, `rep:mandatoryChildNodes` (`NAMES`, supertypes
  merged in);
* `rep:namedPropertyDefinitions/<escaped name>/<key>` and
  `rep:residualPropertyDefinitions/<key>`, where the escaped name maps
  `jcr:primaryType`→`rep:primaryType`, `jcr:mixinTypes`→`rep:mixinTypes`,
  `jcr:uuid`→`rep:uuid`, and the key is the definition's `jcr:requiredType`
  (default `UNDEFINED`) with `S` appended when `jcr:multiple` (`BINARY`
  becomes `BINARIES`);
* `rep:namedChildNodeDefinitions/<name>/<required primary type>` and
  `rep:residualChildNodeDefinitions/<required primary type>`, one child per
  required type, each carrying the definition's `jcr:defaultPrimaryType`,
  `jcr:sameNameSiblings`, `jcr:mandatory`;
* inherited definitions are merged in, so one type node answers alone.

#### 5.1.2 The effective type

`createEffectiveType(primary, mixins)` reads each name from the registry:

| Condition | Code |
| --- | --- |
| primary absent, or its type node does not exist | 1 "The primary type … does not exist" |
| primary is a mixin | 2 |
| primary is abstract — unless it is the parent's default type for this child name, which only logs | 2 |
| a mixin does not exist | 5 |
| a mixin is not a mixin | 6 |
| a mixin is abstract | 7 |

The effective type is the list of the primary's and mixins' type nodes.
`isNodeType(n)` matches `jcr:nodeTypeName` or `rep:supertypes` of any of them.

#### 5.1.3 What is checked, per shape

**Added node** (`childNodeAdded` → `childNodeChanged(name, MISSING_NODE, after)`):
`validate` is true (the primary type changed from absent), so

1. the parent checks `effective.isValidChildNode(name, child)` (code 1 "No
   matching definition found for child node …") — unless the parent itself is
   new, in which case the parent's `checkNodeTypeConstraints` did it (below);
2. the child's `enter` runs `checkNodeTypeConstraints(after)`:
   * every property, hidden ones skipped, gets `checkPropertyTypeConstraints`;
   * every name in `rep:mandatoryProperties` of the effective type must be
     present (code 21);
   * every name in `rep:mandatoryChildNodes` must be a child (code 25);
   * every remaining non-hidden child must satisfy `isValidChildNode` with its
     own effective type (code 25 "Unexpected child node");
   and then sets `checkThisNode = false`, so the node's own property callbacks
   and `childNodeDeleted` are not checked again.

Every node of an added, moved or copied subtree is added, so **every node of
the subtree is fully validated**.

**Changed node, types unchanged** (`validate` false):

* each added or changed property: `checkPropertyTypeConstraints`;
* each deleted property that is in `rep:mandatoryProperties`: code 22;
* each deleted child in `rep:mandatoryChildNodes`: code 26;
* each changed child whose own types are unchanged: no child-definition check.

**Changed node, `jcr:primaryType` or `jcr:mixinTypes` changed** (`set-mixins`):
`validate` is true — `primaryChanged` compares the strict `getName`,
`mixinsChanged` compares the sorted lists, an absent list equal to an empty one
— so the node gets the full added-node treatment of `enter`, and its parent
re-checks `isValidChildNode`.

`checkPropertyTypeConstraints(p)`:

1. hidden `p` is skipped;
2. `EffectiveType.getDefinition(p)`: for each type in order, the named
   definitions for the escaped name — the child keyed by `p`'s exact type
   string (`STRING`, `STRINGS`, …), else `UNDEFINED`/`UNDEFINEDS`, else **any
   `jcr:mandatory` definition of that name**; then for each type the residual
   definitions keyed the same two ways. None: code 4 "No matching property
   definition found";
3. `jcr:uuid` on a node that `isNodeType("mix:referenceable")`: the value must
   parse with `java.util.UUID.fromString` (`oak-commons`
   `commons/UUIDUtils.isValidUUID`), else code 12; nothing else is checked for
   it — **uniqueness is the `uuid` unique index's job** (§4.3);
4. otherwise `jcr:requiredType` (read converting to `STRING`) other than
   `UNDEFINED` must equal `p`'s type tag exactly (code 55) — this bites only
   where the matched definition was the `UNDEFINED`, residual or mandatory
   fallback — and the value constraints (§5.1.4) must hold.

`isValidChildNode(name, child)`: drop a trailing `[n]` index (then same-name
siblings must be allowed); for each type, the named definitions for `name`
keyed by any of the child's type names (its direct types and all their
supertypes) — match; else if any named definition of that name is mandatory,
**fail**; then each type's residual definitions keyed by any of the child's
type names — match; else fail.

#### 5.1.4 Value constraints

`checkValueConstraints` returns at once for an empty value list or a definition
without `jcr:valueConstraints`; otherwise it **passes if any constraint
accepts any one value** — `for constraint { for value { if test → return } }` —
and fails with code 5 only if no pair matches. That is weaker than JCR's "every
value satisfies a constraint", and it is what Oak enforces.

`plugins/nodetype/constraint/Constraints.asPredicate` by required type:

| Type | Predicate |
| --- | --- |
| `NAME` | the value's string equals the constraint |
| `PATH` | constraint `*` matches anything; `<p>/*` matches any descendant of `<p>`; otherwise string equality |
| `BOOLEAN` | constraint `true`/`false`; any other constraint matches nothing |
| `REFERENCE`, `WEAKREFERENCE` | always true (`ReferenceConstraint.test`: "TODO implement") |
| `STRING`, `URI` | `java.util.regex.Pattern.compile(constraint).matcher(v).matches()` |
| `LONG`, `DOUBLE`, `DECIMAL`, `DATE`, `BINARY` | `NumericConstraint`-style ranges `[`/`(` *min* `,` *max* `]`/`)` with type-specific parsing |

#### 5.1.5 Disposition

**Reproduce** every check of §5.1.2–§5.1.3 and the `NAME`, `PATH`, `BOOLEAN`,
`REFERENCE` and `WEAKREFERENCE` constraints. **R-type-constraint**: refuse,
naming `TypeEditor` and the path, when the matched definition carries
`jcr:valueConstraints` for a `STRING`, `URI`, `LONG`, `DOUBLE`, `DECIMAL`,
`DATE` or `BINARY` property — froe carries no Java regular-expression engine
(the same position IPS §4.1 takes on `valuePattern`), and the range parsers are
not specified here. Protected and autocreated flags are **not** checked by any
hook: protection is a session-layer rule, and autocreation is session-layer
behaviour (§5.6, §5.7).

### 5.2 `ReferenceEditor`'s integrity check on removal

`checkReferentialIntegrity(refStores, root, definition.getNodeState(), rmIds ∖ newIds)`
runs after the strong-reference updates of §4.5, against the definition's
**updated** state. For each identifier it throws
`CommitFailedException(INTEGRITY, 1, "Unable to delete referenced node: <id>")`
when `hasReferences`: `:references` exists **and**
`ContentMirrorStoreStrategy.count(root, definition, {id}, 1) > 0`.

`rmIds ∖ newIds` is every `jcr:uuid` that left the tree — removed nodes and all
their descendants, and a changed `jcr:uuid` — minus every `jcr:uuid` that
appeared anywhere. A **move keeps its identifiers**, so it never trips the
check; a `copy` adds fresh ones (§5.6), so it never removes any.

`count` for one key is *not* simply "does `:references/<id>` have an entry"
(`ContentMirrorStoreStrategy.count(Filter, NodeState, NodeState, String, Set, int)`):

1. if the definition has `entryCount` (read converting to `LONG`) ≥ 0, the
   result is `entryCount / max(1, k) + 1`, where `k` is `keyCount` when present
   and `entryCount / (10 × NodeCounterEditor.DEFAULT_RESOLUTION)` =
   `entryCount / 10000` otherwise — **always ≥ 1**, so *every* removal of a
   node with a `jcr:uuid` fails while `:references` exists;
2. else if `:references` carries `:count_*` properties, the result is the sum
   of `ApproximateCounter.getCountSync` over the key node, when that is > 0;
3. else the `match` nodes under `:references/<id>` are counted.

For a consistent index without `entryCount` this is "the key node exists and
holds a `match`", because pruning removes empty key nodes and a key node with
positive counters holds at least one entry. froe reproduces the rule exactly:
**refuse with `ReferenceEditor` and the identifier when, after the batch's
reference deltas, `:references` exists and either the reference definition has
a non-negative `entryCount` or `:references/<id>` exists with a `match` at or
below it or with a positive `getCountSync`.** Weak references are never
checked. No hook checks that an added `REFERENCE` points to an existing node.

### 5.3 `NameValidator`

`NameValidatorProvider.getRootValidator` builds
`new NameValidator(after/jcr:system/rep:namespaces, initPhase)` with
`initPhase = !before.hasChildNode("jcr:system")` — false for every existing
repository — and `prefixes` = the strict `STRINGS` `rep:prefixes` of
`rep:namespaces/rep:nsdata`. The validator is **not** visibility-wrapped.

* `propertyAdded(p)`: `checkValidName(p.name)` and `checkValidValue(p)`.
* `propertyChanged(b, a)`: `checkValidValue(a)` only.
* `propertyDeleted`: nothing.
* `childNodeAdded(name)`: `checkValidName(name)` unless hidden; returns
  itself, so **the whole added subtree's names and values are checked**,
  hidden subtrees included (their property names, not their node names).
* `childNodeChanged`: returns itself; `childNodeDeleted`: `null`.

`checkValidName(name)`:

1. if a `:` occurs at index > 0, the prefix before it must be non-empty and
   either in `prefixes` or a `STRING` property of `rep:namespaces` whose name
   has no `:` (`Namespaces.collectNamespaces`); else `NAME 1`. A name
   starting with `:` (hidden) has no prefix to check;
2. the local part (after the first `:`, or the whole name) — if longer than 3
   and ending in `]`, a trailing `[digits]` is stripped, and anything else
   before the `]` is `NAME 2` "Invalid name index";
3. `Namespaces.isValidLocalName(local)`: not empty, not `.` or `..`; no
   character of `/ : [ ] | *`; no leading or trailing space and no CR, LF or
   TAB anywhere; no other control character below U+0020. (Defaults of the
   system properties `oak.disallowNonASCIIWhitespaceChars`,
   `oak.allowOtherWhitespaceChars`, `oak.allowOtherControlChars`.) Else
   `NAME 3`.

`checkValidValue(p)`: for type `NAME`/`NAMES` every value through
`checkValidName`; for `PATH`/`PATHS` every element of
`PathUtils.elements(value)` through `checkValidName` — so a `PATH` value with a
`..` or `.` element fails `NAME 3`, and so does an identifier path such as
`[<uuid>]` (rule 2). Hidden properties pass rule 1 trivially; `:childOrder` is
`NAMES`, so its values — the child names — are checked whenever it is written.

**Reproduce** exactly, over every name and value the batch adds.

### 5.4 `:childOrder` maintenance

No commit hook writes `:childOrder`; it is maintained by the session's tree
layer, and the commit then carries it as an ordinary hidden `NAMES` property
(invisible to `TypeEditor` and every index editor; seen only by
`NameValidator`, §5.3). Where it is written:

* **Making a node orderable.** `TreeUtil.addChild` (`oak-security-spi`
  `plugins/tree/TreeUtil.java`), used by `NodeDelegate.addChild` for
  `Node.addNode` and by `Workspace.copy`, calls `child.setOrderableChildren(true)`
  when the **primary type's own** `jcr:hasOrderableChildNodes` (strict
  `BOOLEAN` on `/jcr:system/jcr:nodeTypes/<primary>`) is true. Mixins never
  do. `setOrderableChildren(true)` → `updateChildOrder(true)` writes
  `:childOrder` = the current child names — `[]` for a new node.
  `NodeImpl.internalSetPrimaryType` calls
  `dlg.setOrderableChildren(nt.hasOrderableChildNodes())`, so a primary-type
  change adds or **removes** `:childOrder`.
* **Add** — `AbstractMutableTree.addChild(name)` (`oak-core`
  `plugins/tree/impl/AbstractMutableTree.java`): if the parent has
  `:childOrder`, rewrite it as the old list with `name` removed and `name`
  appended. A parent without it is untouched.
* **Remove** — `AbstractMutableTree.remove()`: if the parent has
  `:childOrder`, rewrite it without `name`, order preserved (rewritten even if
  `name` was not listed).
* **Move** — `MutableTree.moveTo` calls `oldParent.updateChildOrder(false)`
  and `newParent.updateChildOrder(false)` after the builder move.
  `updateChildOrder(false)` rewrites `:childOrder` **only on a parent that
  already has one**, as `getChildNames()`: the listed names still present, in
  list order, followed by every unlisted child in the builder's child-name
  order (`plugins/tree/impl/OrderedChildnameIterator.java`). For a consistent
  list that is: source parent loses the name; destination parent gains the new
  name at the end. `getChildNames` reads the builder directly, so **hidden
  children are included** in a list rebuilt this way.
* **Rename** — `NodeImpl.rename` (`oak-jcr` `jcr/session/NodeImpl.java`): if
  the parent `isOrderable` (its primary type or **any mixin** has
  `hasOrderableChildNodes`), remember the next sibling in iteration order; move
  to the new name in the same parent; then `parent.orderBefore(newName, next)`.
  The renamed node keeps its position; when it was last, `beforeName` is
  `null` and no reorder happens, so it stays last after the move appended it.
* **Reorder** — `AbstractMutableTree.orderBefore(name)` on the child being
  moved: build the new list from the parent's `:childOrder` (`getNames`,
  strict `NAMES`), inserting `thisName` before `name` and dropping its old
  position; if `name` is not found there, **rebuild from `getChildNames()`**;
  if `name` is `null`, append `thisName` at the end. Writes `:childOrder`
  (creating it if absent) and returns false only when the target sibling does
  not exist. The JCR call first requires
  `getEffectiveNodeType().checkOrderableChildNodes()`.
* **Copy** — §5.6: the destination's own list is built by `TreeUtil.addChild`
  plus `addChild` of each copied child in the source's iteration order.

froe reproduces these rules. Two inputs make the result depend on the
builder's unlisted-child iteration order, which froe does not specify: a
parent whose `:childOrder` omits existing children, and one whose children
include hidden nodes. A third is a `rename` or `order-before` under a parent
that is orderable by type but has no `:childOrder` at all: `orderBefore` then
creates the list from `getChildNames()`, i.e. from that same order. **Refuse**
a move, rename, add or reorder under such a parent (an open question records
whether that order can be pinned).

### 5.5 Move

`SessionDelegate.move(src, dest, transientOp = true)` checks that `dest` does
not exist, its parent does, and `src` exists, then calls `MutableRoot.move`,
which refuses moving a node into its own subtree, records
`moveTracker.addMove(src, dest)` and calls `MutableTree.moveTo` →
`MemoryNodeBuilder.moveTo(newParent, newName)` (`oak-store-spi`
`plugins/memory/MemoryNodeBuilder.java`; `SegmentNodeBuilder` does not
override it).

`moveTo` first calls `annotateSourcePath()`: **unless the node was added in
this session** (`isTransientlyAdded`: no node at its source path in the base
state), it sets the hidden `STRING` property `:source-path`
(`MoveDetector.SOURCE_PATH`) on the moved node to its source path — the path in
the base state, or, when an ancestor was already moved in this session, that
ancestor's annotation plus the relative path. An annotation already present in
the base state (from an earlier commit) is not treated as an annotation, so a
second move in a later commit overwrites it with the then-current path. Then it
copies the node state under the new parent and removes the original.

Consequences:

* **A moved node is not record-identical to its source**: it gains
  `:source-path`. Its descendants are unchanged and can be shared by identity.
  `:source-path` is hidden, so `VisibleEditor` hides it from every index editor
  and `TypeEditor`; `NameValidator` sees the name and accepts it. Its only
  reader in the chain is `VersionEditor.nodeWasMoved` (§3.2). froe must write
  it, with exactly this value, to publish what Oak publishes. **Correction to
  SCOPE.md and ARCHITECTURE.md**, which treat hidden items as something only
  froe's own maintenance writes and promise that untouched records keep their
  identity.
* **Editors see removal plus addition.** `MoveTracker`
  (`oak-store-spi` `spi/commit/MoveTracker.java`) reaches only
  `getValidators(…, moveTracker)` — that is, `PermissionValidatorProvider`
  (§3.8). `IndexUpdateProvider` takes no tracker, and the segment diff reports
  `childNodeDeleted` at the source parent and `childNodeAdded` at the
  destination. Every index sees the whole subtree removed at the old paths and
  added at the new ones (§4.1); `ReferenceEditor` sees the identifiers leave and
  return (no integrity failure, §5.2) and the references inside move their
  index paths; `TypeEditor` and `NameValidator` validate the whole subtree at
  its new place.

### 5.6 `Workspace.copy`

`oak-jcr` `jcr/session/WorkspaceImpl.copy` → `jcr/delegate/WorkspaceDelegate.copy`
works on `contentSession.getLatestRoot()` — **a separate root, committed
immediately** (`root.commit(copyInfo)`), followed by
`sessionDelegate.refresh(true)`. JCR has no session-scoped copy: in Oak a copy
is always its own commit, never part of a pending `save()`.

#### 5.6.1 What `WorkspaceCopy.copy` builds

Recursively, for source tree `s` and destination parent `p`:

1. `TreeUtil.addChild(p, name, primaryType(s), typeRoot, userId)` — adds the
   child (appending to `p`'s `:childOrder` if `p` has one), sets
   `jcr:primaryType`, sets `:childOrder = []` if the primary type is orderable
   (§5.4), and **autocreates** every named property and child node the primary
   type marks `jcr:autocreated` (`TreeUtil.autoCreateItems`):
   `jcr:uuid` → a fresh random UUID; `jcr:created`/`jcr:lastModified` → the
   current time as `DATE`; `jcr:createdBy`/`jcr:lastModifiedBy` → the session's
   user id; others → `jcr:defaultValues`, else a `RepositoryException`.
   Autocreated child nodes are added with their default primary type.
2. For each property of `s` in iteration order — **hidden properties excluded**
   (`AbstractTree.getProperties` filters them):
   * `jcr:mixinTypes`: `TreeUtil.addMixin(dest, m, …)` per value, which skips a
     mixin already implied (one of the primary's `rep:primarySubtypes`, or an
     existing mixin or its `rep:mixinSubtypes`), rewrites `jcr:mixinTypes`, and
     autocreates the mixin's items not already present;
   * `jcr:uuid`: set to a **fresh** `UUIDUtils.generateUUID()` (random), and
     `translated[old] = new` recorded once per old value;
   * `jcr:primaryType`, every name in `VERSION_PROPERTY_NAMES` and every name in
     `LockConstants.LOCK_PROPERTY_NAMES` (`jcr:lockIsDeep`, `jcr:lockOwner`):
     **not copied**;
   * anything else: copied as is, overwriting an autocreated value.
3. For each child of `s` in iteration order (`:childOrder` order, then
   unlisted) — **hidden children excluded** (`AbstractTree.exists` is false for
   them) — recurse.

Then `updateReferences(source, dest)` walks the **source** tree and, for every
property of type `REFERENCE`, `REFERENCES`, `WEAKREFERENCE` or `WEAKREFERENCES`
not in `VERSION_PROPERTY_NAMES`, rewrites the corresponding destination property
with each value replaced by `translated[value]` when present and kept
otherwise, preserving the type, the single/multiple shape and the value order.
**Weak references are remapped too**; `PATH` values are not.

The commit info carries `copy-source` and, for a versionable source,
`jcr:copiedFrom` (read by `VersionEditor` when it creates the copy's version
history).

#### 5.6.2 Consequences for froe

* **A copy is not a record share.** The destination differs from the source
  wherever the source has a `jcr:uuid` (fresh value), a reference to a copied
  identifier (remapped), a hidden property (`:childOrder` is rebuilt, and only
  on orderable primary types; `:source-path` and any other hidden property
  dropped), a hidden child (dropped), a version or lock property (dropped), an
  autocreated item it lacks (added with a fresh time, user id or UUID), or a
  redundant mixin (dropped). **Correction to SCOPE.md**, whose "Copy shares the
  source subtree's records" holds only for a subtree free of all of these; froe
  must examine every node, and may share a subtree's records by identity only
  where that subtree is unchanged by every rule above.
* Fresh `jcr:uuid` values are random in Oak, so an oracle comparison must match
  them through the remapping, not byte for byte.

#### 5.6.3 Disposition

**Reproduce** steps 1–3 and the reference remap for subtrees whose nodes need
no autocreated value other than `jcr:uuid`, and **R-copy**: refuse, naming
`Workspace.copy` and the path, when copying would autocreate a time-, user- or
default-valued item missing from the source, or when the source subtree
contains a versionable node (R-version), access-control content
(R-access-control) or authorizables (R-authorizable). froe has no session user
id, and inventing a timestamp is outside SCOPE.md's autocreation rule.

### 5.7 `set-mixins` and identity properties

`NodeImpl.setMixins` → `NodeDelegate.setMixins` → `updateMixins(add, remove)`:
each mixin to add through `TreeUtil.addMixin` (with autocreation, so adding
`mix:referenceable` creates a fresh `jcr:uuid` and adding `mix:created`
stamps `jcr:created` and `jcr:createdBy`); then, if anything is removed,
`jcr:mixinTypes` is rewritten and every property and child whose definition
came from a removed mixin is **removed** when no remaining definition matches,
or when the old one was protected and the new one is not. froe reproduces the
`jcr:mixinTypes` rewrite and refuses (R-copy's autocreation rule applied to
`set-mixins`) when adding a mixin would autocreate a time- or user-valued item
the batch does not supply, or when removing one would remove items. `set` and
`remove-property` of `jcr:primaryType`, `jcr:mixinTypes` and `jcr:uuid` are
refused (**R-identity-properties**): the session layer turns those into
`setPrimaryType` (with autocreation and the `:childOrder` change of §5.4),
`setMixins`, or a protected-property error.

---

## 6. Where this document corrects SCOPE.md and ARCHITECTURE.md

1. **"Synchronous" is not "no `async` property".** A property-family definition
   whose `async` contains `nrt` or `sync` is maintained in the commit (§3.6.1).
2. **Every Oak commit writes `:index` for every selected `property` definition
   lacking it** (§4.6) — a reproduce disposition SCOPE.md does not list.
3. **Refusals SCOPE.md does not list, all from `IndexUpdate`:** R-reindex,
   R-disabler, R-nested-definition, R-index-content, R-sync-counter and, for
   1.90.0, R-no-property-names (§3.6).
4. **Access control must be refused by containment**, not only by name: a
   move, copy or removal of a subtree that contains a policy rewrites the
   permission store (§3.7.3).
5. **Versioning must be refused by containment and by checked-in ancestry**:
   moving a versionable node rewrites its version history's path, removing one
   may delete its history, and any property edit under a checked-in node fails
   (§3.2, §3.7.1).
6. **Move writes a hidden property.** `:source-path` is written by Oak's own
   move (§5.5); froe must write it, and the moved node is a new record.
7. **Copy is a rebuild, not a record share** (§5.6.2), and it is its own commit
   in Oak.
8. **Subtree operations are subtree-sized for validation**, not only for
   indexing: the walks of §2 are needed whether or not an index definition can
   index a node in the subtree, contrary to ARCHITECTURE.md's safety-case
   resource note.
9. **Lock properties: no hook** — the session protects them on lockable
   nodes, and the version manager's `checkNotLocked` fails `checkout` and
   `restore` of a locked node with `LockException`; R-lock is withdrawn (§3.9).
10. **Atomic counters, merge-conflict mixins, nodes without a primary type**
    need named refusals (§3.4).
11. **`TypeEditor` value constraints** froe will not evaluate need a named
    refusal (§5.1.5); the any-constraint-any-value rule is weaker than JCR's
    and is what froe reproduces.
12. Confirmed as proposed: the property, unique, node-type and reference
    reproduction; leaving Lucene, the counter and async property definitions to
    the lane; the refusals of `/jcr:system`, access-control content,
    authorizables, version-controlled state, hidden items, hybrid Lucene,
    `valuePattern`, mounts and external blob stores; and `TypeEditor`,
    `ReferenceEditor` and `NameValidator` as reproduced checks.

## 7. Open questions

1. **`:count_*` on incremental edits.** Draw with froe's own random source at
   Oak's call sites (SCOPE.md), or write none (IPS §13 invariant 1)? Both are
   outcomes Oak can produce (§4.4); the safety case must choose.
2. **Unlisted-child order.** When `:childOrder` omits children, the rebuilt list
   appends them in `NodeBuilder.getChildNodeNames()` order, which for a
   segment-backed builder with transient changes is not specified here. §5.4
   refuses that case; pinning the order would lift the refusal.
3. **Run-time order inside the whiteboards and across security
   configurations** (§1.4, §1.5) is not determined by source. It affects only
   which failure Oak reports first, never bytes, for every shape froe does not
   refuse.
4. **Composite permission outcome for the oracle's session.** The oracle saves
   as an administrative principal; with the principal-based configuration in
   the authorization composite, the exact permission provider is assembled by
   `CompositeAuthorizationConfiguration.getPermissionProvider` and its
   aggregation filter, which this document does not trace. froe performs no
   permission check either way.
5. **An oracle for `copy`** cannot place a copy inside the same save as the
   batch's other operations (§5.6): its comparison is with a sequence of Oak
   commits.
6. **`ExternalPrincipalConfiguration` binding** is inferred from its descriptor
   (immediate, no required references, dynamic 0..n binding into
   `principalConfiguration`), not observed; the interop image can confirm it.

## 8. Invariants

1. **A refusal is never narrower than Oak.** Every predicate in §3.12 may
   refuse more than Oak would reject; none may let through an edit whose hook
   effect froe does not reproduce.
2. **Subtree operations walk the subtree.** Refusal predicates, `NameValidator`,
   `TypeEditor` and the reference identifiers all need every node of a moved,
   copied or removed subtree.
3. **Index deltas come from one derivation.** The key sets of §4.1 use IPS
   §4–§6 unchanged, so incremental maintenance equals plan 0007's rebuild of
   the edited content, `:count_*` aside.
4. **A move is removal plus addition, plus `:source-path`.** No index entry
   survives a move by identity; the moved node's record changes.
5. **A copy is rebuilt node by node** with fresh identifiers and remapped
   references; only subtrees the copy rules leave unchanged are shared.
