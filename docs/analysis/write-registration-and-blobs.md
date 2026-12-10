# Registration and external binaries: `/jcr:system` items, namespaces, node types, privileges, and data-store writes

Behaviour-exact specification of what Oak does when an administrative JCR
session edits `/jcr:system`, registers or unregisters namespaces, node types
and privileges, and writes a binary into a segment store configured with an
external blob store — written so that froe can lift the blanket refusals
**R-system** and **R-external-blob-store** of
[`write-content-edits.md`](write-content-edits.md) (cited **WCE §n**) and
reproduce exactly what Oak accepts, while keeping refused what Oak refuses.

Dispositions follow WCE: **reproduce** (froe writes the same bytes, or
performs the same check), **refuse by name** (froe refuses before the head
moves, naming the rule and the Oak code), and **inert**. Where Oak's result
depends on a Java collection's iteration order, the order is specified as an
algorithm and was checked against a store Oak wrote (§0.4).

## Sources and revisions

Oak Java is cited as `<module>` and a path below
`src/main/java/org/apache/jackrabbit/oak/`, read at the pinned commit
`4984c4cf26a7ca58ae9ce12c63190b7f492bda78` ([`README.md`](README.md)).
Every file cited was diffed against tag `jackrabbit-oak-1.90.0` (the consumer
build). Differences that matter here:

| File | Trunk (pinned) | 1.90.0 (specified) |
| --- | --- | --- |
| `oak-blob-plugins` `plugins/blob/datastore/DataStoreBlobStore.java`, `OakFileDataStore.java`, `InMemoryDataRecord.java` | `FileDataStore` and the `DataStore` SPI were moved into `oak-blob` (`spi/blob/data/`) | uses Jackrabbit's `org.apache.jackrabbit.core.data.FileDataStore` from `jackrabbit-data` **2.22.3** (the jar in the Sling image); the write path, id and layout are identical (§6) |
| `oak-segment-tar` `segment/SegmentNodeStoreService.java` | `DEFAULT_BLOB_SNAPSHOT_INTERVAL = 0` | `12 * 60 * 60` (blob-id tracker snapshots, §6.7) |
| `oak-core` `plugins/name/NameValidator.java` | longer message | same rules (WCE table) |

