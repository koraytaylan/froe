# Versioning: what Oak writes for versionable nodes, and froe's "a change makes a version"

Behaviour-exact specification of JCR versioning as Oak 1.90.0 implements it
on a segment-tar store under the Sling launcher, written so that froe can lift
the **R-version** refusal of
[`write-content-edits.md`](write-content-edits.md) §3.2/§3.7.1 and reproduce
Oak's bytes instead. It covers:

* the version-storage layout and how it is created (§2);
* check-in, check-out, checkpoint, restore, labels and version removal — the
  JCR calls, the Oak commits they make, and every byte the hooks write (§3);
* what each versioning hook does for every edit shape froe has (§4);
* froe's semantics for the user's decision *"a change on a versionable node
  just creates a new version"*, and the exact JCR call sequence that
  produces the same end state in Oak (§5);
* the index effects (§6), the refusals (§7) and the interoperability cases
  that prove equivalence (§8).

The chain, the edit shapes and the dispositions are those of
`write-content-edits.md` (cited **WCE §n**); property-index storage is
[`index-property-storage.md`](index-property-storage.md) (**IPS §n**).

## Sources and revisions

Oak Java is cited as `<module>` and a path below
`src/main/java/org/apache/jackrabbit/oak/`. The revision read is the pinned
commit `4984c4cf26a7ca58ae9ce12c63190b7f492bda78`; the consumer build is
1.90.0 (tag `jackrabbit-oak-1.90.0`). Every file cited here was diffed against
the tag:

| File | Trunk (pinned) | 1.90.0 (specified) |
| --- | --- | --- |
| `oak-core` `plugins/version/VersionEditor.java` | `throwCheckedIn`/`throwProtected` messages end with `" at '<path>'"` | messages without the path (`"Cannot add property <n> on checked in node"`, `"Property is protected: <n>"`); codes and rules identical |
| every other file cited (`plugins/version/*`, `security/authorization/permission/VersionablePathHook.java`, `InitialContent.java`, `plugins/nodetype/*`, `plugins/index/reference/*`, `plugins/identifier/*`, `oak-core-spi` `spi/version/*` and `stats/Clock.java`, `oak-jcr` `jcr/version/*`, `jcr/session/*`, `jcr/delegate/{VersionManagerDelegate,VersionHistoryDelegate,NodeDelegate,WorkspaceDelegate}.java`, `oak-commons` `commons/UUIDUtils.java` and `commons/collections/SetUtils.java`, `oak-store-spi` `plugins/memory/PropertyBuilder.java`, `oak-api` `api/CommitFailedException.java`, `oak-core/src/main/resources/org/apache/jackrabbit/oak/builtin_nodetypes.cnd`) | — | identical |

Outside Oak: `org.apache.jackrabbit.util.ISO8601` was read from the image's
`jackrabbit-jcr-commons-2.22.3.jar` (bytecode, `javap -c`); the workspace
name from `org.apache.sling.jcr.oak.server` 1.4.4
`OakSlingRepositoryManagerConfiguration.defaultWorkspace()` (default
`"default"`, not configured in the `oak_tar` feature). The fixture store's
registry and index definitions were read with `froe get` from the interop
`oak-store`: `nt:frozenNode`'s `rep:supertypes` is `[nt:base]`; `/oak:index/uuid`
is a unique `property` definition on `jcr:uuid`; `/oak:index/nodetype` is a
`property` definition on `jcr:primaryType`, `jcr:mixinTypes` **without**
`declaringNodeTypes`; `/jcr:system/jcr:versionStorage` has no children.

---

## 1. Shared predicates

### 1.1 "Versionable"

Every versioning hook decides versionability with
`ReadOnlyNodeTypeManager.isNodeType(tree, "mix:versionable")`
(`oak-core` `plugins/nodetype/ReadOnlyNodeTypeManager.java`), via
`ReadOnlyVersionManager.isVersionable` (`plugins/version/ReadOnlyVersionManager.java`)
or directly (`VersionablePathHook.Node.isVersionable`, `VersionableState.createFrozen`):

1. **shortcut**: if the node has **no `jcr:isCheckedOut` property, it is not
   versionable**, whatever its types;
2. otherwise true when `jcr:primaryType` (only if its type is `NAME`) or any
   `jcr:mixinTypes` value (only if `NAMES`) equals `mix:versionable` or lists
   it in `rep:supertypes` of its registry node under
   `/jcr:system/jcr:nodeTypes` (an unknown type name is simply false).

The registry read is the one in the state being judged (the commit's after
state for hooks). `mix:simpleVersionable` alone is **not** versionable: Oak
has no simple versioning. Such a node gets an autocreated
`jcr:isCheckedOut = true` and nothing else; `VersionManager.checkin` on it
throws `UnsupportedRepositoryOperationException("… is not versionable")`
(`oak-jcr` `jcr/version/ReadWriteVersionManager.checkin`).

A versionable node must carry `jcr:uuid` (`mix:versionable > mix:referenceable`);
`Utils.uuidFromNode` throws `IllegalArgumentException("Not referenceable")`
otherwise, which fails the commit as a runtime exception.

### 1.2 On-parent-version (OPV) resolution

The version code resolves OPV through `ReadOnlyNodeTypeManager.getDefinition`
and `EffectiveNodeTypeImpl` (`plugins/nodetype/`), **not** through
`TypeEditor`'s `EffectiveType` (WCE §5.1.3):

* **effective type order** (`EffectiveNodeTypeImpl` constructor and
  `addNodeType`): the primary type, then depth-first its declared supertypes
  (`jcr:supertypes` of each registry node, in value order, each type visited
  once), then each mixin in `jcr:mixinTypes` order with the same depth-first
  walk, then `nt:base` if not yet present;
* **per type**, definitions are the children of
  `rep:namedPropertyDefinitions/<escaped name>` (resp.
  `rep:residualPropertyDefinitions`, `rep:namedChildNodeDefinitions/<name>`,
  `rep:residualChildNodeDefinitions`) **whose `rep:declaringNodeType` equals
  that type** (`NodeTypeImpl.getDeclaredPropertyDefs`/`getDeclaredNodeDefs`),
  in child order. The name escaping is WCE §5.1.1's (`jcr:uuid`→`rep:uuid` …);
* **property OPV** (`getDefinition(tree, property, exactTypeMatch=false)` →
  `getPropertyDefinition(name, isMultiple, type, false)`): the first named
  definition, over all types in order, whose `jcr:multiple` equals the
  property's multiplicity — the required type is **not** compared; else the
  first residual definition with equal multiplicity; else
  `ConstraintViolationException("No matching property definition found for …")`;
* **child-node OPV**, with the child's effective type
  (`getDefinition(parentTree, childTree)` → `getNodeDefinition(name, childEffective)`):
  the first named definition whose `jcr:requiredPrimaryTypes` (default
  `[nt:base]`) are all included in the child's effective type, else the
  first such residual definition, else `ConstraintViolationException`;
  a trailing `[n]` is dropped from the name. **By name only**
  (`getDefinition(parentTree, name)`, used by `VersionEditor.isIgnoreOnOPV`):
  the first named, else first residual definition, required types ignored;
* the value is `jcr:onParentVersion` mapped by
  `OnParentVersionAction.valueFromName`; **absent means `COPY`**
  (`ItemDefinitionImpl.getOnParentVersion`).

Built-in OPVs that matter (`builtin_nodetypes.cnd`, unchanged in 1.90.0):
`jcr:primaryType`, `jcr:mixinTypes` COMPUTE; `jcr:uuid` INITIALIZE;
`jcr:isCheckedOut`, `jcr:versionHistory`, `jcr:baseVersion`,
`jcr:predecessors`, `jcr:configuration` **IGNORE**; `jcr:mergeFailed` ABORT;
`jcr:activity` (no OPV) COPY; `mix:lockable` properties IGNORE;
`nt:unstructured` residual children VERSION; `nt:folder` children VERSION;
`nt:file`'s `jcr:content` (no OPV) **COPY**; everything else under
`nt:versionHistory`, `nt:version`, `nt:frozenNode`, `rep:versionStorage`
ABORT.

> **Determinism caveat.** Two definitions of one name, one multiplicity and
> one declaring type but different OPVs make the answer depend on the
> registry's child order. froe refuses that case (**R-version-opv**, §7)
> rather than pin an order; the built-in types have none.
>
> **Correction (plan 0012).** The order is pinned: the version code reads
> the compiled types through `ImmutableTree`, in the stored map order, which
> is canonical. froe takes the first definition in that order;
> R-version-opv is withdrawn.

### 1.3 "Checked out" — two different walks

