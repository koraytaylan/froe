# Content edits

Read any node or property by path, and change content surgically in a
**stopped** repository: set and remove properties of every JCR type
including binaries, add and remove nodes, move, copy, rename and reorder —
in one commit per batch, with every synchronous index kept exactly as
Oak's own commit would leave it. Plan 0011 specifies and proves it;
`docs/analysis/write-content-edits.md` is the specification of Oak's
commit-hook chain the behaviour follows.

## Reading: `froe get`

`froe get` is read-only and safe against a live repository. It prints one
node — or with `PATH/@NAME` one property — as a single line in the format
below, so what it prints can be edited and applied:

```console
$ froe get /path/to/segmentstore /content/site/en/jcr:content
{"primaryType":"cq:PageContent","properties":{"jcr:title":{"type":"String","value":"Home"}, …}}
$ froe get /path/to/segmentstore /content/site/en/jcr:content/@jcr:title
{"type":"String","value":"Home"}
$ froe get /path/to/segmentstore /content/site/en --depth 2
$ froe get /path/to/segmentstore /content/site/en --checkpoint <name>
$ froe get /path/to/segmentstore /content/site/en --revision <record from froe journal>
```

The path is resolved through the child maps one segment at a time, so a read
costs in proportion to the path's depth, not the store's size. Binaries are
printed as `{"record":…,"length":…}` references, never as content. Hidden
(`:`-prefixed) properties and children are Oak's bookkeeping and are left
out; `froe node` shows them. A missing node, property or checkpoint exits
with status 1 and a message on standard error.

## Writing: `froe apply` and the one-shot commands

Every writing command takes the repository lock, so the repository must be
offline: no Oak or AEM instance may be running against it. Each one
plans, shows what it will do, asks for confirmation (or takes `--yes`),
and commits with one head move.

```console
$ froe apply /path/to/segmentstore edits.jsonl            # a batch file
$ froe apply /path/to/segmentstore - < edits.jsonl        # from standard input
$ froe set /path/to/segmentstore /content/site/en/jcr:content jcr:title Welcome
$ froe set /path/to/segmentstore /content/site/en/jcr:content count 3 --type Long
$ froe set /path/to/segmentstore /content/site/en/jcr:content cq:tags a b --multiple
$ froe set /path/to/segmentstore /content/dam/x.png/jcr:content/renditions/original/jcr:content jcr:data ./x.png --type Binary
$ froe remove /path/to/segmentstore /content/site/en/obsolete        # a node and its subtree
$ froe remove /path/to/segmentstore /content/site/en/jcr:content/@legacy   # one property
$ froe move /path/to/segmentstore /content/site/en/old /content/site/archive/old
$ froe copy /path/to/segmentstore /content/site/en /content/site/de
```

The one-shot commands are one-line batches and validate exactly as `apply`
does. Every writing command takes:

| Flag | Effect |
|---|---|
| `--dry-run` | Plan read-only, without the lock, and print every change, every index entry the batch would add or remove, the asynchronous indexes that will catch up, and the binaries it would write. Nothing is written and no lock file is created. |
| `--yes` | Answer the confirmation in advance. Without it, and without a terminal to answer on, the command refuses. |
| `--expect-head RECORD` | Refuse unless the head is this record (as `froe journal` prints it), so a batch planned against one revision is never applied to another. |
| `--output json` | Print the outcome as one JSON object: the heads, the changes, each maintained index's added and removed entries, the lanes, the binaries, what versioning did, what the permission store gained and lost (`permissions`), and every generated value. |
| `--user ID` | The session user Oak would write for `jcr:createdBy`, `jcr:lastModifiedBy` and `jcr:lockOwner`. Default `admin`. |
| `--now DATE` | The instant every autocreated date gets, as a JCR date (`2024-01-31T12:00:00.000+01:00`); its zone becomes the default zone. Default: the host clock, read once per plan. |
| `--time-zone ZONE` | The zone autocreated dates are written in: `UTC`, `Z` or `±hh:mm`. Default `UTC`, or the zone of `--now`. |
| `--data-store DIR` | The `FileDataStore` root (its `path`) new binaries of at least 16 512 bytes go to — see [Binaries in a data store](#binaries-in-a-data-store). |
| `--data-store-min-record-length N` | With `--data-store`: content up to `N` bytes gets an in-memory `0x…` id instead of a record (the data store's `minRecordLength`). Default `4096`. |
| `--data-store-length-in-id true\|false` | With `--data-store`: whether ids end in `#<length>` (`encodeLengthInId`); must agree with the ids the store already holds. Default `true`. |
| `--no-auto-version` | Save as Oak's plain session does: no version is created for a changed versionable node, and an edit a checked-in node forbids is refused with Oak's code — see [Versioning](#versioning). |

What a successful edit prints:

```text
changed  /content/site/en/jcr:content
index    /oak:index/jcrTitle: 1 added, 1 removed
lane     /oak:index/lucene catches up on lane async
generated /content/site/en/new/@jcr:created time: 2024-01-31T12:00:00.000Z
head moved: 4b0f…:00001a2c -> 8c31…:00000158
```

Relative binary file paths in a batch file are resolved against the batch
file's directory (standard input: the current directory).

### Binaries in a data store

The data store's configuration is not recorded in the segment store, so
froe infers it: a store whose archives reference external binaries refuses
new binary content unless `--data-store` names the `FileDataStore` root.
A store configured with a data store that holds no external reference yet
looks like one without; name the data store for it too, or froe keeps new
binaries in segments, which Oak reads equally
([specification](analysis/write-registration-and-blobs.md) §6).

With `--data-store`, as Oak's segment writer and data store blob store do:
a binary under 16 512 bytes stays in a segment; one up to the minimum
record length gets an in-memory `0x…` id and no file; a larger one is
stored at `DIR/ab/cd/ef/<sha-256>` and named `<sha-256>#<length>`. The
record is written to a temporary file in `DIR`, fsynced and linked into
place — an existing record is never rewritten, only its modification time
advanced — and every record is durable before the head moves. A failed
batch can leave records nothing references, which Oak's data store garbage
collection removes and a retry reuses. `--dry-run` prints each id without
writing. froe follows no symbolic link below `DIR`, and refuses a
directory holding none of the records the store references. S3 and Azure
data stores are refused: Oak itself cannot open them without the service.

### What the session generates

froe writes what Oak's session and commit editors would, and lists each
generated value (`generated` lines, the JSON `generated` array):

- **autocreated items** of a node's types and mixins, when a node is added,
  copied, given a mixin or a new primary type: a random `jcr:uuid`, the
  session clock for `jcr:created`/`jcr:lastModified`, the session user for
  `jcr:createdBy`/`jcr:lastModifiedBy`, a definition's default values
  otherwise, and autocreated child nodes;
- **the default primary type** for a node added without `primaryType`, or
  any reported node that has none (the parent's default child type);
- **atomic counters**: an `oak:increment` added on a `mix:atomicCounter`
  node is consolidated into `oak:counter` at commit, as Oak's synchronous
  `AtomicCounterEditor` does;
- **locks**: `jcr:lockIsDeep` and `jcr:lockOwner` (the session user).

Removing a mixin removes the properties and children only it defined (or
that it defined protected while no remaining type does). Protected items
— `jcr:uuid` on a referenceable node, `jcr:created` under `mix:created`,
lock properties on a lockable node, … — cannot be set or supplied, and a
value is converted to its definition's required type as Oak's session
converts it. Value constraints of every type are evaluated, regular
expressions with Java's `java.util.regex` semantics.

### Versioning

A change on a versionable node creates a new version
([specification](analysis/write-versioning.md) §5). Every versionable node
whose versioned state the batch changes — a property or child its
on-parent-version actions copy into a version, anywhere in the scope a
check-in freezes — ends the batch with one new version recording the
result, and in the check-out state it had before: a checked-out node is
check-pointed after the save (`checkin` then `checkout`), a checked-in one
is checked out before the content operations and checked in after them.
Nested versionable nodes are checked in deepest first. A versionable node
that is only moved or renamed, newly created (it gets its history and root
version, as Oak does), removed or unversioned gets no version. The batch is
still one head move: froe writes, in memory, the commits Oak's
`VersionManager` calls and `session.save()` would make, each through the
version hooks and the index stage, and publishes their end state.

Every effect of Oak's `VersionHook` and `VersionablePathHook` is
reproduced, with or without automatic versioning: version histories with
their root version and labels node for every new versionable node, the
`rep:VersionablePaths` path of each, `jcr:copiedFrom` on copies, the
removal of an empty history with its versionable node, and the index
entries of everything written under `/jcr:system/jcr:versionStorage`. New
identifiers are random version 4 UUIDs and each `jcr:created` comes from
the batch's clock (`--now`, in `--time-zone`), strictly increasing per
check-in; all are listed with the generated values, and each history
created or removed, check-out, check-in (with the version's name),
restore and label change is listed as a `version` line (the JSON
`versioning` array).

### Access control

Policies are edited through the access-control manager's calls
([specification](analysis/write-access-control.md) §5.2): `add-ace`,
`remove-ace`, `order-ace`, `set-acl` and `remove-acl` on a node's ACL
(`"path": null` is the repository-level policy on the root), and the
principal-based family on a system user's policy below
`/home/users/system/sling`. Each reads the policy as Oak's manager does,
edits it, and writes it back as `setPolicy` does: the whole ACL is
rewritten, merged entries included, every entry named by its position
(`allow`, `deny1`, `allow2`, …) and its `rep:privileges` in Oak's order.
The commit runs Oak's `AccessControlValidator` and `PolicyValidator`, and
then `PermissionHook`: the permission store under
`/jcr:system/rep:permissionStore/default` follows every ACL the batch
adds, changes or removes — directly, or inside a moved, renamed, copied
or removed subtree, or with a dropped `rep:AccessControllable` — with
Oak's hashed paths, collision nodes and `rep:numPermissions` counters.
The store is written after the index stage, so nothing there is indexed;
each principal's change is listed as a `permission` line (the JSON
`permissions` array). Policy nodes stay protected: generic operations on
them are refused as the session refuses them.

Refused, naming the rule:

- **R-ac-api**: a call Oak's manager throws on — a missing node, a target
  that is itself access-control content, an empty, unknown or abstract
  privilege, an empty principal, a restriction Oak does not support (or any
  at the repository level), no policy to remove, an entry to remove or
  order that the policy does not hold;
- **R-ac-not-controllable**: a `rep:policy` child without the mixin, or a
  mixin type not registered;
- **R-ac-principal**: a principal-based edit for a name that is no system
  user at or below `/home/users/system/sling`;
- **R-ac-validator**: the batch's end state fails Oak's validators, named
  by Oak's code (`OakAccessControl0001`–`0013`, `0030`–`0039`,
  `OakConstraint0021`);
- **R-ac-root**: the root's policy and the repository policy both lose
  principals in one batch — Oak keeps only one removal, in an order froe
  does not reproduce; save them in two batches;
- **R-ac-collision**: removing a permission-store hash node that holds two
  or more collision children, whose promotion Oak leaves to an enumeration
  order froe does not reproduce;
- **R-ac-workspace**: the permission root of workspace `default` is
  missing.

```json
{"op":"add-ace","path":"/content/site","principal":"editors","allow":true,"privileges":["jcr:read","jcr:write"],"restrictions":{"rep:glob":{"type":"String","value":"/x"}}}
{"op":"remove-ace","path":"/content/site","principal":"editors","allow":true,"privileges":["jcr:read","jcr:write"],"restrictions":{"rep:glob":{"type":"String","value":"/x"}}}
{"op":"order-ace","path":"/content/site","entry":{"principal":"b","allow":false,"privileges":["jcr:write"]},"before":{"principal":"a","allow":true,"privileges":["jcr:read"]}}
{"op":"set-acl","path":null,"entries":[{"principal":"admins","allow":true,"privileges":["jcr:namespaceManagement"]}]}
{"op":"remove-acl","path":"/content/site"}
{"op":"add-principal-entry","principal":"my-service","effectivePath":"/content","privileges":["jcr:read"]}
{"op":"remove-principal-policy","principal":"my-service"}
```

### Users and groups

Users, system users and groups are managed through Oak's user manager
([specification](analysis/write-user-management.md) §9), as an
administrative session with Sling's configuration: random 21-character
node names (`RandomAuthorizableNodeName`), one folder level below
`/home/users`, `/home/groups` and `/home/users/system`, SHA-256 password
hashes of 1000 iterations with an 8-byte salt, and the besteffort member
import. A creation writes the authorizable's folders, its autocreated
items, `rep:authorizableId`, the content ID as `jcr:uuid` (a name UUID of
the lower-cased ID, so IDs are unique case-insensitively), its principal,
the password hash, and `AccessControlAction`'s entry — `jcr:all` for a user
other than `admin` and `anonymous`, `jcr:read` for a group, none for a
system user — through the access-control manager, so `PermissionHook`
follows it. The node name, the creation time and creator, and the password
hash may be pinned (`nodeName`, `created`, `createdBy`, `passwordHash`);
whatever is drawn — node name, salt, identifiers, times — is listed with
the generated values. Members are stored as `rep:members` weak references,
at most 100 per property, the rest on `rep:membersList` overflow nodes, in
the Java hash order Oak writes them in. An operation finds an authorizable
by ID as Oak's user manager does: one created earlier in the batch, or the
committed one the `uuid` index names, if the batch still holds it.

What Oak reports without failing — a creation, a removal, members it did
not add or remove (the group itself, members already present, any member
of `everyone`), an impersonation not granted (an unknown, group or admin
principal, the user's own) or not revoked, an absent property, a
`disable-user` with no reason on a user that is not disabled — is listed
as a `user` line (the JSON `users` array). The commit runs Oak's
`UserValidator`, `CacheValidator`, `TokenValidator` and
`ExternalIdentityValidator` over every batch, so generic operations on
user content, token and external-identity properties are judged as Oak
judges them.

Refused, naming the rule:

- **R-um-api**: a call Oak's user manager throws on — an existing ID or
  principal, the reserved `everyone` principal for a user, a path outside
  the authorizable root or a system user outside `system`, a missing or
  wrong kind of authorizable, a system user's password, disabling or
  removing `admin`, a property with no matching or a protected definition,
  a relative path outside the authorizable — with Oak's exception;
- **R-um-duplicate**: an ID or principal created twice in one batch, which
  Oak's unique indexes refuse at commit (`OakConstraint0030`);
- **R-user-validator**: the batch's end state fails a validator, named by
  Oak's code (`OakConstraint0020`–`0029`, `0032`–`0034`, `0061`–`0069`,
  `0070`–`0075`) — removing or moving the admin, a changed principal or
  ID, an authorizable outside its root or folders, the cache, tokens, and
  external identities;
- **R-um-path**: an intermediate path with an empty element, whose
  handling Oak leaves unspecified;
- **R-um-hash-order**: a member or impersonator set whose Java hash
  collection would build a tree bin (below one in a billion);
- **R-um-member-tiebreak**: overflow nodes tie for the fewest members
  after the batch changed `rep:membersList`.

```json
{"op":"create-user","id":"jdoe","password":"secret","principal":"John Doe"}
{"op":"create-system-user","id":"my-service","intermediatePath":"system/myapp"}
{"op":"create-group","id":"editors"}
{"op":"add-members","group":"editors","members":["jdoe"]}
{"op":"set-authorizable-property","id":"jdoe","property":"profile/email","value":{"type":"String","value":"jdoe@example.com"}}
{"op":"grant-impersonation","id":"jdoe","principal":"my-service"}
{"op":"disable-user","id":"jdoe","reason":"left"}
```

### What happens to indexes

froe runs the index stage of Oak's commit (`IndexUpdate`) over the batch, at
every save boundary, and the plan and outcome report what it did:

- **Synchronous property-family indexes** — `property`, unique and
  `reference` definitions without `async`, or whose `async` lists `nrt` or
  `sync` — are updated in the same commit, entry by entry, as Oak's
  `PropertyIndexEditor` and `ReferenceEditor` would: removals and
  insertions in the content mirror with empty nodes pruned, the unique
  `entry` lists, `:references`/`:weakreferences`, and the approximate
  `:count_*` counters drawn at Oak's own call sites. A synchronous
  `counter` keeps its `:index` counts, drawing a `seed` when it has none.
  A duplicate unique key refuses the batch, as Oak fails the commit.
- **Definitions are content.** Adding, changing, removing, renaming,
  moving or copying a definition — under `/oak:index` or any content
  node's `oak:index`, where it indexes that node's subtree with paths
  relative to it — is judged as Oak judges it. A definition that is new, or
  carries `reindex = true`, is **rebuilt in the same commit** over its
  owner's subtree (`reindexCount` raised, hidden children removed unless
  they carry `retainNodeInReindex`, `corrupt` cleared); `reindex-async`
  moves it to the `async-reindex` lane instead. A type without a provider
  gains `reindex = true`; a `corrupt` definition is skipped. Each rebuild
  is a traversal of the owner's subtree and is reported as `rebuild` (JSON
  `rebuilds`), with what the stage wrote into definitions as `index`
  lines (JSON `index_actions`).
- **The disabler**: a rebuilt definition with `supersedes` raises
  `:disableIndexesOnNextCycle`, and the next commit marks the superseded
  definitions `disabled` (or removes a node type from their
  `declaringNodeTypes`).
- **Composite-mount storage** (`:oak:mount-*` children) is left alone by
  incremental updates and removed by a rebuild, as Oak does.
- **A hybrid Lucene definition** (`async` plus `nrt` or `sync`) keeps its
  `:property-index` for its `sync` properties; a `unique` one is checked
  against that store and the persisted Lucene index, as Oak does.
- **A Lucene definition without `async`** is rebuilt whole with
  `froe index reindex`'s Lucene rebuild in each commit that touches content.
- **Asynchronous indexes** are not written. Oak's indexing lane compares
  its checkpoint with the new head on its next cycle and indexes the edit
  itself.

### What is refused

A batch Oak's commit hooks would act on in a way froe does not reproduce is
refused whole, before anything is published, naming the rule and the path
(the full table is §3.12 of the specification):

- under `/jcr:system`: any item edit at or below version storage,
  activities, configurations, `jcr:nodeTypes` or `rep:privileges`, which
  the session protects (**R-system-protected**; types and privileges are
  registered through their own operations instead), and any change at or
  below the permission store (**R-permission-store**, Oak's `Constraint
  41`); the rest of `/jcr:system` — the node itself, its other children,
  the namespace mappings — is edited as content, under the same checks;
- a registration after a content operation of the batch
  (**R-registration-order**);
- what Oak's user management and its validators refuse — see
  [Users and groups](#users-and-groups);
- with `--no-auto-version`, an edit Oak refuses because of a checked-in
  node: a `set`, `remove-property` or `set-mixins` (`VersionException`), or
  a change the commit's read-only rule rejects (`OakVersion0001`,
  `OakVersion0000`); a changed version property (`OakConstraint0100`);
- a check-in Oak would fail — an ABORT item in the frozen scope
  (`OakVersion0003`), a definition lookup failure, a frozen copy that
  duplicates a unique key — and states Oak's version code would crash on
  or corrupt (**R-version-inconsistent**, **R-version-name-collision**,
  **R-version-successor-order**, **R-version-opv**);
- a version operation after a content operation (**R-version-op-order**),
  on a node that is not versionable
  (`UnsupportedRepositoryOperationException`) or that carries a lock
  (**R-lock**), and a restore that needs a chained restore of a versioned
  child (**R-version-restore**);
- a commit Oak's index stage fails, named by Oak's exception
  (`IndexUpdate` rule): a multi-valued `reindex`, a `corrupt` that is not a
  date, an `async` naming no single lane, a duplicate key found by a
  rebuild, a property definition without `propertyNames`, a `valuePattern`
  Java cannot compile, and a hybrid definition without `indexRules`, whose
  owner arrives with the batch, whose storage lacks `head` or `entry`, or
  whose unique value another node already holds;
- a synchronous Lucene definition `froe index reindex` does not reproduce,
  or whose binaries need a Tika parser to run — a PDF, an OpenDocument file,
  a text file naming its charset; the parser is named (`R-sync-lucene`); a
  hybrid definition with a `function` nested more than 1000 deep
  (`R-hybrid-definition`);
- `rep:MergeConflict`;
- a node type check `TypeEditor` would fail, a name `NameValidator` would
  reject, a removal of a node that is still referenced, and a duplicate
  unique key;
- what Oak's session refuses: a protected item set, supplied or removed, a
  property no definition matches, a single value over a multi-valued one,
  a failing conversion, a lock on a node that is not lockable or already
  locked, an unlock of a node that is not locked (`Session` rule);
- conversions Oak leaves unspecified (binary content froe does not hold), value
  constraints froe cannot decide (a regular expression past froe's bounds,
  where Java's outcome depends on its stack; the length of a binary in an
  external blob store), and a node without a primary type that Oak's
  commit would validate without reporting it;
- new binary content in a store that uses an external blob store, unless
  `--data-store` names it.

### If something goes wrong

Everything is written into new archives before the head moves. A refusal,
an error or a crash before the head moves leaves the store as it was plus
unreferenced archives, which the next `froe compact` removes; rerun the
batch. A crash after the head moved leaves the new head published;
`froe journal` and `froe get --revision` show both revisions.

## The edit format

An edit batch is a file of JSON lines: one operation per line, blank lines
skipped. The batch is one commit — every operation applies or none does —
and each operation sees the effect of the ones before it, as successive JCR
`Session` calls before one `save()` do.

A `copy`, `lock` or `unlock` is a save boundary: Oak's `Workspace.copy` and
`LockManager` commit on their own, so froe stands for `save()` before it and
continues the batch from its commit. Every commit check runs at each boundary — a batch whose earlier
part Oak would refuse to save is refused, even if a later operation would
have repaired it — and the head still moves once, at the end. After the
boundary, a node the batch added or copied is ordinary stored content: a
later `move` or `rename` of it records its `:source-path`.

Where an operation rebuilds a `:childOrder` from children it does not list
(`order-before … null`, a move into or a rename under an orderable parent),
the unlisted children come in the order Oak's session gives them: the ones
the batch has not touched in stored order, then the touched ones in Java
`HashMap` order, as Oak's session builder keeps them.

## Operations

| `op` | Fields | Effect |
|---|---|---|
| `set` | `path`, `property`, `value` | Set a property, replacing any of the same name |
| `remove-property` | `path`, `property` | Remove a property |
| `add-node` | `path`, optional `primaryType`, `mixins`, `properties`, `children` | Add a node (and nested children) where none exists; without `primaryType`, the parent's default child type |
| `remove-node` | `path` | Remove a node and its subtree |
| `move` | `from`, `to` | Move a subtree, keeping its identifiers |
| `copy` | `from`, `to` | Copy a subtree as JCR's workspace copy does |
| `rename` | `path`, `name` | Rename a node in place, keeping its position |
| `order-before` | `path`, `before` (sibling name, or `null` for last) | Reorder a node among its siblings |
| `set-mixins` | `path`, `mixins` | Replace a node's mixin types, removing what a removed mixin alone defined |
| `set-primary-type` | `path`, `primaryType` | Change a node's primary type, autocreating its items |
| `lock` | `path`, optional `deep` (default `false`) | Lock a `mix:lockable` node, owned by the session user |
| `unlock` | `path` | Remove a node's lock |
| `test` | `path` and one of `exists`; `property` + `equals`; `property` + `absent: true` — or `head` alone | Abort the whole batch unless the condition holds |
| `register-namespace` | `prefix`, `uri` | Map a new prefix, as `NamespaceRegistry.registerNamespace`; `rep:nsdata` is rebuilt |
| `unregister-namespace` | `prefix` | Remove a mapping |
| `register-node-types` | `cnd` (and optional `reregisterExisting`), or `types` (and optional `allowUpdate`) | Import a CND as Jackrabbit's `CndImporter` does, or register JSON node type templates as `NodeTypeManager.registerNodeTypes`; the registry is recompiled and, for a change that is not trivial, the whole repository re-validated |
| `unregister-node-types` | `names` | Remove node types; content still using one refuses the batch |
| `register-privilege` | `name`, optional `abstract`, `aggregates` | Register a custom privilege with the next free bits, updating `jcr:all` |
| `checkin` | `path` | `VersionManager.checkin`: a new version of a checked-out versionable node, which ends checked in; nothing for a checked-in one |
| `checkout` | `path` | `VersionManager.checkout` of a checked-in versionable node |
| `checkpoint` | `path` | `VersionManager.checkpoint`: `checkin` then `checkout` |
| `restore` | `path`, `version` | `VersionManager.restore(path, version, false)`: the node's state replaced by the version's, checked in |
| `add-version-label` | `path`, `version`, `label`, optional `move` (default `false`) | `VersionHistory.addVersionLabel` on the node's history; the label is a JCR name (an expanded `{uri}local` is stored under its prefix), judged as Oak judges it |
| `remove-version-label` | `path`, `label` | `VersionHistory.removeVersionLabel` |
| `remove-version` | `path`, `version` | `VersionHistory.removeVersion`, relinking its predecessors and successors and dropping its labels |
| `add-ace` | `path` (or `null`), `principal`, `allow`, `privileges`, optional `restrictions` | `JackrabbitAccessControlList.addEntry` on the node's policy (merging as Oak does), then `setPolicy` |
| `remove-ace` | as `add-ace` | Remove the first equal entry, then `setPolicy` |
| `order-ace` | `path`, `entry`, `before` (entry or `null` for last) | `orderBefore`, then `setPolicy` |
| `set-acl` | `path`, `entries` (may be empty) | Replace every entry, adding each given one in order, then `setPolicy` |
| `remove-acl` | `path` | `removePolicy`: the ACL goes, the mixin stays |
| `add-principal-entry` | `principal`, `effectivePath` (or `null`), `privileges`, optional `restrictions` | Append an entry to the system user's principal-based policy, then `setPolicy` |
| `remove-principal-entry` | as `add-principal-entry` | Remove the equal entry, then `setPolicy` |
| `order-principal-entry` | `principal`, `entry`, `before` | `orderBefore`, then `setPolicy` |
| `set-principal-policy` | `principal`, `entries` | Replace every entry, then `setPolicy` |
| `remove-principal-policy` | `principal` | `removePolicy` on the system user |
| `create-user` | `id`, optional `password` or `passwordHash`, `principal`, `intermediatePath`, `nodeName`, `created`, `createdBy` | `UserManager.createUser`, with `AccessControlAction`'s entry |
| `create-system-user` | `id`, optional `intermediatePath`, `nodeName`, `created`, `createdBy` | `UserManager.createSystemUser` below `/home/users/system` |
| `create-group` | `id`, optional `principal`, `intermediatePath`, `nodeName`, `created`, `createdBy` | `UserManager.createGroup`, with `AccessControlAction`'s entry |
| `add-members` | `group`, `members` (IDs) | `Group.addMembers`; members Oak skips are reported |
| `remove-members` | `group`, `members` (IDs) | `Group.removeMembers`; members not found are reported |
| `set-password` | `id`, `password` or `passwordHash` | `User.changePassword` (a fresh salt for a plaintext password) |
| `disable-user` | `id`, `reason` (string, or `null` to enable) | `User.disable` |
| `grant-impersonation` | `id`, `principal` | `Impersonation.grantImpersonation`; an invalid principal is reported |
| `revoke-impersonation` | `id`, `principal` | `Impersonation.revokeImpersonation` |
| `set-authorizable-property` | `id`, `property` (relative path), `value` | `Authorizable.setProperty`, creating intermediate `nt:unstructured` nodes |
| `remove-authorizable-property` | `id`, `property` (relative path) | `Authorizable.removeProperty`; an absent property is reported |
| `remove-authorizable` | `id` | `Authorizable.remove`: the node and its subtree |

Each registration is its own commit, as Oak's registry calls are: the
registrations come first in a batch, each sees the ones before it, and the
content operations after them see what they registered. Oak's failures are
reported by their codes (`NS-1`…`NS-5`, `NT-33`…`NT-35`, `PRIV-1`,
`PRIV-41`…`PRIV-53`) or by the exception the API throws
(`NamespaceRegistry`, `NodeTypeManager`, `CndImporter`, `PrivilegeManager`).
A CND's namespace declaration Oak refuses is skipped, as `CndImporter`
skips it.

The version operations address a versionable node by path and are also
commits of their own, made through the version manager: they come after
the registrations and before every content operation, and automatic
versioning judges the content operations against their result. Oak's
failures are reported by their exception (`VersionException`,
`LabelExistsVersionException`, `ItemExistsException`,
`UnsupportedRepositoryOperationException`) or commit code
(`OakVersion0002` for a label on the root version, `OakVersion0007` for
removing it, `OakIntegrity0001` for removing a version still referenced).

`jcr:primaryType` and `jcr:mixinTypes` are never set as properties; they
have their own fields (`primaryType`, `mixins`, `set-mixins`,
`set-primary-type`).

```json
{"op":"test","path":"/content/site/en/jcr:content","property":"jcr:title","equals":{"type":"String","value":"Home"}}
{"op":"set","path":"/content/site/en/jcr:content","property":"jcr:title","value":{"type":"String","value":"Welcome"}}
{"op":"set","path":"/content/site/en/jcr:content","property":"cq:tags","value":{"type":"String","values":["a","b"]}}
{"op":"set","path":"/content/dam/x.png/jcr:content/renditions/original/jcr:content","property":"jcr:data","value":{"type":"Binary","value":{"file":"./x.png"}}}
{"op":"remove-property","path":"/content/site/en/jcr:content","property":"legacy"}
{"op":"add-node","path":"/content/site/en/new","primaryType":"cq:Page","children":{"jcr:content":{"primaryType":"cq:PageContent","properties":{"jcr:title":{"type":"String","value":"New"}}}}}
{"op":"move","from":"/content/site/en/old","to":"/content/site/archive/old"}
{"op":"order-before","path":"/content/site/en/new","before":"about"}
{"op":"remove-node","path":"/content/site/en/obsolete"}
```

```json
{"op":"register-namespace","prefix":"ex","uri":"http://example.com/ns/1.0"}
{"op":"register-node-types","cnd":"<ex='http://example.com/ns/1.0'>\n[ex:Thing] > nt:unstructured\n - ex:size (LONG) = '1' mandatory autocreated"}
{"op":"register-node-types","allowUpdate":true,"types":[{"name":"ex:Tag","mixin":true,"properties":[{"name":"ex:label","requiredType":"String"}]}]}
{"op":"unregister-node-types","names":["ex:Tag"]}
{"op":"register-privilege","name":"ex:approve","abstract":false,"aggregates":[]}
```

```json
{"op":"checkin","path":"/content/site/en"}
{"op":"add-version-label","path":"/content/site/en","version":"1.0","label":"launch"}
{"op":"restore","path":"/content/site/fr","version":"1.2"}
```

## Values

Every property names its JCR type, using JCR's own type names: `String`,
`Binary`, `Long`, `Double`, `Date`, `Boolean`, `Name`, `Path`, `Reference`,
`WeakReference`, `URI`, `Decimal`. A single-valued property is
`{"type":T,"value":v}`; a multi-valued one `{"type":T,"values":[…]}`, which
may be empty. `"value":"a"` and `"values":["a"]` are different properties,
as they are to Oak.

| Type | JSON | Accepted |
|---|---|---|
| `Long` | integer | within 64 bits, read exactly (not through a double) |
| `Double` | number, or `"NaN"`, `"Infinity"`, `"-Infinity"` | finite numbers; stored as Java's `Double.toString` renders them |
| `Boolean` | `true` / `false` | |
| `Date` | string | only Jackrabbit's `±YYYY-MM-DDThh:mm:ss.SSSTZD`, what Oak's `ISO8601.parse` accepts |
| `Decimal` | string | what `new BigDecimal(text)` accepts; stored in `BigDecimal.toString` form (`"1e3"` becomes `"1E+3"`) |
| `Name`, `Path`, `Reference`, `WeakReference` | string | non-empty |
| `String`, `URI` | string | anything |
| `Binary` | object | one of the sources below |

Binary sources:

- `{"file":"./x.png"}` — streamed from a file when the batch is applied.
- `{"base64":"…"}` — standard padded base64 carried in the line.
- `{"record":"<segment-uuid>.<record>","length":n}` — an existing
  segment-stored binary kept by record identity; this is what `froe get`
  prints, so a printed node round-trips without copying content.
- `{"external":"<blob id>"}` — an existing external blob reference.

## What the format refuses

Parsing refuses the batch at the first invalid line, naming the line and
the field (for example `line 4: value.values[2]: must be a string`):

- malformed JSON, invalid UTF-8, lone surrogates, a line over 64 MiB, or
  nesting over 256 levels;
- unknown fields and duplicate keys — a misspelled field must not silently
  drop a constraint;
- paths that are not absolute and normalized, and names that are empty,
  `.`/`..`, hidden (`:`-prefixed, Oak's own bookkeeping), carry a
  same-name-sibling index, or contain `/`, `|`, `*` or a control character;
- values whose JSON shape or text does not fit their type.

What needs the repository — whether nodes exist, node-type rules,
references, index constraints, and the hooks froe refuses to emulate — is
judged when the batch is planned against the store.
