# Content edits: the JCR session layer froe's operations stand for

Behaviour-exact specification of what Oak's JCR session layer does **before**
the commit hooks run, for every operation froe's `apply` accepts and for the
operations this document proposes, written so that froe can reproduce — not
refuse — every edit an administrative Oak session accepts, and refuse exactly
what that session refuses. It complements
[`write-content-edits.md`](write-content-edits.md) (cited as **WCE §n**), which
specifies the commit-hook chain; where the two meet, this document says which
side owns the effect, and where it corrects WCE it says so (§12).

It covers, in order: autocreated values (§1), mixin removal (§2),
`Node.setPrimaryType` (§3), the child-name order Oak builds `:childOrder` from
(§4), copies, locks and other operations that commit on their own (§5, §6),
atomic counters (§7), nodes without a primary type (§8), value constraints
(§9), and every other session-layer rule froe's operations touch (§10). §11
lists interoperability cases, §12 the refusals that remain, §13 the questions
only the product owner can answer.

## Sources and revisions

Oak Java is cited as `<module>` and a path below
`src/main/java/org/apache/jackrabbit/oak/`. The revision read is the one
[`README.md`](README.md) pins, commit
`4984c4cf26a7ca58ae9ce12c63190b7f492bda78`.

**Consumer build 1.90.0.** Every Oak file cited here was diffed against tag
`jackrabbit-oak-1.90.0`. None differs in anything specified: of the cited
files only `oak-commons` `commons/collections/IterableUtils.java` (trunk adds
`isInOrder`, used by nothing below) and `oak-segment-tar`
`segment/SegmentNodeStoreRegistrar.java` (trunk registers the `OAK-12214`
cache feature toggle) differ. **The specified behaviour is the same in both.**

Code outside Oak, read from the pinned Sling image
(`docker.io/apache/sling@sha256:8722cd66…`):

* `jackrabbit-jcr-commons` **2.22.3**
  (`artifacts/org/apache/jackrabbit/jackrabbit-jcr-commons/2.22.3/`):
  `org.apache.jackrabbit.util.ISO8601`, `org.apache.jackrabbit.value.DateValue`
  and `org.apache.jackrabbit.value.ValueHelper`, read from the jar's bytecode
  (`javap -c`); cited as **jcr-commons**.
* The JVM: the image configuration sets `JAVA_VERSION=jdk-21.0.10+7`,
  `LANG=en_US.UTF-8` and **no `TZ`**; neither `bin/launch.sh` nor any feature
  file sets `oak.locksupport`, `update.limit`, `user.timezone`,
  `oak.relaxed-locking` or `oak.refresh-interval`. `java.util.HashMap` was read
  from a JDK 22.0.1 `src.zip`; the code paths §4 relies on (`hash`,
  `putVal`, `resize`, `treeifyBin`, `putMapEntries` with `Math.ceil` sizing
  since JDK 19) are the same in JDK 21 — **inferred, not read from the image**;
  interop case I-4g (§11) confirms it.
* The Sling node types (`sling:Folder`, `sling:OrderedFolder`,
  `slingevent:Job` > `mix:lockable`, …) from the CNDs inside
  `org.apache.sling.jcr.resource` 3.3.6 and `org.apache.sling.event` 4.4.0.

The oracle session is the one the interop probe uses: Sling's request session
for HTTP basic `admin:admin`, so `AuthInfo.getUserID()` is `admin`, the
principal is administrative (every permission granted, hidden items
readable), and no login attributes are set (`RepositoryImpl.login`: refresh
interval `null`, relaxed locking `false`).

---

## 0. The model: a batch is a JCR call sequence with save boundaries

A froe batch stands for a sequence of JCR calls on one administrative session.
Most operations are transient session calls that one `Session.save()` commits
at the end. Three JCR operations are not transient — they read the
**persisted** head through `ContentSession.getLatestRoot()`, commit on their
own, and then `refresh(true)` the session:

| JCR call | Own commit | Source |
| --- | --- | --- |
| `Workspace.copy` | `WorkspaceDelegate.WorkspaceCopy.perform` → `root.commit(copyInfo)` | `oak-jcr` `jcr/delegate/WorkspaceDelegate.java` |
| `LockManager.lock` | `NodeDelegate.lock` → `sessionDelegate.commit(root)` | `oak-jcr` `jcr/lock/LockManagerImpl.java`, `jcr/delegate/NodeDelegate.java` |
| `LockManager.unlock` | `NodeDelegate.unlock` → `sessionDelegate.commit(root)` | same |

**Specified semantic.** An operation of this kind is a **save boundary**: the
batch is cut into *segments*; the transient operations before the boundary are
committed as one `save()`, the boundary operation commits as its own commit,
and the session continues from the new head. The equivalent JCR program for a
batch `o1 … ok copy o(k+2) …` is

```java
/* o1 … ok as session calls */  s.save();
s.getWorkspace().copy(from, to);   // its own commit, then refresh(true)
/* o(k+2) … */                    s.save();
```

froe still publishes **one** head move, whose content must equal the content
Oak's final head has after that sequence. That requires, at every boundary,
exactly what an Oak commit does (§5.1): the full hook chain (validation and
writes), and the reset of every session-scoped notion — the base state
(“transiently added”, `:source-path` annotation, §5.3), the touched-child order
model (§4.3) and the builder update counter (§4.4). A batch is refused if
**any** segment's commit would fail in Oak, even if a later segment would have
repaired it (Oak would have stopped at that `save()`).

The current interop probe calls `Workspace.copy` *without* a preceding
`save()`; §5.2 explains why that is a different (and for froe undesirable)
semantic, and §11 changes the probe.

---

## 1. Autocreated values

### 1.1 Where autocreation runs

Only these session operations autocreate; **no commit hook does**
(`TypeEditor.childNodeAdded` carries the comment “TODO: add any auto-created
items that are still missing” and does nothing):

| Call | Autocreates for | Source |
| --- | --- | --- |
| `Node.addNode(name, type)` | the primary type | `NodeDelegate.addChild` → `TreeUtil.addChild` |
| `Node.addMixin`, `setMixins` (added part) | each added mixin | `NodeDelegate.addMixin`/`updateMixins` → `TreeUtil.addMixin` |
| `Node.setPrimaryType` | the new primary type | `NodeImpl.internalSetPrimaryType` → `TreeUtil.autoCreateItems` |
| `Workspace.copy` | every copied node's primary type and mixins | `WorkspaceCopy.copy` → `TreeUtil.addChild`, `TreeUtil.addMixin` |
| an autocreated child node | its own primary type, recursively | `TreeUtil.autoCreateItems` → `TreeUtil.addChild` |

`TreeUtil` is `oak-security-spi` `plugins/tree/TreeUtil.java`; the others are in
`oak-jcr` `jcr/session/NodeImpl.java`, `jcr/delegate/NodeDelegate.java`,
`jcr/delegate/WorkspaceDelegate.java`.

### 1.2 `TreeUtil.autoCreateItems(tree, type, typeRoot, userID)`

`type` is the **compiled** type node `/jcr:system/jcr:nodeTypes/<name>` (WCE
§5.1.1), which already contains every inherited definition. In order:

1. **Properties** (`autoCreateProperties`): for each child `definitions` of
   `type/rep:namedPropertyDefinitions`, in the order `Tree.getChildren()`
   returns them (§4: `plugins/nodetype/TypeRegistration` writes these nodes
   through `NodeBuilder` and never a `:childOrder`, so it is the map order of
   the persisted state, i.e. ascending `(unsigned MapRecord.getHash(name),
   name)`):
   * name `rep:primaryType` or `rep:mixinTypes` → skipped; name `rep:uuid` →
     treated as `jcr:uuid`;
   * `definition` = the **first** child of `definitions` (same iteration
     order; the children are keyed by required type, `STRING`, `LONGS`, …)
     whose `jcr:autoCreated` is `true` (`TreeUtil.getBoolean`: a `BOOLEAN`
     property whose value is true); none → skip;
   * if `tree.hasProperty(name)` (a visible property of that name exists, any
     type) → skip — **an existing value is never replaced**;
   * otherwise `autoCreateProperty(name, definition, userID)` (§1.3); a `null`
     result throws `RepositoryException("Unable to auto-create value for
     <path>/<name>")`, which fails the JCR call.
2. **Child nodes**: for each child `definitions` of
   `type/rep:namedChildNodeDefinitions` (same order), the first child
   definition with `jcr:autoCreated` true; if one exists and
   `!tree.hasChild(name)`: `TreeUtil.addChild(tree, name,
   getName(definition, "jcr:defaultPrimaryType"), typeRoot, userID)` (§1.6).
   Residual definitions never autocreate.

Properties are set with `Tree.setProperty`, i.e. **without** the session-layer
definition and protection checks of §10.1; the values are validated only by
`TypeEditor` at commit. The order in which properties are set does not reach
the bytes: `oak-segment-tar` `segment/Template.java` sorts a node's property
templates.

### 1.3 `TreeUtil.autoCreateProperty(name, definition, userID)`

Dispatch is on the **property name**, not on the declaring type or the
definition's required type:

| Name | Value | Type |
| --- | --- | --- |
| `jcr:uuid` | `UUIDUtils.generateUUID()` = `UUID.randomUUID().toString()` (version-4, lower-case, 36 characters) | `STRING` |
| `jcr:created`, `jcr:lastModified` | `ISO8601.format(Calendar.getInstance())` (§1.7) | `DATE` |
| `jcr:createdBy`, `jcr:lastModifiedBy` | `Objects.toString(userID, "")` | `STRING` |
| anything else, definition has `jcr:defaultValues`, `jcr:multiple` true | all default values, with the stored property's type (`values.getType()`) | the defaults' array type |
| anything else, `jcr:defaultValues` with ≥ 1 value, not multiple | the first default value | the defaults' base type |
| anything else | `null` → the `RepositoryException` of §1.2 | — |