* **Session walk** (`ReadOnlyVersionManager.isCheckedOut(tree)`): if the node
  has `jcr:isCheckedOut` **and is versionable** (§1.1), answer its value;
  otherwise answer the parent's walk; the root answers `true`.
  `VersionManagerImpl.isCheckedOut(nodeDelegate)` (`oak-jcr`
  `jcr/version/VersionManagerImpl.java`) additionally answers `true` when the
  walk says false but **the node's own definition** (`getDefinition(parent,
  node)`) has OPV `IGNORE`. This is `NodeImpl.internalIsCheckedOut`.
* **Commit walk** (`VersionEditor.wasCheckedIn`, `plugins/version/VersionEditor.java`):
  on the **before** state, if the node has `jcr:isCheckedOut`, answer
  `!value && isVersionable(after state of that node)` and **stop** — even on
  a non-versionable node (`mix:simpleVersionable`), which therefore shields
  its subtree; otherwise the parent's answer; the root answers false.

The two walks disagree around `mix:simpleVersionable` nodes and on new nodes
(the session sees the transient parent chain). froe evaluates both (§5.3).

### 1.4 Random and clock-derived values

| Value | Source | Form |
| --- | --- | --- |
| history, version, (referenceable) frozen-node `jcr:uuid` | `oak-commons` `UUIDUtils.generateUUID()` = `java.util.UUID.randomUUID().toString()` | RFC 4122 **version 4** (random, variant `10`), lowercase hex `8-4-4-4-12` |
| `jcr:created` of every `nt:version` (root versions included) | `ISO8601.format(Calendar.getInstance())` in the hook (`ReadWriteVersionManager.createRootVersion`/`createVersion`) | `YYYY-MM-DDThh:mm:ss.SSS` followed by `Z` when the JVM default zone's offset at that instant is 0, else `+hh:mm`/`-hh:mm` (bytecode of `ISO8601.format(Calendar, boolean)`: four-digit zero-padded year, two-digit fields, three-digit millis); stored as a `DATE` property holding that string |

Oak uses the JVM default time zone, which froe cannot observe; §5.6 and the
questions settle froe's choice. The Sling image's zone is assumed UTC (not
verified); the interop comparison masks timestamps anyway (§8.1).

---

## 2. Version-storage layout

### 2.1 `getOrCreateVersionHistory`

`ReadWriteVersionManager.getOrCreateVersionHistory(versionable, infoMap)`
(`plugins/version/ReadWriteVersionManager.java`), with
`versionStorageNode = /jcr:system/jcr:versionStorage`:

1. `vUUID = versionable.jcr:uuid` (§1.1).
2. **Path** (`ReadOnlyVersionManager.getVersionHistoryPath`):
   `vUUID[0..2]/vUUID[2..4]/vUUID[4..6]/vUUID` — the first three character
   pairs of the identifier **as stored** (no case folding), e.g.
   `/jcr:system/jcr:versionStorage/a1/b2/c3/a1b2c3d4-…`.
3. Walk the four names with `NodeBuilder.child` (creating as needed); each
   node lacking `jcr:primaryType` gets `rep:versionStorage` (the three
   intermediates) or `nt:versionHistory` (the last), type `NAME`. Existing
   nodes are reused untouched. None of these types is orderable, so no
   `:childOrder` is written anywhere in version storage by this path.
4. If `infoMap` has `jcr:copiedFrom`: set `jcr:copiedFrom` (`WEAKREFERENCE`,
   the value's string) on the history — **unconditionally, whether the
   history is new or not** (§4.6 shows why this matters).
5. If the history has **no `jcr:rootVersion` child** (initialisation):
   * `jcr:versionableUuid` = `vUUID` (`STRING`);
   * `jcr:uuid` = random v4 (`STRING`);
   * child `jcr:versionLabels` with `jcr:primaryType = nt:versionLabels`
     (no other properties);
   * `createRootVersion(history, versionable)` (§2.2).
6. Else, if the versionable lacks `jcr:versionHistory`, **`connectHistory`**:
   on the versionable set `jcr:isCheckedOut = true`, `jcr:versionHistory` =
   history `jcr:uuid` (`REFERENCE`), `jcr:baseVersion` = root version
   `jcr:uuid` (`REFERENCE`), `jcr:predecessors = [root uuid]` (`REFERENCES`)
   — even when the history has later versions.
7. Else nothing.

### 2.2 The root version and what the versionable gets

`createRootVersion`:

| Node | Property | Type | Value |
| --- | --- | --- | --- |
| `<history>/jcr:rootVersion` | `jcr:uuid` | `STRING` | random v4 |
| | `jcr:primaryType` | `NAME` | `nt:version` |
| | `jcr:created` | `DATE` | now (§1.4) |
| | `jcr:predecessors` | `REFERENCES` | `[]` |
| | `jcr:successors` | `REFERENCES` | `[]` |
| `…/jcr:rootVersion/jcr:frozenNode` | `jcr:uuid` | `STRING` | random v4 **only if** `nt:frozenNode` is referenceable (§2.3) |
| | `jcr:primaryType` | `NAME` | `nt:frozenNode` |
| | `jcr:frozenUuid` | `STRING` | `vUUID` |
| | `jcr:frozenPrimaryType` | `NAME` | the versionable's `jcr:primaryType` |
| | `jcr:frozenMixinTypes` | `NAMES` | the versionable's `jcr:mixinTypes` values in stored order — **absent** when it has none |
| versionable | `jcr:isCheckedOut` | `BOOLEAN` | `true` |
| | `jcr:versionHistory` | `REFERENCE` | history `jcr:uuid` |
| | `jcr:baseVersion` | `REFERENCE` | root version `jcr:uuid` |
| | `jcr:predecessors` | `REFERENCES` | `[root version jcr:uuid]` |

The root version's frozen node is **incomplete** by design
(`VersionableState.fromVersion` only, never `create()`): it holds the four or
five identity properties above and no content.

Property insertion order is irrelevant to the bytes: templates sort property
names canonically (`node-layer.md` §1.4) and child maps are hash-ordered
(`write-record-writers.md` §5.1). Only multi-value order matters, and it is
stated wherever it is not trivial.

### 2.3 Is the frozen node referenceable?

`Utils.isFrozenNodeReferenceable(ntMgr)`: true iff any of
`nt:frozenNode`'s supertypes (`NodeType.getSupertypes()`, transitive)
is-a `mix:referenceable` (OAK-9134: repositories created before Oak removed
it). The 1.90.0 built-in CND declares `[nt:frozenNode] orderable` with no
supertype; the fixture registry has `rep:supertypes = [nt:base]`. froe reads
the registry of the store it edits and writes `jcr:uuid` on **every** frozen
node it creates (root, version, and descendants — `initFrozen` runs for each)
exactly when this predicate holds. Descendant frozen nodes never get a
`jcr:uuid` otherwise.

### 2.4 `VersionablePathHook`: `rep:VersionablePaths`

`VersionablePathHook.processCommit` (`oak-core`
`security/authorization/permission/VersionablePathHook.java`) runs **after
`IndexUpdate`** (WCE §1.6, hook 7). It diffs the whole commit, skipping hidden
child names, and for every `propertyAdded`/`propertyChanged` of
`jcr:versionHistory` on a node that is versionable (§1.1) in the after state:

1. `getOrCreateVersionHistory(node, {})` (§2.1 — normally an existing history);
2. if the history has no `jcr:mixinTypes`: set it to `[rep:VersionablePaths]`
   (`NAMES`);
3. set property **`default`** (the workspace name) = the node's absolute path,
   type `PATH`.

A diff of an added subtree reports every property as added, so a versionable
that is **added, moved, renamed or copied** (or inside such a subtree) gets
its new path; a check-in, which rewrites `jcr:versionHistory` with an equal
value, does not. A removed versionable's history keeps its stale path.

**Because it runs after `IndexUpdate`, nothing it writes is indexed in that
commit**, and no later commit re-reports an unchanged property, so
`rep:VersionablePaths` is **never** in the `nodetype` index unless the index is
rebuilt (§6.3).

---

## 3. Version operations: the JCR calls and the commits they make

All of these run through `oak-jcr` `jcr/version/VersionManagerImpl` →
`jcr/delegate/VersionManagerDelegate` → `jcr/version/ReadWriteVersionManager`
(the `oak-jcr` subclass), and every commit runs the full hook chain of WCE §1.

### 3.1 `checkin(absPath)`

Session side (`oak-jcr` `ReadWriteVersionManager.checkin`):

1. pending session changes → `InvalidItemStateException("Unable to perform
   checkin. Session has pending changes.")`;
2. not versionable → `UnsupportedRepositoryOperationException`;
3. if **not** checked out (session walk without the IGNORE exemption): no
   commit; returns the existing base version;
4. else set `jcr:isCheckedOut = false` on the session root, wait on
   `Clock.ACCURATE` until `getTimeIncreasing() ≥ max(base version's
   jcr:created in ms, getTimeIncreasing())` (OAK-7512: the new version's
   timestamp is never before the base version's, and distinct from the last
   check-in in this JVM), then `sessionDelegate.commit()`.

Commit side: `VersionEditor.propertyChanged(jcr:isCheckedOut)` on a
versionable whose `wasCheckedIn()` is false → `vMgr.checkin(node)` →
`getOrCreateVersionHistory(node, {})` then `createVersion(history, node)`:

1. (no root version → create it and return; unreachable after §2.1);
2. `predecessors` = the versionable's `jcr:predecessors` values, in order
   (`IllegalStateException` if absent);
3. **name** = `calculateVersion` (§3.2); `version = history.child(name)`;
4. on the version: `jcr:uuid` random v4, `jcr:primaryType = nt:version`,
   `jcr:created` now (§1.4), `jcr:predecessors = predecessors`
   (`REFERENCES`), `jcr:successors = []`;
5. for each predecessor id: path via the identifier manager (a `jcr:uuid`
   lookup, §3.2), `predecessor = history.getChildNode(name of that path)`;
   its `jcr:successors` (`IllegalStateException` if absent) becomes
   **`new HashSet<>(old values)` plus the new id, written in `HashSet`
   iteration order** (`SetUtils.toSet` is a `java.util.HashSet`; §3.3);
6. the frozen node: `VersionableState.fromVersion(...).create()` (§3.4);
7. on the versionable: `jcr:isCheckedOut = false`, `jcr:versionHistory` =
   history uuid (unchanged value), `jcr:baseVersion` = new version uuid,
   `jcr:predecessors = []`.

### 3.2 Version names (`calculateVersion`)

1. `jcr:predecessors` missing or empty → `IllegalStateException`.
2. For each predecessor id in order, `name = PathUtils.getName(getIdentifierManager().getPath(id))`
   — resolved through the `uuid` index of the commit's after state
   (`IdentifierManager` over a read-only root of the builder); **best** = the
   first name of strictly smallest length.
3. If `best` contains `.` at a position > 0: candidate = `best` up to and
   including the last `.` + (`Integer.parseInt(rest) + 1`). **While the
   history has a child named the candidate**: `base := base + ".0"`,
   candidate := `base` (so `1.0` with `1.1` taken gives `1.0.0`, then
   `1.0.0.0`, …; the incremented form is tried only once).
4. Otherwise (`best` is `jcr:rootVersion`): `(rootVersion.jcr:successors
   count + 1) + ".0"` — **with no collision check**.

Consequences froe must handle:

* linear history from the root: `1.0`, `1.1`, `1.2`, …;
* after a restore of `1.0` and a new check-in: `1.0.0` (because `1.1`
  exists), and `1.0`'s successors become two;
* step 4 can name an existing version after a `removeVersion` that reduced
  the root's successor count (root successors `[1.0, 2.0]`, remove `1.0` with
  no successors → count 1 → `2.0` again); Oak then **overwrites** `2.0` in
  place;