No other cited file differs: `plugins/name/*`, `plugins/nodetype/**`,
`security/privilege/*`, `security/authorization/permission/*`,
`plugins/version/*` (apart from WCE's `VersionEditor` message change),
`oak-security-spi` `spi/security/privilege/PrivilegeBits.java`,
`oak-store-spi` `plugins/memory/*` (except `AbstractBlob`, not used here),
`spi/commit/*`, `oak-commons` `commons/collections/SetUtils.java`,
`CollectionUtils.java`, `oak-segment-tar` `segment/Template.java`,
`PropertyTemplate.java`, `DefaultSegmentWriter.java` (import only),
`oak-jcr` `jcr/session/*`, `jcr/delegate/*` (except `UserManagerDelegator`).

Jackrabbit 2 sources (`jackrabbit-jcr-commons`, `jackrabbit-data`) are not in
the Oak checkout. They were read at Apache Jackrabbit tag `jackrabbit-2.22.3`
(commit `5dce857600dae10e562ff3fe24547ee574cc2412`), the version the Sling
feature bundles, and the load-bearing constants were cross-checked with
`javap -c` against the image's jars
(`jackrabbit-jcr-commons-2.22.3.jar`: `Text.escapeIllegalJcrChars` uses
`"%/:[]*|\t\r\n"`; `jackrabbit-data-2.22.3.jar`: `AbstractDataStore.DIGEST`
defaults to `"SHA-256"`). Cited as `jackrabbit-jcr-commons`
`commons/cnd/CndImporter.java` (below `org/apache/jackrabbit/`) and
`jackrabbit-data` `core/data/FileDataStore.java`.

The Sling side is the pinned image of WCE §Sources: its `oak_tar` feature
configures `org.apache.jackrabbit.oak.segment.SegmentNodeStoreService` with
only `name = "Default NodeStore"` — no `customBlobStore`, and no
`FileDataStore`/`S3DataStore` configuration — so **the interop store keeps
every binary in segments** (§6.1).

Builds on, without repeating: WCE (the hook chain, §1.6; `TypeEditor`, §5.1;
the refusal table, §3.12), [`write-record-writers.md`](write-record-writers.md)
(**WRW**: `BLOB_ID` records §3.6, binary streams §3.5, map entry order §5.1),
[`index-property-storage.md`](index-property-storage.md) (**IPS**).

---

## 0. Orders that leak into stored values

Several stored multi-values below are built by iterating Java collections.
froe must reproduce three orders exactly.

### 0.1 Template order `T`

`oak-segment-tar` `segment/Template.java` (constructor) stores
`jcr:primaryType`, then `jcr:mixinTypes`, then every other property sorted by
`PropertyTemplate.compareTo` = `name.hashCode()` (signed `int`), then name,
then type. `SegmentNodeState.getProperties()` returns them in that order.
Every `after` state a whiteboard editor's builder starts from is a
`SegmentNodeState`: `scheduler/Commit.apply` passes `changes.getNodeState()`
(a `SegmentNodeBuilder.getNodeState()`, which always writes and returns a
`SegmentNodeState`), and each `EditorHook.processCommit` returns
`builder.getNodeState()` of a builder over the previous result.

### 0.2 Child-map order `M`

`SegmentNodeState.getChildNodeNames()` iterates the stored child map in
record order (WRW §5.1: hash, then name). Because a builder over an unmodified
segment node returns `base.getChildNodeNames()` unchanged
(`oak-store-spi` `plugins/memory/ModifiedNodeState.getChildNodeNames`,
"shortcut"), any loop over an untouched builder's children sees `M`. froe
computes `M` from the map it writes for the `after` state.

### 0.3 Hash-set and hash-map order `H(cap, insertion)`

`java.util.HashMap`/`HashSet` iterate buckets in ascending index
`(h ^ (h >>> 16)) & (cap − 1)` with `h = String.hashCode()`; within a bucket,
in insertion order. Resizes split buckets preserving relative order, and the
copy constructor inserts in source iteration order, so the in-bucket order is
always first-insertion order. The one exception is a *treeified* bin (a bucket
reaching 9 entries in a table of at least 64): `TreeNode.putTreeVal` links a
new node after its tree parent, not at the end. froe must refuse, naming
**R-hash-order**, if any bucket of a set or map it simulates would reach 9
entries (never observed with real names, but not excluded by source).

Capacities: `new HashMap<>()`/`new HashSet<>()` start at 16 and double while
`size > 0.75·cap`; `SetUtils.toSet(T...)` (`oak-commons`
`commons/collections/SetUtils.java`) presizes with
`CollectionUtils.ensureCapacity(n) = 1 + (int)(n / 0.75f)`, i.e. table size
`tableSizeFor(that)`, threshold `(int)(cap·0.75)`; the copy constructor
`new HashMap<>(m)` sizes `tableSizeFor((int)(m.size()/0.75f + 1.0f))`. The
final capacity is the smallest power of two ≥ the initial one with
`size ≤ threshold(cap)` (`threshold(2) = 1`, `threshold(4) = 3`,
`threshold(8) = 6`, then `0.75·cap`).

### 0.4 Empirical check

Against the store Oak wrote in the interop run (`interop/content-edit/oak`):

* `rep:nsdata`'s `rep:prefixes` and `rep:uris` (§2.3) were recomputed from
  `rep:namespaces`' properties in `T` order with the §2.3 algorithm in
  `jshell` and matched value for value;
* `nt:base`'s `rep:primarySubtypes` (70 names) is exactly the subsequence of
  the §3.3 `H` order of all 102 type names — and is **not** the `M` order.

---

## 1. `/jcr:system` through a plain session

### 1.1 The definitions (`oak-core` `src/main/resources/org/apache/jackrabbit/oak/builtin_nodetypes.cnd`)

```
[rep:root] > nt:unstructured
  + jcr:system (rep:system) = rep:system mandatory IGNORE
[rep:system]
  orderable
  + jcr:versionStorage (rep:versionStorage) = rep:versionStorage mandatory protected ABORT
  + jcr:nodeTypes (rep:nodeTypes) = rep:nodeTypes mandatory protected ABORT
  + jcr:activities (rep:Activities) = rep:Activities mandatory protected ABORT
  + jcr:configurations (rep:Configurations) = rep:Configurations protected ABORT
  + * (nt:base) = nt:base IGNORE
  + rep:privileges (rep:Privileges) = rep:Privileges protected ABORT
```

`rep:system` declares no properties of its own (only `nt:base`'s). Its
residual child definition is **unprotected**, and `rep:namespaces`
(`rep:Unstructured`) and `rep:permissionStore` (`rep:PermissionStore`) are
matched by it — they have no named definition. In the pinned store
`/jcr:system` has the children `rep:privileges`, `jcr:versionStorage`,
`rep:permissionStore`, `jcr:activities`, `jcr:nodeTypes`, `rep:namespaces`,
and no `:childOrder`.

Below them: `rep:versionStorage`, `rep:nodeTypes`, `rep:Activities`,
`rep:Privileges` and `rep:PermissionStore` declare only **protected** child
definitions; `rep:Configurations`' residual children are unprotected but its
node is protected; `nt:nodeType`/`rep:NodeType` declare only protected
properties and children; `rep:Unstructured` declares unprotected residual
properties and children.

### 1.2 What the session layer checks (`oak-jcr`)

* `jcr/delegate/NodeDelegate.isProtected()` — a node is protected iff its
  *parent's* effective type lists its name in `rep:protectedChildNodes`, or a
  protected residual child definition matches it (§3.3 compiles both).
* `jcr/session/ItemImpl.ItemWriteOperation.checkPreconditions` refuses with
  `ConstraintViolationException("Item is protected.")` when the item the call
  is made **on** is protected. `Node.addNode`, `setProperty`, `addMixin`,
  `removeMixin`, `setMixins`, `orderBefore`, `Item.remove` are such
  operations. `NodeImpl.addNode` checks only the node it is called on: the
  **new child's definition is not checked for protection**
  (`TreeUtil.addChild(parent, name, type, typeRoot, userID)` checks existence,
  abstractness and mixin-ness only).
* `NodeDelegate.setProperty` additionally refuses
  `"Property is protected"` when the matching property definition is protected.
* `SessionImpl.move` requires the source's and the destination's **parents**
  unprotected (`SessionDelegate.checkProtectedNode`); `SessionImpl.removeItem`
  requires the item unprotected; `WorkspaceImpl.copy` checks only the
  destination's parent. *Correction (plan 0012):* a copy **out of**
  `jcr:versionStorage` still fails for frozen nodes, versions and histories:
  `WorkspaceDelegate.WorkspaceCopy` creates the destination with
  `TreeUtil.addChild`, which autocreates the type's mandatory items before
  any source property is copied, and `jcr:frozenPrimaryType`,
  `jcr:frozenUuid`, `jcr:versionableUuid` and `jcr:childVersionHistory`
  have no default — `RepositoryException("Unable to auto-create value for
  …")` (`write-versioning.md` §4.7). froe names that failure, and copies
  what Oak accepts (a `jcr:versionLabels` node, an empty intermediate) as
  Oak copies it.

### 1.3 What the commit chain refuses under `/jcr:system`

| Subtree | Hook | Effect |
| --- | --- | --- |
| `rep:namespaces` | `NamespaceEditor` (§2) | validates mapping properties; rebuilds `rep:nsdata` |
| `jcr:nodeTypes` | `TypeEditorProvider` registration (§3) | compiles the registry; may scan the repository |
| `rep:privileges` | `PrivilegeValidator` (§4.3), `JcrAllCommitHook` (§4.4) | — |
| `rep:permissionStore` | `PermissionStoreValidatorProvider`: `SubtreeValidator(FailingValidator("Constraint", 41, "Attempt to modify permission store."), jcr:system, rep:permissionStore)` (`oak-core` `security/authorization/permission/`) | **any** property or child added, changed or deleted at or below it — including deleting or re-adding the node itself (the deleted subtree is diffed against `MISSING_NODE`) — fails `Constraint 41` |
| `jcr:versionStorage` | `VersionEditorProvider` → `SubtreeEditor(VersionStorageEditor, jcr:system, jcr:versionStorage)` (`oak-core` `plugins/version/`); `PermissionValidator` `ACCESS 21`/`22` | WCE R-version |
| `/jcr:system` itself | `TypeEditor` | removing it (or moving it away) fails code 26 (mandatory child of `rep:root`) |

### 1.4 The resulting permitted set

An administrative session (`PermissionValidator` grants everything,
WCE §3.8) can do exactly this under `/jcr:system`; everything else there is
refused by §1.2 or §1.3:

| Target | Session | Commit | Disposition |
| --- | --- | --- | --- |
| `/jcr:system`: add/remove mixins and set the properties those mixins define; `orderBefore` among its children | allowed (node unprotected; `rep:system` is orderable) | `TypeEditor`; `:childOrder` per WCE §5.4 | **reproduce** as ordinary content |
| `/jcr:system`: add a child of any name not present — **including** an absent protected name such as `jcr:configurations` (§1.2: child protection is not checked) | allowed | `TypeEditor` (the named definition fixes the type: `rep:Configurations`) | **reproduce** |
| a residual child other than `rep:namespaces`/`rep:permissionStore`, and anything inside it: every content operation | allowed | the ordinary chain (WCE) | **reproduce**; WCE's other predicates still apply inside it |
| move/copy into `/jcr:system` (destination parent unprotected), move out of a residual child, copy out of anywhere under `/jcr:system` | allowed (copy checks the destination parent only) | ordinary chain | **reproduce** under WCE's move/copy rules and predicates |
| `rep:namespaces`: add or remove a mapping property, edit `rep:nsdata`, add other children | allowed | `NamespaceEditor` (§2.4) | **reproduce** |
| `rep:namespaces`: change a mapping, add a mixin, remove or move the node | allowed by the session | `NAMESPACE 5`/`4` | refuse, naming the code |
| `rep:permissionStore`: any change at or below it, including removal, a mixin, a move | session refuses below it; allows on the node itself | `Constraint 41` | refuse |
| `jcr:versionStorage`, `jcr:activities`, `jcr:configurations` (once present), `jcr:nodeTypes`, `rep:privileges`: any item operation on or below them; moving into or out of them; removing them | `Item is protected` | — | refuse (**R-system-protected**); node types and privileges are reachable through §3 and §4 instead |
| `/jcr:system` removed, moved or renamed | allowed | `TypeEditor` 26 (and §1.3's validators on the deleted subtree) | refuse |

> **R-system** is replaced by:
> * **R-system-protected** — an operation whose target is at or below
>   `/jcr:system/{jcr:versionStorage, jcr:activities, jcr:configurations,
>   jcr:nodeTypes, rep:privileges}` (for `add-node`: whose parent is; for
>   `move`: whose source or destination parent is; `copy` *from* these is
>   permitted, §1.2), or that removes/moves one of them;
> * **R-permission-store** — a change to `/jcr:system/rep:permissionStore`
>   that the session lets through — removing the store, or changing its own
>   primary type or mixins — fails `PermissionStoreValidator` (Oak
>   `Constraint 41`); everything below it is protected by its node type
>   (`rep:PermissionStore`, `rep:Permissions`), so the session refuses it
>   first (`ConstraintViolationException`: *Item is protected*, *Node … is
>   protected*, *No matching property definition*; image-verified per
>   operation);
> * the `NamespaceEditor` codes of §2.4 for `rep:namespaces`;
> * WCE's `TypeEditor` reproduction for `/jcr:system` itself.

A `copy` out of version storage or the permission store is accepted by Oak
(§1.2); froe evaluates the copied subtree with WCE's predicates
(R-version, R-access-control, …), which may refuse more than Oak — see
Questions.

---

## 2. Namespace registration

### 2.1 The API path (`oak-core` `plugins/name/ReadWriteNamespaceRegistry.java`)

`Workspace.getNamespaceRegistry()` (`oak-jcr` `jcr/session/WorkspaceImpl.java`)
returns a `ReadWriteNamespaceRegistry` whose write root is
`getContentSession().getLatestRoot()` — a fresh root, **committed immediately
and independently of the session's pending changes**, which a
`refresh(true)` then rebases.

`registerNamespace(prefix, uri)`:

1. a URI without `:` (other than `internal`) is only logged;
2. `prefix` and `uri` both empty → no-op; exactly one empty →
   `NamespaceException("Cannot remap the default empty namespace")`;
3. the session's view already maps `prefix` to the same `uri` (a `STRING`) →
   no-op, **no commit**;
4. otherwise, on the fresh root: remove **every** `STRING` property of
   `/jcr:system/rep:namespaces` whose value equals `uri`, set
   `prefix = uri` (`STRING`), commit.

*Correction (plan 0012):* with no `rep:namespaces`, step 4's `setProperty`
throws `IllegalStateException("The tree for /jcr:system/rep:namespaces does
not exist")` (`MutableTree.beforeWrite`) — not a `RepositoryException`, so a
CND import does not swallow it; froe fails the batch naming it.

`unregisterNamespace(prefix)`: empty prefix → `NamespaceException`; no
property `prefix` on `rep:namespaces` → `NamespaceException("... can not be
unregistered")`; otherwise remove the property and commit. No check that the
prefix is unused.

### 2.2 The commit (`oak-core` `plugins/name/NamespaceEditor.java`, `NamespaceEditorProvider.java`)

`NamespaceEditorProvider` wraps `NamespaceEditor(before, builder)` in
`SubtreeEditor(…, jcr:system, rep:namespaces)`, so it sees only the
`rep:namespaces` node (added, changed, or deleted — `SubtreeEditor` descends
on all three). `namespaces` is the **before** state's `rep:namespaces`.

| Callback | Rule |
| --- | --- |
| `propertyAdded(p)`, `p` = `jcr:primaryType` | ignored |
| `propertyAdded(p)` | `namespaces.hasProperty(p)` → `NAMESPACE 1` "Namespace mapping already registered"; `p` contains `:` (`Namespaces.isValidPrefix`) → `NAMESPACE 4` "Not a valid namespace prefix"; `p` is an array or not `STRING` → `NAMESPACE 2`; `p.toLowerCase(Locale.ENGLISH).startsWith("xml")` and `namespaces.hasProperty("xml")` → `NAMESPACE 3` "XML prefixes are reserved"; the value is in `namespaces/rep:nsdata/rep:uris` → `NAMESPACE 5`; else `modified = true` |
| `propertyChanged` (any, `jcr:primaryType` included) | `NAMESPACE 5` "Namespace modification not allowed" |
| `propertyDeleted(p)` | `p ∈ {jcr, nt, mix, sv}` → `NAMESPACE 5`; else `modified = true` (any other prefix — `xml`, `rep`, `oak`, an in-use one — may be removed) |
| `childNodeChanged(rep:nsdata, b, a)`, `b ≠ a` | `modified = true` (system property `oak.strictIntegrityCheck`, unset under Sling, would make it `NAMESPACE 5`) |
| other child callbacks | ignored (`DefaultEditor` returns `null`) — adding or **deleting** `rep:nsdata`, or any other child, sets nothing |
| `leave` | if `modified`: `Namespaces.buildIndexNode(builder/jcr:system/rep:namespaces)` (§2.3) |

`NameValidator` (WCE §5.3) also checks the added property's name as a JCR
name, so a prefix must additionally pass `checkValidName` (a local name with
the `[n]` index rule; WCE §5.3). `TypeEditor` accepts any property on
`rep:Unstructured`. The order of the two editors in the whiteboard is
unspecified (WCE §1.4); both only refuse, so the batch is refused either way.

Combining §2.1 with §2.2, **the registry accepts a registration only for a
prefix not yet mapped, with a URI not yet mapped**: re-mapping a prefix is a
`propertyChanged` (`NAMESPACE 5`), and mapping a registered URI to a new
prefix removes the old property and adds the new one, whose value is still in
the before `rep:uris` (`NAMESPACE 5`).

### 2.3 `rep:nsdata`, byte for byte (`oak-core` `plugins/name/Namespaces.buildIndexNode`, `collectNamespaces`, `encodeUri`)

Input: the properties of the **after** `rep:namespaces` in `T` order (§0.1;
the editor's builder has not touched them).

1. `nsmap = new HashMap<String,String>()`; for each property in `T` order
   whose type is `STRING` and whose name contains no `:`:
   `nsmap.put(name, value)`.
2. `prefixes = SetUtils.toSet("")` (capacity `tableSizeFor(2) = 2`);
   `prefixes.addAll(nsmap.keySet())` (in `nsmap` order).
3. `uris = SetUtils.toSet("")`; `uris.addAll(nsmap.values())` (in `nsmap`
   order).
4. `rep:nsdata` is **replaced** (`setChildNode`) by a node with
   * `jcr:primaryType` = `rep:Unstructured` (`NAME`);
   * `rep:prefixes` = `prefixes` in iteration order (`STRINGS`);
   * `rep:uris` = `uris` in iteration order (`STRINGS`);
   * for each `(prefix, uri)` in `nsmap` order: a `STRING` property named
     `encodeUri(uri)` with value `prefix` (a later entry overwrites an earlier
     one with the same encoded name).

All three iteration orders are §0.3's `H`. `encodeUri(uri)` is Jackrabbit's
`Text.escapeIllegalJcrChars`: each UTF-16 unit `c` is replaced by `%` plus
two **upper-case** hex digits of `c` when `c ∈ "%/:[]*|\t\r\n"`, or `c = '.'`
and the URI is shorter than 3 units, or `c = ' '` at the first or last
position; every other unit is copied. Example from the pinned store:
`http://www.jcp.org/jcr/1.0` → `http%3A%2F%2Fwww.jcp.org%2Fjcr%2F1.0`.

`rep:nsdata` has no children. Node and property order inside the record are
froe's ordinary template rules.

### 2.4 Disposition

**Reproduce**, for both entry points:

* op `register-namespace` (§2.6) = §2.1 steps 2–4 then §2.2 on the result;
* op `unregister-namespace` = §2.1's checks then §2.2;
* item edits of `rep:namespaces` through `set`/`remove-property`/`add-node`/
  `remove-node` = §2.2 directly (the session allows them, §1.4).

froe evaluates §2.2's callbacks against the before state of the commit they
belong to (§5), rebuilds `rep:nsdata` per §2.3 when `modified`, and leaves it
alone otherwise (so deleting it, with no mapping change, deletes it, as Oak
does). froe's `NameValidator` reproduction must accept a prefix that is
registered in the **after** `rep:namespaces` properties even if absent from
`rep:nsdata` — `NameValidator.contains` checks both (`oak-core`
`plugins/name/NameValidator.java`), which is what lets content added after a
registration use the new prefix.

### 2.5 What Oak refuses

`NamespaceException` (empty prefix or URI, §2.1; unregistering an unmapped
prefix); `NAMESPACE 1`–`5` (§2.2); `NAME 1`–`3` (`NameValidator`). Refused
names: `NS-1` … `NS-5` mirror the codes.

### 2.6 Proposed operations

```json
{"op":"register-namespace","prefix":"ex","uri":"http://example.com/ns/1.0"}
{"op":"unregister-namespace","prefix":"ex"}
```

---

## 3. Node type registration

### 3.1 The API path (`oak-core` `plugins/nodetype/write/ReadWriteNodeTypeManager.java`)

`registerNodeTypes(ntds, allowUpdate)` takes a fresh latest root (as §2.1),
creates `/jcr:system/jcr:nodeTypes` if missing (*correction (plan 0012):*
`getOrCreateNodeTypes` adds `jcr:system` and `jcr:nodeTypes` bare through
`Tree.addChild`; `TypeEditor` writes their default primary types into its
builder but validates the reported after state without them, so the commit
fails `CONSTRAINT 21` (*correction, task 1210*: `write-session-semantics.md`
§8.3);
`unregisterNodeTypes` with no registry throws `NoSuchNodeTypeException("Node
types can not be unregistered.")` — froe reproduces both), calls
`NodeTypeTemplateImpl.writeTo(types, allowUpdate)` for each definition (a
non-`NodeTypeTemplateImpl` is first copied into one), and commits **once** for
the whole array. `registerNodeType(ntd, allowUpdate)` is a one-element array.
`unregisterNodeType(name)` / `unregisterNodeTypes(names)` remove the type
nodes (each must exist, else `NoSuchNodeTypeException`) and commit once.

### 3.2 The nodes written (`plugins/nodetype/write/NodeTypeTemplateImpl.writeTo`, `ItemDefinitionTemplate.writeTo`, `PropertyDefinitionTemplateImpl.writeTo`, `NodeDefinitionTemplateImpl.writeTo`)

Type node `/jcr:system/jcr:nodeTypes/<oak name>`:

* new: `jcr:primaryType = nt:nodeType` (`NAME`); existing and `!allowUpdate` →
  `NodeTypeExistsException`; existing and `allowUpdate` → kept as is
  (normally `rep:NodeType`, with its compiled items still present until §3.3);
* `jcr:nodeTypeName` (`NAME`); `jcr:supertypes` = declared supertypes in
  declared order (`NAMES`), **removed** when none are declared;
  `jcr:isAbstract`, `jcr:isQueryable`, `jcr:isMixin`,
  `jcr:hasOrderableChildNodes` (`BOOLEAN`); `jcr:primaryItemName` (`NAME`)
  or removed;
* every existing child named `jcr:propertyDefinition` or
  `jcr:propertyDefinition[…` is removed, then one child per property
  definition, in declared order, named `jcr:propertyDefinition`,
  `jcr:propertyDefinition[2]`, `[3]`, …, with
  `jcr:primaryType = nt:propertyDefinition`; likewise
  `jcr:childNodeDefinition[n]` with `nt:childNodeDefinition`.

Every definition child: `jcr:name` (`NAME`, absent for residual `*`),
`jcr:autoCreated`, `jcr:mandatory`, `jcr:protected` (`BOOLEAN`),
`jcr:onParentVersion` (`STRING`: `COPY`, `VERSION`, `INITIALIZE`, `COMPUTE`,
`IGNORE`, `ABORT`). A property definition adds `jcr:requiredType`
(`STRING`, `PropertyType.nameFromValue(t).toUpperCase(Locale.ENGLISH)`, e.g.
`WEAKREFERENCE`, `UNDEFINED`), `jcr:multiple`, `jcr:isFullTextSearchable`,
`jcr:isQueryOrderable` (`BOOLEAN`), `jcr:availableQueryOperators` (`NAMES`,
the operator constants verbatim, default all seven in the order
`jcr.operator.equal.to`, `…greater.than`, `…greater.than.or.equal.to`,
`…less.than`, `…less.than.or.equal.to`, `…like`, `…not.equal.to`),
`jcr:valueConstraints` (`STRINGS`, or removed when the template's array is
`null`), `jcr:defaultValues` (or removed when `null`) — built by
`PropertyStates.createProperty(name, values)` (`oak-store-spi`
`plugins/memory/PropertyStates.java`): the array type of the **first** value,
and `STRINGS` when the array is empty. A child-node definition adds
`jcr:sameNameSiblings` (`BOOLEAN`), `jcr:requiredPrimaryTypes` (`NAMES`, as
given — **an empty array stays empty**) and `jcr:defaultPrimaryType` (`NAME`)
or removed.

Template defaults for a programmatic template: required type `STRING`,
`onParentVersion COPY`, full-text and query-orderable `true`, constraints and
default values `null`. Names are mapped JCR→Oak and validated with
`oak-core-spi` `namepath/JcrNameParser` (non-empty; not `.`/`..`; prefix an
XML NCName and registered — or `{uri}local` with a registered URI; no
`[`, `]`, `*`, `|`; non-empty local name) else
`ConstraintViolationException("Invalid name: …")`.

None of these nodes is orderable and none gets `:childOrder`
(`MutableTree.addChild` adds one only under a parent that already has it).

### 3.3 The commit: `TypeEditorProvider` (`oak-core` `plugins/nodetype/TypeEditorProvider.java`, `TypeRegistration.java`)

`getRootEditor` diffs `after/jcr:system/jcr:nodeTypes` against `before`'s
with `TypeRegistration`, which records **added** (`childNodeAdded`),
**changed** (`childNodeChanged` with `!before.equals(after)` — full node-state
equality, compiled items included) and **removed** type names. If any, it
calls `apply(builder)` and continues as §3.4.

`apply(builder)`, on `types = builder/jcr:system/jcr:nodeTypes`:

**Loop 1** — for each type name in `M` order (§0.2; the builder is untouched
so far), `validateAndCompileType`:

1. `jcr:nodeTypeName` absent or ≠ the node name → `CONSTRAINT 34`;
2. set `jcr:primaryType = rep:NodeType`; **remove** `rep:supertypes`; set
   `rep:primarySubtypes`, `rep:mandatoryProperties`,
   `rep:mandatoryChildNodes`, `rep:protectedProperties`,
   `rep:protectedChildNodes`, `rep:namedSingleValuedProperties` to empty
   `NAMES`; `rep:hasProtectedResidualProperties` and
   `rep:hasProtectedResidualChildNodes` to `false`; remove the four children
   `rep:namedPropertyDefinitions`, `rep:residualPropertyDefinitions`,
   `rep:namedChildNodeDefinitions`, `rep:residualChildNodeDefinitions`.
   **`rep:mixinSubtypes` is neither reset nor removed** — it only ever grows
   (stale names of removed types stay);
3. for each child of the type node in that node's `M` order (the snapshot is
   taken after step 2's removals, so it holds the definition children): a
   name starting with `jcr:propertyDefinition` → property compile, a name
   starting with `jcr:childNodeDefinition` → child compile, others ignored.

The first write to a type (step 2) inserts it into the `types` builder's
`HashMap` of modified children (`oak-store-spi`
`plugins/memory/MutableNodeState.nodes`), so after loop 1 that map holds every
type in loop-1 order.

*Property compile* (`validateAndCompilePropertyDefinition`), `d` the
definition, `n = d/jcr:name`:

* named: escaped name `e` = `rep:primaryType` for `jcr:primaryType`,
  `rep:mixinTypes` for `jcr:mixinTypes`, `rep:uuid` for `jcr:uuid`, else `n`;
  container `rep:namedPropertyDefinitions` (`jcr:primaryType =
  rep:NamedPropertyDefinitions`) / `e`; `jcr:mandatory` → append `n` to
  `rep:mandatoryProperties`; `jcr:protected` → append `n` to
  `rep:protectedProperties` (append = `addNameToList`: add at the end unless
  present);
* residual: container `rep:residualPropertyDefinitions`; `jcr:protected` →
  `rep:hasProtectedResidualProperties = true`;
* container gets `jcr:primaryType = rep:PropertyDefinitions`;
* key `k` = `jcr:requiredType` read as `STRING` (`UNDEFINED` if absent);
  multiple → `BINARIES` for `BINARY`, else `k + "S"`; single and named →
  append `n` to `rep:namedSingleValuedProperties`;
* `container/k` is **set** (overwriting an earlier same-key definition of the
  same type: the later one in `M` order wins) to a copy of `d` with
  `jcr:primaryType = rep:PropertyDefinition` and
  `rep:declaringNodeType = <type name>` (`NAME`).

*Child compile* (`validateAndCompileChildNodeDefinition`):

* named: container `rep:namedChildNodeDefinitions`
  (`rep:NamedChildNodeDefinitions`) / `n`; mandatory → append to
  `rep:mandatoryChildNodes`; protected → append to `rep:protectedChildNodes`;
  residual: container `rep:residualChildNodeDefinitions`, protected →
  `rep:hasProtectedResidualChildNodes = true`; container gets
  `jcr:primaryType = rep:ChildNodeDefinitions`;
* for each required primary type `r` in value order: no type `r` in the
  registry → `Constraint 33` "Unknown required primary type"; else, if
  `container/r` does not exist yet, set it to a copy of `d` with
  `jcr:primaryType = rep:ChildNodeDefinition` and
  `rep:declaringNodeType` (the **first** definition wins). An empty
  `jcr:requiredPrimaryTypes` compiles to nothing — such a definition can never
  match a child.

**Loop 2** — iterate the type names again. The builder's names are now all in
the modified map, so `ModifiedNodeState.getChildNodeNames` yields the
`HashMap` copy's order: **`H`** with `cap = tableSizeFor((int)(N/0.75f + 1))`,
`N` the number of types, in-bucket order = loop-1 (`M`) order. For each:
`mergeSupertypes(type)` then `ensureNtBase(type)`.

`mergeSupertypes(T)` runs only if `T` has no `rep:supertypes` (the visit mark
loop 1 removed): set `rep:supertypes = []`; for each `S` in `jcr:supertypes`
in value order: no type `S` → `CONSTRAINT 35` "Missing supertype"; else
`mergeSupertypes(S)` (recursively), then `mergeSupertype(T, S)`. Then, if `T`
is not a mixin, `rep:supertypes` lacks `nt:base` and `T ≠ nt:base`:
`mergeSupertypes(nt:base)`, `mergeSupertype(T, nt:base)` (`CONSTRAINT 35` if
`nt:base` is missing). **There is no cycle check**: a type already marked is
merged with whatever partial lists it has (Oak accepts circular inheritance;
froe reproduces the same recursion and marking).

`mergeSupertype(T, S)`: append `S` to `T/rep:supertypes`; then for
`rep:supertypes`, `rep:mandatoryProperties`, `rep:mandatoryChildNodes`,
`rep:protectedProperties`, `rep:protectedChildNodes`,
`rep:namedSingleValuedProperties`: `T`'s list as a linked set followed by
`S`'s values not already present (`mergeNameList`); `S`'s
`rep:hasProtectedResidual{Properties,ChildNodes} = true` → set on `T`; then
`mergeSubtree` of `rep:namedPropertyDefinitions` (depth 2),
`rep:residualPropertyDefinitions` (1), `rep:namedChildNodeDefinitions` (2),
`rep:residualChildNodeDefinitions` (1): a subtree `T` lacks is copied whole
from `S`; otherwise recurse into `S`'s children, down to the given depth,
copying what `T` lacks. **`T`'s own definitions win, then supertypes in
depth-first declared order**; copies keep the supertype's
`rep:declaringNodeType`.

`ensureNtBase(T)` (not a mixin, not `nt:base`): no `jcr:supertypes` → set
`jcr:supertypes = [nt:base]`; all declared supertypes mixins → **append**
`nt:base` to `jcr:supertypes`. (This persists; `CndImporter` already
*prepends* `nt:base` in that case, §3.7, so CND-registered types arrive with
it.)

**Loop 3** — names again in `H` order; for each `T` with list
`L = rep:mixinSubtypes` if `T` is a mixin else `rep:primarySubtypes`: for each
`S` in `T/rep:supertypes`, append `T` to `S/L`. Hence
`rep:primarySubtypes` of every type is rebuilt in `H` order, and new names are
appended to the never-reset `rep:mixinSubtypes` in `H` order.

The compiled items are builder writes: no editor in this commit validates
them. The `after` diff the commit's `TypeEditor` walks (WCE §5.1) is the
*uncompiled* one, validated against the compiled `afterTypes`; its added type
nodes are `nt:nodeType` trees, which the template always fills validly —
**but** `nt:propertyDefinition`'s `jcr:requiredType` and
`jcr:onParentVersion` carry `STRING` value constraints (`'COPY'`, `'STRING'`,
…), which WCE §5.1.5 refuses as **R-type-constraint**. These constraints are
literal words; a regular expression made only of `[A-Za-z0-9_]` matches
exactly its own text, so froe must evaluate such constraints as string
equality (extending WCE §5.1.5) or every registration is refused.

### 3.4 Triviality and the repository scan

After `apply`, `getModifiedTypes(beforeTypes)` = changed ∪ removed types plus
the **before** registry's `rep:primarySubtypes` and `rep:mixinSubtypes` of
each. Purely added types are not in it. For each modified type,
`isTrivialChange(ntBefore, ntAfter, t)` with read-only managers over the
before root and the **uncompiled** after root:

* absent before → trivial; absent after (removed) → **not** trivial;
* else `NodeTypeDefDiff.create(before, after)` (`plugins/nodetype/NodeTypeDefDiff.java`):
  `NONE` or `TRIVIAL` → trivial; `MAJOR` → not.

If any modified type is not trivial, Oak runs
`EditorDiff.process(VisibleEditor(TypeEditor(callback, modifiedTypes,
afterTypes, …, builder)), MISSING_NODE, after)` — every visible node of the
repository as an addition — and fails the commit with the first violation.

`NodeTypeDefDiff` (both sides `NodeTypeImpl`; `NodeTypeImpl.equals` compares
the CND rendering, and `ItemDefinitionImpl.equals` compares **only the
declaring node type**). Since a changed type's two renderings differ, every
pair of definitions compares unequal; and since all definitions of one type
share one declaring type, any two of the new type's definitions compare equal
to each other. The result is `MAJOR` iff any of:

1. declared supertype sets, `nt:base` removed, differ;
2. `isMixin` differs;
3. `isAbstract` was `true` and is now `false`;
4. property definitions, keyed by (declaring type, name, residual) in a
   `HashMap` — a later declared definition with the same key **replaces** an
   earlier one (so of `- * multiple` and `- *`, only the later-declared
   residual is compared): a key removed; a key added with `mandatory`; a key
   kept where `mandatory` became true; else, value-constraint sets differ and
   the new set is non-empty and (the old is empty or the new does not contain
   all old); else required type changed to anything but `UNDEFINED`; else
   `multiple` became `false`;
5. child-node definitions, grouped by (declaring type, name): per group, the
   single result kept by `ChildNodeDefDiffs` — the **minimum** type among all
   old×new pair diffs, plus removal diffs if the new group is smaller and
   addition diffs if the old is smaller (the equality quirk above makes every
   further candidate "already matched") — is `MAJOR`. Pair diff: mandatory
   became true → `MAJOR`; else `TRIVIAL`, then SNS true→false → `MAJOR`, then
   required-type sets (minus `nt:base`) differ and old ⊉ new → `MAJOR`.
   Added: `MAJOR` iff mandatory; removed: `MAJOR`.

Scan semantics (`plugins/nodetype/TypeEditor.java`): a node is *checked*
(`checkThisNode`) iff its primary type or one of its mixins — direct names
only — is in `modifiedTypes`; a checked node gets the full added-node
treatment (WCE §5.1.3, including `isValidChildNode` of each child). But
`createEffectiveType` runs for **every** visited node, checked or not: any
node anywhere whose primary type is missing, a mixin, or abstract (except as
its parent's default), or whose mixin is missing, not a mixin, or abstract,
fails the scan (codes 1, 2, 5, 6, 7). A node without `jcr:primaryType` gets
`effective.getDefaultType(name)` **written** into the commit's builder (code 4
if none) — the candidates are iterated in the order of the registry
`TypeRegistration.apply` leaves in memory. **Correction (plan 0012):** that
order is reproduced, and R-no-primary withdrawn. Every compiled definition list
(`rep:namedChildNodeDefinitions/<name>`, `rep:residualChildNodeDefinitions`) is
a `MemoryNodeBuilder` child whose `MutableNodeState.nodes` is a fresh
`HashMap` (`validateAndCompileType` removes and recreates it); its snapshot's
`getChildNodeEntries` iterates a `HashMap` copy with the same keys. So a list
iterates as a `java.util.HashMap` into which its keys (the required types) were
put in this order: the type's own definitions, in compile order, each
`jcr:requiredPrimaryTypes` value not yet present; then, for each supertype
`mergeSupertypes` merges (declared order, then `nt:base`), the supertype's keys
the type lacks, in the supertype's own iteration order (`mergeSubtree` either
copies the supertype's list into a fresh map or adds the missing keys one by
one — the same sequence). `compile` records those sequences and the scan's
registry reorders each list by them (`NodeTypeRegistry::in_memory`); the first
definition with a default (named before residual, types in order) wins, as
`getDefaultType` returns it. The root's missing primary type is code 1.

The property definition lists (`rep:namedPropertyDefinitions/<escaped name>`,
`rep:residualPropertyDefinitions`, keyed by `STRING`, `LONGS`, …) are built the
same way — `setChildNode(key, …)` of a key already present keeps its place, as
`HashMap.put` does — and their order is recorded too: `getDefinition` returns
the **first mandatory** named definition in that order when no key matches
(OAK-822). `getDefinition`'s key lookups and `isValidChildNode` do not depend
on the order.

**Every commit that changes the types, scanning or not.** `TypeEditorProvider`
hands the in-memory registry (`afterTypes = registration.apply(builder)`) to
the ordinary `TypeEditor` too, so froe's hooks read the recorded order whenever
`compile` ran (`Hooks::with_definition_orders`), not only in the scan. Which
commits that reaches: registry calls are save boundaries, each its own commit,
and item edits below `/jcr:nodeTypes` are refused (R-system-protected), so a
commit that changes the types carries only the registry call's own writes. Every
node those write has a primary type (`nt:nodeType`, `nt:propertyDefinition`,
`nt:childNodeDefinition`, the namespace and privilege nodes), so
`getDefaultType` is never asked there; `getDefinition`'s mandatory fallback is,
when a built-in definition type was re-registered with two mandatory
definitions of one name — reproduced by the same order.

### 3.5 Re-registration and unregistration

* **Re-registration** (`allowUpdate`): §3.2 rewrites the type node in place;
  if the result equals the stored node, nothing is modified and nothing is
  compiled. Otherwise the type is *changed*: everything recompiles (§3.3) and
  §3.4 decides whether the whole repository is scanned.
* **Unregistration**: the type node is removed. Loop 2 fails with
  `CONSTRAINT 35` for a remaining type that declares it as a supertype, loop 1
  with `Constraint 33` for a child definition requiring it (a
  `jcr:defaultPrimaryType` naming it is **not** checked). The type is
  removed-hence-not-trivial, so the scan runs with it and its before-subtypes
  in `modifiedTypes`; any node in the repository using it fails
  `createEffectiveType` (code 1 or 5). Its name stays in other types'
  `rep:mixinSubtypes`. Built-in types are not special: an unused type with no
  dependents can be unregistered.

### 3.6 Disposition

**Reproduce** §3.2–§3.5 completely: the written definition nodes, the
three-loop compilation with its `M`/`H` orders, triviality, and the scan.
The scan reads every visible node; froe performs it only when §3.4 says Oak
does (a froe-side "always scan" would refuse changes Oak accepts as trivial
over invalid content), and reports its progress. Raw item edits under
`jcr:nodeTypes` stay refused (**R-system-protected**, §1.4).

### 3.7 CND (`jackrabbit-jcr-commons` `commons/cnd/CndImporter.java`, `TemplateBuilderFactory.java`, `CompactNodeTypeDefReader.java`, `Lexer.java`)

`CndImporter.registerNodeTypes(reader, session[, reregisterExisting = false])`:

1. Parse. Each `<prefix = uri>` declaration (they must precede all types)
   calls `NamespaceRegistry.registerNamespace(prefix, uri)` **immediately** —
   one §2 commit each — and **ignores any `RepositoryException`**, so a
   conflicting declaration is silently skipped and names using it then fail
   to resolve.
2. Each `[name] > supertypes options items` becomes a
   `NodeTypeTemplateImpl` via the node type manager. Parser defaults
   (`CompactNodeTypeDefReader.parse`, `doItemDefs`): type not orderable, not
   mixin, not abstract, **queryable**; property: not autocreated/mandatory/
   multiple/protected, `COPY`, **`STRING`**, full-text and query-orderable;
   child: no SNS, not autocreated/mandatory/protected, `COPY`. The builders
   always set value constraints, default values and required primary types to
   arrays (possibly empty), so a CND-registered definition always stores
   `jcr:valueConstraints`, `jcr:defaultValues` (empty → `STRINGS []`) and
   `jcr:requiredPrimaryTypes` (empty if no `( … )` is given — such a child
   definition never matches, §3.3). Default values are converted at parse
   time with the session value factory for the required type in force *when
   the `=` is read* (`oak-store-spi` `plugins/value/jcr/PartialValueFactory.createValue(String, int)`):
   `UNDEFINED` fails ("Invalid type"), `DATE` keeps the given text after an
   `ISO8601.parse` check, `NAME`/`PATH` are mapped to Oak form, `REFERENCE`/
   `WEAKREFERENCE` must be UUIDs, `BINARY` stores the text's bytes.
   *Correction (plan 0012):* `URI` is `new URI(value)` — JDK 21's RFC 2396
   parser, ported exactly (`java/uri.rs`, replayed against 1 519 JDK
   verdicts) — and `PATH` is `NamePathMapperImpl.getOakPath` then
   `JcrPathParser.validate` (ported, `system/jcr_path.rs`): only `{uri}local`
   is resolved (`GlobalNameMapper`), so an **unregistered** prefix is
   accepted as written; `[id]` paths are kept. A failure is
   `ValueFormatException("Invalid value … for type URI")` /
   `"Invalid path"`, as Oak's. Both were refused before.
   `queryops` maps `=`, `<>`, `<`, `<=`, `>`, `>=`, `LIKE` to the constants in
   the order written.
3. Templates go into a `HashMap` by name (a duplicate definition replaces the
   earlier one); without `reregisterExisting`, already-registered names are
   **skipped silently**; for each kept primary type other than `nt:base`:
   no supertypes → `[nt:base]`; all supertypes mixins (looked up in the CND,
   else the registry — `NoSuchNodeTypeException` fails the import) →
   **`nt:base` prepended**.
4. `registerNodeTypes(templates, allowUpdate = true)` — one §3.1 commit (the
   array order, `HashMap` order, does not reach stored content: the type nodes
   live in an unordered child map).

Grammar: the lexer is `java.io.StreamTokenizer` configured by `Lexer`'s
constructor — word characters `a–z`, `A–Z`, `:`, `_` plus the tokenizer's
defaults (bytes 160–255), number parsing **left on** (an unquoted token
starting with a digit, `.` or `-`… becomes a number rendered by
`String.valueOf(double)`), `'`/`"` quoting with Java escape processing, `//`
and `/* */` comments, and `[ ] > , - + ( ) = <` as single-character tokens.
Keywords are compared case-insensitively (`currentTokenEquals(String[])`):
type options `orderable|ord|o`, `mixin|mix|m`, `abstract|abs|a`,
`noquery|nq`, `query|q`, `primaryitem|!` *name*; property attributes
`primary|pri|!`, `autocreated|aut|a`, `mandatory|man|m`,
`protected|pro|p`, `multiple|mul|*`, `queryops|qop` *'list'*,
`nofulltext|nof`, `noqueryorder|nqord`, and the OPV words; child attributes
the same with `sns|*|multiple` instead of `multiple`, `queryops`,
`nofulltext`, `noqueryorder`; types `STRING BINARY LONG DECIMAL DOUBLE
BOOLEAN DATE NAME PATH URI REFERENCE WEAKREFERENCE UNDEFINED|*`. Order inside
a definition is fixed: property `name (type) = defaults attributes < constraints`,
child `name (required, …) = default attributes`.

Disposition: **reproduce** `CndImporter` semantics if froe accepts CND —
which requires a faithful port of `StreamTokenizer`'s state machine (its
number parsing and escape rules are part of what Oak accepts). A JSON form of
the templates avoids the tokenizer; both are proposed.

### 3.8 Proposed operations

```json
{"op":"register-node-types","cnd":"<ex='http://example.com/ns/1.0'>\n[ex:Thing] > nt:unstructured\n - ex:size (LONG) = '1' mandatory","reregisterExisting":false}
{"op":"register-node-types","allowUpdate":false,"types":[{"name":"ex:Tag","mixin":true,"supertypes":[],"orderable":false,"abstract":false,"queryable":true,"primaryItem":null,"properties":[{"name":"ex:label","requiredType":"String","multiple":false,"mandatory":false,"autoCreated":false,"protected":false,"onParentVersion":"COPY","valueConstraints":null,"defaultValues":null,"queryOperators":null,"fullTextSearchable":true,"queryOrderable":true}],"children":[]}]}
{"op":"unregister-node-types","names":["ex:Tag"]}
```

`cnd` follows §3.7 exactly; `types` follows `NodeTypeManager.registerNodeTypes`
(§3.1–§3.2): template defaults when a field is omitted, `null` meaning "not
set" (property removed), names in JCR form, default values typed as in
[`content-edits.md`](../content-edits.md)'s value format.

---

## 4. Privilege registration

### 4.1 The API path (`oak-core` `security/privilege/PrivilegeManagerImpl.registerPrivilege`, `PrivilegeDefinitionWriter.java`)

`JackrabbitWorkspace.getPrivilegeManager()` (`oak-jcr`
`jcr/session/WorkspaceImpl.java` → `SessionContext`) is bound to the
session's root. `registerPrivilege(name, isAbstract, aggregates)`:

* the **session** has pending changes → `InvalidItemStateException`
  (unlike §2 and §3, a privilege cannot be registered mid-session);
* empty name → `RepositoryException`; names mapped JCR→Oak; the declared
  aggregates become a linked set (order of first occurrence kept);
* a fresh latest root: `rep:privileges` missing → `RepositoryException`
  (`"Privilege store does not exist."`, reproduced since plan 0012);
  a child of that name exists → `RepositoryException("… already exists")`;
* `TreeUtil.addChild(privileges, name, rep:Privilege)` — `jcr:primaryType`
  only; `rep:isAbstract = true` (`BOOLEAN`) only when abstract;
  `rep:aggregates` (`NAMES`, the linked-set order) only when aggregates are
  declared;
* `rep:bits` (`LONGS`, always an array): a built-in name → its built-in bits;
  an aggregate → the OR of the declared privileges' bits (`PrivilegeBitsProvider.getBits`:
  unknown names **ignored**; all unknown → `RepositoryException("Illegal
  aggregation …")`); otherwise `next` — the current `rep:next`
  (`NEXT_AFTER_BUILT_INS` = 2²¹ if absent), and `next` advances;
* `rep:next` is written back (`LONGS`) — unchanged for an aggregate — and
  the root commits.

`PrivilegeBits` (`oak-security-spi` `spi/security/privilege/PrivilegeBits.java`):
a single long `b < Long.MAX_VALUE/2` advances to `b << 1`; at or above it the
value becomes the array `[b]`, whose next is computed by the array rule: last
element `< MAX/2` → shifted left; else a **new array one longer whose only
non-zero element is the last, `1`** (earlier elements zero). `asPropertyState`
writes the longs as `LONGS`. OR of arrays is element-wise with the longer
length. In the pinned store `rep:next = [2097152]` and `jcr:all`
`rep:bits = [2097151]`.

### 4.2 The commit

`PrivilegeValidatorProvider` → `SubtreeValidator(PrivilegeValidator,
jcr:system, rep:privileges)` (validators run after `IndexUpdate`, WCE §1.6);
then the post-validation `JcrAllCommitHook`.

### 4.3 `PrivilegeValidator` (`security/privilege/PrivilegeValidator.java`)

| Change | Rule |
| --- | --- |
| property added on `rep:privileges` | allowed |
| `rep:next` changed | the after value must equal `before.nextBits()` else `CONSTRAINT 43` |
| any other property changed / deleted | `CONSTRAINT 45` / `46` |
| `rep:Privilege` child changed / deleted | `CONSTRAINT 41` / `42` (no unregistration, no modification) |
| `rep:Privilege` child added | prefix of the name (`Text.getNamespacePrefix`, `""` when none) in `xml, jcr, nt, mix, xmlns, rep, sv, oak` (`oak-core-spi` `spi/namespace/NamespaceConstants.RESERVED_PREFIXES`) → `Privilege 1`; `rep:privileges` missing before → `CONSTRAINT 44`; empty `rep:bits` → `48`; **non-aggregate**: its bits already used by a registered privilege → `49`, then `rep:next` rule (`43`); **aggregate** of exactly one name → `50`; per declared name: not registered → `51`, circular → `52`; an existing aggregate with the same declared set or the same resolved set of non-aggregates (this includes `jcr:all` when the new one resolves to every non-aggregate) → `53`; bits ≠ OR of the declared bits → `53` |

### 4.4 `JcrAllCommitHook` (`security/privilege/JcrAllCommitHook.java`)

For every child added under `/jcr:system/rep:privileges` other than
`jcr:all`: append its name to `jcr:all/rep:aggregates` (`NAMES`, appended at
the end if absent); if the new privilege has no `rep:aggregates`,
`jcr:all/rep:bits` = OR of `jcr:all`'s bits and the new bits (`LONGS`).
**Correction (plan 0012):** the hook calls `nodeBuilder.child("jcr:all")`,
so a store without `jcr:all` gets one, with no primary type, filled as
above; froe no longer refuses that store. Stored bits are read with
`getValue(Type.LONG, i)`, which converts any type.

### 4.5 Disposition and operation

**Reproduce**. One `register-privilege` op is one Oak commit (§5); it must
precede every content op of the batch (§4.1's pending-changes rule).

```json
{"op":"register-privilege","name":"ex:approve","abstract":false,"aggregates":[]}
{"op":"register-privilege","name":"ex:publish","abstract":false,"aggregates":["ex:approve","jcr:read"]}
```

There is no unregistration API; raw item edits under `rep:privileges` stay
refused (**R-system-protected**; Oak `CONSTRAINT 41`/`42`/`45`/`46`).

---

## 5. Registration inside one froe batch

Each registration call above is **its own Oak commit**, made before and
independently of the session's `save()`. A JCR caller replaying a froe batch
therefore performs, in order: every registration as a separate commit, then
one `save()` of the content operations (rebased onto them). Several stored
values depend on the commit boundaries — `rep:mixinSubtypes` grows by one
append pass **per commit** (two mixin subtypes of one mixin registered by two
imports are appended in commit order, by one import in `H` order), and each
privilege advances `rep:next` once per commit.

froe reproduces this inside its single head move:

1. Registration ops (`register-namespace`, `unregister-namespace`,
   `register-node-types`, `unregister-node-types`, `register-privilege`) must
   form a **prefix** of the batch; a registration op after a content op is
   refused (**R-registration-order**) — for privileges Oak itself refuses that
   order (§4.1), and for the others the replayed order would differ from the
   written one.

   > **Correction (plan 0012).** A registration is a save boundary, like
   > `copy` and `lock`: froe stands for `save()` before it, so the session
   > has no pending changes when `registerPrivilege` checks, and the
   > content before it is committed first. R-registration-order is
   > withdrawn; content using a prefix before its registration fails in
   > `NameValidator` as in Oak.
2. Each registration op is applied as one *virtual commit* against the
   result of the previous one: the hooks it triggers (§2.2, §3.3–§3.4, §4.3–
   §4.4, and index maintenance §7) run with that commit's before and after.
   A CND op is first its namespace commits (§3.7 step 1), then one type
   commit.
3. Content ops follow as one commit against the last registration's result,
   exactly as WCE specifies.
4. The batch publishes one head. The intermediate states are not persisted;
   Oak would have left N + 1 journal entries where froe leaves one (see
   Questions).

Index deltas computed per virtual commit compose to the delta of the whole
(property-family maintenance is a function of before and after keys, IPS §4);
the approximate `:count_*` counters are drawn per virtual commit at Oak's call
sites.

---

## 6. Binaries in a store with an external blob store

### 6.1 How Oak decides (`oak-segment-tar` `segment/DefaultSegmentWriter.internalWriteStream`, WRW §3.5)

With a blob store configured (`SegmentNodeStoreService` property
`customBlobStore = true` and a bound `BlobStore` service), a binary shorter
than `binariesInlineThreshold` stays a segment value record; one of at least
that length goes to `blobStore.writeBlob(stream)` and the segment stores the
returned id as a `BLOB_ID` record (WRW §3.6). `SegmentNodeStoreService` never
calls `FileStoreBuilder.withBinariesInlineThreshold`, so the threshold is the
builder default `Segment.MEDIUM_LIMIT` = **16 512** bytes. Every `BLOB_ID`
record of a data segment — external or `0x` inline id — is added to the TAR
entry's binary-references index (`FileStore.writeSegment` →
`AbstractFileStore.readBinaryReferences`), which froe already writes
(`writer/segment_builder.rs` `register_binary_reference`).

The pinned Sling image configures **no** blob store (§Sources): every new
binary is a segment value or bulk-segment list, which froe already writes.
AEM installations typically configure `FileDataStoreService`
(`org.apache.jackrabbit.oak.plugins.blob.datastore.FileDataStore`); its
configuration lives outside the segment store.

### 6.2 Detection

The configuration is not recorded in the store. froe's current signal —
any non-empty binary-references index (`tree/binary.rs`
`uses_external_blob_store`) — proves only that a blob store *was* used; a
blob-store-configured store whose binaries were all under 16 512 bytes shows
nothing. Proposal (§6.8): the operator names the data store; with external
references present and no data store named, keep refusing
(**R-external-blob-store**).

### 6.3 `DataStoreBlobStore.writeBlob` (`oak-blob-plugins` `plugins/blob/datastore/DataStoreBlobStore.java`, 1.90.0)

* `writeStream`: read up to `minRecordLength + 1` bytes; if the stream ends
  first (length ≤ `minRecordLength`), the record is an `InMemoryDataRecord`
  whose identifier is `"0x"` + two **lower-case** hex digits per byte
  (`InMemoryDataRecord.toString`); nothing is written to disk. Otherwise
  `delegate.addRecord(prefix ++ rest)`.
* id: with `encodeLengthInId` (the `AbstractDataStoreService` property, default
  **true**) `identifier + "#" + length` (decimal), else the identifier alone
  (`BlobId.encodedValue`).
* `minRecordLength`: `OakFileDataStore` sets **4096**
  (`DEFAULT_MIN_RECORD_LENGTH`, overriding `FileDataStore`'s 100); a
  `minRecordLength` configuration property overrides it
  (`PropertiesUtil.populate`). Since the segment writer only calls
  `writeBlob` from 16 512 bytes on, an in-memory id arises only when
  `minRecordLength ≥ 16 512`; it is then at least 33 026 characters and is
  stored as a large `BLOB_ID` record (WRW §3.6, string reference).
* the blob-id tracker (`updateTracker`) is skipped for `0x` ids (§6.7).

### 6.4 `FileDataStore.addRecord` (`jackrabbit-data` `core/data/FileDataStore.java`, `AbstractDataStore.java`, 2.22.3)

1. `File.createTempFile("tmp", null, directory)` — a file `tmp<random>.tmp`
   in the data store **root**;
2. copy the stream into it through a `MessageDigest` of `DIGEST`
   (`System.getProperty("ds.digest.algorithm", "SHA-256")`); identifier =
   lower-case hex of the digest (`encodeHexString`): 64 characters for
   SHA-256 (older stores also hold 40-character SHA-1 ids, which remain
   readable);
3. target `directory/id[0..2]/id[2..4]/id[4..6]/id`; if it does not exist:
   `mkdirs` the parent and `Files.move(temp, target, ATOMIC_MOVE)`; if it
   exists: set its last-modified time to `now + 2000` ms when it is older
   than that, and delete the temporary file;
4. `target.length() != length` → `IOException("SHA-256 collision")`.

No `fsync` is performed. `directory` is the configured `path`, else
`<repository.home>/repository/datastore` (`FileDataStore.init`). Top-level
files of the root (temporaries, `repository-*` markers) are never data
records (`OakFileDataStore.getAllIdentifiers` skips them).
`CachingFileDataStore` (configuration `cacheSize > 0`) stages the same
identifier asynchronously and its `FSBackend.write` lands on the same path
(`plugins/blob/datastore/FSBackend.getFile`, temp `fsbackend*` + `renameTo`).

### 6.5 What froe writes

For a new binary of length `L` in a store with a named file data store:

* `L < 16 512`: a segment value record, as today;
* `16 512 ≤ L ≤ minRecordLength`: the `0x…#L` id (or `0x…`) as a `BLOB_ID`
  record; no file;
* otherwise: §6.4 with SHA-256 — stream to a temporary file in the data store
  root, digest, `rename` into place (or touch an existing record, checking
  its length) — then a `BLOB_ID` record `"<hex>#<L>"`.

*When* (plan 0012 review): `ValueFactory.createBinary` → `Root.createBlob`
→ `SegmentWriter.writeStream` writes the record when the value is created,
not when the session saves, so a value the same save replaces or removes
keeps its record, and so does a save that changes nothing. froe writes
each new binary value's record as its operation applies (`set`: values in
order; `add-node`: properties in order, then children depth first — the
calls the edit probe makes), and lists the ids in that order
(`StagedBatch::created_binaries`); the final tree's write finds them in
place. A batch that changes nothing writes those records and moves no head.

**Lucene index files** follow another rule (*corrected, plan 0012*): the
Lucene provider's `BlobStoreBlobFactory` hands every index file to
`writeBlob` whatever its length, so with a named data store every
`:data`/`:suggest-data` file is a `0x…` id or a record, never a segment
value record, and each record id reaches the tracker (§6.7) after the
content's, in Lucene's close order. A file Lucene writes and deletes
before the commit gets no record: whether Oak's copy-on-write copier
uploads one is thread scheduling, and froe writes the schedule in which it
does not (one Oak's own `IndexCopier` produces). The details, and the
files whose marking depends on the JVM's deleted-blob collector
(**R-lucene-active-deletion**), are in
[`index-lucene-storage.md`](index-lucene-storage.md) §4.

Durability is froe's addition, not Oak's: fsync the record and its new
directories **before** any segment referencing it is written, so a published
head never references a missing record. A refused or failed batch may leave
new records unreferenced; Oak's data store garbage collection removes them.
`--dry-run` lists the identifiers without writing.

### 6.6 S3 and Azure

`S3DataStore`/`AzureDataStore` (`oak-blob-cloud`, `oak-blob-cloud-azure`,
not in the Sling image) store a record under key
`id[0..4] + "-" + id[4..]` (`S3Backend.getKeyName`,
`AzureBlobStoreBackend.getKeyName`, identical at 1.90.0) in a bucket or
container, and their `init` contacts the service
(`S3Backend.createBucketIfNeeded`, the Azure container check). Oak cannot
open such a repository without reaching the service, so there is no offline
Oak behaviour to reproduce: froe refuses new binaries there
(**R-external-blob-store**, reason "cloud data store"). The local upload
staging cache (`UploadStagingCache`, which re-schedules files found in its
`upload` directory at start) was considered and rejected: its directory,
size limit and purge policy are runtime configuration, and a staged file lost
before upload is lost content.

### 6.7 Blob-id tracker

*Corrected (plan 0012).* With a `BlobTrackingStore` the data store blob
store appends each non-`0x` id to the local tracker
(`DataStoreBlobStore.updateTracker`, after every `writeBlob`, a
deduplicated record's included; a failure is logged, not thrown).

* **Enabled when** `SegmentNodeStoreRegistrar` finds a custom blob store
  that is a `SharedDataStore` of type `SHARED` (`OakFileDataStore` is) and
  `BlobIdTracker.build` gets a positive `blobTrackSnapshotIntervalInSecs`
  (default 12 h); otherwise the tracker is a no-op.
* **Where:** `BlobIdTracker.build(getRepositoryHome(), getOrCreateId(store),
  …)` → `<repository.home>/blobids` (created by `forceMkdir`), and
  `SegmentNodeStoreService` puts the segment store at
  `<repository.home>/segmentstore`. The repository id is
  `ClusterRepositoryInfo.getOrCreateId`: `/:clusterConfig/:clusterId`.
* **Format** (`BlobIdTracker.BlobIdStore`): UTF-8, one id per line. The
  open tracker appends to `blob-<repositoryId>.<millis>.gen.process`,
  renamed to `blob-<repositoryId>.<millis>.gen` on close or snapshot; at
  the next snapshot every `blob-<id>*.gen*` file not ending in `.process`
  is sorted and merged into `blob-<id>.refs`.

froe reproduces the append (`tree/blob_id_tracker.rs`) when the store
directory is named `segmentstore`, a sibling `blobids` directory exists, and
the store has a `:clusterId`: after the data store's records are durable
and before the head moves, it writes the batch's record ids — every
`createBinary` call's, in call order, duplicates and replaced values
included (§6.5) — as one closed
generation `blob-<id>.<millis>.gen` (`millis` = the session's clock,
bumped past any existing name), through a temporary name and an atomic
link. As in Oak a failure to write is not the commit's failure. Without
that layout froe cannot derive the repository home (`repository.home` is an
OSGi/framework property, not in the store) and writes nothing; the
consequence stays confined to data store garbage collection, which takes
candidates from the tracker (`MarkSweepGarbageCollector`), so a record
could only be retained longer, never deleted while referenced. No option to
name another directory is added: the CLI surface is task 1209's.

### 6.8 Proposed CLI

`froe apply … --data-store <DIR>` names the `FileDataStore` root (`path`);
`--data-store-min-record-length <N>` (default 4096) and
`--data-store-length-in-id true|false` (default `true`, cross-checked against
the store's existing ids: a mismatch refuses) complete the configuration.
Without `--data-store`, a store whose archives hold external references keeps
**R-external-blob-store**.

---

## 7. Index effects

froe's property-family maintenance (WCE §4) runs over each virtual commit's
complete diff, compiled registry items included. Concretely, in the pinned
image (the `nodetype` index is synchronous and has **no**
`declaringNodeTypes`, so it indexes every node's `jcr:primaryType`):

| Registration | Synchronous index effect |
| --- | --- |
| namespace (register/unregister) | none: `rep:nsdata` is replaced in place with the same primary type (an `rep:nsdata` that did not exist before gains a `rep:Unstructured` entry) |
| node type added | `nodetype` entries for the type node (`rep:NodeType` — compilation runs before `IndexUpdate`), its `jcr:propertyDefinition*` (`nt:propertyDefinition`), `jcr:childNodeDefinition*` (`nt:childNodeDefinition`), and every compiled node: `rep:namedPropertyDefinitions` (`rep:NamedPropertyDefinitions`), its children (`rep:PropertyDefinitions`) and grandchildren (`rep:PropertyDefinition`), `rep:residualPropertyDefinitions`, `rep:namedChildNodeDefinitions` (`rep:NamedChildNodeDefinitions`) / `<name>` (`rep:ChildNodeDefinitions`) / `<type>` (`rep:ChildNodeDefinition`), `rep:residualChildNodeDefinitions` — including definitions copied from supertypes |
| node type changed | the same, for definition and compiled nodes added or removed — also in **subtypes**, whose compiled subtrees copy the changed supertype's definitions |
| node type removed | removal of all of the above |
| privilege | a `rep:Privilege` entry for the new node; `jcr:all`'s changes come after `IndexUpdate` and touch no indexed property |
| `REFERENCE`/`WEAKREFERENCE` default values | `reference` index entries (`ReferenceEditor` excludes only version storage); a hard reference to a node that does not exist is refused as WCE §5.2 |
| raw `/jcr:system` content (§1.4) | ordinary maintenance |

No registration touches the `uuid` index (no registry node is referenceable).
Asynchronous indexes (`counter`, Lucene) are left to the lane.

---

## 8. Refusals collected

| Rule | Predicate | Oak |
| --- | --- | --- |
| **R-system-protected** | §1.4 | `ConstraintViolationException` "Item is protected" / "… is protected" |
| **R-permission-store** | removing `rep:permissionStore`, or changing its own type or mixins (below it, the session's `ConstraintViolationException` comes first) | `Constraint 41` |
| `NS-1`…`NS-5`, `NamespaceException` | §2.1, §2.2 | `NAMESPACE 1`–`5` |
| `NodeTypeExistsException`, `NoSuchNodeTypeException`, invalid name | §3.1, §3.2, §3.7 | session layer |
| `NT-33`, `NT-34`, `NT-35` | unknown required type, name mismatch, missing supertype | `Constraint 33`, `CONSTRAINT 34`, `35` |
| `TypeEditor` codes | registry nodes, scan (§3.4) | `CONSTRAINT 1`–`55` |
| ~~R-no-primary~~ (removed: reproduced, §3.4) | the scan takes the first default in the in-memory registry's `HashMap` order; a typeless node with no default is `CONSTRAINT 1` (plan 0012) | — |
| **R-type-constraint** (narrowed) | as WCE §5.1.5, minus literal-word constraints (§3.3) | — |
| `PRIV-1`, `PRIV-41`…`53` | §4.1, §4.3 | `Privilege 1`, `CONSTRAINT 41`–`53` |
| stored privilege bits Oak cannot read (plan 0012) | `PrivilegeBits.getInstance` over `getValue(LONG, i)` | `NumberFormatException`, `IllegalArgumentException` (one negative value) |
| stored circular aggregation (plan 0012) | `isCircularAggregation`, `resolveAggregates` recurse without end | `StackOverflowError` |
| **R-privilege-depth** (plan 0012) | a stored aggregation deeper than 1024 | — |
| namespace mapped to the empty URI (plan 0012) | `buildIndexNode` sets a property named `""` | `IllegalArgumentException` *Invalid name* |
| **R-hash-order** | a simulated hash bucket reaches 9 entries | — |
| **R-external-blob-store** | new binary ≥ 16 512 bytes, or a Lucene index file of any size, external references present, no `--data-store`; or a cloud data store | — |
| **R-lucene-active-deletion** | with `--data-store`, a Lucene `:data` file is marked `unsafeForActiveDeletion` | — |

---

## 9. Interoperability tests

`phase_content_edit.rs` extends its probe with lines that run *before* the
content lines (registration commits immediately, §5):

| Probe op | JCR call |
| --- | --- |
| `register-namespace p u` | `s.getWorkspace().getNamespaceRegistry().registerNamespace(p, u)` |
| `unregister-namespace p` | `….unregisterNamespace(p)` |
| `register-cnd text rereg` | `org.apache.jackrabbit.commons.cnd.CndImporter.registerNodeTypes(new StringReader(text), s, rereg)` |
| `unregister-node-type n` | `s.getWorkspace().getNodeTypeManager().unregisterNodeType(n)` |
| `register-privilege n abstract aggs` | `((org.apache.jackrabbit.api.JackrabbitWorkspace) s.getWorkspace()).getPrivilegeManager().registerPrivilege(n, abstract, aggs)` |

The comparison adds the digest lines under `/jcr:system/rep:namespaces`,
`/jcr:system/jcr:nodeTypes` (**all** types: recompilation reorders
`rep:primarySubtypes` everywhere), `/jcr:system/rep:privileges`, new residual
children of `/jcr:system`, and the `nodetype`/`reference` index storage lines
naming those paths, `:count_*` removed.

Accepted cases (both sides must agree byte for byte):

1. register a namespace, then in the same batch add content whose property
   names use it;
2. one CND import with a mixin `> mix:title`, a primary `> nt:unstructured`
   (enough new types to cross a `H` capacity boundary, e.g. 100 → 129 types),
   a primary `> sling:Folder`, a type with only mixin supertypes (prepended
   `nt:base`), named mandatory and residual properties, two same-key
   definitions, SNS child, default values of `LONG`, `NAME`, `DATE`, value
   constraints, `queryops`, `nofulltext`, `primaryitem`, `orderable`, a child
   without required types;
3. two separate CND imports each adding a mixin subtype of the same mixin
   (§5's append-per-commit);
4. re-registration with an added optional property (trivial: no scan) over a
   type used by content that would fail a scan;
5. unregister an unused type, and unregister a namespace;
6. register a non-aggregate privilege, then an aggregate of it and
   `jcr:read`;
7. item edits: add `/jcr:system/froe-residual` (`nt:unstructured`) with a
   child and properties; set a new mapping property on `rep:namespaces`;
   remove a custom mapping property; overwrite a property of `rep:nsdata`
   (rebuilt).

Refused cases (both sides refuse; the head stays): re-map a prefix
(`NAMESPACE 5`); register `xmlfoo` (`3`); unregister `jcr` (`5`);
re-registration adding a mandatory property to a type used by content
(`TypeEditor 21` in the scan); unregister a used type; a CND with a missing
supertype (`35`); `add-node` under `jcr:nodeTypes`; `set` on
`rep:permissionStore` (`41`); privilege `rep:x` (`Privilege 1`); an aggregate
of one privilege (`50`); a registration op after a content op
(R-registration-order, which the probe reproduces for privileges only).

External blob store: a second Sling configuration adding
`SegmentNodeStoreService` `customBlobStore=B"true"` and
`org.apache.jackrabbit.oak.plugins.blob.datastore.FileDataStore`
`path=<dir>`; the batch writes binaries of 16 511, 16 512 and 300 000 bytes
and one already present in the data store; the comparison adds the data store
tree (relative paths, lengths, content hashes; modification times excluded).

---

## 10. Invariants

1. **A registration op is one Oak commit.** Its hooks see that commit's before
   and after; nothing in it sees a later op.
2. **Compiled registry values follow source orders.** `rep:primarySubtypes`
   in `H`; `rep:mixinSubtypes` appended per commit; supertype lists by
   depth-first declared order; `rep:nsdata` sets in `H`.
3. **Triviality gates the scan, never the compile.** Every registration
   recompiles every type; only a `MAJOR` change or a removal scans.
4. **A referenced data store record is durable before the segment that names
   it.**

---

## Questions for the user

1. **One head move or one per Oak commit?** A batch with registrations is
   N + 1 Oak commits (§5). *Recommended default:* keep froe's single atomic
   head move with virtual commits; the content is identical, only the journal
   history differs.
2. **Copy out of version storage or the permission store.** Oak's
   `Workspace.copy` accepts it (§1.2, §1.4); WCE's predicates may refuse the
   copied subtree. *Recommended default:* keep those predicates (refusal is
   never narrower than Oak) and list it as a known policy gap; lifting it
   needs version-node copy semantics specified first.
3. **CND, JSON templates, or both** (§3.7–§3.8)? *Recommended default:*
   both, with CND implemented as an exact `StreamTokenizer` port and tested
   against the probe; JSON for programmatic use.
4. **Data store detection** (§6.2): a blob-store-configured store with no
   external references yet is indistinguishable from an inline one, and froe
   would then write a large binary into segments where Oak would use the data
   store. *Recommended default:* infer as today and document that
   `--data-store` must be given for such stores; Oak reads either form.