Consequences froe must reproduce:

* A registered type declaring, say, `- jcr:created (STRING) autocreated` still
  gets a `DATE`; `TypeEditor` then fails the commit with code 55 (WCE §5.1.3).
* Every `jcr:created`/`jcr:lastModified` is a separate `Calendar.getInstance()`
  call, so two such values written in one batch may differ by milliseconds in
  Oak; froe writes one instant (§1.10), and the interop harness maps (§1.11).
* The type of a default value is the type of the stored `jcr:defaultValues`
  property in the compiled registry (for `mix:atomicCounter`'s `oak:counter =
  '0'` that is `LONGS`, so the value is `LONG 0`); froe reads it from the
  registry, it does not re-derive it from the CND.

### 1.4 Autocreated items of the built-in types

From `oak-core` `src/main/resources/org/apache/jackrabbit/oak/builtin_nodetypes.cnd`
(identical at 1.90.0). `jcr:primaryType` (nt:base, autocreated) is skipped by
rule 1.

| Declared on (and inherited by) | Item | Oak's value | Disposition |
| --- | --- | --- | --- |
| `mix:created` (→ `nt:hierarchyNode`, `nt:file`, `nt:folder`, `nt:linkedFile`, `sling:Folder`, `sling:OrderedFolder`, …) | `jcr:created` (DATE, protected), `jcr:createdBy` (STRING, protected) | now, user id | reproduce (§1.10) |
| `mix:lastModified` (→ `nt:resource`, `oak:Resource`) | `jcr:lastModified` (DATE), `jcr:lastModifiedBy` (STRING) — **not** protected | now, user id | reproduce |
| `mix:referenceable` (→ `nt:resource`, `mix:shareable`, `mix:versionable`, …) | `jcr:uuid` (STRING, protected, mandatory) | random UUID | reproduce (froe's own random UUID; interop maps) |
| `mix:atomicCounter` | `oak:counter` (LONG, protected) `= '0'` | `LONG 0` | reproduce (§7) |
| `mix:etag` | `jcr:etag` (STRING, protected), **no default** | none: `RepositoryException` | **Oak refuses** adding `mix:etag` (or a type inheriting it) unless the node already has a visible `jcr:etag` |
| `mix:simpleVersionable` (→ `mix:versionable`) | `jcr:isCheckedOut` (BOOLEAN) `= 'true'` | `true` | out of scope: **R-version** (WCE §3.2) |
| `nt:versionHistory`, `nt:version`, `nt:frozenNode`, `nt:versionedChild`, `nt:activity`, `nt:configuration`, `rep:NodeType` | version / system items, several with no default | — | **R-system**/**R-version**; `nt:activity` (`jcr:activityTitle`, no default) and `nt:configuration` (`jcr:root`, no default) are refused by Oak itself |

No built-in **non-system** type autocreates a child node.

### 1.5 Registered types

The rule of §1.2–§1.3 is generic: any named property definition with
`jcr:autoCreated` true is filled by name-dispatch, default values, or fails the
call; any named child-node definition with `jcr:autoCreated` true is added. froe
evaluates it against the compiled registry it already reads
(`crates/froe/src/writer/content_edit/node_types.rs`), with the registry's
persisted iteration order for “first definition”.

### 1.6 Autocreated child nodes

`TreeUtil.addChild(parent, name, typeName, typeRoot, userID)`:

1. `typeName == null` (the definition has no `jcr:defaultPrimaryType`) →
   `getDefaultChildType(typeRoot, parent, name)`: over the parent's effective
   types (`getEffectiveType`: primary then mixins, each only if its type node
   exists), first **all named** definitions `rep:namedChildNodeDefinitions/<name>`
   then **all residual** ones, each through `findDefaultPrimaryType` (first child
   with a `NAME` `jcr:defaultPrimaryType`, and for a name with an `[n]` index
   only a definition with `jcr:sameNameSiblings`). None →
   `ConstraintViolationException("No default node type available for …")`.
   (Note the order differs from `EffectiveType.getDefaultType`, §8, which goes
   type by type, named then residual.)
2. The type must exist (`NoSuchNodeTypeException`), must not be abstract —
   **unless** it equals `getDefaultChildType(...)` for this name (OAK-1013) —
   and must not be a mixin.
3. `parent.addChild(name)` — appends `name` to the parent's `:childOrder` if
   the parent has one (WCE §5.4) — then `jcr:primaryType` (`NAME`), then
   `setOrderableChildren(true)` if the type's own `jcr:hasOrderableChildNodes`
   is true (`:childOrder = []`), then `autoCreateItems` for the type.

So an autocreated child is appended to the parent's `:childOrder` **after** the
parent's own `:childOrder` was created — the parent's list names it.

### 1.7 “Now” as Oak writes it

`ISO8601.format(Calendar.getInstance())` (jcr-commons 2.22.3, `format(Calendar)`
= `format(cal, true)`):

* `Calendar.getInstance()` is a `GregorianCalendar` (locale `en_US` in the
  image) in the JVM default time zone, set to the current
  `System.currentTimeMillis()` — **millisecond precision, truncated**, never
  rounded;
* text: `YYYY-MM-DDThh:mm:ss.SSS` from the calendar's fields in that zone —
  year zero-padded to 4 digits (`getYear`: BC years become `1 - year`; a year
  outside ±9999 throws), month `MONTH + 1`, `HOUR_OF_DAY`, all zero-padded to
  2, milliseconds to 3;
* then the zone designator from `TimeZone.getOffset(timeInMillis)` at that
  instant: `Z` when the offset is 0, else `+hh:mm`/`-hh:mm` with
  `hh = |offset| / 3 600 000` and `mm = (|offset| / 60 000) mod 60` (seconds of
  the offset are dropped);
* stored as a `DATE` property whose segment value is exactly that string.

In the image no `TZ` is set, so the default zone is the base image's
`/etc/localtime` — **expected UTC, giving the `Z` suffix; not verified**
(interop case I-1a asserts it).

### 1.8 The user id

`sessionDelegate.getAuthInfo().getUserID()` — the same value Oak uses for
`jcr:createdBy`/`jcr:lastModifiedBy`, `jcr:lockOwner` (§6) and the copy
(`WorkspaceDelegate.copy` passes it to `WorkspaceCopy.perform`). `null` becomes
`""`. For the oracle and for an AEM/Sling administrator it is `admin`.

### 1.9 `jcr:uuid`

A fresh random UUID per autocreation and per copied `jcr:uuid` (WCE §5.6.1).
froe already draws its own (`fresh_uuid`,
`crates/froe/src/writer/content_edit/tree/session.rs`); only its source differs
from Oak's `SecureRandom`, which no comparison can observe.

### 1.10 Proposal: how froe obtains “now” and the user id

Two options on every writing command (`apply`, `set`, `copy`, …):

| Option | Meaning | Proposed default |
| --- | --- | --- |
| `--user ID` | the session user id of §1.8 | `admin` (Q1) |
| `--now TIMESTAMP` | the instant every autocreated `DATE` gets | the current time, truncated to the millisecond, in the host's default zone — what `Calendar.getInstance()` on this host would give (Q2) |

* `--now` must parse with jcr-commons `ISO8601.parse` (§9.3 grammar) **and**
  equal `ISO8601.format` of the parsed calendar (canonical form), so the stored
  string is exactly what an Oak with that clock and zone writes; anything else
  is a usage error.
* froe uses **one** instant for the whole batch. Oak's values for one batch are
  each a separate clock read; any of them is a value Oak could have written,
  and one fixed instant is the case of a fast enough Oak.
* The plan (and `--dry-run`, `--output json`) lists every autocreated item with
  path, value and reason, so a user sees `jcr:createdBy = admin` before
  confirming.
* With these, the existing **R-copy** autocreation refusals (WCE §5.6.3, §5.7)
  disappear; what remains is what Oak itself refuses (`mix:etag`, no default).

### 1.11 Interop mapping

Oak's run writes its own clock readings and UUIDs. The harness:

1. derives from the batch the list of `(path, name)` of every autocreated
   `DATE`, `STRING`-user and `jcr:uuid` item (froe's `--output json` lists
   them);
2. runs froe with `--now T --user admin`, `T` captured before Oak's run;
3. on Oak's digest lines replaces each Oak value of a listed `DATE` item by `T`
   (textual, as the copy's UUID is replaced today), after asserting the Oak
   value matches `^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}(Z|[+-]\d\d:\d\d)$`,
   lies within the probe request's wall-clock interval, and has the **same zone
   designator** as `T` (this is what verifies §1.7's zone claim);
4. maps every fresh `jcr:uuid` by path, as for the copy today, and with it the
   references the copy remapped;
5. compares user-id values unmapped (`admin` on both sides).

Index entries keyed by such values (a property index over `jcr:created`, the
`uuid` unique index) are covered by the same textual replacement, because the
comparison is a set of digest lines (`edited_lines` in
`crates/froe-cli/tests/interop/phase_content_edit.rs`), not an ordered list.

---

## 2. Mixin removal

### 2.1 `setMixins`, `removeMixin`, `updateMixins`

`NodeImpl.setMixins(String[])` builds a `LinkedHashSet` of the Oak names (input
order, duplicates dropped) and calls `NodeDelegate.setMixins(set)`:

* existing = `LinkedHashSet` of the node's `jcr:mixinTypes` (`TreeUtil.getNames`:
  only a `NAMES` property counts; anything else is “no mixins”);
* if existing is empty: `updateMixins(requested, ∅)`;
* else `toRemove` = existing names not in `requested` (existing order), and
  `requested` loses every existing name; `updateMixins(requested, toRemove)`.

`NodeImpl.removeMixin(m)` → `NodeDelegate.removeMixin`: `m` not among the
`NAMES` mixins → `NoSuchNodeTypeException`; else
`updateMixins(existing − m, {m})` — note it passes the **remaining** mixins as
“to add”, which step 1 below skips as already present.

`NodeDelegate.updateMixins(add, removed)`:

1. For each name in `add`, in order: `TreeUtil.addMixin(tree,
   TreeUtil::getMixinTypeNames, name, typeRoot, userID)`:
   * type missing → `NoSuchNodeTypeException`; abstract →
     `ConstraintViolationException`; not a mixin → `ConstraintViolationException`;
   * if the primary type is in the mixin's `rep:primarySubtypes` → return
     (implied, nothing written);
   * if any current mixin equals it or is in its `rep:mixinSubtypes` → return;
   * else `jcr:mixinTypes` = current list + name (`NAMES`), then
     `autoCreateItems(tree, mixinType, …)` (§1.2).
2. If `removed` is non-empty: `mixins` = `LinkedHashSet` of the current
   `jcr:mixinTypes` (after step 1); if `mixins.removeAll(removed)` changed it:
   `mixins.addAll(add)` (**all** of `add`, including names step 1 skipped as
   implied — Oak's own `FIXME`), and `jcr:mixinTypes` is set to `mixins`
   (`NAMES`). **When nothing remains the property is written as an empty
   `NAMES` array, not removed.**
3. If `removed` is non-empty, the clean-up (always, even if step 2 changed
   nothing):
   * `removedTypes` = `typeRoot.getChild(m)` for each removed name;
     `remaining` = `getNodeTypes(tree, typeRoot)`: the primary type's node (or
     `nt:base` when the node has no `NAME` `jcr:primaryType`) followed by each
     current mixin's node, existing or not;
   * **properties**: for each visible property `p` (`Tree.getProperties()`;
     hidden ones excluded), `old = findMatchingPropertyDefinition(removedTypes,
     p.name, p.type, exactTypeMatch = true)`; if `old` exists, `new =
     findMatchingPropertyDefinition(remaining, …, true)`; remove `p` when
     `new` is absent, or `old` is protected and `new` is not;
   * **child nodes**: for each visible child `c` (`Tree.getChildren()`),
     `typeNames` = for each of `c`'s `getNodeTypes` (primary or `nt:base`, then
     mixins) its `jcr:nodeTypeName` followed by its `rep:supertypes` (a
     `LinkedHashSet`); `old = findMatchingChildNodeDefinition(removedTypes,
     c.name, typeNames)`; if it exists, `new` = the same over `remaining`;
     `c.remove()` (which also drops `c` from the node's `:childOrder`) when `new`
     is absent, or `old` is protected and `new` is not.

`findMatchingPropertyDefinition(types, name, type, exact = true)` (`NodeDelegate`):

1. escaped name: `jcr:primaryType` → `rep:primaryType`, `jcr:mixinTypes` →
   `rep:mixinTypes`, `jcr:uuid` → `rep:uuid`;
2. for each type in order: `rep:namedPropertyDefinitions/<escaped>/<T>` where
   `T` is the property's type string (`STRING`, `LONGS`, …) — exists → return
   it; else `…/<UNDEFINED or UNDEFINEDS>` — exists → return it; else scan that
   name's definitions: one whose `jcr:multiple` equals the property's array-ness
   and that is **protected** → return **null at once** (“no fuzzy matches for
   protected items”, which also skips the residual search); with `exact` no
   fuzzy candidate is kept;
3. then for each type: `rep:residualPropertyDefinitions/<T>`, else
   `…/<UNDEFINED(S)>` → return; else null.

`findMatchingChildNodeDefinition(types, name, typeNames)`: for each type, for
each name in `typeNames`, `rep:namedChildNodeDefinitions/<name>/<typeName>`
exists → return; then the same over `rep:residualChildNodeDefinitions/<typeName>`;
else null. (A child whose type node is missing contributes a `null` type name;
`Tree.getChild(null)` throws — Oak fails the call. froe refuses that case.)

Worked examples, all on `nt:unstructured`:

| Removed | Items | Result |
| --- | --- | --- |
| `mix:created` | `jcr:created` (DATE), `jcr:createdBy` (STRING) | old named protected; new = residual `UNDEFINED`, unprotected → **both removed** |
| `mix:title` | `jcr:title` | old named unprotected; new residual → kept |
| `mix:lastModified` | `jcr:lastModified`, `jcr:lastModifiedBy` | unprotected → kept |
| `mix:referenceable` | `jcr:uuid` | old `rep:uuid/STRING` protected; new residual → **removed** |
| `mix:lockable` | `jcr:lockOwner`, `jcr:lockIsDeep` | protected → **removed** (the lock vanishes) |
| `mix:atomicCounter` | `oak:counter` | protected → **removed**; hidden `:oak-counter-`/`:rev-` stay (hidden, not visited) |

On a primary type without residual definitions the same items are removed
because `new` is absent.

### 2.2 Preconditions (all refuse in Oak)

`ItemWriteOperation.checkPreconditions` (`oak-jcr` `jcr/session/ItemImpl.java`):
the node must not be protected (`NodeDelegate.isProtected`, §10.2); the node
must be checked out (**R-version**). `setMixins` checks permissions only.

### 2.3 Disposition

**Reproduce** §2.1 exactly, including the empty `jcr:mixinTypes`, the
re-adding of implied mixins after a removal, and the removals; the subsequent
commit runs `TypeEditor` with `validate = true` (mixins changed), so the node is
fully re-validated (WCE §5.1.3). This replaces froe's `check_mixin_removal`
refusal (`crates/froe/src/writer/content_edit/tree/session.rs`).

---

## 3. `Node.setPrimaryType`

### 3.1 What Oak does

`NodeImpl.setPrimaryType(name)` (`oak-jcr` `jcr/session/NodeImpl.java`):

1. preconditions: node not protected (§10.2); node checked out (`VersionException`;
   **R-version** in froe);
2. `internalSetPrimaryType`: `getNodeTypeManager().getNodeType(name)` —
   missing → `NoSuchNodeTypeException`; abstract or mixin →
   `ConstraintViolationException`;
3. `dlg.setProperty(jcr:primaryType = name (NAME), exactTypeMatch = true,
   setProtected = true)` (§10.1): fails if the existing `jcr:primaryType` is an
   array (`ValueFormatException`), or if no definition matches against the
   node's **current** types (always found when the current primary type exists,
   via the `rep:primaryType/NAME` definition every primary type inherits from
   `nt:base`); the protection check is skipped;
4. `TreeUtil.autoCreateItems(tree, newType, …)` (§1.2) — only items not
   present;
5. `dlg.setOrderableChildren(nt.hasOrderableChildNodes())` — the **new type's
   own** `jcr:hasOrderableChildNodes` (`NodeTypeImpl`): true →
   `updateChildOrder(true)`: `:childOrder` = `getChildNames()` (§4, hidden
   children included) — written even when it existed (it is normalised:
   stale entries dropped, unlisted children appended); false →
   `removeProperty(:childOrder)` (touches the node even when absent, §4.3).

Nothing is cleaned up: properties and children of the old type stay. At commit
`TypeEditor` sees `primaryChanged` and fully re-validates the node and its
parent's `isValidChildNode` (WCE §5.1.3): an old property without a definition
in the new type fails with code 4, a missing mandatory item with 21/25.
Setting the same type again changes nothing but the `:childOrder`
normalisation and autocreation of missing items.

### 3.2 Proposed operation

```json
{"op":"set-primary-type","path":"/content/a","primaryType":"nt:unstructured"}
```

Effect: steps 1–5 exactly; the probe calls `n.setPrimaryType(t)`.
`R-identity-properties` for `set`/`remove-property` of `jcr:primaryType` stays —
Oak refuses those as protected (§10.1) — and this op is the way to change it.

---

## 4. Child-name order

### 4.1 Where Oak reads a child-name order

Every write of `:childOrder` other than an append/remove of one known name
(WCE §5.4) takes its order from `AbstractTree.getChildNames()`
(`oak-core` `plugins/tree/impl/AbstractTree.java`): if the node has a `NAMES`
`:childOrder`, `OrderedChildnameIterator(order, builder.getChildNodeNames())` —
listed names that are present, in list order, **each at most once** (a second
occurrence is no longer present), then every unlisted present name in builder
order; else `builder.getChildNodeNames()` alone. Builder names are read through
`SecureNodeBuilder.getChildNodeNames`, which for the administrative session
keeps every existing child, **hidden ones included**.

Readers, in froe's operations:

| Call | Order used | Source |
| --- | --- | --- |
| `orderBefore(name, before)`, `before` listed in `:childOrder` and an existing visible child | `:childOrder` alone (stale and duplicate entries kept) | `AbstractMutableTree.orderBefore` |
| `orderBefore(name, before)`, `before` not listed | `getChildNames()` | same |
| `orderBefore(name, null)` | **always** `getChildNames()` (the first loop never sets `found` for `null`) | same |
| move, both parents with `:childOrder` | `updateChildOrder(false)` = `getChildNames()` | `MutableTree.moveTo` |
| rename's “next sibling” | `parent.getNodes()` = `getChildNames()` filtered to existing visible children | `NodeImpl.rename`, `AbstractTree.getChildren` |
| `setPrimaryType` to an orderable type | `getChildNames()` | §3 |
| `Workspace.copy` source iteration | `getChildNames()` of the source in a fresh latest root | WCE §5.6.1 |

Builder order matters only where it is consumed: an unlisted child, a parent
without `:childOrder` (orderable only through a mixin — `TreeUtil.addChild`
looks at the primary type only — or never initialised), `orderBefore(…, null)`
with unlisted or hidden children, a rename's next sibling under such a parent,
and `setPrimaryType`.

### 4.2 Builder order of a persisted node

`SegmentNodeState.getChildNodeNames()` (`oak-segment-tar`
`segment/SegmentNodeState.java`): no children → empty; one → the template's
child name; more → `MapRecord.getKeys()` (`segment/MapRecord.java`): a diff
record answers its base map's keys; a leaf its keys in stored order; a branch
its buckets in bitmap order, recursively. Leaves are written sorted by
`MapEntry.compareTo` — `(getHash(name) & 0xFFFFFFFF, name, value)` with
`getHash(name) = (name.hashCode() ^ M) * M + A` — and branch buckets partition
by the hash's top bits (at level 6 all entries share bits 2–31, so the shift
quirk selects one bucket). Hence:

> **Base order** of any written child set = names sorted ascending by
> `(unsigned getHash(name), String.compareTo)` — canonical, independent of the
> map's history.

froe's reader (`crates/froe/src/content/map/mod.rs` `map_entries`) enumerates
diff → trie root, buckets in ascending bit order, leaf entries in stored order:
the **same order as `getKeys()`** for every well-formed map, and
`crates/froe/src/hashing.rs` `map_entry_hash` is `getHash`. froe can therefore
produce the base order of a stored node by reading it, and of any not-yet-written
child set by sorting with that key.

### 4.3 Builder order inside a session

The session's builder is a `SegmentNodeBuilder` (`MutableRoot`:
`store.getRoot().builder()`), a `MemoryNodeBuilder` (`oak-store-spi`
`plugins/memory/MemoryNodeBuilder.java`) whose modified nodes are
`MutableNodeState`s (`plugins/memory/MutableNodeState.java`). For a node `N`:

* untouched (no `MutableNodeState`): the base order of `N`'s current state;
* touched: `ModifiedNodeState.getChildNodeNames(base, nodes, copy = true)`:
  1. the names of `N`'s **base** (`MutableNodeState.base`) in base order,
     minus every key of `N.nodes`;
  2. then the keys of `new HashMap<>(N.nodes)` whose value exists, in that
     **copied** `HashMap`'s iteration order (`MapUtils.filterValues` collects
     into a `LinkedHashMap`, preserving it).

**`N.nodes`** maps child names to `MutableNodeState`s; a key is inserted the
first time a child is *touched* and is **never removed** (a removed child stays
as a key whose state is `MISSING_NODE`):

* `getMutableNodeState()` on any builder connects the chain root → that node
  (`UnconnectedHead.getMutableNodeState` recurses to the parent first, then
  `parentState.getMutableChildNode(name)` inserts the name if absent). It is
  called by `setProperty`, `removeProperty` (**even when the property is
  absent**), `setChildNode`, `remove()` (on the removed node, then on its
  parent), and `moveTo` (below);
* `setChildNode(name, state)` inserts `name` with a **fresh** child state, or,
  when `name` is already a key, `reset`s the existing one, which **keeps the
  child's own keys** (`ModifiedNodeState.unwrap` resets each key's state, never
  drops a key) — so a node removed and re-added in one segment keeps its old
  touched keys, as `MISSING` entries that revive in their old positions;
* reads (`getChildNode`, `hasChildNode`, `getProperty`, `getChildNodeNames`) never
  insert.

The **base** of a touched `N` is the state `N` had when its `MutableNodeState`
was created (the segment's persisted state, or a flushed state), or, after a
`reset`, the state it was reset to; a new node's base is `EMPTY_NODE`, so all its
children are in `nodes`.

**Java `HashMap` order** (`java.util.HashMap`, JDK 21): `spread(k) = h ^ (h >>> 16)`
with `h = String.hashCode()` (UTF-16, froe's `utf16_string_hash`). `N.nodes` is
a `new HashMap<>()`: capacity 16 on first insertion, doubled whenever the
entry count (all keys, missing ones included) exceeds `0.75 × capacity`, and
also doubled instead of treeified when an insertion makes a bin hold ≥ 9
entries while the capacity is below 64. Bins iterate in index order
`spread & (capacity − 1)`, entries within a bin in insertion order (resizes
split bins preserving relative order). The copy `new HashMap<>(nodes)` has
capacity `tableSizeFor(ceil(n / 0.75))` for `n` keys and is filled in the
original's iteration order. Since the copy's capacity never exceeds the
original's:

> **Touched order** = the existing keys of `N.nodes` sorted by
> `(spread & (C′ − 1), spread & (C − 1), insertion index)`, `C` the original
> capacity, `C′` the copy's — valid while no bin of either map is treeified.

A bin is treeified only when it reaches ≥ 9 entries at capacity ≥ 64; tree bins
iterate by their `next` links, where `putTreeVal` links a new node directly
after its tree parent and `moveRootToFront` moves the balanced root to the bin's
front. Reaching it needs ≥ 9 touched names of one node colliding in the low six
or more spread bits (Q3).

**Flushes.** A `SegmentNodeBuilder.getNodeState()` writes the builder's state
and `set`s the builder to the written `SegmentNodeState`:

* on the **root** builder it calls `RootHead.setState` → a brand-new root
  `MutableNodeState`: **every `nodes` map in the session is discarded**, and
  every node's base becomes the written current state (canonical base order);
  `updateCount` returns to 0;
* on a child builder it calls `parent.setChildNode(name, written)`: inserts or
  resets that key (a touch of the parent chain and of `name`), keeping `N`'s
  keys.

Flushes that occur during froe's operations:

1. **Every move** (`moveTo` → `annotateSourcePath` → `getSourcePath`): the walk
   calls `getNodeState()` on the moved node, then each ancestor, until one
   carries a session annotation (`:source-path` whose head value differs from
   its base value and is non-null) — each a child flush — and on reaching the
   root without one, a **root flush**. Then: `:source-path` is set on the moved
   node unless transiently added (WCE §5.5); the moved node's `getNodeState()`
   (a child flush); `newParent.setChildNode(newName, state)` (a **fresh** state
   for the moved node, its children back in base order — unless `newName` is
   already a key of the new parent, e.g. a node of that name was removed in
   this segment, in which case that entry is reset and keeps its keys);
   `remove()` of the
   source (its name becomes a `MISSING` key of the source parent). Rename is a
   move.
2. **The update limit**: `SegmentNodeBuilder.updated()` counts every
   `MemoryNodeBuilder.updated()` call of the session (child builders forward to
   the root): `setProperty` 1, `removeProperty` 1 only if something was
   removed, `setChildNode` 1, `remove()` 1 if the node existed, and the
   `setChildNode` inside each child flush. When the count exceeds
   `update.limit` = **10 000** (unset in the image), a root flush follows at
   once. A root flush also resets the count; a `save()` (`Commit` calls
   `changes.getNodeState()`) resets it and the whole session state (§0).
3. **A query with pending changes**: `MutableRoot.getQueryEngine`'s
   `getExecutionContext` wraps the index provider in a
   `UUIDDiffIndexProviderWrapper` over `getRootState()` — the root builder's
   `getNodeState()`, a root flush — whenever `hasPendingChanges()`
   (`modCount > 0`, any write since the last save). froe's operations reach
   it through the user manager's lookups: `getAuthorizable(id)` and
   `getAuthorizable(principal)` (`checkValidId`, `checkValidPrincipal`, the
   group or user an operation names when the batch did not create it,
   `isValidPrincipal` for an impersonator) and `IdentifierManager.getPath`.
   Image-verified (interop U16): a removal touches overflow node `0`, the
   add's group lookup flushes, and the add reads `rep:membersList` in stored
   order again.
4. Not reached by froe's operations: session refresh or rebase.

### 4.4 Can froe reproduce it exactly?

**Yes**, deterministically from the batch, with this model kept per segment:

* per node: its base child set (persisted, or the overlay at the last flush),
  the ordered touched-key list with existence, and the two capacities;
* per segment: the update counter and the flush points of §4.3, including the
  `:source-path` annotation walk that decides between a root flush and a chain
  of child flushes;
* the exact touch sequence of each JCR call froe stands for (the
  `MemoryNodeBuilder` calls listed in §4.3 for `addNode`/`TreeUtil.addChild`,
  autocreation, `setProperty`, `removeProperty`, `remove`, `moveTo`,
  `setOrderableChildren`, `:childOrder` writes on the parent).

froe today (`crates/froe/src/writer/content_edit/tree.rs` `child_names_of`)
lists base children in base position whether touched or not and appends new
ones in `BTreeMap` order, and `session.rs` `ordered_child_names` keeps
duplicate `:childOrder` entries; both differ from Oak and are why `R-child-order`
exists. With the model, `R-child-order` is lifted for every case except the
treeified-bin case of Q3.

---

## 5. Copy after edits, and moving what was copied

### 5.1 The segmented semantic

`Workspace.copy` (`WorkspaceImpl.copy` → `WorkspaceDelegate.copy`): checks the
destination's parent is not protected **in the session** (`checkProtectedNode`),
rejects an `[n]` index in the destination name, then on
`getLatestRoot()`: destination must not exist, its parent must, the source must
exist and not be the root; builds the copy (WCE §5.6.1) with the session's user
id; `root.commit(copyInfo)`; `sessionDelegate.refresh(true)`.

froe's semantic (§0): the operations before the copy are saved, the copy
commits from that head, the batch continues. To yield Oak's final state froe
must, at the boundary:

1. run the full commit reproduction for the segment (WCE §2–§5: validation,
   index maintenance, `TypeEditor` default types (§8), atomic counters (§7)),
   refusing if it would fail;
2. copy from the resulting state;
3. run the commit reproduction for the copy (its own diff: the new subtree and
   the destination parent's `:childOrder`);
4. reset the session notions for the next segment.

**Is that “copying the batch's current overlay”?** Only if the overlay copied
is the state *after* step 1's hook writes. Copy reads visible items only
(hidden properties and children excluded, WCE §5.6.1), so index storage,
`:source-path`, `:childOrder`, `:oak-counter-*` never matter; but two hook
writes are visible and do: a `jcr:primaryType` `TypeEditor` defaulted (§8) and
`oak:counter`/the removal of `oak:increment` (§7). With those applied, the
copied subtree is identical. The copy's own autocreated `DATE`s use the same
`--now` (Oak's are a later clock read; the harness maps them, §1.11).

The copy's source children are iterated in the latest root, which is a fresh
builder: the order is `:childOrder` (if `NAMES`) plus unlisted children in base
order (§4.2) — always pinned, so froe's copy-order refusal in
`structure.rs` `source_children` is lifted.

**Copy into its own subtree** (`to` below `from`): `WorkspaceCopy.copy` has no
check, iterates `source.getChildren()` lazily while adding below it, and
recurses without end (each level copies the copy just made); the call fails
with `StackOverflowError` and nothing commits. The recursion has no bound, so
it overflows every stack (measured in the image: 1 497 levels on a 512 KiB
thread stack, 14 734 on 4 MiB; larger stacks only take longer): it is Oak's
own failure, not a JVM limit, and froe reports it as
`java.lang.StackOverflowError` (rule name `StackOverflowError`).

### 5.2 Why not the probe's current call sequence

Today the probe runs `copy` inside the pending session. Oak then copies the
**persisted** source (ignoring the session's pending edits to it), commits, and
`refresh(true)` → `MutableRoot.rebase()` → `SegmentNodeStore.rebase`, which
resets the builder to the new head and replays the pending changes as a diff
(`ConflictAnnotatingRebaseDiff`), re-inserting every touched key in diff order
(§4.3 changes) and turning conflicts (a pending node at the copy's destination)
into a failed save. That semantic makes a batch's operations not see each
other, contrary to `docs/content-edits.md` (“each operation sees the effect of
the ones before it”), so froe does not adopt it; the probe gets an explicit
`s.save()` before every copy (§11).

### 5.3 Moving or renaming a node copied earlier

After the boundary the copy is persisted, so moving it is simply a move of a
persisted node: `annotateSourcePath` finds no session annotation on it or an
ancestor (unless an ancestor was itself moved earlier **in the same segment**),
`isTransientlyAdded` is false, and `:source-path` = its path in the segment's
base — the copy destination (or the annotated ancestor's source plus the
relative path). The same segment rules apply to every node, which froe must
implement because a boundary changes them:

* a node added in segment *k* and moved in segment *k+1* is **not** transiently
  added any more: it gains `:source-path`;
* a node moved in segment *k* carries `:source-path` in segment *k+1*'s base;
  `getSourcePathAnnotation` treats a head value equal to the base value as no
  annotation, so a second move overwrites it with the then-current path (WCE
  §5.5);
* `isTransientlyAdded(path)` asks whether the segment's base has **any** node at
  the computed source path — if a different node happens to be there, Oak
  annotates; froe asks the same question of the same base.

This lifts the `R-copy` refusal in `structure.rs` `move_node`.

---

## 6. Locks

### 6.1 What Oak does

`LockManagerImpl.lock(path, isDeep, isSessionScoped, timeoutHint, ownerInfo)`
(`oak-jcr` `jcr/lock/LockManagerImpl.java`):

1. `LockDeprecation.handleCall("lock")`: throws only when system property
   `oak.locksupport` is `disabled` (unset in the image: supported, a one-time
   warning);
2. the node must exist in the session (`PathNotFoundException`) and have
   `getStatus() == UNCHANGED` — no pending change on the node itself — else
   `InvalidItemStateException`;
3. `NodeDelegate.lock(isDeep)` on `getLatestRoot()`:
   * node exists (else `ItemNotFoundException`), `TreeUtil.isNodeType(tree,
     mix:lockable)` (primary, mixins, or a supertype — `slingevent:Job` qualifies),
     else `LockException("… is not lockable")`;
   * it has no `jcr:lockIsDeep` of any type, else “already locked”;
   * no ancestor has a `BOOLEAN` `jcr:lockIsDeep` = `true` (`findLock(tree,
     true)`; the ancestor's type is not checked), else “indirectly locked”;
   * if `isDeep`: no visible descendant (depth-first over `getChildren()`) has a
     `BOOLEAN` `jcr:lockIsDeep` of either value, else “Lock conflicts”;
   * writes `jcr:lockIsDeep` = `isDeep` (`BOOLEAN`) and `jcr:lockOwner` =
     user id or `""` (`STRING`); `sessionDelegate.commit(root)` — the full hook
     chain;
4. records the token (the node path) as session- or open-scoped;
   `session.refresh(true)`.

`timeoutHint` and `ownerInfo` are **ignored**: nothing but the two properties is
written. A **session-scoped** lock is unlocked again by
`SessionContext.dispose` → `unlockAllSessionScopedLocks` at logout (end of the
request), in another commit: its net effect on content is nil.

`unlock(path)`: same path/existence checks; `canUnlock`: the path is among the
session's tokens, else (only with the `oak.relaxed-locking` login attribute,
not set) owner or admin; otherwise `LockException("Not an owner …")`. Then on
`getLatestRoot()`: exists, `mix:lockable`, has `jcr:lockIsDeep` (any type), else
“not locked”; removes `jcr:lockIsDeep` and `jcr:lockOwner`; commits; refreshes.

`addLockToken(token)`: the token is a path; succeeds iff that node
`holdsLock(false)` — a `BOOLEAN` `jcr:lockIsDeep` and `mix:lockable` — and adds
it to the open-scoped tokens. Any session can therefore unlock any lock by
`addLockToken(path); unlock(path)`.

**Oak enforces no lock on writes.** No session write path checks
`isLocked()` (only `Session.hasCapability` consults it), and no commit hook
does (WCE §3.9). A locked node is edited like any other. The one exception is
the version manager: `checkout` and `restore` call `checkNotLocked`, which
fails a node locked — itself, or by a deep lock on a lockable ancestor — with
`LockException("Node at <path> is locked")` unless the session holds a token
for that very path (`write-versioning.md` §5.7); `checkin`, labels and
`removeVersion` do not look.

`jcr:lockOwner`/`jcr:lockIsDeep` as ordinary properties: `mix:lockable`
defines both **protected**, so `setProperty`/`remove` on a lockable node are
refused (§10.1–§10.2); on a node that is **not** lockable they match residual
definitions (e.g. `nt:unstructured`'s) and Oak accepts them like any property.
`Workspace.copy` never copies them (WCE §5.6.1).

### 6.2 Proposed operations

```json
{"op":"lock","path":"/content/a","deep":false}
{"op":"unlock","path":"/content/a"}
```

* `lock` = save boundary + open-scoped `lock(path, deep, false, Long.MAX_VALUE,
  null)` with every check of §6.1 step 3, written with `--user`. Session-scoped
  locks are not offered (no net effect).
* `unlock` = save boundary + `addLockToken(path)` (its `holdsLock(false)`
  check) + `unlock(path)`.

**R-lock** is replaced by these operations plus the generic protection rule of
§10.1: setting `jcr:lockOwner` on a non-lockable `nt:unstructured` node is
accepted, as in Oak. (The interop refusal case that expects `R-lock` for
exactly that edit, `assert_refusals_leave_the_head`, asserts a refusal Oak would
not make and must change.) The version operations' R-lock is withdrawn too:
`checkout` and `restore` of a locked node fail with Oak's `LockException`, the
other version operations ignore locks (`write-versioning.md` §5.7).

---

## 7. Atomic counters

### 7.1 Is the editor active, and how does it run?

`AtomicCounterEditorProvider` (`oak-core` `plugins/atomic/AtomicCounterEditorProvider.java`)
is an immediate whiteboard `EditorProvider` in the image (WCE §1.4). Its
optional dynamic references: `cluster` (`Clusterable`) and `store`
(`NodeStore`). In the image:

* **no `Clusterable` service exists**: the only implementations are
  `DocumentNodeStore` (not used under `oak_tar`) and `CompositeNodeStore`, whose
  service `CompositeNodeStoreService` has `configuration-policy="require"` and
  no configuration in the feature; the segment store registers only
  `NodeStore` (`SegmentNodeStoreRegistrar`, primary store). So
  `getInstanceId()` is `null`;
* `activate` sets the whiteboard and a 10-thread scheduler.

`AtomicCounterEditor` (`plugins/atomic/AtomicCounterEditor.java`), constructed
with `instanceId == null`: `counterName = ":oak-counter-"`, `revisionName =
":rev-"`; `leave` consolidates **synchronously** because `instanceId == null`
(the asynchronous `ConsolidatorTask` branch needs all four of instance id,
store, executor and whiteboard). It is **not** wrapped in `VisibleEditor`.

### 7.2 What one commit does

For every node reported added or changed (child editors on
`childNodeAdded`/`childNodeChanged`), on `propertyAdded(p)` only:

1. process iff `p.name == "oak:increment"` **and** the node builder's current
   `jcr:mixinTypes` is a `NAMES` property containing exactly
   `mix:atomicCounter` (no subtype check) **and** `p.type == LONG`; a non-`LONG`
   `oak:increment` only logs a warning and stays;
2. `:oak-counter-` = (current `LONG` value or 0) + `p`'s value, `:rev-` =
   (current or 0) + 1, both `LONG` on the builder; `oak:increment` removed;
3. in `leave`, if anything was processed: `oak:counter` = the sum of the `LONG`
   values of **every** property whose name starts with `:oak-counter-`
   (including any left by other instance ids), written with
   `setProperty(String, long)` → `LONG`.

`propertyChanged` is not handled: an `oak:increment` present in the commit's
*before* state (set before the mixin existed, or non-`LONG`) is never
processed, even if later changed. Within one segment several sets of
`oak:increment` are one added property with the last value: **one** increment
of that value and one `:rev-` step. Across segments, each segment is a commit.

The editor runs in the same composite pass as `TypeEditor`, which validates the
diff — so `oak:increment` must still match a property definition of the node
(e.g. `nt:unstructured`'s residual), or the commit fails with code 4, although
the property never reaches the head. `IndexUpdate` runs later and sees
`oak:counter` changed and no `oak:increment`. `oak:counter` itself is protected
(§10.1): setting it with `set` is refused by the session, adding the mixin
autocreates `0` (§1.4).

A copy of a counter copies `oak:counter` and any visible `oak:increment`, drops
the hidden properties, and the copy's commit then processes the copied
`oak:increment` (added, `LONG`, mixin copied) on the destination.

### 7.3 Disposition

**Reproduce** §7.2 bytes exactly, per segment. **R-atomic-counter** is
withdrawn. The reproduction is tied to the image's deployment shape (segment
store, no `Clusterable`); froe documents that assumption.

---

## 8. Nodes without a primary type (`R-no-primary`)

“Without a primary type” means `NodeState.getName("jcr:primaryType")` is
`null`: absent, or not a `NAME` (`AbstractNodeState.getName`).

### 8.1 Session layer

`NodeDelegate.getNodeTypes` substitutes `nt:base`, so on such a node:

* `setProperty` finds a definition only through a mixin (nt:base has named
  definitions for `jcr:primaryType`/`jcr:mixinTypes` only) — otherwise
  `ConstraintViolationException("No matching property definition")`;
* `addNode` below it is **accepted** in the session (no definition check, §10.4);
  removal of a child, or of the node itself (its parent's definitions decide
  protection), moves into and out of it are accepted;
* `setPrimaryType` on it works (§3) and is the natural repair.

### 8.2 Commit: `TypeEditor` writes a default

`TypeEditor.childNodeChanged(name, before, after)` (`oak-core`
`plugins/nodetype/TypeEditor.java`), reached for every reported node — every
ancestor of a change and every node of an added, moved or copied subtree,
hidden ones excepted (`VisibleEditor`):

1. `primary == null` → `effective.getDefaultType(name)` of the **parent's**
   effective type (`plugins/nodetype/EffectiveType.java`): drop an `[n]` index;
   for each of the parent's types in order (primary, then mixins), the entries
   of `rep:namedChildNodeDefinitions/<name>` **then**
   `rep:residualChildNodeDefinitions`, in persisted map order; the first whose
   `jcr:defaultPrimaryType` is a `NAME` and that `snsMatch`es (no index, or
   `jcr:sameNameSiblings`) wins;
2. found → `builder.setProperty("jcr:primaryType", default, NAME)` — written
   into the head, replacing a non-`NAME` value; not found → constraint
   violation code 4 (“No default primary type available”): the commit fails;
3. `validate = primaryChanged(before, default)` is true, so the node is fully
   validated against the default type and the parent checks
   `isValidChildNode` — a primary-less node with, say, a property no residual
   definition of the default type allows fails here.

Moves and copies place nodes under a new parent, whose effective type decides
the default. The defaults are written top-down (a parent's default determines
its children's).

### 8.3 Disposition

**Reproduce**: §8.1 in the session operations, §8.2 as a write of the commit
reproduction. `R-no-primary` is withdrawn; what Oak refuses (no default, or the
defaulted node invalid) froe refuses with `TypeEditor` and the code.

> **Correction (plan 0012).** A node without a primary type that
> `TypeEditor` validates in full — a child read by
> `checkNodeTypeConstraints` of a parent whose type changed — is read from
> the after state before any default is written, so Oak fails it with
> code 1, *The primary type null does not exist*; froe does the same. The
> default type of a node is the first one Oak's `getDefaultType` finds:
> types in order (primary, then mixins), named definitions before
> residual ones.
>
> **Correction (plan 0012, task 1210 interop).** The default written in
> step 2 goes into the builder; `enter` then validates (step 3) the after
> state the diff reported, which has no `jcr:primaryType`, so the node
> itself fails code 21 (*Mandatory properties '[jcr:primaryType]' not
> found*). A node without a primary type that `TypeEditor` visits is
> therefore refused whenever a default exists (21) or does not (4); the
> interop case I-8a observed it on Oak 1.90.0, and froe answers the same.
> Step 2's `builder` is the editor's own — the **parent's**: where no
> validation follows (the repository scan of a type change, for a node
> whose types are not checked), the parent's `jcr:primaryType` becomes the
> default and the node stays typeless (interop case R-5).

---

## 9. Value constraints

`TypeEditor.checkValueConstraints` (WCE §5.1.4): runs only when the matched
definition's `jcr:requiredType` is not `UNDEFINED` and the property's type
equals it (code 55 first); an empty value list or no `jcr:valueConstraints`
passes; otherwise **pass iff some constraint accepts some value** (constraints
in stored order, values in order). Values are `javax.jcr.Value`s from
`PartialValueFactory(NamePathMapper.DEFAULT)` (no name remapping). Predicates
(`oak-core` `plugins/nodetype/constraint/`), constructed once per constraint
string:

### 9.1 Per type

| Type | Class | Constraint string → predicate |
| --- | --- | --- |
| `STRING`, `URI` | `StringConstraint` | `Pattern.compile(c)` with no flags; test `pattern.matcher(v.getString()).matches()` (whole value). An invalid pattern logs and leaves `pattern == null`; testing it throws `NullPointerException`, which fails the commit — but only if the loop reaches that constraint (an earlier constraint matching an earlier value returns first). Regex semantics: [`java-regex.md`](java-regex.md). |
| `LONG` | `LongConstraint` | range (§9.2), bound `Long.parseLong` (optional `+`/`-`, decimal digits, **no whitespace**); compare `<`, equality `Long.equals` |
| `BINARY` | `BinaryConstraint` | as `LONG`, value = `getBinary().getSize()` (the blob length) |
| `DOUBLE` | `DoubleConstraint` | range, bound `Double.parseDouble` (trims leading/trailing characters ≤ U+0020; accepts `NaN`, `Infinity`, hexadecimal floats, `d`/`f` suffixes, exponents); compare primitive `<`; equality `Double.equals` (bitwise: `NaN` equals `NaN`, `0.0` ≠ `-0.0`) |
| `DECIMAL` | `DecimalConstraint` | range, bound `new BigDecimal(s)` (no whitespace; exponent allowed); compare and equality `compareTo` (scale ignored) |
| `DATE` | `DateConstraint` | range, bound `DateValue.valueOf(s)` (jcr-commons: `ISO8601.parse`, §9.3); **an empty bound is invalid** (`parse("")` → `null` → `ValueFormatException` → `NumberFormatException`), so open-ended DATE ranges never match; compare and equality on `getTimeInMillis()` |
| `BOOLEAN` | `BooleanConstraint` | `"true"` or `"false"` exactly; any other string matches nothing; test `v.getBoolean() == required` |
| `NAME` | `NameConstraint` | `c.equals(v.getString())` |
| `PATH` | `PathConstraint` | `c == "*"` → always; if `c` ends with `/*`: strip it to `r`, match when `PathUtils.isAncestor(r, v)` (for `r == "/"`: any non-root absolute path; else `v` starts with `r + "/"`; empty `r` or `v` → false), and **otherwise fall through to `r.equals(v)`** — so `/a/*` matches `/a` itself and every descendant, and `/*` matches nothing; any other `c` → `c.equals(v)` |
| `REFERENCE`, `WEAKREFERENCE` | `ReferenceConstraint` | always true (“TODO implement”) |

### 9.2 Range syntax (`NumericConstraint`)

`Pattern.compile("([\\(\\[])([^,]*),([^\\)\\]]*)([\\)\\]])").matcher(c).matches()`:
group 1 `[` inclusive / `(` exclusive lower; group 2 the lower bound text (no
comma); group 3 the upper bound text (anything but `)`/`]`, commas included);
group 4 `]` inclusive / `)` exclusive. No trimming: whitespace stays in the
bound text, where only `Double.parseDouble` tolerates it. An empty bound means
unbounded for `LONG`/`BINARY`/`DOUBLE`/`DECIMAL` (`getBound` returns `null`) —
not for `DATE`. A non-matching string, or a bound that fails to parse, makes the
constraint **invalid: it matches no value** (it does not fail the commit by
itself). Test, for a valid constraint: lower bound present → inclusive fails if
`v < lo`, exclusive fails if `v < lo || v == lo`; upper present → inclusive
fails if `hi < v`, exclusive fails if `hi < v || v == hi`; otherwise passes
(so a `DOUBLE` `NaN` passes every range).

### 9.3 `ISO8601.parse` (jcr-commons 2.22.3)

Optional leading `-`/`+` (sign of the year), then exactly
`YYYY-MM-DDThh:mm:ss.SSS` followed by the zone designator: each numeric field
by `Integer.parseInt` of a fixed-width substring, the separators checked
literally, **milliseconds required**; the remainder is the zone: `Z`, or
`±hh:mm` accepted when `TimeZone.getTimeZone("GMT" + tz).getID()` equals
`"GMT" + tz` (cached for common values); a non-lenient `GregorianCalendar` in
that zone; any field error, index error or calendar rejection → `null`. froe
already parses `DATE` values; the bound parser is the same grammar.

### 9.4 Disposition

**Reproduce** every row. `STRING`/`URI` require the Java regular-expression
engine of [`java-regex.md`](java-regex.md) (`Pattern.compile(c)` default
flags, `Matcher.matches()`); `R-type-constraint` is withdrawn once that engine
exists, and remains only for a pattern the engine cannot decide identically
(which that specification bounds).

---

## 10. Other session-layer rules froe's operations touch

### 10.1 `set` is `Node.setProperty`, with definition, protection and conversion

froe's `set` stands for what the probe calls: a single value
`n.setProperty(name, Value)` (**`exactTypeMatch = false`**), a multi-value
`n.setProperty(name, Value[], type)` (**`exactTypeMatch = true`**; with
`UNDEFINED` it would be `STRING`/false). `NodeImpl.internalSetProperty` →
`NodeDelegate.setProperty(state, exactTypeMatch, setProtected = false)`:

1. the node not protected (§10.2); checked out unless the property's
   on-parent-version is `IGNORE` (**R-version**);
2. an existing property that is multi-valued while the new one is single, or
   the reverse → `ValueFormatException`;
3. `definition = findMatchingPropertyDefinition(getNodeTypes(tree), name,
   type, exactTypeMatch)` (§2.1); with `exactTypeMatch = false` a named
   definition of the same array-ness and any type, or a residual of the same
   array-ness, is accepted as a *fuzzy* match (first found; a protected named one
   still returns `null`); none → `ConstraintViolationException("No matching
   property definition")`;
4. `definition` protected → `ConstraintViolationException("Property is
   protected")`;
5. `requiredType` of the definition not `UNDEFINED` → (array type if
   `jcr:multiple`) `ValueHelper.checkSupportedConversion(from, to)` and
   `PropertyStates.convert(state, requiredType)`: **the stored value is
   converted to the definition's type.**

Supported conversions (jcr-commons `ValueHelper.isSupportedConversion`): equal
types; from `STRING` or `BINARY` to anything; otherwise

| From | To |
| --- | --- |
| `DATE` | `STRING`, `BINARY`, `DOUBLE`, `DECIMAL`, `LONG` |
| `DOUBLE`, `DECIMAL`, `LONG` | `STRING`, `BINARY`, and the other two of `DOUBLE`/`DECIMAL`/`LONG`, and `DATE` |
| `BOOLEAN` | `STRING`, `BINARY` |
| `NAME`, `PATH`, `URI` | `STRING`, `BINARY`, the other two |
| `REFERENCE`, `WEAKREFERENCE` | `STRING`, `BINARY`, the other one |

The converted values are those `oak-store-spi` `plugins/value/Conversions.java`
produces (`STRING`→`LONG` `Long.parseLong`, →`DOUBLE` `Double.parseDouble`,
→`BOOLEAN` `Boolean.parseBoolean` (anything but case-insensitive `true` is
`false`), →`DECIMAL` `new BigDecimal`, →`DATE` `ISO8601.parse` then
`ISO8601.format` of it (the string's own zone kept), `LONG`/`DOUBLE`→`DATE`
from epoch milliseconds in UTC (suffix `Z`), …); a parse
failure throws and Oak refuses the call. froe today writes the batch's type
as given and lets `TypeEditor` refuse (code 55) where Oak converts — a
divergence. **Reproduce** steps 1–5, the conversion table and the
`Conversions` results.

*Correction (plan 0012):* the cases once refused as unspecified are
specified by the JDK. `DOUBLE`→`DECIMAL` is `BigDecimal.valueOf(double)` =
`new BigDecimal(Double.toString(d))` (JDK 19+ `Double.toString`, so
`Double.MIN_VALUE` is `4.9E-324`); `NaN`/`±Infinity` throw an unwrapped
`NumberFormatException`, which fails the call. `DECIMAL`→`LONG` is
`BigDecimal.longValue()`: the low 64 bits of the integer part, wrapping
(`2E+63` → `0`, `3E+63` → `-9223372036854775808`; a scale ≤ −64 gives `0`).
`new BigDecimal(String)` reads digits with `Character.digit`, so non-ASCII
decimal digits (`١٢.٥` → `12.5`, `１E３` → `1E+3`) convert. Only a stored
binary's content froe does not hold stays refused (`R-conversion`).
**Correction (plan 0012):** froe now reads it — an inline or file binary
directly, an external one from the `FileDataStore` named with
`--data-store` (`R-external-blob-store` without one); an unreadable blob is
Oak's `IllegalArgumentException`. R-conversion is withdrawn.

Consequences: `jcr:primaryType`, `jcr:mixinTypes` (nt:base's protected
definitions), `jcr:uuid` on a referenceable node, `jcr:created`/`jcr:createdBy`
under `mix:created`, `oak:counter`, and lock properties on a lockable node are
refused **by this rule**; `jcr:uuid` and lock properties on nodes whose types do
not define them protected are ordinary properties. `R-identity-properties` and
`R-lock` reduce to this rule (plus `set-primary-type`/`set-mixins`/`lock`).
An `add-node`'s `properties` are such `setProperty` calls after `addNode` and
the `addMixin`s: supplying `jcr:created` for an `nt:folder`, or `jcr:uuid` for a
referenceable node, is refused (the autocreated value stays).

### 10.2 Protection of nodes and of removed properties

`NodeDelegate.isProtected()` (for a node): false for the root; else the
parent's effective types — any listing the name (index dropped) in
`rep:protectedChildNodes` → protected; else, if any has
`rep:hasProtectedResidualChildNodes`, a residual definition keyed by one of the
node's type names (its types' `jcr:nodeTypeName` and `rep:supertypes`) that is
protected (and SNS-compatible) → protected. `isProtected(name, type)` for a
property: `rep:protectedProperties` of the node's types, else a matching
protected residual (exact type key, then `UNDEFINED(S)`).

Where it applies: every `ItemWriteOperation` on a node (`setProperty`,
`addNode` on it as parent, `addMixin`, `setMixins`, `setPrimaryType`,
`remove`, `orderBefore`) checks **the node itself**; `Property.remove()` checks
the property's protection (`PropertyDelegate.isProtected`); `Session.move`
checks the source's and the destination's **parents** (`checkProtectedNode`),
not the moved node; `Workspace.copy` checks the destination's parent in the
session. froe reproduces each, refusing where Oak throws
`ConstraintViolationException`.

### 10.3 Removing a property that is absent

`Property.remove()` needs the property to exist (the probe's
`getProperty(name)` throws `PathNotFoundException` otherwise); froe's
`remove-property` of an absent property is refused, as today.

### 10.4 `addNode`

`NodeImpl.addNode(relPath, type)`: the parent must exist (a property at that
path → “Can't add new node to property”), the child must not
(`ItemExistsException`), the name must carry no `[n]` index
(`checkIndexOnName`); then `TreeUtil.addChild` (§1.6). No child-definition check
in the session — `TypeEditor` does it at commit. A `null` type takes the
default child type of §1.6 step 1; froe could accept `add-node` without
`primaryType` with exactly that meaning (Q4).

### 10.5 `orderBefore` details

`NodeImpl.orderBefore(src, dest)`: the effective type must be orderable (primary
or any mixin, `checkOrderableChildNodes`, else
`UnsupportedRepositoryOperationException`); `src` must be an existing visible
child, and `dest` too when non-null (`ItemNotFoundException`); `src == dest` is a
no-op (`AbstractMutableTree.orderBefore` returns false, ignored). Otherwise
§4.1. froe matches, given §4.

### 10.6 Same-name and hidden items

`AbstractMutableTree.addChild`/`setProperty` reject hidden names
(`checkArgument`), so **R-hidden** remains a refusal Oak makes. Names with an
`[n]` index are rejected by `checkIndexOnName` (addNode, move, copy) and by
`NameValidator`.

---

## 11. Interoperability cases

The probe (`EDIT_PROBE` in `crates/froe-cli/tests/interop/phase_content_edit.rs`)
gains, per operation:

| froe op | Probe call sequence |
| --- | --- |
| `copy` | `s.save(); s.getWorkspace().copy(from, to);` |
| `lock` | `s.save(); s.getWorkspace().getLockManager().lock(path, deep, false, Long.MAX_VALUE, null);` |
| `unlock` | `s.save(); LockManager lm = …; lm.addLockToken(path); lm.unlock(path);` |
| `set-primary-type` | `s.getNode(path).setPrimaryType(type);` |

Setup additions: register a test CND through
`org.apache.jackrabbit.commons.cnd.CndImporter.registerNodeTypes(reader, s)`
(jcr-commons, in the image) with an orderable mixin, value-constrained
properties and an autocreated child; create primary-less nodes through the
`NodeStore` OSGi service (`builder.child(…)`, `merge` with `EmptyHook`). Every
case runs on both sides; **accepted** cases compare digests (with the §1.11
mapping), **refused** cases assert Oak's probe returns 500 and froe refuses with
the head unmoved.

| Case | Batch | Expectation |
| --- | --- | --- |
| I-1a | `add-node` `nt:folder` and `sling:Folder` (with `nt:file`/`nt:resource` child), `set-mixins` `mix:created`,`mix:lastModified` on an `nt:unstructured` | accepted; `jcr:created*`/`jcr:lastModified*` equal after mapping; Oak's zone designator equals froe's |
| I-1b | `add-node` with `mixins: ["mix:referenceable"]` and a supplied `jcr:uuid` | refused by both (protected) |
| I-1c | `set-mixins` `mix:etag` | refused by both (no default) |
| I-1d | test type with an autocreated child and default values | accepted; child appended to the parent's `:childOrder` |
| I-2a | `set-mixins []` on a node with `mix:created`, `mix:title`, `mix:referenceable`, `mix:lockable` + lock | accepted; `jcr:created*`, `jcr:uuid`, lock props removed, `jcr:title` kept, `jcr:mixinTypes` = `[]` |
| I-2b | `set-mixins` replacing `mix:versionable`-free set with an implied mixin plus a removal | accepted; the implied mixin is re-added (FIXME path) |
| I-3a | `set-primary-type` `sling:Folder` (≥ 3 children) → `nt:unstructured` | accepted; `:childOrder` in base order |
| I-3b | `set-primary-type` to a type the existing properties violate | refused by both (`TypeEditor` 4) |
| I-4a | as I-3a after `set` on two children, `add-node`, `remove-node` of a third in the same batch | accepted; touched children last, in HashMap order |
| I-4b | as I-4a with a `move` before the `set-primary-type` | accepted; the move's root flush resets the order |
| I-4c | `rename` and `order-before … null` under a parent orderable only through the test mixin | accepted |
| I-4d | 40 touched children of one parent, then `set-primary-type` | accepted; exercises resizes and the copy capacity |
| I-4g | ≥ 4 children whose names collide in `spread & 15` | accepted; within-bin insertion order (confirms JDK 21 = the read source) |
| I-5a | `set` on the source, then `copy`, then `move` of the copy, then `rename` of a node added before the copy | accepted; `:source-path` on the moved copy and on the formerly new node |
| I-5b | a segment that would fail (remove a referenced node) followed by a copy and a re-reference | refused by both |
| I-5c | `copy` into its own subtree | `java.lang.StackOverflowError` on both sides |
| I-6a | `lock` shallow and deep on `mix:lockable` nodes, conflicting deep lock under a deep-locked ancestor, `unlock` | accepted/refused as §6.1; `jcr:lockOwner = admin`; Sling's `jcrLockOwner` index identical |
| I-6b | `set` `jcr:lockOwner` on a non-lockable `nt:unstructured` | accepted by both |
| I-7a | `nt:unstructured` + `mix:atomicCounter`, `set oak:increment` Long 5; a later batch +3; one batch setting it twice | accepted; `oak:counter`, `:oak-counter-`, `:rev-` identical |
| I-7b | `oak:increment` as String | accepted; property stays |
| I-8a | edit below, and `add-node` under, a primary-less node whose parent has a default child type | refused by both (`TypeEditor` 21 — see the correction in §8.3) |
| I-8b | the same where no default exists | refused by both (`TypeEditor` 4) |
| I-9a | per type: values on, inside and outside inclusive/exclusive bounds, unbounded sides, whitespace in bounds, open-ended DATE, `/a/*` vs `/a`, `BOOLEAN` `"TRUE"` | accept/refuse exactly per §9 |
| I-10a | single-value `set` of a String on a property defined `LONG`; a multi-value `set` of the same | single: accepted, stored as `LONG`; multi (exact match): refused unless a residual matches |

Two existing refusal cases in `assert_refusals_leave_the_head` change: setting
`jcr:lockOwner` on the non-lockable `page` is accepted by Oak (I-6b), and the
`add-node` supplying a duplicate `jcr:uuid` is refused by Oak's session as a
protected property before the unique index is reached, so the expected reason
becomes the protection refusal rather than `constraint 30`.

---

## 12. Refusals that remain, and corrections to WCE

### 12.1 What Oak refuses (froe refuses the same, naming Oak's reason)

| Case | Oak's failure |
| --- | --- |
| autocreated item with no special name and no default (`mix:etag`, `nt:activity`, …) | `RepositoryException` “Unable to auto-create value” |
| `set` of a protected property, no matching definition, single/multi mismatch, unsupported or failing conversion | `ConstraintViolationException`, `ValueFormatException` (§10.1) |
| any write on a protected node; `remove-property` of a protected property; move/copy into or out of a protected parent | `ConstraintViolationException` (§10.2) |
| `set-primary-type` to a missing, abstract or mixin type; `set-mixins` with a missing, abstract or primary type | `NoSuchNodeTypeException`, `ConstraintViolationException` |
| lock on a non-lockable node, already locked, indirectly locked, descendant conflict (deep); unlock of a node not lockable or not locked | `LockException` (§6.1) |
| copy into its own subtree | `StackOverflowError` (§5.1) |
| a segment whose commit fails | the commit's `CommitFailedException` (§0) |
| a child whose type node is missing during mixin clean-up | exception from `Tree.getChild(null)` (§2.1) |
| treeified `HashMap` bin consumed as an order, if Q3 is answered “refuse” | — (froe-side limit, not Oak) |

Unchanged from WCE and still refusals by policy or because Oak's effect lies
outside froe's scope: **R-system**, **R-hidden**, **R-version**,
**R-access-control**, **R-authorizable**, **R-external-identity**,
**R-merge-conflict** (`ConflictValidator` fails it: an Oak refusal),
`IndexUpdate`'s **R-reindex**, **R-disabler**, **R-nested-definition**,
**R-index-content**, **R-sync-counter**, **R-no-property-names**, **R-hybrid**.

### 12.2 Withdrawn or narrowed

| Rule | Now |
| --- | --- |
| **R-copy** (autocreated values) | reproduced with `--now`/`--user` (§1.10) |
| **R-copy** (copy after edits; move of a copy) | segmented semantic (§5) |
| **R-copy** (mixin removal) | reproduced (§2) |
| **R-child-order** | reproduced by the order model (§4); a `:childOrder` that is not `NAMES` is read as Oak reads it (plan 0012) — `getValue(NAMES)` converts it in `addChild`/`remove`, `getNames` and `getChildNames` ignore it |
| **R-type-constraint** | reproduced (§9); `STRING`/`URI` with the java-regex engine |
| **R-atomic-counter** | reproduced (§7) |
| **R-lock** | `lock`/`unlock` ops and §10.1's protection rule (§6); version operations: `checkNotLocked`'s `LockException` for `checkout`/`restore` (`write-versioning.md` §5.7) |
| **R-no-primary** | reproduced (§8), the repository scan included (`write-registration-and-blobs.md` §3.4) |
| **R-identity-properties** | reduces to §10.1 plus `set-primary-type` (§3) |

### 12.3 Corrections to WCE

1. **WCE §5.1.4, `PATH` row**: `<p>/*` also matches `<p>` itself, and `/*`
   matches nothing (§9.1).
2. **WCE §5.1.4**: numeric ranges are not trimmed; a `DATE` range with an empty
   bound never matches (§9.2).
3. **WCE §5.1.5** (“protected and autocreated flags are not checked by any
   hook”) is right about hooks, but the session checks protection on every
   `set`, removal and structural write (§10.1–§10.2) — froe must, too.
4. **WCE §3.9** basis of R-lock: Oak accepts lock properties on non-lockable
   nodes; on lockable ones the session refuses them as protected (§6.1).
5. **WCE §5.4** `orderBefore` with `null`: always rebuilt from
   `getChildNames()`, dropping stale `:childOrder` entries and adding hidden
   children (§4.1).
6. **WCE §5.7**: removing all mixins writes `jcr:mixinTypes = []`, and the
   removal rule uses exact-type matching with the protected-fuzzy short-cut
   (§2.1).
7. **WCE §3.4.7**: the counter is synchronous in the image and fully
   reproducible (§7).

---

## 13. Questions for the user

1. **Default user id.** When the batch autocreates a user-valued item or locks,
   froe needs the session user id. *Recommended:* default `--user admin` (the
   id of Oak's administrative session in AEM/Sling and of the interop oracle),
   always shown in the plan; the alternative is to require `--user` whenever it
   is consumed.
2. **Default “now”.** *Recommended:* the current instant in the **host's**
   default zone, as `Calendar.getInstance()` on the same host would write it,
   shown in the plan and overridable with `--now`; the alternative is always
   UTC (`Z`), which differs from Oak whenever the repository host's zone is not
   UTC.
3. **Treeified `HashMap` bins** (§4.3): reproduce Java's red-black-tree bin
   order (a port of `TreeNode.putTreeVal`/`balanceInsertion`/`moveRootToFront`,
   tested differentially against the JDK) or refuse the case by name (it needs
   ≥ 9 touched children of one node in one 64-plus-bucket bin within one
   segment, and only matters when that node's order is then consumed).
   *Recommended:* reproduce, so no Oak-accepted batch is refused.
4. **`add-node` without `primaryType`.** Allow it, meaning JCR `addNode(name)`
   with the default child type (§1.6)? *Recommended:* yes — it is the only way to
   express what an Oak client does with `addNode(name)`.

No blocker: everything specified is determined by source. Two facts are
inferred and must be confirmed by the interop cases named: the container's
default time zone (I-1a) and JDK 21's `HashMap` matching the JDK 22 source read
(I-4g).