* a non-numeric suffix (`NumberFormatException`) or an unresolvable
  predecessor id (`NullPointerException`) fails Oak's commit.

> **Correction (plan 0012).** froe no longer refuses either case with a rule
> of its own (R-version-name-collision and R-version-inconsistent are
> withdrawn). A name that exists is reproduced as Oak writes it:
> `vHistory.child(name)` reuses the node, `createVersion` overwrites its
> `jcr:uuid`, `jcr:primaryType`, `jcr:created`, `jcr:predecessors` and
> `jcr:successors` and leaves anything else on it, and
> `VersionableState.fromVersion(…).create()` rewrites
> `version.child(jcr:frozenNode)` in place — every property and child the new
> frozen state sets is written over the old one (`initFrozen` removing
> `jcr:frozenMixinTypes` when the source has none), and the old frozen node's
> other properties and children stay. The root version's `jcr:successors`
> becomes the `HashSet` of its old values (the overwritten version's old
> identifier included) plus the new one. The changed `jcr:uuid` is a removal
> for `ReferenceEditor`, so a strong reference to the old version from outside
> version storage fails the commit with `OakIntegrity0001`; nothing else in
> the hook chain objects. The failures are refused under the name of the
> exception Oak throws: `NumberFormatException` (`For input string: "…"`),
> `NullPointerException` (`PathUtils.getName(null)`; a root version without
> `jcr:successors`), `IllegalStateException` (`Missing jcr:successors property
> on …` in the successor update), `IllegalArgumentException` (`Not a valid
> identifier '…'` from `IdentifierManager.getTree`). Predecessor ids resolve
> as `IdentifierManager.getPath` does, through the commit's `uuid` index.

### 3.3 `jcr:successors` order

The rewritten value list is the iteration order of a `java.util.HashSet<String>`
built by `new HashSet<>()`, adding the old values in order, then the new id.
For froe: table size `n = 16`, doubling whenever the size exceeds `0.75·n`
(before the next insertion); bucket of `s` = `(h ^ (h >>> 16)) & (n − 1)`
with `h` = Java `String.hashCode` over UTF-16 units (i32 wrapping, as
`node-layer.md` §1.4); iteration is by ascending bucket, and within a bucket
in insertion order (resizes split buckets preserving relative order).
Duplicates collapse. Tree bins appear only at `n ≥ 64` with ≥ 8 entries in one
bucket; froe refuses a successor set larger than 48 entries
(**R-version-successor-order**) rather than emulate them. **Correction
(plan 0012):** `SetUtils.toSet` is a plain `HashSet`, and froe's
`JavaHashSet` emulates JDK 21's, tree bins included; the refusal is
withdrawn. In practice the set
has one element (linear history); two after a branch (§3.2).

### 3.4 The frozen node (`VersionableState`)

`createFrozen(src, srcId, dest, opva)` (`plugins/version/VersionableState.java`),
called with `(versionable, vUUID, version/jcr:frozenNode, VERSION)`:

1. **`initFrozen(dest, src, srcId)`**: `jcr:uuid` random v4 if frozen nodes
   are referenceable (§2.3); `jcr:primaryType = nt:frozenNode`;
   `jcr:frozenUuid = srcId`; `jcr:frozenPrimaryType = src.jcr:primaryType`;
   `jcr:frozenMixinTypes = src.jcr:mixinTypes` (stored order) if non-empty,
   else absent.
2. **Properties** (`copyProperties(src, dest, provider, ignoreTypeAndUUID=true)`),
   for each property of `src` (hidden ones included in the iteration):
   * action = provider: at the versionable (`opva = VERSION`) `OPVVersion` —
     `jcr:primaryType`, `jcr:uuid`, `jcr:mixinTypes`, `jcr:frozen*` → IGNORE;
     hidden names other than `:childOrder` → IGNORE; otherwise §1.2's OPV,
     where any `:`-name (so `:childOrder`) answers **COPY**. Below a COPY
     (`opva = COPY`) `OPVForceCopy`: **COPY for every property**;
   * ABORT → `CommitFailedException(VERSION, 3, "Checkin aborted due to OPV
     abort in <name>")` (**before** the basic/hidden skip);
   * `jcr:primaryType`, `jcr:uuid`, `jcr:mixinTypes` skipped; hidden names
     other than `:childOrder` skipped;
   * COPY or VERSION → the property state is copied unchanged (name, type,
     values; binaries by reference); IGNORE, INITIALIZE, COMPUTE → nothing.

   So the frozen node of the versionable holds its COPY/VERSION properties
   and its **`:childOrder` verbatim** (names of IGNORE'd children included);
   a frozen node below a COPY holds **every** non-identity property, including
   `VERSION_PROPERTY_NAMES` of a versionable reached that way.
3. **Children**, for each child of `src` in builder order, hidden names
   skipped (`NodeStateUtils.isHidden`):
   * `childId` = the child's `jcr:uuid` if present, else `srcId + "/" + name`
     (so non-referenceable descendants get path-derived ids like
     `<vUUID>/jcr:content/par`);
   * `opv` = §1.2 child OPV of the child under `src` (**consulted below a COPY
     too**);
   * ABORT → `CommitFailedException(VERSION, 3, …)`;
   * VERSION and the child is versionable (§1.1, shortcut included) →
     **`nt:versionedChild`**: `dest.child(name)` with `jcr:primaryType =
     nt:versionedChild`, `jcr:childVersionHistory` = the child's
     `jcr:versionHistory` (`REFERENCE`); a versionable child lacking
     `jcr:versionHistory` → `NullPointerException`, commit fails;
   * VERSION and not versionable, or COPY → `createFrozen(child, childId,
     dest.child(name), COPY)`;
   * IGNORE, INITIALIZE, COMPUTE → nothing.

Frozen nodes get no `:childOrder` other than the copied one; their child map
order does not reach the bytes. An OPV lookup failure (§1.2) is a
`RepositoryException` wrapped as `CommitFailedException(VERSION, 0,
"Unexpected RepositoryException")`.

### 3.5 `checkout(absPath)`

`VersionManagerImpl.checkout` → `checkNotLocked` → delegate on a **fresh
root** (`getLatestRoot()`, so pending session changes are not committed) →
if not checked out (session walk): set `jcr:isCheckedOut = true`, commit.
Commit side: `VersionEditor.propertyChanged(jcr:isCheckedOut)` with
`wasCheckedIn()` true → `vMgr.checkout(node)`: `jcr:isCheckedOut = true`,
`jcr:predecessors = [jcr:baseVersion]` (`REFERENCES`). Nothing in version
storage changes.

### 3.6 `checkpoint(absPath)`

`VersionManagerImpl.checkpoint` = `checkin(absPath)` then
`checkout(absPath)` — **two commits**. On a checked-in node the check-in is a
no-op, so a checkpoint creates **no** version; it only checks out.

### 3.7 Version labels

`VersionHistory.addVersionLabel(versionName, label, moveLabel)` →
`VersionHistoryDelegate.getVersion(name)` (`VersionException("No such
Version")` if no such child) → on a fresh root: if the label property exists
and `!moveLabel` → `LabelExistsVersionException`; else (re)set
`<history>/jcr:versionLabels/<label>` = the version's `jcr:uuid`
(`REFERENCE`); commit. `removeVersionLabel(label)`: absent →
`VersionException`; else remove the property; commit.

Hook: `VersionStorageEditor.childNodeChanged` hands `jcr:versionLabels` at
history depth to `VersionLabelsEditor`, whose `propertyAdded`/`Changed`
validate: unresolvable id → `CommitFailedException(CONSTRAINT, 0, "Version
label references unknown node")`; the version is `jcr:rootVersion` or not in
this history → `CommitFailedException(VERSION, 2, "Not a valid version on
this history: …")`. Child additions/changes/removals under the labels node →
`CONSTRAINT 100` ("Item is protected"). The label name is a property name in
the commit, so `NameValidator` (WCE §5.3) checks it.

The label's checks, exactly (`oak-jcr` `VersionHistoryImpl.addVersionLabel` /
`removeVersionLabel`, `ReadWriteVersionManager`, `oak-core`
`AbstractMutableTree`): first `sessionContext.getOakName(label)` —
`GlobalNameMapper.getOakNameOrNull`: only an expanded `{uri}local` is mapped
(`{}x` → `x`, `{internal}x` → `rep:x`, a URI with a colon → its registered
prefix, an unregistered one → `RepositoryException("Invalid jcr name …")`);
any other string is its own Oak name, unvalidated. Then, for an add,
`getVersion` and the existing-label check as above; `Tree.setProperty` on a
hidden (`:`-prefixed) name fails `checkArgument` with an
`IllegalArgumentException`; the commit's `NameValidator.propertyAdded` judges
the new property's name (prefix registered, `isValidLocalName`). A moved label
is a `propertyChanged`, whose name `NameValidator` does not judge. For a
removal there is no name check at all: `Tree.hasProperty` sees no hidden
property, so an invalid or hidden label is simply absent
(`VersionException`).

### 3.8 `removeVersion(versionName)`

`VersionHistory.removeVersion` → on a fresh root, `VersionException` if the
history or the child is missing; else remove the child; commit. Hook:
`VersionStorageEditor.childNodeDeleted` at history depth (6) restores the node
on the builder and calls `ReadWriteVersionManager.removeVersion(relPath)`:

1. `jcr:rootVersion` → `CommitFailedException(VERSION, 7, "Removal of root
   version not allowed.")`; `jcr:versionLabels` (no `jcr:uuid`) →
   `NullPointerException` (froe refuses both);
2. every label whose `REFERENCE` value equals the version id is removed;
3. for each successor id (in `jcr:successors` order) found by scanning the
   history's children for a matching `jcr:uuid`: its `jcr:predecessors` :=
   old list, **first occurrence** of the removed id deleted, then the removed
   version's predecessors **appended** (`PropertyBuilder` is a list;
   duplicates are kept); a missing successor is skipped;
4. for each predecessor id likewise on `jcr:successors`, appending the
   removed version's successors;
5. the version node (with its frozen subtree) is removed.

Then `ReferenceEditor`'s integrity check (WCE §5.2) runs over the removed
`jcr:uuid`s: a version still referenced from outside version storage — the
versionable's `jcr:baseVersion` or `jcr:predecessors`, or content —
fails `CommitFailedException(INTEGRITY, 1, "Unable to delete referenced node: …")`.
References from inside version storage are not indexed (§6.2), so they never
block it.

### 3.9 `restore(absPath, versionName, removeExisting = false)`

Session side (`VersionManagerImpl.restore(Version[], boolean)`): more than one
version → unsupported (OAK-168); the root version →
`VersionException("Restore of root version not possible")`; pending changes →
`InvalidItemStateException`; the versionable is found by the history's
`jcr:versionableUuid` (absent → `VersionException`); `checkNotLocked`;
`getExisting`: every non-empty `jcr:frozenUuid` in the version's frozen tree
and the `jcr:versionableUuid` of every `nt:versionedChild`'s history that
resolves (`getNodeByIdentifier`, which accepts the `uuid/rel/path` form) to a
node whose path does **not** start with the versionable's path (a string
prefix test) is "existing" → `ItemExistsException` (with `removeExisting =
false`). Then `jcr:baseVersion` := `"restore-" + versionId` (`REFERENCE`),
commit.

Commit side: `VersionEditor.propertyChanged(jcr:baseVersion)` on the
versionable, not moved (§4.1) → strip the prefix, set `jcr:baseVersion` = id,
`vMgr.restore(node, id, null)`: resolve the version's path through the
`uuid` index, take the history's child of that name (else
`CommitFailedException(VERSION, 2, "… does not have a Version with UUID …")`),
then `VersionableState.restore(null)` with selector
`DateVersionSelector(version.jcr:created)`:

`restoreFrozen(frozen, dest = versionable)`:

1. collect `opvs`: every property of `dest` (hidden ones included) not in
   {`jcr:primaryType`, `jcr:uuid`, `jcr:mixinTypes`} and absent from
   `frozen`, with its §1.2 OPV under the **current** types (`:`-names → COPY);
2. restore type and identity: `jcr:primaryType := jcr:frozenPrimaryType`;
   `jcr:uuid := jcr:frozenUuid` only if it contains no `/`;
   `jcr:mixinTypes := jcr:frozenMixinTypes` **only if present** (an absent
   frozen list leaves `dest`'s mixins as they are);
3. for each `frozen` property not in the basic/frozen identity set, with OPV
   under the restored types: COPY/VERSION → set on `dest` (`:childOrder`
   included);
4. for each `opvs` entry: COPY/VERSION/ABORT → remove; IGNORE → keep;
   INITIALIZE → reset to the definition's `jcr:defaultValues` (multi: all;
   single: the first; none: keep); COMPUTE → keep;
5. `restoreChildren(frozen, dest)`: for each frozen child, OPV under `dest`
   computed on a **translated** node carrying only `jcr:primaryType =
   jcr:frozenPrimaryType` and an empty `jcr:mixinTypes` (the code reads the
   frozen node's absent `jcr:mixinTypes`, so mixins never take part);
   `:`-names → IGNORE:
   * COPY → remove `dest/name`, `restoreCopiedNode` into a new `dest/name`:
     type and identity as step 2, then every frozen property except the
     identity set and hidden-but-not-`:childOrder` ones, then
     `restoreChildren` recursively;
   * VERSION → `restoreState`: a frozen child replaces `dest/name` by a fresh
     node and recurses `restoreFrozen`; an `nt:versionedChild` is **left
     alone if `dest/name` exists**, else a **chained restore** of the child
     history by the date selector (`restoreVersionedChild`, reproduced; see
     below); any
     other type → as COPY;
   * every `dest` child absent from `frozen`: COPY/VERSION/ABORT → removed,
     IGNORE/INITIALIZE/COMPUTE → kept;

   The **chained restore** (`VersionableState.restoreVersionedChild`,
   `ReadWriteVersionManager.restore(historyId, selector, dest)`), on a new
   child `dest/name`: `jcr:childVersionHistory` absent →
   `RepositoryException` (`OakVersion0000`), multi-valued →
   `IllegalStateException` (`SegmentPropertyState.getValue(REFERENCE)`'s
   `Validate.checkState(type.isArray())`); the history's path by
   `IdentifierManager.getPath` — `null` → `NullPointerException`
   (`PathUtils.relativize`), outside version storage →
   `IllegalArgumentException` "Cannot relativize …", missing →
   `IllegalStateException` "Version history does not exist: …"; then
   `DateVersionSelector.select`: in the history's child order, hidden
   children, `jcr:rootVersion` and `jcr:versionLabels` skipped, the version
   with the latest `jcr:created` at or before the selector's time (the
   outer restored version's `jcr:created`; a missing or unparsable date →
   `NullPointerException`), a version created at the same millisecond as
   the one chosen so far → `RepositoryException` (`OakVersion0000`); none
   → `CommitFailedException(VERSION, 4, "VersionSelector did not select
   any version from history: <path>")`. `dest/name` gets `jcr:uuid` =
   the history's `jcr:versionableUuid`, then `restore(dest/name, version
   id, selector)`: `getOrCreateVersionHistory` connects the existing
   history (§2.1), and `restoreFrozen` — on a node without a primary type,
   the frozen type and identity come first (OAK-9459), so the connected
   version properties are judged under `mix:versionable` (IGNORE, kept) —
   then `restoreVersionable`. The child ends checked in at the selected
   version, before its parent's restore completes.
6. `restoreVersionable`: `jcr:isCheckedOut = false`, `jcr:versionHistory` =
   history uuid, `jcr:baseVersion` = version uuid, `jcr:predecessors = []`.

The node ends **checked in**. `TypeEditor`, the indexes and the uniqueness
check then judge the result like any other commit.

### 3.10 Not implemented by Oak

Activities, configurations, merge, `removeActivity`, `doneMerge`,
`cancelMerge`, `createConfiguration`, restore of several versions:
`UnsupportedRepositoryOperationException` (`VersionManagerImpl`). Restore to a
new path (`restore(absPath, version, …)` where the node does not exist) builds
a sentinel node handled by `VersionEditor.propertyAdded` (OAK-10462); froe
does not offer it.

---

## 4. The hooks, per edit shape

### 4.1 `VersionEditor` rules (save commits)

`VersionHook` (WCE §3.2) runs `VersionEditorProvider` → `VisibleEditor`
(hidden items invisible: `:childOrder` and `:source-path` changes are never
reported to it) over `CompositeEditor(VersionEditor, SubtreeEditor(VersionStorageEditor,
jcr:system, jcr:versionStorage))`. For each node the diff enters:

* **`enter`**: if versionable (after state) → `getOrCreateVersionHistory(node,
  commitInfo.getInfo())` — for **every** changed, added or moved-in
  versionable node, and for every changed **ancestor** of an edit that is
  versionable. With an empty info map this is a no-op when the history exists
  and the node has `jcr:versionHistory`; otherwise §2.1 creates or connects.
  Then `isReadOnly`:
  * after exists or versionable → `wasCheckedIn() && !hasNewIdentifier() &&
    !isIgnoreOnOPV()`;
  * deleted → `parent.isReadOnly && !isIgnoreOnOPV()`;
  where `hasNewIdentifier` compares the before and after identifiers built as
  "own `jcr:uuid`, else parent's identifier + `/` + name" (a node added with
  a fresh `jcr:uuid`, and its descendants, are exempt), and `isIgnoreOnOPV`
  is the node's by-name definition OPV under its parent's **after** builder
  (§1.2).
* **`propertyAdded(p)`**: the restore sentinel (§3.10); else throw
  `CommitFailedException(VERSION, 1, "Cannot add property <n> on checked in
  node")` if `isReadOnly`, `p`'s OPV ≠ IGNORE and `p` is not `jcr:lockOwner`/
  `jcr:lockIsDeep`. Version properties are **not** protected on add.
* **`propertyChanged(b, a)`**, node not versionable: throw `VERSION 1` if
  `a` is not a version property, `isReadOnly` and OPV ≠ IGNORE.
  Node versionable: `jcr:isCheckedOut` → `wasCheckedIn() ? checkout : checkin`
  (§3.1, §3.5); `jcr:baseVersion` → restore (§3.9) unless `nodeWasMoved()`;
  any other `VERSION_PROPERTY_NAMES` member → `CommitFailedException(CONSTRAINT,
  100, "Property is protected: <n>")` unless `nodeWasMoved()`; else `VERSION
  1` under the read-only rule.
* **`propertyDeleted(b)`**: `VERSION 1` if `isReadOnly`, not a version or
  lock property, and OPV ≠ IGNORE.
* OPV lookups use the node's **after** builder; for a deleted node that is an
  empty builder with no primary type, so any OPV lookup there fails as
  `CommitFailedException(VERSION, 0, …)` — removing a node below a
  checked-in node (unless its definition is IGNORE) therefore fails with
  `OakVersion0000` at its first non-version, non-lock property.
* `nodeWasMoved()` = `:source-path` absent before and present after — true
  only when a moved node lands **at a path that existed in the before state**
  (a move over a node removed in the same save, OAK-8848). Note that a change
  of `jcr:isCheckedOut` has no such guard (§4.5).

`VERSION_PROPERTY_NAMES` (`oak-core-spi` `spi/version/VersionConstants.java`):
`jcr:activity`, `jcr:activityTitle`, `jcr:baseVersion`,
`jcr:childVersionHistory`, `jcr:configuration`, `jcr:copiedFrom`,
`jcr:frozenMixinTypes`, `jcr:frozenPrimaryType`, `jcr:frozenUuid`,
`jcr:isCheckedOut`, `jcr:mergeFailed`, `jcr:predecessors`, `jcr:root`,
`jcr:successors`, `jcr:versionableUuid`, `jcr:versionHistory`. They are also
protected at the session layer, and `Workspace.copy` drops them
(WCE §5.6.1).

### 4.2 `VersionStorageEditor` and `VersionLabelsEditor`

They see only the **session's** changes under
`/jcr:system/jcr:versionStorage`, not what the hooks write. Node additions are
protected (`CONSTRAINT 100 "Item is protected: <path>"`) unless the commit is
the initialisation phase (only `:initialized` added to the storage root) or
the child of the storage root is not of a version-storage type; property
changes at depth ≥ 6 (histories, versions, frozen nodes) are protected;
deleting a node of a version-storage type above history depth, or anything
deeper than a history's children, is protected; deleting a history child is
§3.8; label properties are §3.7. froe never edits version storage through
batch operations: **R-system-protected** (`write-registration-and-blobs.md`
§1.4) refuses every operation whose target is at or below
`/jcr:system/jcr:versionStorage`; a `copy` *out of* it is §4.7.

### 4.3 `VersionableCollector` and `OrphanedVersionCleaner`

Two further `EditorHook`s of `VersionHook`, **not** wrapped in `VisibleEditor`,
each visiting every changed, added and deleted node (deleted subtrees
included). The collector gathers the `jcr:uuid` of every visited node that is
versionable in its **after** state. The cleaner, in `leave`, for every node
versionable **before** and **not after** at the same path — deleted, mixin
removed, or (rare) its `jcr:isCheckedOut` removed — whose uuid the collector
did not see: `removeEmptyHistory(before)`:

* resolve the history by §2.1's path **without creating**; missing →
  `IllegalArgumentException("No version history for this node")`, a commit
  failure (froe refuses naming it — **Correction (plan 0012)**: formerly
  R-version-inconsistent). The collector and cleaner both read
  `uuidFromNode`, so a versionable they visit without `jcr:uuid` fails with
  `IllegalArgumentException("Not referenceable")`;
* **empty** = no child other than `jcr:rootVersion` that is an `nt:version`
  (by `TypePredicate`, subtypes included), and no `REFERENCE` property on
  `jcr:versionLabels`; if empty, the **history node** (and its subtree) is
  removed — the three `rep:versionStorage` intermediates stay, even if now
  empty.

A move keeps the history (the moved node is seen at its destination). A node
**replaced** at the same path by another versionable keeps the old node's
history even when empty, because the path is versionable after (§4.5).

### 4.4 Per edit shape

| Edit | `VersionHook` | `VersionablePathHook` |
| --- | --- | --- |
| `add-node` of a node whose type is versionable (primary type or a mixin; the session has autocreated `jcr:isCheckedOut = true` and `jcr:uuid`) — or of a subtree containing such nodes | §2.1–§2.2 for each, in diff order | path of each |
| `set-mixins` adding `mix:versionable` | same; the session autocreated `jcr:isCheckedOut = true` and, if absent, a random `jcr:uuid` (WCE §5.7) | path |
| `set-mixins` adding only `mix:simpleVersionable` | nothing (not versionable); the session autocreates `jcr:isCheckedOut = true` | nothing |
| `set-mixins` removing `mix:versionable` (session requires checked-out, §5.3) | the session's `NodeDelegate.updateMixins` step 3 removes every property whose exact definition (type key or `UNDEFINED[S]`) came from the removed type and has no exact match in the remaining types (or was protected and is not any more): `jcr:isCheckedOut`, `jcr:versionHistory`, `jcr:baseVersion`, `jcr:predecessors`, and `jcr:mergeFailed`/`jcr:activity`/`jcr:configuration` if present — and `jcr:uuid` unless the primary type or another mixin still defines `rep:uuid`; then the cleaner (§4.3) removes an empty history | nothing |
| `set` / `remove-property` on or below a versionable | the read-only rule (§4.1); `enter` of the versionable and its changed ancestors is a no-op | nothing |
| `remove-node` of a versionable, or of a subtree containing versionables | the deletion is allowed unless a **checked-in ancestor** makes the parent read-only; the cleaner per removed versionable | nothing (stale path stays) |
| `move` / `rename` of a versionable or of a subtree containing one | no history change (`enter` is a no-op); the moved nodes are added at the destination, so the read-only rule applies there; `:source-path` is written as WCE §5.5 | new path for each moved versionable |
| move onto a path whose versionable was removed in the same save | §4.5 | new path |
| `copy` (`Workspace.copy`, its own commit) of a versionable or a subtree with versionables | each copy is a new versionable (fresh `jcr:uuid`, `jcr:isCheckedOut = true` autocreated, version properties not copied) and gets a **new** history; when the **copy root** is versionable the commit info carries `jcr:copiedFrom` = the source's `jcr:baseVersion` id (`WorkspaceDelegate.copy`), and §4.6 applies | path of each copy |
| `order-before` | invisible (`:childOrder` is hidden) | nothing |

### 4.5 Replacing a versionable at the same path in one save

When the before and after states both have a versionable node at path *p*
but they are different nodes:

* the cleaner does **not** remove the old node's history (§4.3);
* if the new node was **moved** there (`nodeWasMoved`), its different
  `jcr:versionHistory`/`jcr:baseVersion`/`jcr:predecessors` are accepted, no
  restore runs, but a **different `jcr:isCheckedOut` value triggers a
  check-out (old checked in, new checked out: `jcr:predecessors :=
  [jcr:baseVersion]`) or a check-in (old checked out, new checked in)**. The
  check-in cannot succeed: `ReadWriteVersionManager.createVersion` reads the
  moved node's `jcr:predecessors`, which its own check-in emptied, and
  `calculateVersion` throws `IllegalStateException("Mandatory
  jcr:predecessors property is empty on node <jcr:uuid>")` — a runtime
  exception out of the save (a node without the property fails
  `Validate.checkState` first, with an `IllegalStateException` too);
* if the new node was **added** there, `jcr:versionHistory` appears as
  deleted in the session diff (the new node gets its own history in `enter`)
  and is accepted because the node has a new identifier; a differing
  `jcr:isCheckedOut` likewise triggers check-out/check-in of the new node.

froe reproduces the check-out and refuses the check-in naming
`IllegalStateException` and Oak's message (§8 case 19).

### 4.6 `jcr:copiedFrom` in a copy commit

`getOrCreateVersionHistory` writes `jcr:copiedFrom` on **every** history it
visits in a commit whose info has the key (§2.1 step 4). In a
`Workspace.copy` commit with a versionable copy root, `VersionEditor.enter`
calls it for every versionable node the diff enters, so `jcr:copiedFrom =
<source base version id>` lands on:

* the copy root's new history (the intended effect);
* the new histories of versionable descendants of the copy (the source
  root's id, not their own sources');
* the **existing** histories of versionable **ancestors** of the copy
  destination (they are entered as changed), overwriting any previous value.

froe reproduces all three.

### 4.7 A copy out of version storage

`Workspace.copy` checks only the destination's parent for protection, so a
source in version storage is copied like any other (`WorkspaceDelegate`
`WorkspaceCopy.copy`): `TreeUtil.addChild(dest, name, <source primary type>)`
autocreates the type's items on the **fresh** node before the source's
properties are written — and every `VERSION_PROPERTY_NAMES` property of the
source is dropped. A mandatory autocreated property with neither a default
nor a generated value (`jcr:uuid`, `jcr:created`, …) fails
`TreeUtil.autoCreateProperties` with `RepositoryException("Unable to
auto-create value for <dest>/<name>")`: `nt:frozenNode`'s
`jcr:frozenPrimaryType`/`jcr:frozenUuid`, `nt:versionHistory`'s
`jcr:versionableUuid`, `nt:versionedChild`'s `jcr:childVersionHistory`. Every
frozen node, version, history, and storage intermediate holding a history
fails so; froe refuses those copies with Oak's exception. What Oak accepts —
a `jcr:versionLabels` node (its labels, `REFERENCE`s to the versions,
copied with it), an intermediate left empty by §4.3 — froe copies as Oak
does.

---

## 5. froe's semantics: "a change on a versionable node creates a new version"

### 5.1 Scope and modes

* **`auto` (default)**: a batch that changes the versioned state of an
  existing versionable node leaves that node with one new version recording
  the result, and in the check-out state it had before the batch.
* **`--no-auto-version`**: Oak's plain save — no versions are created;
  edits Oak would refuse because of a checked-in node are refused with Oak's
  code (§5.3, §7). Versionable nodes are still created, moved, copied and
  removed with all of §4's effects.

Both modes reproduce every hook effect of §2–§4; R-version is retired in
favour of the narrower refusals of §7.

### 5.2 Which versionable nodes get a new version

Let *S₀* be the state after the batch's explicit version operations (§5.7)
and *S₁* the state after the batch's content operations and Oak's save hooks.

**Frozen state.** For a versionable node *V* in a state *S*, `F(V, S)` is the
tree §3.4 would build for *V* in *S*, with these removed: every `jcr:uuid` of
a frozen node (random), every property in `VERSION_PROPERTY_NAMES` anywhere
(maintained by Oak, never by the batch), and the version node around it. It
includes `jcr:frozenPrimaryType`, `jcr:frozenMixinTypes`, `jcr:frozenUuid`
(path-derived ids included, so renames inside the scope count), the copied
properties, the copied `:childOrder`, and each `nt:versionedChild` with its
`jcr:childVersionHistory`.

**A — changed versioned state.** *V* ∈ **A** iff a node with *V*'s
`jcr:uuid` is versionable (§1.1) in both *S₀* and *S₁* and `F(V, S₀) ≠
F(V, S₁)`. Its path may differ between the two (a moved versionable is judged
by identity).

Hence, informally:

* a COPY/VERSION property of *V* set, changed or removed → *V* ∈ A; an
  IGNORE/INITIALIZE/COMPUTE property (e.g. `mix:lockable`'s) → not;
* a descendant reached through COPY children, or VERSION children that are
  not versionable, changed (any non-identity property, its types, its
  `:childOrder`, a child added, removed, moved in or out, renamed) → *V* ∈ A;
* below a VERSION child that is itself versionable, only that child's
  existence and history identity are in *V*'s state: edits inside it version
  the inner node, not *V* — unless the inner node is reached through a COPY
  child, where its whole state (version properties excepted) is in *V*'s;
* `order-before` among *V*'s scope children → *V* ∈ A (the frozen node copies
  `:childOrder`), although Oak's save itself does not see it;
* a versionable child added below *V* through a VERSION child, or an existing
  child becoming versionable → *V* ∈ A (a frozen copy becomes an
  `nt:versionedChild`);
* *V* moved or renamed with nothing else changed → **not** in A (a version
  has no name or path); *V* removed, or no longer versionable → not in A;
* *V* newly versionable (added, copied, mixin added) → not in A: it gets its
  history and root version (§2) and **no first version** — this is exactly
  what Oak does on creation, the root version marks the creation, and the
  first content version comes with the first change. (Question 1.)

An implementation need not build `F`: walking each change the batch's diff
reports up its ancestors decides membership — at each step from a node to its
parent, continue through COPY, and through VERSION only if the node is not
versionable; a versionable node met on the way is a candidate (and, entered
through VERSION, ends the walk for property changes of deeper nodes); then
compare only the reached items between *S₀* and *S₁*.

**R — checked-in nodes Oak needs checked out.** *C* ∈ **R** iff *C* is
versionable with `jcr:isCheckedOut = false` in *S₀* and, with every member of
R checked out, Oak would still reject a batch operation because of *C*:

* **session rule**, evaluated per operation on the transient state as the
  batch proceeds: `set` and `remove-property` on node *N* with the property's
  OPV ≠ IGNORE, and `set-mixins` on *N*, are rejected when
  `internalIsCheckedOut(N)` (§1.3) is false; *C* is the node where the walk
  stopped;
* **commit rule**, evaluated over the diff of each Oak commit the batch
  makes (each copy commit and the save): a `VERSION 1`/`VERSION 0` of §4.1;
  *C* is the node where the `wasCheckedIn` walk that made the failing node
  (or, for a removed node, its nearest surviving ancestor) read-only stopped.

Iterate to a fixed point (checking out *C* only flips *C*'s walk; each round
adds distinct nodes). In auto mode R is checked out before the operations;
with `--no-auto-version` a non-empty R refuses the batch with the first
rejection's code.

**W = A ∪ R**, each member identified by `jcr:uuid`.

### 5.3 What each member gets

For *V* ∈ W, with `c₀` = its `jcr:isCheckedOut` in *S₀*:

| `c₀` | before the content operations | after the save |
| --- | --- | --- |
| `false` (checked in) | `checkout(V)` | `checkin(V)` — ends checked in with a new base version |
| `true` (checked out) | nothing | `checkpoint(V)` = `checkin` + `checkout` — ends checked out, `jcr:predecessors = [new version]` |

A member that no longer exists, or is not versionable, in *S₁* gets nothing
after the save (its check-out, if any, stays — Oak offers no other way to
remove or unversion a checked-in node's content). A member's check-in that Oak
would fail (an OPV ABORT item in its scope — e.g. a `jcr:mergeFailed`
property —, an OPV lookup failure, a versionable child without
`jcr:versionHistory`, a name collision, a unique-index violation by a frozen
copy) refuses the **whole** batch before anything is written: froe never
publishes the partial result Oak's sequence would leave.

### 5.4 Order

1. Explicit version operations (§5.7) before the phase (§5.7: each phase
   of content between two operations follows steps 2–4 on its own).
2. `checkout` of each `c₀ = false` member of W, in ascending path order of
   *S₀* (check-outs commute; the order is only for the oracle's determinism).
3. The batch's content operations, in batch order: each `copy` is its own
   commit at its position, the rest one `save()` at the end
   (WCE §5.6, unchanged).
4. For each member existing and versionable in *S₁*, **deepest first**
   (descending path depth in *S₁*, ties in ascending path order): `checkin`
   or `checkpoint` per §5.3.

Deepest first makes an outer node's version — which records an inner
versionable reached through COPY with its version properties — capture the
inner node's newest state; for the usual VERSION nesting the order is
immaterial (an `nt:versionedChild` holds only the history id).

### 5.5 The JCR call sequence (the oracle)

With `vm = session.getWorkspace().getVersionManager()`:

```java
// 1. explicit operations, each committing by itself (§5.7)
// 2.
for (String p : checkoutPathsAscending) vm.checkout(p);
// 3.
for (Op op : batch) { if (op.isCopy()) ws.copy(op.from, op.to); else op.applyTo(session); }
session.save();
// 4.
for (Member m : membersDeepestFirst) {
    if (m.wasCheckedIn) vm.checkin(m.pathAfter); else vm.checkpoint(m.pathAfter);
}
```

Each call is one Oak commit (two for `checkpoint`), so Oak's history is
`|checkouts| + |copies| + 1 + |checkins| + 2·|checkpoints|` commits; froe
publishes their composed end state with one head move. Index maintenance must
equal the commit-by-commit composition (§6.4).

### 5.6 Values froe chooses

* **Identifiers**: RFC 4122 v4, lowercase, from a cryptographic random source
  (§1.4). Collisions with existing `jcr:uuid` values are caught by the `uuid`
  index's uniqueness check like any other.
* **`jcr:created`**: froe takes one wall-clock reading *t* (ms) at planning
  time. Root versions created in the save get *t*. Check-ins are numbered in
  the order of §5.4 step 4 (explicit check-ins in step 1 first); the *k*-th
  gets `t_k = max(t_{k−1} + 1, created(base version of that node) + 1, t)`,
  `t_0 = t`. This is strictly increasing per history — what Oak's
  `Clock.ACCURATE` wait guarantees and `DateVersionSelector` relies on
  (`"two versions share the same jcr:created timestamp"` otherwise) — and is
  a value Oak could have produced. The text is §1.4's format in the zone of
  Question 2 (default UTC, `Z`).
* `--dry-run` lists, per member of W, the check-out, the version name it will
  get, and the histories it creates or removes.

### 5.7 Explicit version operations

Recommended, because they are small, fully specified above, and needed for
the `--no-auto-version` mode to be complete:

| `op` | Fields | Oak call | Effect |
| --- | --- | --- | --- |
| `checkin` | `path` | `vm.checkin(path)` | §3.1 |
| `checkout` | `path` | `vm.checkout(path)` | §3.5 |
| `checkpoint` | `path` | `vm.checkpoint(path)` | §3.6 |
| `add-version-label` | `path` (versionable), `version` (name), `label`, optional `move` (default `false`) | `vm.getVersionHistory(path).addVersionLabel(version, label, move)` | §3.7 |
| `remove-version-label` | `path`, `label` | `….removeVersionLabel(label)` | §3.7 |
| `remove-version` | `path`, `version` | `….removeVersion(version)` | §3.8 |
| `restore` | `path`, `version` | `vm.restore(path, version, false)` | §3.9, chained restores refused |

Rules:

* They address a **versionable node by path** (its history is derived); an
  orphaned history is not addressable (froe's maintenance handles those).
* Each is a **save boundary** (`write-session-semantics.md` §0), anywhere
  in the batch: the content before it is saved first (the probe's
  `s.save()` before the call). In Oak `checkout`, the label calls and
  `removeVersion` commit on a fresh `getLatestRoot()` and then
  `refresh(true)` the session, and `checkin` and `restore` throw
  `InvalidItemStateException` ("Unable to perform checkin. / Unable to
  restore. Session has pending changes.") when the session has pending
  changes; after the save there are none, so the rebase has nothing to
  carry and the exception never arises.
* Auto-versioning (§5.2) runs per **phase**: the content between two
  explicit operations (or the batch's ends) is one phase, whose *S₀* is
  the state the operation before it left; its check-outs come before the
  phase's content, its check-ins after the phase's save and before the
  next operation. The operations' own changes never trigger further
  versions.
* `checkout` and `restore` — and automatic versioning's own check-outs,
  including a `checkpoint`'s second call — run `checkNotLocked`
  (`VersionManagerImpl`): the node is locked when the first of itself
  carrying a `BOOLEAN` `jcr:lockIsDeep` and its nearest ancestor whose
  `jcr:lockIsDeep` is `true` is `mix:lockable` (`NodeDelegate.getLock`
  looks no further); a locked node fails with `LockException("Node at
  <path> is locked")` unless the session holds a token for that very path
  (`LockManagerImpl.canUnlock`) — one a `lock` earlier in the batch took
  and no `unlock` gave back. `checkin`, the label calls and
  `removeVersion` do not look at locks; `jcr:lockOwner` plays no part.
* Every refusal of §3 applies, with Oak's exception type or commit code in
  the message.

---

## 6. Index effects

Every node §2–§4 writes is an ordinary changed node to `IndexUpdate`: hooks
2 (`VersionHook`) runs before hook 6 (`IndexUpdate`), and `CompositeHook`
hands each hook the previous one's result (WCE §1.1). froe's incremental
maintenance (WCE §4), which runs over every changed node of the new tree,
**must include version storage**, with the exceptions below.

### 6.1 Property family

* `/oak:index/uuid` (unique, `jcr:uuid`, no path restriction): an entry for
  every new history, version and root version, and for every frozen node when
  §2.3 holds; removals for removed versions (§3.8) and histories (§4.3). The
  uniqueness check (WCE §4.3) applies.
* `/oak:index/nodetype` (fixture: `jcr:primaryType`, `jcr:mixinTypes`, no
  `declaringNodeTypes`): entries under `rep:versionStorage` for every **new**
  intermediate, `nt:versionHistory`, `nt:versionLabels`, `nt:version`,
  `nt:frozenNode`, `nt:versionedChild`. Frozen nodes carry no
  `jcr:mixinTypes` (it is skipped, §3.4), so no mixin keys. A store whose
  definition has `declaringNodeTypes` follows IPS §6 unchanged.
* **Every other synchronous property definition** sees the properties copied
  into frozen nodes: a definition on, say, `sling:resourceType` gains entries
  under `/jcr:system/jcr:versionStorage/…/jcr:frozenNode/…` at each check-in,
  subject to its own path filter; a **unique** definition whose property is
  copied into a frozen node therefore fails the check-in with `CONSTRAINT 30`
  (froe refuses, §5.3).

### 6.2 Reference index

`ReferenceEditor` (`plugins/index/reference/ReferenceEditor.java`) skips
**strong** `REFERENCE` values on nodes whose path starts with
`/jcr:system/jcr:versionStorage` but **indexes weak references everywhere**:

| Property | Indexed? |
| --- | --- |
| versionable's `jcr:versionHistory`, `jcr:baseVersion`, `jcr:predecessors` (`REFERENCE`s outside version storage) | yes, in `:references` — changed by creation, check-in (base X→Y, predecessors [X]→[]), check-out ([]→[Y]), restore and history connection |
| version `jcr:predecessors`/`jcr:successors`, `jcr:childVersionHistory`, labels, `REFERENCE`s copied into frozen nodes | **no** |
| history `jcr:copiedFrom` (`WEAKREFERENCE`), weak references copied into frozen nodes | **yes**, in `:weakreferences`, with version-storage paths |

`jcr:uuid`s of removed version-storage nodes join `rmIds`; the integrity check
then sees only references outside version storage (§3.8). A content node
referenced only from frozen copies can be removed.

### 6.3 What is not indexed

* `VersionablePathHook`'s writes (`jcr:mixinTypes = [rep:VersionablePaths]`
  and `default` on histories) happen after `IndexUpdate` (§2.4) and are
  **excluded** from froe's index diff, now and in every later batch (they are
  unchanged then). When a history carrying them is later removed, the deleted
  node's `rep:VersionablePaths` key is removed from the mirror anyway — a
  removal of an absent entry, which WCE §4.4 already covers (the `:index`
  counter is still drawn).
* Asynchronous definitions (Lucene, `counter`) are left to the lane.

### 6.4 Commit boundaries

The Oak sequence of §5.5 is several commits; froe applies one. The written
index state is the commit-by-commit composition, and the only order-sensitive
rules — the unique check and `ReferenceEditor`'s skip of a strong reference
added in the commit that removes its target (WCE §4.5) — must be evaluated per
Oak commit: froe computes each commit's delta on its in-memory overlay in
sequence and writes each definition's storage once. `:count_*` draws happen at
each commit's call sites (WCE §4.4).

---

## 7. Refusals

**Oak's own failures**, which froe reproduces as refusals naming the code and
the path (with `--no-auto-version`, and in `auto` for anything §5 cannot
avoid):

| Code / exception | Trigger | Where |
| --- | --- | --- |
| `javax.jcr.version.VersionException` "Node [...] is checked in" | `set`/`remove-property` (OPV ≠ IGNORE) or `set-mixins` on a node whose session walk is checked in | `NodeImpl`/`PropertyImpl` preconditions |
| `OakVersion0001` NODE_CHECKED_IN | commit read-only rule (§4.1) | `VersionEditor` |
| `OakVersion0000` UNEXPECTED_REPOSITORY_EXCEPTION | OPV lookup failure in the editor or in `VersionableState` (no matching definition; deleting below a read-only node) | `VersionEditor`, `VersionableState` |
| `OakConstraint0100` "Property is protected" | a change of a `VERSION_PROPERTY_NAMES` property on a versionable (not moved over a deleted node) | `VersionEditor` |
| `OakConstraint0100` "Item is protected" | any session change in version storage | `VersionStorageEditor`, `VersionLabelsEditor` — covered by **R-system-protected** |
| `IllegalStateException` "Mandatory jcr:predecessors property is empty on node …" | a checked-in versionable moved over a removed checked-out one (§4.5) | `ReadWriteVersionManager.calculateVersion` |
| `RepositoryException` "Unable to auto-create value for …" | a copy out of version storage of a frozen node, version or history (§4.7) | `TreeUtil.autoCreateProperties` |
| `RepositoryException` "Invalid jcr name …", `IllegalArgumentException`, `NameValidator` | a label Oak's name mapping, tree or `NameValidator` refuses (§3.7) | `GlobalNameMapper`, `AbstractMutableTree`, `NameValidator` |
| `TypeEditor`, `NameValidator` codes | anything `VersionHook` writes — a restored value, a history — that the type registry or the namespaces refuse (§9 item 7) | the whiteboard editors, after `VersionHook` |
| `OakVersion0003` OPV_ABORT_ITEM_PRESENT | check-in with an ABORT property or child in the frozen scope | `VersionableState` |
| `OakVersion0002` NO_SUCH_VERSION | label or restore pointing at a version not in the history, or at the root version | `VersionLabelsEditor`, `ReadWriteVersionManager.restore` |
| `OakConstraint0000` | label referencing an unknown identifier | `VersionLabelsEditor` |
| `OakVersion0007` ROOT_VERSION_REMOVAL | `remove-version` of `jcr:rootVersion` | `ReadWriteVersionManager.removeVersion` |
| `OakIntegrity0001` | `remove-version` of a still-referenced version (base version, predecessor of a checked-out node) | `ReferenceEditor` |
| `OakConstraint0030` | a frozen copy or restored node duplicating a unique key | `PropertyIndexEditor` |
| `UnsupportedRepositoryOperationException` | version operation on a non-versionable node (incl. `mix:simpleVersionable`); activities, configurations, merge | `oak-jcr` |
| `LabelExistsVersionException`, `VersionException` (no such version/label, root restore, missing versionable), `ItemExistsException` (restore conflicts) | §3.7–§3.9 | `oak-jcr` |
| `LockException` "Node at … is locked" | `checkout`/`restore` (explicit, a checkpoint's second call, automatic versioning's check-outs) of a node locked without this session's token (§5.7) | `VersionManagerImpl.checkNotLocked` |
| `OakVersion0004` NO_VERSION_TO_RESTORE | a chained restore whose child history has no version created by the restored version's time (§3.9) | `ReadWriteVersionManager.restore` |

**froe's own**, where Oak would corrupt, crash or behave non-deterministically:

| Name | Predicate |
| --- | --- |
| **R-system-protected** | any batch operation whose target is at or below `/jcr:system/jcr:versionStorage` (`write-registration-and-blobs.md` §1.4) |

> **Correction (plan 0012 review).** R-version-restore, R-version-op-order,
> R-copy-version-storage and the version operations' R-lock are withdrawn:
> a chained restore is reproduced (§3.9), a version operation after content
> is a save boundary (§5.7), a copy out of version storage Oak accepts is
> copied (§4.7), and locks are judged as `checkNotLocked` judges them
> (§5.7). `removeExisting` is not offered.

> **Correction (plan 0012).** R-version-inconsistent and
> R-version-name-collision are withdrawn. A name collision is reproduced
> (§3.2). Every state they covered is now refused under the runtime exception
> Oak's version code throws, with Oak's message where it has one:
> `IllegalArgumentException` — `Not referenceable` (`Utils.uuidFromNode`: a
> versionable, removed versionable, history, root version or restored version
> without `jcr:uuid`), `No version history for this node`
> (`getVersionHistory`), `Cannot append absolute path …` / `Invalid name: `
> (`getVersionHistoryPath` and the builder walk over an identifier containing
> `/`, which otherwise nests the history as Oak does), `Not a valid identifier
> '…'`, and a clock year past 9999 (`ISO8601.format`);
> `StringIndexOutOfBoundsException` — an identifier shorter than six UTF-16
> units (`begin …, end …, length …`); `NullPointerException` — an unresolvable
> predecessor, a root version or removed version without
> `jcr:successors`/`jcr:predecessors`, `remove-version` of
> `jcr:versionLabels` (no `jcr:uuid`), a checkout without `jcr:baseVersion`, a
> versionable child without `jcr:versionHistory`, a restored version without
> `jcr:created`, a frozen node without a `NAME` `jcr:frozenPrimaryType` or
> without `jcr:frozenUuid`, and the session's `getVersionHistory` on a
> versionable without `jcr:uuid`; `IllegalStateException` — `Missing
> jcr:successors property on …`, `Node does not have a jcr:primaryType`
> (`primaryTypeOf`); `NumberFormatException` — a non-numeric version-name
> suffix; `RepositoryException` — `Inconsistent version storage. Version at …
> does not have a jcr:frozenNode` (session-side restore). A restore whose
> history is missing is `OakVersion0002` with Oak's message, after
> `getOrCreateVersionHistory` creates it; a version without `jcr:uuid` gets the
> session's path-derived identifier — a label to it is stored as Oak stores
> it, a restore of it fails with `Not referenceable` in `restoreVersionable`.
> A commit whose state has no `/jcr:system/jcr:versionStorage` runs no
> `VersionHook` editor at all (its providers return none), so froe versions
> nothing there; `VersionablePathHook` creates the storage untyped through
> `child`. States froe's own code never leaves (a node it just wrote missing,
> a checkpoint reaching the commit step whole) are reported as internal
> errors, not refusals.

R-version itself (WCE §3.2, §3.12) is withdrawn; R-copy's versionable clause
(WCE §5.6.3) is withdrawn — copies of versionables are reproduced (§4.4, §4.6).

---

## 8. Interoperability cases

`phase_content_edit.rs` gains a versioning phase. The edit probe learns the
calls of §5.5/§5.7 (`checkin`, `checkout`, `checkpoint`, `restore`,
`add-version-label`, `remove-version-label`, `remove-version`, and
`add-mixin`/`set-mixins` already exist). Setup (Oak's own commits) creates the
versionables, the version histories the cases start from (by real
check-ins), and registers a test node type `froe:opv`
(`NodeTypeManager.registerNodeType`) with one property and one child-node
definition per OPV action (COPY, VERSION, INITIALIZE with a default value,
COMPUTE, IGNORE, ABORT) and an orderable residual child.

Each case lists the batch, and the **hand-derived** sequence §5.5 prescribes;
froe's `--dry-run --output json` must list the same checkouts, check-ins and
version names, and Oak replays the hand-derived sequence through the probe.

### 8.1 Comparison

As today, digest lines about the edited subtree, **plus** every digest line
under the histories of the versionables involved and every index line naming
version storage, with `:count_*` removed and:

* **identifier mapping** built structurally, then applied to values, index
  keys and paths: versionables by path; histories by their versionable's
  (mapped) uuid, which also maps the history's path; versions by
  (history, version name); frozen nodes by path when referenceable;
* **timestamps**: every `jcr:created` under version storage replaced by a
  token, after asserting it parses, is strictly increasing per history in
  version-graph order, and is at least the base version's;
* `jcr:successors` with two or more values: the order is a function of the
  (different, random) strings, so the lines are compared as mapped **sets**,
  and separately each store's emitted order is asserted to equal §3.3's
  `HashSet` order of that store's own values.

Oak booted on froe's result must then answer like Oak on its own result:
`getVersionHistory(p).getAllVersions()` names, `getBaseVersion(p).getName()`,
`isCheckedOut(p)`, `getVersionLabels()`, `getNodeByIdentifier` of a version,
and a `nodetype`/`uuid` index query over version storage.

### 8.2 Cases

| # | Batch (setup state) | Expected sequence / effect |
| --- | --- | --- |
| 1 | `add-node` `nt:unstructured` with mixin `mix:versionable` | history + root version (§2), `rep:VersionablePaths`/`default`, `uuid`/`nodetype`/`:references` entries; **no** version |
| 2 | `set-mixins` adding `mix:versionable` to a `mix:referenceable` node, and to a non-referenceable one | as 1; uuid kept / autocreated |
| 3 | `set` a property on a checked-out versionable | save; `checkpoint` → `1.0`, root `jcr:successors = [1.0]`, frozen node, predecessors `[1.0]` |
| 4 | same on a checked-in versionable with `1.0` | `checkout`; save; `checkin` → `1.1` |
| 5 | edit a grandchild through VERSION non-versionable children, plus `order-before` there | version of the outer node; frozen `jcr:frozenUuid` path ids; `:childOrder` copied |
| 6 | edit inside a nested versionable (VERSION child) | inner versioned only; outer's existing frozen `nt:versionedChild` untouched |
| 7 | edits in both nested nodes, inner reached through a COPY child (`froe:opv` and `nt:file/jcr:content` made versionable) | deepest first; outer's frozen copy holds the inner's new `jcr:baseVersion` |
| 8 | `froe:opv` node: change each OPV-kind property in turn | COPY/VERSION → version; IGNORE/INITIALIZE/COMPUTE → none (and on a checked-in node, IGNORE needs no check-out) |
| 9 | ABORT property present, any versioned edit | froe refuses `OakVersion0003`; Oak's check-in fails |
| 10 | `remove-node` of a versionable with an empty history / with `1.0` / of a subtree with two versionables | history removed / kept; intermediates stay |
| 11 | `set-mixins` removing `mix:versionable` (checked out, empty history; and checked in → auto check-out first) | properties removed per §4.4; history removed when empty |
| 12 | `move` and `rename` of a versionable (checked in) | no version; `default` path rewritten; `:source-path` |
| 13 | `move` a node into and out of a versionable's scope | both containers versioned |
| 14 | `copy` of a versionable into a versionable ancestor's scope | new history with `jcr:copiedFrom` (weak reference indexed); ancestor's history gets `jcr:copiedFrom` (§4.6); ancestor versioned |
| 15 | `add-node` (referenceable, and not) under a checked-in versionable | check-out, save, check-in in both (A), although Oak's save alone would accept the referenceable one |
| 16 | explicit `checkin`, `checkout`, `checkpoint` (incl. checkpoint on a checked-in node: no version) | §3.1, §3.5, §3.6 |
| 17 | explicit labels: add, add existing without/with `move`, on root version, remove, remove absent | §3.7 codes |
| 18 | explicit `remove-version` of a middle version (relinking, labels dropped), of the base version, of the root | §3.8; `OakIntegrity0001`; `OakVersion0007` |
| 19 | remove a checked-out versionable and move a checked-in one onto its path, one save; and the reverse | §4.5: the reverse checks the moved node out; this way round the save's check-in throws `IllegalStateException` (empty `jcr:predecessors`), which froe names |
| 20 | `restore` of `1.0` with `1.1` present, then an edit in the same batch (auto) | restored state, checked in; then `checkout`, save, `checkin` → `1.0.0`; `1.0`'s two successors in `HashSet` order |
| 21 | a synchronous `property` index on a property copied into frozen nodes; a unique one | entries under version storage; `OakConstraint0030` refusal |
| 22 | any case creating a history | `nodetype` index has no `rep:VersionablePaths` entry (§6.3) |
| 23 | `--no-auto-version`: edit a checked-out versionable; edit a checked-in one; remove a checked-in one | no version; `VersionException`/`OakVersion0001` refusal; removal accepted |
| 24 | explicit operation after a content operation (`--no-auto-version`) | save, then the operation (§5.7) |
| 25 | a locked versionable (another session's lock): `checkin`, label; `checkout`, `restore`; `lock` + `checkout` in one batch; a deep lock on a lockable ancestor | accepted; `LockException`; accepted (token held); `LockException` |
| 26 | `restore` of a version whose versioned child is gone, its history holding a version older / only newer ones | chained restore; `OakVersion0004` |
| 27 | `copy` of a `jcr:versionLabels` node | copied with its labels |

---

## 9. Corrections to earlier documents

1. WCE §3.2's R-version and §6 item 5 are replaced by §5 and §7: versionable
   nodes are edited, moved, copied and removed, with every hook effect
   reproduced.
2. WCE §3.7.1: `VersionablePathHook` writes after `IndexUpdate`; its writes
   are never indexed (§6.3).
3. WCE §5.6.3: copying versionables is reproduced; `jcr:copiedFrom` lands on
   more histories than the copied one (§4.6).
4. WCE §5.7: `set-mixins` removal of `mix:versionable` follows
   `NodeDelegate.updateMixins` step 3 instead of refusing (§4.4).
5. WCE §4: incremental maintenance covers version storage, composes Oak's
   commits (§6.4), and indexes weak references in version storage.
6. ARCHITECTURE.md's "a batch changes exactly the nodes … its operations
   name": in `auto` mode a batch also writes check-out state, versions and
   frozen copies of the versioned scopes it touches; a check-in costs a walk
   and a copy of the node's whole versioned scope (binaries shared by record).
7. WCE §1.6, §3.4.2, §3.4.4: `VersionHook` (#2) runs before the whiteboard
   editors (#4) in the composite hook, and `EditorHook` diffs the previous
   hook's output, so `TypeEditor` (a `VisibleEditor`, hidden items aside)
   and `NameValidator` see everything `VersionHook` writes — histories,
   versions, frozen nodes, check-in state, restored content — and a version
   history call's own commit (§3.7, §3.8). froe runs both over those writes,
   without the session's rules, which judge the session's changes only.
8. §4.5 and case 19: the check-in a checked-in node moved over a checked-out
   one triggers throws `IllegalStateException` (empty `jcr:predecessors`);
   it was described as succeeding.
9. §3.7: a label is a JCR name mapped by `getOakName`, judged by the tree and
   `NameValidator` only; the earlier "plain JCR name" rule was froe's own,
   stricter for expanded names and laxer for unregistered prefixes.
10. `write-registration-and-blobs.md` §1.4 and Question 2: a copy out of
    version storage is accepted by the session, failed by `TreeUtil.addChild`
    for every frozen node, version and history (§4.7), and otherwise refused
    by policy.
11. §5.2's trial run, which decides the members to check out first, writes
    into memory of its own over the store — with a data store that only
    hashes — and the batch is then run for real; `apply` publishes no record
    the trial wrote.

## 10. Invariants

1. **Oak's sequence is the reference.** froe's single commit equals the end
   state of §5.5's JCR sequence, random identifiers and timestamps aside.
2. **No partial versioning.** If any step of the sequence would fail in Oak,
   froe refuses the batch.
3. **Versions depend only on frozen state.** Membership in A is decided by
   `F`, never by which operations were named.
4. **Hooks before `IndexUpdate` are indexed; `VersionablePathHook` is not.**
5. **Identity, not path.** Versionables are tracked by `jcr:uuid` across
   moves; histories by the derived path.

## Questions for the user

1. **First version for new versionables.** A node created versionable (added,
   copied, or given `mix:versionable`) gets its history and root version only
   — Oak's behaviour; its first content version comes with its first change.
   *Recommended: keep (no first version).*
2. **Time zone of `jcr:created`.** Oak writes the server JVM's zone, which
   froe cannot know. *Recommended: UTC (`Z`) by default, with an option
   `--time-zone ±hh:mm` for stores whose server runs elsewhere.*
3. **Move or rename of a versionable.** A version records no name or path, so
   a pure move creates no version. *Recommended: no version.*
4. **Default mode.** *Recommended: `auto` by default, `--no-auto-version` for
   Oak's plain save.*
5. **Restore scope.** Single-version restore onto the existing node is
   specified; chained restores of versioned children and `removeExisting`
   would add `DateVersionSelector` and identifier-removal semantics.
   *Recommended: offer the specified restore, refuse the rest for now.*
