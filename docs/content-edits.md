# Content edits

Read any node or property by path, and change content in a **stopped**
repository exactly as an administrative JCR session of Oak 1.90.0 would:
properties of every type, nodes, moves, copies, renames and reorders,
mixins and primary types, locks, namespace, node type and privilege
registration, versions, access control, users and groups. A batch is
written as the session's calls, saves and commits would write it — the
session layer's checks and autocreated values, every commit hook in Oak's
order, every synchronous index, version storage, the permission store —
and content changes are published with **one** head move. What Oak would
reject is refused with Oak's failure.

The behaviour follows the specifications under `docs/analysis/`:
[`write-content-edits.md`](analysis/write-content-edits.md) (the commit-hook
chain), [`write-session-semantics.md`](analysis/write-session-semantics.md),
[`spec-java-regex.md`](clean-room/spec-java-regex.md),
[`write-index-lifecycle.md`](analysis/write-index-lifecycle.md),
[`write-registration-and-blobs.md`](analysis/write-registration-and-blobs.md),
[`write-versioning.md`](analysis/write-versioning.md),
[`write-access-control.md`](analysis/write-access-control.md) and
[`write-user-management.md`](analysis/write-user-management.md).

## Reading: `froe get`

`froe get` is read-only and safe against a live repository. It prints one
node — or with `PATH/@NAME` one property — as a single line in the edit
format, so what it prints can be edited and applied:

```console
$ froe get /path/to/segmentstore /content/site/en/jcr:content
{"primaryType":"cq:PageContent","properties":{"jcr:title":{"type":"String","value":"Home"}, …}}
$ froe get /path/to/segmentstore /content/site/en/jcr:content/@jcr:title
{"type":"String","value":"Home"}
$ froe get /path/to/segmentstore /@team/jcr:content
$ froe get /path/to/segmentstore /@team --node
$ froe get /path/to/segmentstore /@team --property jcr:title
$ froe get /path/to/segmentstore /content/site/en --depth 2
$ froe get /path/to/segmentstore /content/site/en --checkpoint <name>
$ froe get /path/to/segmentstore /content/site/en --revision <record from froe journal>
```

Pass several paths to open the store and select the revision once. For example,
`froe get STORE /content/page /content/page/@jcr:title` prints two JSON lines
in argument order. Every path uses the same head, checkpoint or revision.
Flags apply to the whole batch. Repeated paths yield repeated lines. On the
first failure, earlier complete lines remain on stdout and the command exits
with status 1. Check the exit status before consuming a batch as complete.

Only a final path segment beginning with `@` selects a property. Earlier
segments such as `@team` in `/@team/jcr:content` are node names. Use
`--node` to read a node whose own name starts with `@`, or
`--property NAME` to read a property on the node at the literal path.

After opening the archives and validating the journal, froe resolves each
path one segment at a time. Binaries are printed as
`{"record":…,"length":…}` references, never as content. Hidden
(`:`-prefixed) properties and children are Oak's bookkeeping and are left
out. `froe node` shows them. When including children, `get` uses
`:childOrder` to emit visible children in their declared order, followed by
unlisted children in storage order. Keep that JSON key order when reusing
the snapshot with `add-node`. A missing node, property or checkpoint exits
with status 1 and a message on standard error.

A snapshot must fit the edit reader’s 256 JSON nesting levels and 64 MiB
line limit. Each child adds two levels. Arrays and binary descriptors
need extra levels. As it walks, `get` counts the encoded bytes including
JSON escapes and repeated values. It stops when the snapshot exceeds
either limit and exits 1 without printing a partial line.
Reduce `--depth` and read deeper subtrees separately.
Leave room for the operation and path when adding them to the line.

## Writing: `froe apply` and the one-shot commands

Every writing command takes the repository lock, so the repository must be
offline: no Oak or AEM instance may be running against it. Each one plans,
shows what it will do and asks for confirmation (or takes `--yes`) before
writing. A batch that only writes [data store records](#binaries-in-a-data-store)
also requires confirmation, even though the head stays in place.

```console
$ froe apply /path/to/segmentstore edits.jsonl            # a batch file
$ froe apply /path/to/segmentstore - < edits.jsonl        # from standard input
$ froe set /path/to/segmentstore /content/site/en/jcr:content jcr:title Welcome
$ froe set /path/to/segmentstore /content/site/en/jcr:content count 3 --type Long
$ froe set /path/to/segmentstore /content/site/en/jcr:content cq:tags a b --multiple
$ froe set /path/to/segmentstore /content/dam/x.png/jcr:content/renditions/original/jcr:content jcr:data ./x.png --type Binary
$ froe remove /path/to/segmentstore /content/site/en/obsolete        # a node and its subtree
$ froe remove /path/to/segmentstore /content/site/en/jcr:content/@legacy   # one property
$ froe remove /path/to/segmentstore /@team --node
$ froe remove /path/to/segmentstore /@team --property legacy
$ froe move /path/to/segmentstore /content/site/en/old /content/site/archive/old
$ froe copy /path/to/segmentstore /content/site/en /content/site/de
```

`froe remove` uses the same terminal property selector and explicit
`--node` and `--property NAME` flags as `froe get`.

The one-shot commands are one-line batches and validate exactly as `apply`
does. Relative binary file paths in a batch file are resolved against the
batch file's directory (standard input: the current directory).

### Options

Every writing command takes:

| Flag | Effect |
|---|---|
| `--dry-run` | Plan read-only, without the lock, and print everything the batch would do — every change, every index entry added or removed — without writing a byte or creating a lock file. Binary content the plan writes (Oak's 256 KiB bulk segments) waits in an owner-only file under the system temporary directory (`TMPDIR`), unlinked as soon as it is open, so later commits of the batch read it back without holding it in memory. |
| `--yes`, `-y` | Answer the confirmation in advance. Otherwise the prompt reads standard input, including a pipe. An [affirmative answer](cli-output.md#confirmation-prompts) authorizes the edit. EOF declines it. Use `--yes` when `apply STORE -` consumes standard input for the batch. |
| `--expect-head RECORD` | Refuse unless the head is this record (as `froe journal` prints it), so a batch planned against one revision is never applied to another. |
| `--expect-plan ID` | Compare the resolved plan with the reviewed `plan_id` before confirmation or application. Use `--generated` to reproduce its draws. |
| `--show-values` | Include small non-binary property values in the preview and report. These may contain sensitive data. |
| `--output text\|json` | Print the outcome as lines (default) or as one JSON object — see [What the outcome reports](#what-the-outcome-reports). |
| `--user ID` | The session user Oak writes for `jcr:createdBy`, `jcr:lastModifiedBy` and `jcr:lockOwner`. Default `admin`; must not be empty. |
| `--now DATE` | The instant every generated date gets, as a JCR date exactly as Oak writes one (`2024-01-31T12:00:00.000+01:00`); its zone becomes the default zone. Default: the host clock, read once per plan. |
| `--time-zone ZONE` | The zone generated dates are written in: `UTC`, `Z` or `±hh:mm`. Default `UTC`, or the zone of `--now`. |
| `--no-auto-version` | Save as Oak's plain session does: no version is created for a changed versionable node, and an edit a checked-in node forbids is refused with Oak's failure — see [Versioning](#versioning). |
| `--data-store DIR` | The `FileDataStore` root (its `path`) new binaries of at least 16 512 bytes go to — see [Binaries in a data store](#binaries-in-a-data-store). |
| `--data-store-min-record-length BYTES` | With `--data-store`: content up to this length gets an in-memory `0x…` id instead of a record (the data store's `minRecordLength`). Default `4096`. |
| `--data-store-length-in-id true\|false` | With `--data-store`: whether ids end in `#<length>` (`encodeLengthInId`); must agree with the ids the store already holds. Default `true`. |
| `--generated FILE` | Reuse the values an earlier run generated instead of drawing new ones — see [Generated values and replay](#generated-values-and-replay). |

An invalid `--now`, `--time-zone`, `--expect-head` or `--generated` file,
an empty `--user`, or a data-store length flag without `--data-store` is
rejected before the repository is opened.

A dry run warns if the current user cannot preserve repository ownership
or this host cannot apply edits. The JSON field `apply_warning` contains
that warning or `null`. A successful preview validates the content plan.
Applying still requires the lock, directory sync support and a fresh check
of metadata under the lock.

### Applying a reviewed plan

Save the dry run to a private file. Review its effects and keep the approved
`plan_id` separately. Supply that ID when applying the same batch.

```console
$ froe apply STORE edits.jsonl --dry-run --output json > plan.json
$ froe apply STORE edits.jsonl --generated plan.json --expect-plan APPROVED_ID
```

The second command computes the plan again under the repository lock.
A mismatch stops the edit before confirmation, data store writes or head
publication, even with `--yes`. The ID covers the starting head, parsed
operations in order, session user, explicit clock and time zone settings,
automatic versioning, data store directory and options, the paths and
contents of binary input files read by the plan, and the generated values.
Keep file paths and the froe version consistent across the two commands.
Report formatting and `--show-values` do not affect the ID.

Treat the ID and report as sensitive. The ID is a SHA-256 fingerprint of
the inputs, including any password operations. It checks for changes and
provides no proof of who approved the batch.

### What the outcome reports

An interactive edit shows the effects of the locked plan before asking for
confirmation. Text mode prints each effect once and reports whether the
head moved. With `--output json`, the preview goes to standard error
and summarizes generated values by count. Standard output stays empty on
cancellation and carries the full JSON result on success. Use `--dry-run`
for the individual index entries or `--yes` to skip the prompt.

After publication the CLI streams the JSON receipt with bounded buffering.
If the output pipe closes early, check stderr for the committed revision
before retrying. Losing the receipt does not undo the edit.

The text report uses one line per effect.

| Line | Effect |
|---|---|
| `plan` *id* | The plan fingerprint for `--expect-plan`. |
| `+`, `~`, `-` *property* | A property added, changed or removed on an existing node. Arrays include their count, such as `String[2]`. |
| `changed`, `added`, `removed`, `replaced` *path* | A node changed in place, a subtree added, removed or replaced (printed before the confirmation and by `--dry-run`). |
| `reorder` *child* `before` *sibling* or `to end` | The child’s final position under the changed parent. |
| `index` *definition*`: N added, M removed` | A synchronous index's entries; `--dry-run` lists each as `+ key path` / `- key path`. |
| `index` *definition*`:` *action* | What the index stage wrote into a definition (`reindex` cleared, `reindexCount` raised, `disabled`, …). |
| `rebuild` *definition* `over` *owner* | A definition rebuilt in the commit, with the nodes traversed and entries written. |
| `lane` *definition* `catches up on lane` *name* | An asynchronous index Oak's lane will bring up to date. |
| `data store record` *id* | A record written or reused, including a value removed or replaced before saving. |
| `binary` *path*`/@`*property* | New binary content: its length, CRC-32 and, when it is not in a segment, its blob id. |
| `version` *kind path* [*detail*] | `history-created`, `history-removed`, `checkout`, `checkin` (with the version's name), `restore`, `label-added`, `label-removed`, `version-removed`. |
| `permission written\|removed` *principal* `at` *path* | A principal's entries for an access-controlled path in the permission store (`(repository)` for the repository policy). |
| `user` *kind id* `at` *path* [*detail*] | `created`, `removed`, and what Oak's user manager reports without failing: `members-not-added`, `members-not-removed`, `impersonation-not-granted`, `impersonation-not-revoked`, `property-absent`, `not-disabled`. Printed even when the batch changes nothing. |
| `generated` *path*[`/@`*property*] *kind*`:` *value* | A value the session or a commit generated — see below. |
| `head moved: A -> B` | The published head; `--dry-run` prints `dry-run: repository was not modified (head A)`. |
| `data store updated, head unchanged: A` | The batch wrote or reused records without publishing a journal entry. |

With `--output json` the same is one object on standard output:
`dry_run`, `head_before`, `head_after` (`null` unless a new head was published),
`would_change` (the plan moves the head), `would_write_storage` (the plan
moves the head or writes or reuses data store records), `planned_head`
and `plan_id`, plus the arrays `changes` (`{path, change}`),
`order_changes` (`{path, child, before}`),
`property_changes` (`{path, property, before, after}`), `indexes` (`{path, added, removed}`, entries as
`[key, path]`), `lanes` (`{path, lane}`), `rebuilds`
(`{path, owner, nodes_visited, entries}`), `index_actions`
(`{path, action}`), `created_binaries` (data store record ids in call order,
including repeats), `binaries` (`{path, property, length, crc32, blob_id}`),
`versioning` (`{kind, path, detail}`), `permissions`
(`{kind, principal, path, entries}`), `users` (`{kind, id, path, detail}`)
and `generated` (`{path, property, kind, value}`). Prompts, progress and
errors go to standard error, as for every command
([output conventions](cli-output.md)).

For explicit `order-before` edits on an existing parent, `path` is the
final parent path and `before` is the following visible sibling or `null`
for last. The report follows explicit moves and renames of the child,
its siblings and its ancestors. If you order `c` before `b` and then
rename `c` to `d`, the preview shows `reorder d before b`. When a moved
subtree contains the parent, text output gives that parent its own
`order` heading if needed.

The report compares visible positions and following siblings before and
after the batch, using the same order as `get`. It lists each affected
child once in final order. Canceled reorders and removed children drop
out. Reusing a removed child's name does not carry over its reorder.

Property changes compare the initial and final state of each node changed
in place. Hidden properties are omitted. Added, removed and replaced
subtrees retain a single node change without expanding their contents.
A missing property is `null`. Each present side gives `type`, `multiple`
and `count` (one for a scalar). With `--show-values`, a non-binary property
also gets a `preview` in edit format when its encoded form fits in 512 bytes.
A failed property test reports only type and arity by default. With
`--show-values`, the same 512-byte preview limit applies independently
to each side of the comparison. Binary values stay hidden.
The separate index, binary and generated-value reports keep their usual detail.

The top-level fields are present even on a no-op. The legacy `planned_head` is
always `null`. Earlier releases printed a temporary record id that changed
on every run. Pin `head_before` with `--expect-head` and compare the effects.
Use `--generated` to replay generated values across runs.

For example, with `--data-store` and its default settings, setting a
22,000-byte binary on a new property and then removing that property in
the same save leaves a record. The result lists its id in `created_binaries`,
leaves `binaries` empty and sets `head_after` to `null`.
Changing a title in that batch also publishes a new
head. In-memory `0x…` ids create no records and never appear in
`created_binaries`. A saved binary's `blob_id` can contain the inline bytes.

## The edit format

An edit batch is a file of JSON lines: one operation per line, blank lines
skipped. The batch publishes all content changes in one head move. Each
operation sees the effect of the ones before it, as successive JCR calls
in one session do.

Oak commits more than once for some calls, and froe stands for each of
those commits inside the batch:

- **Save boundaries.** A `copy`, `lock`, `unlock`, registration or
  version operation is a save boundary: Oak's `Workspace.copy`,
  `LockManager`, the registries and the version manager commit on their
  own, so froe stands for `save()` before it and continues from its
  commit. Every
  commit check runs at each boundary — a batch whose earlier part Oak
  would refuse to save is refused, even if a later operation would have
  repaired it. After the boundary, a node the batch added or copied is
  stored content: a later `move` or `rename` of it records its
  `:source-path`.
- **Registrations** are commits of the registries, at their place in the
  batch: the content before one is saved first, and what follows sees what
  it registered. Content that uses a prefix before the prefix's
  registration fails as Oak's `NameValidator` fails it.
- **Version operations** are commits of the version manager, at their
  place in the batch: the content before one is saved first, so Oak's
  `checkin` and `restore` never meet pending changes (their
  `InvalidItemStateException`), and what follows sees what the operation
  committed.
- **Automatic versioning** adds the check-outs before the content commits
  and the check-ins after them (see [Versioning](#versioning)); the content
  between two version operations is versioned on its own, judged against
  the state the operation before it left.

Where an operation rebuilds a `:childOrder` from children it does not list
(`order-before … null`, a move into or a rename under an orderable parent),
the unlisted children come in the order Oak's session gives them: the
untouched ones in stored order, then the touched ones in Java `HashMap`
order, as Oak's session builder keeps them.

`jcr:primaryType` and `jcr:mixinTypes` are never set as properties; they
have their own fields and operations.

## Operations

### Content

| `op` | Fields | Effect |
|---|---|---|
| `set` | `path`, `property`, `value` | Set a property, replacing any of the same name; the value is converted to its definition's required type as the session converts it |
| `remove-property` | `path`, `property` | Remove a property |
| `add-node` | `path`, optional `primaryType`, `mixins`, `properties`, `children` | Add a node (and nested children) where none exists; without `primaryType`, the parent's default child type. Autocreated items are written |
| `remove-node` | `path` | Remove a node and its subtree |
| `test` | `path` and one of `exists`; `property` + `equals`; `property` + `absent: true` — or `head` alone | Abort the whole batch unless the condition holds |

### Structure

| `op` | Fields | Effect |
|---|---|---|
| `move` | `from`, `to` | `Session.move`: a subtree moves, keeping its identifiers |
| `copy` | `from`, `to` | `Workspace.copy`: new identifiers for referenceable nodes, `jcr:copiedFrom` on versionable ones; a save boundary |
| `rename` | `path`, `name` | Rename a node in place, keeping its position |
| `order-before` | `path`, `before` (sibling name, or `null` for last) | Reorder a node among its siblings |
| `set-mixins` | `path`, `mixins` | Replace a node's mixin types; a removed mixin's own properties and children go with it |
| `set-primary-type` | `path`, `primaryType` | Change a node's primary type, autocreating its items |

### Locks

| `op` | Fields | Effect |
|---|---|---|
| `lock` | `path`, optional `deep` (default `false`) | `LockManager.lock` of a `mix:lockable` node, owned by the session user; a save boundary |
| `unlock` | `path` | `LockManager.unlock`; a save boundary |

### Registration

| `op` | Fields | Effect |
|---|---|---|
| `register-namespace` | `prefix`, `uri` | `NamespaceRegistry.registerNamespace`; `rep:nsdata` is rebuilt |
| `unregister-namespace` | `prefix` | `NamespaceRegistry.unregisterNamespace` |
| `register-node-types` | `cnd` (and optional `reregisterExisting`), or `types` (and optional `allowUpdate`) | A CND imported as Jackrabbit's `CndImporter` does (a namespace declaration Oak refuses is skipped, as it skips it), or JSON node type templates registered as `NodeTypeManager.registerNodeTypes`; the registry is recompiled and, for a change that is not trivial, the whole repository re-validated |
| `unregister-node-types` | `names` | `NodeTypeManager.unregisterNodeTypes` |
| `register-privilege` | `name`, optional `abstract`, `aggregates` | `PrivilegeManager.registerPrivilege`, with the next free bits and `jcr:all` updated |

### Versioning

| `op` | Fields | Effect |
|---|---|---|
| `checkin` | `path` | `VersionManager.checkin`: a new version of a checked-out versionable node, which ends checked in; nothing for a checked-in one |
| `checkout` | `path` | `VersionManager.checkout` |
| `checkpoint` | `path` | `VersionManager.checkpoint`: `checkin` then `checkout` |
| `restore` | `path`, `version` | `VersionManager.restore(path, version, false)`: the node's state replaced by the version's, checked in; a versioned child whose node is gone is restored from its own history (the version created last by the restored version's time) |
| `add-version-label` | `path`, `version`, `label`, optional `move` (default `false`) | `VersionHistory.addVersionLabel`; the label is a JCR name (an expanded `{uri}local` is stored under its prefix) |
| `remove-version-label` | `path`, `label` | `VersionHistory.removeVersionLabel` |
| `remove-version` | `path`, `version` | `VersionHistory.removeVersion`, relinking predecessors and successors and dropping its labels |

**A change on a versionable node creates a new version**
([`write-versioning.md`](analysis/write-versioning.md) §5). Every
versionable node whose versioned state the batch changes — a property or
child its on-parent-version actions copy into a version, anywhere in the
scope a check-in freezes — ends the batch with one new version recording
the result, and in the check-out state it had before: a checked-out node is
check-pointed after the save, a checked-in one is checked out before the
content operations and checked in after them. Nested versionable nodes are
checked in deepest first. A versionable node that is only moved or
renamed, newly created (it gets its history and root version, as Oak
does), removed or unversioned gets no version. `--no-auto-version` turns
this off and saves as Oak's plain session does.

Every effect of Oak's `VersionHook` and `VersionablePathHook` is
reproduced either way: version histories with their root version and
labels node for every new versionable node, the `rep:VersionablePaths`
path of each, `jcr:copiedFrom` on copies, the removal of an empty history
with its versionable node, and the index entries of everything written
under `/jcr:system/jcr:versionStorage`. Each `jcr:created` the version
code writes comes from the batch's clock and is strictly increasing per
check-in.

### Access control

| `op` | Fields | Effect |
|---|---|---|
| `add-ace` | `path` (or `null` for the repository policy), `principal`, `allow`, `privileges`, optional `restrictions` | `JackrabbitAccessControlList.addEntry` on the node's policy (merging as Oak does), then `setPolicy` |
| `remove-ace` | as `add-ace` | Remove the first equal entry, then `setPolicy` |
| `order-ace` | `path`, `entry`, `before` (entry or `null` for last) | `orderBefore`, then `setPolicy` |
| `set-acl` | `path`, `entries` (may be empty) | Replace every entry, adding each given one in order, then `setPolicy` |
| `remove-acl` | `path` | `removePolicy`: the ACL goes, the mixin stays |
| `add-principal-entry` | `principal`, `effectivePath` (or `null`), `privileges`, optional `restrictions` | Append an entry to a system user's principal-based policy, then `setPolicy` |
| `remove-principal-entry` | as `add-principal-entry` | Remove the equal entry, then `setPolicy` |
| `order-principal-entry` | `principal`, `entry`, `before` | `orderBefore`, then `setPolicy` |
| `set-principal-policy` | `principal`, `entries` | Replace every entry, then `setPolicy` |
| `remove-principal-policy` | `principal` | `removePolicy` on the system user |

Each operation reads the policy as Oak's manager does, edits it, and
writes it back as `setPolicy` does: the whole ACL is rewritten, merged
entries included, every entry named by its position (`allow`, `deny1`,
`allow2`, …) and its `rep:privileges` in Oak's order. The principal-based
family addresses a system user below `/home/users/system/sling`. The
commit runs `AccessControlValidator` and `PolicyValidator`, then
`PermissionHook`: the permission store under
`/jcr:system/rep:permissionStore/default` follows every ACL the batch
adds, changes or removes — directly, or inside a moved, renamed, copied or
removed subtree, or with a dropped `rep:AccessControllable` — with Oak's
hashed paths, collision nodes and `rep:numPermissions` counters. Policy
nodes stay protected: generic operations on them are judged as the session
judges them.

### Users and groups

| `op` | Fields | Effect |
|---|---|---|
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

Authorizables are managed as an administrative session with Sling's
configuration does ([`write-user-management.md`](analysis/write-user-management.md)
§9): random 21-character node names, one folder level below `/home/users`,
`/home/groups` and `/home/users/system`, SHA-256 password hashes of 1000
iterations with an 8-byte salt, and the best-effort member import. A
creation writes the folders, the autocreated items, `rep:authorizableId`,
the content ID as `jcr:uuid` (a name UUID of the lower-cased ID, so IDs are
unique case-insensitively), the principal, the password hash, and
`AccessControlAction`'s entry — `jcr:all` for a user other than `admin` and
`anonymous`, `jcr:read` for a group, none for a system user. Members are
stored as `rep:members` weak references, at most 100 per property, the rest
on `rep:membersList` overflow nodes, in the Java hash order Oak writes
them in (tree bins included), on the overflow node Oak picks in the
session's child order. An operation finds an authorizable by ID as Oak's user manager
does: one created earlier in the batch, or the committed one the `uuid`
index names. What Oak reports without failing is listed as a `user` line
and does not refuse the batch. The commit runs `UserValidator`,
`CacheValidator`, `TokenValidator` and `ExternalIdentityValidator` over
every batch, so generic operations on user content are judged as Oak
judges them.

An absolute `intermediatePath` whose first character past the
authorizable root lies outside the Basic Multilingual Plane is cut as
Oak's `substring` cuts it, inside the character: the folder's name keeps
a lone surrogate, which the segment writer stores as `?` under the hash
of the Java string. froe settles it as Oak's commit does: as the root's
only child the folder is stored and found as `?…`; among several children
Oak's own hooks miss it by that hash and refuse the commit
(`OakConstraint0021` on an empty `?…` node typed `rep:User`). Oak's
session flushes its root to the segment writer on every query with
pending changes — each `getAuthorizable` of an ID the batch did not
create, each principal lookup — and past 10000 updates; froe replays
those writes, so the folder is then found as Oak finds it: a later write
that rebuilds the leaf stores it where `?…` finds it, a second creation
under the cut makes a second folder that the commit's hooks mirror into
the first (`OakConstraint0001`), and an object created below the cut is
disconnected (`IllegalStateException`), also when the flush falls inside
one operation. Two entries of one name and hash merged into one leaf
are ordered as `MapEntry.compareTo` orders them, by their values' record
identifiers: froe writes those records into segments it draws after the
stored values' and in write order — identifiers an Oak run could have
drawn — so a stored value comes first, and `?…` finds what Oak's
interpolation search finds in that order (the stored folder). A
later batch over a map that stores two entries of one key, or an entry
under another hash than its key's, updates it as Oak's writer does
(`writer::oak_map_update`): one changed child writes a diff record and
keeps both entries, a changed bucket of a branch leaves the others as
they are, and a rebuilt leaf keeps one entry per key — the later stored
one, or the changed one — so Oak's own commit drops the other there too.
Compaction keeps the later of two such entries, as Oak's compactor does.
A version history whose `jcr:uuid` splits a character is placed the same
way, and the commit fails on the identifier (`OakConstraint0012`).

### Examples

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

```json
{"op":"add-ace","path":"/content/site","principal":"editors","allow":true,"privileges":["jcr:read","jcr:write"],"restrictions":{"rep:glob":{"type":"String","value":"/x"}}}
{"op":"order-ace","path":"/content/site","entry":{"principal":"b","allow":false,"privileges":["jcr:write"]},"before":{"principal":"a","allow":true,"privileges":["jcr:read"]}}
{"op":"set-acl","path":null,"entries":[{"principal":"admins","allow":true,"privileges":["jcr:namespaceManagement"]}]}
{"op":"remove-acl","path":"/content/site"}
{"op":"add-principal-entry","principal":"my-service","effectivePath":"/content","privileges":["jcr:read"]}
```

```json
{"op":"create-user","id":"jdoe","password":"secret","principal":"John Doe"}
{"op":"create-system-user","id":"my-service","intermediatePath":"system/myapp"}
{"op":"create-group","id":"editors"}
{"op":"add-members","group":"editors","members":["jdoe"]}
{"op":"set-authorizable-property","id":"jdoe","property":"profile/email","value":{"type":"String","value":"jdoe@example.com"}}
{"op":"grant-impersonation","id":"jdoe","principal":"my-service"}
{"op":"disable-user","id":"jdoe","reason":"left"}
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
| `Double` | number, or `"NaN"`, `"Infinity"`, `"-Infinity"` | stored as Java's `Double.toString` renders them |
| `Boolean` | `true` / `false` | |
| `Date` | string | only Jackrabbit's `±YYYY-MM-DDThh:mm:ss.SSSTZD`, what Oak's `ISO8601.parse` accepts |
| `Decimal` | string | what `new BigDecimal(text)` accepts; stored in `BigDecimal.toString` form (`"1e3"` becomes `"1E+3"`) |
| `Name`, `Path`, `Reference`, `WeakReference` | string | non-empty |
| `String`, `URI` | string | anything |
| `Binary` | object | one of the sources below |

Binary sources:

- `{"file":"./x.png"}` — streamed from a file. Relative paths use the batch
  file’s directory for every operation, including `test`, authorizable
  properties and node type defaults. Standard input and one-shot commands
  use the current working directory. The locked plan records
  the SHA-256 of each file it reads. Every subsequent read checks the bytes
  as they stream, including conversions and writes to a data store. If the
  content differs, froe stops before publishing the head or placing the
  changed data-store record. Run the command again to review the new
  content. A separate `--dry-run` does not pin files for a later command.
- `{"base64":"…"}` — standard padded base64 carried in the line.
- `{"record":"<segment-uuid>.<record>","length":n}` — an existing
  segment-stored binary kept by record identity; this is what `froe get`
  prints, so a printed node round-trips without copying content.
- `{"external":"<blob id>"}` — an existing external blob reference.
  For an explicit assignment, supply `--data-store DIR` for file IDs.
  Planning and application check the record, including records created
  earlier in the batch, its declared length and its SHA-256 name. Legacy
  SHA-1 records get readability and length checks. Self-contained `0x`
  identifiers need no directory. New opaque remote IDs cannot be verified
  and are refused. Copying existing properties keeps their stored references.
  To check existing content, run `froe check STORE --strict --data-store DIR`.
  Restore missing files from the corresponding data-store backup first.

When a `set` supplies the same bytes as a segment-stored binary, froe
keeps the existing record. A retry with only that change writes no new
segments and leaves the head in place. Arrays must match in length and
order. The comparison streams files and segment records in bounded
chunks, and files read during planning remain part of the plan ID.

For external binaries, a retry that produces the same external identifier
also keeps the original property. With no other changes, the journal and
archives stay unchanged. A checked-in versionable can still require checkout
and check-in for the assignment, even when its value matches. Those version
operations advance the head. Record creation, verification, timestamp updates
and tracking still run for file-backed records. Changing the storage policy
can change the identifier and require a new revision.

Storage policy still applies. Naming a data store can move a large
segment value into that store even when its bytes match. An explicit
file or base64 input that creates a data-store record still triggers
the normal record and tracker handling described below.

A binary `test` with `equals` compares bytes across files, base64 inputs
and stored records. A scalar differs from a one-element array, and
array order matters. Identical external IDs match by identity. Other
comparisons involving external content read the in-memory ID or the
record in `--data-store`. If the record is unavailable, froe explains
why it cannot compare the bytes. Tests never create data-store records.
They can read records staged earlier in the batch, including across
versioning operations. If only data-store writes remain at apply time,
froe repeats comparisons that read external records before writing.

Value constraints of every type are evaluated as Oak evaluates them,
regular expressions with Java's `java.util.regex` semantics
([`spec-java-regex.md`](clean-room/spec-java-regex.md)).

## What the commit writes besides the batch

### What the session generates

froe writes what Oak's session and commit editors would, and lists each
generated value (`generated` lines, the JSON `generated` array) by node,
property and kind:

| Kind | What |
|---|---|
| `identifier` | A random version 4 `jcr:uuid` — autocreated, given to a copied referenceable node, or of a version history, version or frozen node — or an authorizable's name UUID. |
| `time` | A generated date — `jcr:created`, `jcr:lastModified`, a version's `jcr:created` — from `--now` in `--time-zone`, at millisecond precision; or a `LONG` clock reading. |
| `user` | The session user (`--user`) for `jcr:createdBy`, `jcr:lastModifiedBy`, `jcr:lockOwner`. |
| `counter` | An atomic counter's `oak:counter`: an `oak:increment` added on a `mix:atomicCounter` node is consolidated at commit, as Oak's synchronous `AtomicCounterEditor` does. |
| `seed` | The random `seed` a synchronous `counter` index draws when it has none. |
| `node-name` | A new authorizable's random node name (`RandomAuthorizableNodeName`). |
| `salt` | The random salt of a password hashed from plaintext. |
| `counter-seed` | The seed of the `java.util.Random` every approximate `:count_*` counter of the batch draws from — whether a counter is written, its value and its `:count_<uuid>` name — listed once, at the definition whose counter drew first. Oak's own generator is a static `Random` whose state no store records. |
| `unique-key` | A Lucene index file's random `uniqueKey` (32 hex digits), listed at the definition under `:data/<file>/uniqueKey` or `:suggest-data/<file>/uniqueKey`. |

A synchronous `lucene` definition's hidden `:status` node is listed at the
definition, under the property `:status/<name>`: its `uid` (a `time`, in
epoch milliseconds, drawn only when there is none), `lastUpdated`, and
`reindexCompletionTimestamp` on a reindex. Each Lucene segment descriptor
a commit writes records the clock in its `timestamp` diagnostic, listed as
`:data/timestamp` (the flush's, then each merge's) or
`:suggest-data/timestamp` (a suggester build's), a `time` in epoch
milliseconds; pinned, the descriptors are written with those readings.
Each file a commit adds to `:data` or `:suggest-data` records its
`jcr:lastModified` — Oak's `System.currentTimeMillis()` when the file is
flushed, that is, the batch's clock (`--now`) — listed as a `time` in
epoch milliseconds under `<directory>/<file>/jcr:lastModified`, beside its
`unique-key`.

Autocreated items are written when a node is added, copied, given a mixin
or a new primary type: random identifiers, the clock, the session user, a
definition's default values otherwise, and autocreated child nodes. A node
added without `primaryType` — or any reported node that has none — gets
its parent's default child type. Removing a mixin removes the properties
and children only it defined. A lock writes `jcr:lockIsDeep` and
`jcr:lockOwner`.

### Indexes

froe runs Oak's index stage (`IndexUpdate`) over every commit of the batch:

- **Synchronous property-family indexes** — `property`, unique and
  `reference` definitions without `async`, or whose `async` lists `nrt` or
  `sync` — are updated in the same commit, entry by entry, as Oak's
  `PropertyIndexEditor` and `ReferenceEditor` would: the content mirror
  with empty nodes pruned, the unique `entry` lists,
  `:references`/`:weakreferences`, and the approximate `:count_*`
  counters. A synchronous `counter` keeps its `:index` counts.
- **Definitions are content.** Adding, changing, removing, renaming,
  moving or copying a definition — under `/oak:index` or any content
  node's `oak:index`, where it indexes that node's subtree — is judged as
  Oak judges it. A definition that is new, or carries `reindex = true`, is
  rebuilt in the same commit over its owner's subtree (`reindexCount`
  raised, hidden children removed unless they carry
  `retainNodeInReindex`, `corrupt` cleared); `reindex-async` moves it to
  the `async-reindex` lane instead. A type without a provider gains
  `reindex = true`; a `corrupt` definition is skipped.
- **The disabler**: a rebuilt definition with `supersedes` raises
  `:disableIndexesOnNextCycle`, and the next commit marks the superseded
  definitions `disabled` (or removes a node type from their
  `declaringNodeTypes`).
- **Composite-mount storage** (`:oak:mount-*` children) is left alone by
  incremental updates and removed by a rebuild, as Oak does.
- **A hybrid Lucene definition** (`async` plus `nrt` or `sync`) keeps its
  `:property-index` for its `sync` properties; a `unique` one is checked
  against that store and the persisted Lucene index, as Oak does.
- **A Lucene definition without `async`** is built with
  `froe index reindex`'s Lucene rebuild when it is new or reindexed, and
  otherwise updated incrementally, as Oak's `IndexWriter` updates it: the
  editor's `updateDocument` and subtree deletes are replayed over the
  index in `:data`, writing one new segment per commit, `.del` files for
  the documents deleted from older segments, the merges the definition's
  `mergePolicy` (`tiered`, the default; `logbyte`; `logdoc`; `no`) finds,
  and the next `segments_N`, and deleting the files Lucene's
  `IndexFileDeleter` deletes. A document whose inversion throws an
  `IllegalArgumentException` stays in the new segment, deleted, and its
  delete term is never applied, so the path's earlier document stays live,
  as in Oak. A commit whose writer changes nothing writes nothing, and
  `:status` is written only when Oak's `indexUpdated` holds.
  A definition with `useInSuggest` keeps `:suggest-data` as Oak's
  `DefaultIndexWriter` does at commit: the suggester is rebuilt (an
  `AnalyzingInfixSuggester` over the `:suggest` terms of the commit's
  near-real-time reader) on a reindex, and otherwise once
  `suggestUpdateFrequencyMinutes` (default 10) has passed since its
  `lastUpdated` and the index changed since; the build replaces the
  previous one, and `lastUpdated` is the commit's time, a generated value.
  A merge that runs before `close` — one the near-real-time reader's
  `maybeMerge` finds, or one the policy finds after a flush the 16 MiB RAM
  buffer forces mid-session — runs on Oak's concurrent merge thread; froe
  writes it as that thread commits it when it runs ahead of Oak's (see
  "What froe refuses by decision" below).
- **Asynchronous indexes** are not written: Oak's lane compares its
  checkpoint with the new head on its next cycle and indexes the edit
  itself.

The permission store and version storage are written as Oak writes them:
version storage before the index stage (so its content is indexed), the
permission store after it.

### Binaries in a data store

The data store's configuration is not recorded in the segment store, so
froe infers it: a store whose archives reference external binaries needs
`--data-store` naming the `FileDataStore` root to take new binary content.
A store configured with a data store that holds no external reference yet
looks like one without; name the data store for it too, or froe keeps new
binaries in segments, which Oak reads equally
([`write-registration-and-blobs.md`](analysis/write-registration-and-blobs.md)
§6).

The same validation applies to binary properties on users and groups
and to binary defaults in node type templates. A file must be a regular
file, and a preserved record must resolve to an inline binary of the
declared length. Data-store IDs for explicit file and base64 inputs enter
the creation log in call order, including repeated values and values
removed before save. When a property
definition converts text into binary content, or a CND declaration supplies
a binary default as text, only values written at save create records.
Both paths follow the same storage policy and feed the same tracker.

With `--data-store`, as Oak's segment writer and data store blob store do:
a binary under 16 512 bytes stays in a segment; one up to the minimum
record length gets an in-memory `0x…` id and no file; a larger one is
stored at `DIR/ab/cd/ef/<sha-256>` and named `<sha-256>#<length>`. The
record is written when the operation creates the value, as Oak's
`ValueFactory.createBinary` writes it — so a value the same save replaces
or removes keeps its record, and a batch that changes nothing still writes
the records of the binaries it created — to a temporary file in `DIR`,
fsynced and linked into place. An existing record is never rewritten.
Before advancing its modification time,
froe reads the record in bounded chunks and checks its length and SHA-256
against the incoming content. A mismatch stops the edit before publication
and leaves the existing record untouched. The record and directory syncs
complete before publication. A failed batch can leave records nothing references, which Oak's data store garbage
collection removes and a retry reuses. In Oak's layout (`<home>/segmentstore`
beside a `<home>/blobids` tracker), every created record's id is added to
the blob-id tracker, in creation order, as `DataStoreBlobStore.writeBlob`
adds it. Each save reuses the identifier, length and checksum from creation
when writing the segment reference. Versioning trials, planning and application
verify their own input streams. A dry run can stage records in a private
temporary directory and leaves the named data store unchanged. froe follows no
symbolic link below `DIR`, and does not accept a directory holding none of
the records the store references. When recent archives contain only stale
references, froe continues through older archives until it finds a match
or exhausts the catalogs. It holds one archive’s catalog at a time.

Lucene index files a synchronous `lucene` definition's commit writes go to
the data store at **every** size, as Oak's Lucene provider writes them
through the blob store: an in-memory `0x…` id up to the minimum record
length, a record past it. The commit reports each as a binary, after its
content's, in the order Lucene closed them, and the blob-id tracker lists
their records in that order. A file Lucene writes and deletes before the
commit (a compound segment's per-format files, a segment merged away) gets
no record and no tracker line: Oak's copy-on-write directory uploads one
only if its copier thread reaches it before Lucene deletes it, which is
thread scheduling, and froe writes the schedule in which the copier
reaches each such file after Lucene deleted it — one Oak's own
`IndexCopier` produces (the `copier` probe). A flagged deleted-blob
collector is refused (`R-lucene-active-deletion`;
[`index-lucene-storage.md`](analysis/index-lucene-storage.md) §4).

## Generated values and replay

The `generated` log records identifiers, times, seeds, node names, salts,
the approximate counters' seed, and Lucene files' `uniqueKey` and
`jcr:lastModified`. Replaying the same batch with the same inputs over
the same starting state reuses these values in the logical content and
indexes. Physical details such as segment identifiers, archive bytes and
journal entries can differ between runs. Use `--expect-head` to check
the starting revision separately.

- **The apply shows what it publishes.** A confirmed run plans under the
  lock, prints the plan, and then writes the batch reusing every value that
  plan generated, so the identifiers and times in the plan are the ones
  published. The head cannot move while the lock is held; if the values
  written ever differed from the plan's, the run stops before publishing.
- **`--generated FILE`** reuses the values of an earlier run. The file is
  the `--output json` outcome of that run — a `--dry-run` included — or
  JSON lines of `{"path","property","kind","value"}` entries, in the order
  they were generated:

  ```console
  $ froe apply STORE edits.jsonl --dry-run --output json > plan.json
  $ froe apply STORE edits.jsonl --generated plan.json --expect-head <head_before of plan.json>
  ```

  A complete JSON outcome can exceed 64 MiB. Replay reads it incrementally,
  validates the entire object and keeps the generated entries for the batch.
  The 64 MiB line limit still applies to standalone entries and edit operations.

  Each time the batch generates a value, it takes the first unused entry of
  the same kind for the same node and property instead of drawing. A node
  name is drawn before its node's path is known, so node names are taken
  in order and checked against their path once it is. A path is written
  and matched in its *stored form*: a node name only Java can hold (an
  intermediate path cut inside a supplementary character, which leaves a
  lone surrogate) appears as Oak's segment writer stores it, with `?` in
  place of the surrogate (`/home/groups/?abc/…`), as in the outcome's
  `users` events and refusals and in Oak's own store. A pinned time takes
  precedence over `--now`, a pinned user over `--user`. Values froe derives
  rather than draws — an authorizable's `jcr:uuid`, an atomic counter's
  total — must equal the entry. Each value must be one froe could have
  generated: a lower-case UUID, a JCR date as Oak writes it (or epoch
  milliseconds for a `LONG` clock reading), a 64-bit integer, a
  21-character node name, a 16-digit hex salt, a 32-digit hex
  `uniqueKey`. The counter seed is taken by kind alone, by the batch's
  first counter draw. A missing, unused or incompatible entry rejects
  the batch during planning, before publication. An empty file or an
  empty `generated` array therefore permits only a batch that generates
  no values. This includes transient values, such as a UUID drawn for a node
  added and removed before the same save. Keep those entries even when the
  head stays unchanged. Omit `--generated` to let froe draw fresh values.
- **Operation fields** fix single values too: `create-user`,
  `create-system-user` and `create-group` take `nodeName`, `created` and
  `createdBy`, and `passwordHash` stores a hash verbatim.

## What is refused

A refused batch is refused whole, before anything is published, naming
the operation, the path and the reason. Besides malformed input (below)
and the preconditions you set yourself (`test`, `--expect-head`,
`--generated`), froe refuses only what Oak itself fails, and the cases the
plan decided to refuse.

### What Oak fails

froe raises the failure Oak would raise for the same calls, named by its
exception or commit-failure code:

- **The session**: a protected item set, supplied or removed
  (`ConstraintViolationException`, *Item is protected* — this covers the
  protected parts of `/jcr:system`: version storage, activities,
  configurations, `jcr:nodeTypes`, `rep:privileges`; rule
  `R-system-protected`), and every node and property below the permission
  store itself, whose definitions are all protected (*Item is protected*,
  *Node … is protected*, *No matching property definition*); a `copy` of a
  node into its own subtree (`java.lang.StackOverflowError`:
  `WorkspaceCopy.copy` recurses without end, at every stack size); a property no definition matches, a single value
  over a multi-valued definition or the reverse, a missing node
  (`ConstraintViolationException`, `PathNotFoundException`,
  `ItemExistsException`); a conversion that fails (`ValueFormatException`);
  a lock on a node that is not lockable or already locked, an unlock of a
  node that is not locked, a `checkout` or `restore` — explicit, a
  `checkpoint`'s second call, or automatic versioning's own — of a node
  locked, itself or by a deep lock on a lockable ancestor, without a token
  this batch's session holds (`LockException`, *Node at … is locked*;
  `checkin`, labels and `remove-version` ignore locks, as Oak's do); a
  stored binary whose content Oak
  cannot read when it converts or measures it (`IllegalArgumentException`),
  or extracts it for a synchronous `lucene` definition (the segment
  store's own read failure; `R-store`).
- **Commit hooks**: `TypeEditor` (`CommitFailedException` type
  `Constraint`, including every value constraint, and code 1 for a node it
  validates in full that has no primary type), `NameValidator` (type
  `Name`), referential integrity (`OakIntegrity0001`), a duplicate unique
  key (`OakConstraint0030`), `rep:MergeConflict` (`ConflictValidator`,
  `OakState0001`; `R-merge-conflict`), a change to the permission store
  the session lets through — removing it, or changing its own type or
  mixins (`OakConstraint0041`; `R-permission-store`).
- **The index stage** (`IndexUpdate`), named by Oak's exception: a
  multi-valued `reindex`, a `corrupt` that is not a date, an `async`
  naming no single lane, a duplicate key found by a rebuild, a property
  definition without `propertyNames`, a `valuePattern` Java cannot
  compile, a hybrid definition whose own state has no `indexRules` (Oak
  rewrites it on a read-only builder: `ReadyOnlyBuilderException`, Oak's
  spelling), whose storage lacks
  `head` or `entry`, or whose unique value another node already holds, and
  a Lucene setting Oak cannot convert.
- **Registration**: `NS-1`…`NS-5`, `NT-33`…`NT-35`, `PRIV-1`,
  `PRIV-41`…`PRIV-53`, or the exception `NamespaceRegistry`,
  `NodeTypeManager`, `CndImporter` or `PrivilegeManager` throws —
  including content still using a type being unregistered; and the
  exceptions the hooks throw over a stored registry: a namespace mapped to
  the empty URI, whose `rep:nsdata` entry has no name
  (`IllegalArgumentException`), privilege bits Oak cannot read as longs
  (`NumberFormatException`, or `IllegalArgumentException` for a single
  negative value), a stored circular aggregation (`StackOverflowError`).
- **Versioning**: with `--no-auto-version`, an edit a checked-in node
  forbids (`VersionException`, `OakVersion0001`, `OakVersion0000`); a
  changed version property (`OakConstraint0100`); an ABORT item in a
  check-in's frozen scope (`OakVersion0003`); a chained restore of a
  versioned child whose history holds no version created by the restored
  version's time (`OakVersion0004`); a version operation on a
  node that is not versionable (`UnsupportedRepositoryOperationException`);
  a label that exists or a version that does not (`VersionException`,
  `LabelExistsVersionException`, `ItemExistsException`); a label on the
  root version (`OakVersion0002`), removing the root version
  (`OakVersion0007`) or a version still referenced (`OakIntegrity0001`);
  over damaged version storage, the runtime exception Oak's version code
  throws (`NullPointerException`, `IllegalArgumentException` *Not
  referenceable*, `IllegalStateException`, `NumberFormatException`, …). A
  check-in whose version name already exists in the history reuses that
  version node, as Oak's `createVersion` does.
- **Access control**: a call Oak's manager throws on
  (`AccessControlException` and the API's other exceptions; `R-ac-api`) —
  a missing node, a target that is itself access-control content, an
  empty, unknown or abstract privilege, an empty principal, a restriction
  Oak does not support, no policy to remove, an entry the policy does not
  hold; a `rep:policy` without the mixin or an unregistered mixin
  (`R-ac-not-controllable`); a principal-based edit for a principal that is
  not a system user below `/home/users/system/sling` (`R-ac-principal`);
  the validators' codes `OakAccessControl0001`–`0013`, `0030`–`0039` and
  `OakConstraint0021` (`R-ac-validator`); a missing permission root of
  workspace `default`, on which `PermissionHook` fails (`R-ac-workspace`).
- **Users and groups**: a call Oak's user manager throws on, with its
  exception (`AuthorizableExistsException`, `ConstraintViolationException`,
  `RepositoryException`, …; `R-um-api`) — an existing ID or principal, the
  reserved `everyone` principal for a user, a path outside the authorizable
  root or a system user outside `system`, a missing or wrong kind of
  authorizable, a system user's password, disabling or removing `admin`, a
  property with no matching or a protected definition, an intermediate
  path with an empty element or one that climbs above the root, an
  identifier path whose identifier is not a UUID; an ID or principal
  created twice in one batch (`OakConstraint0030`; `R-um-duplicate`); the
  validators' codes `OakConstraint0020`–`0029`, `0032`–`0034`,
  `0061`–`0069` and `0070`–`0075` (`R-user-validator`).

### What froe refuses by decision

Plan 0012 ([scope](plans/0012-complete-content-edits/SCOPE.md)) decided to
refuse these, because Oak's own result would depend on stack
depth, because Oak itself cannot write the target, or because reproducing it would mean
reproducing a JVM limit of the consumer's.

Where Oak's result depends only on how its threads are scheduled, froe
does not refuse: it writes one outcome a real Oak run produces, the same
every time, and names the interleaving. Two places have such a race:

* **The copy-on-write copier** (Lucene files with `--data-store`, and the
  `dirListing` order): the copier thread reaches each file Lucene writes
  and deletes before the commit only after Lucene deleted it, so none of
  them is uploaded — no record, no tracker line, no name in the buffered
  directory's set.
* **The concurrent merge thread** (a near-real-time reader's merges for a
  suggester update, and a merge the policy finds after a flush the RAM
  buffer forces mid-session): the merge thread runs ahead — each merge it
  is handed, and every merge its completion finds, commits before Oak's
  thread takes its next step. This is what Lucene's `SerialMergeScheduler`
  writes.

Each is checked against the pinned image forced into that interleaving
(`tests/fixtures/lucene-incremental/copier`, `ram/ahead`, `race`,
`suggest/sugout`); an interop comparison against a Sling that ran
another accepts froe's output wherever it equals one Oak can produce.
The refused cases:

| Rule | Refused | Why |
|---|---|---|
| `R-type-constraint` | A regular expression in a value constraint deep enough to pass froe's bounds | Java's outcome depends on its thread stack |
| `R-external-blob-store` | New binary content — a Lucene index file of any size included — in a store that uses an external blob store, without `--data-store`, or into S3 or Azure; reading an external binary's content or length (a conversion, a `BINARY` range constraint on an id without `#length`, an analyzer resource or a binary a synchronous `lucene` definition extracts) without `--data-store` | Oak cannot write S3 or Azure without the service; a `FileDataStore` must be named |
| `R-privilege-depth` | A stored privilege aggregation deeper than 1024 levels | Java's outcome depends on its thread stack |
| `R-java-stack-depth` | A Lucene `function` nested past 1000 levels | Java's outcome depends on the consumer JVM's thread stack |
| `R-tika-undecidable` | A binary under a synchronous `lucene` definition whose parse in the image would hit a limit of the consumer JVM rather than an answer of the content: stack depth, heap, wall clock (Oak's 60 s extraction timeout), a PDFBox hang, a state left by an earlier parse in the same JVM (`IptcAnpaParser`'s static format), or the deployment's filesystem; the refusal names which | Oak's text, or its `TextExtractionError`, depends on that JVM, not on the binary |
| `R-tika-config` | A synchronous `lucene` definition with its own `tika/config.xml` | Its parser and detector classes resolve against the consumer deployment's OSGi wiring |
| `R-analysis-undecidable` | An analyzer whose answer in the image depends on the consumer JVM or deployment: an n-gram tokenizer buffer whose allocation depends on the heap, a mapping file looked up on the deployment's file system, a regular expression or Hunspell affix condition past the depth Java's thread stack reaches, a class whose failing static initialiser answers by the JVM's history; the refusal names which. Nothing the port lacks is refused under it: Oak's own exceptions are reproduced | Oak's tokens, or its exception, depend on that JVM or deployment, not on the definition and the content |
| `R-hyphenation-xml` | A hyphenation grammar whose XML reaches what varies (an external entity on the deployment's file system, a `jar:` URL's jar file copied into a temporary file there, the network, a URL protocol the running framework's bundles serve, the bundled DTD's URL with the framework's random UUID, a recycled thread-local buffer, a directory order the file system decides, an entry of a jar archive the deployment ships — its JDK's `jmods` and `lib` archives and its OSGi bundles); the refusal names which. Nothing the port lacks is refused under it: `x-JISAutoDetect` reads are followed until they settle, and what only the image's own DTD text or partly carried files could hold is proven impossible | The deployment's file system, network, framework state and installed classes and files, not the definition or the content, decide Oak's answer |
| `R-lucene-ram-flush` | A commit to a synchronous `lucene` definition whose writer session fills Lucene's 16 MiB RAM buffer (or the deletes' share of it) after one call with compressed object references and after another without | `RamUsageEstimator` sizes the deletes, norms and doc values Lucene counts by the consumer JVM's object reference size — 4 bytes with compressed oops, 8 with a heap past 32 GiB or `-XX:-UseCompressedOops` — which froe cannot see. Where both sizes flush (or apply the deletes) at the same calls, froe writes the segments Oak writes |
| `R-lucene-active-deletion` | With `--data-store`, a commit writing Lucene files while a Lucene `:data` file (of the directory written, or of any index path Oak's index path service lists) is marked `unsafeForActiveDeletion`, or while that service cannot list the index paths (the node-type index unusable) | The marking shows the deployment's deleted-blob collector was flagged through its MBean; whether the running JVM still holds that flag, which makes Oak mark every file it writes, is not in the store |
| `R-merge-mitigated` | A commit to a synchronous `lucene` definition whose `mergePolicy` is `mitigated` (`CommitMitigatingTieredMergePolicy`) that leaves fewer than 20 segments and for which the policy's selection finds a merge; with 20 segments or more, or no merge to find, froe writes what Oak writes | Below 20 segments the policy runs or skips that merge by the documents and megabytes per second it measures on the consumer JVM's wall clock (the pinned image merged or not for one script depending only on how long each commit took) |

## Malformed input

Parsing rejects a batch (or a `--generated` file) at the first invalid
line, naming the line and the field (for example
`line 4: value.values[2]: must be a string`), before the repository is
read:

- malformed JSON, invalid UTF-8, lone surrogates, an edit or standalone generated
  entry over 64 MiB, or nesting over 256 levels;
- unknown fields and duplicate keys — a misspelled field must not silently
  drop a constraint;
- paths that are not absolute and normalized, and names that are empty,
  `.`/`..`, hidden (`:`-prefixed, Oak's own bookkeeping), carry a
  same-name-sibling index, or contain `/`, `|`, `*` or a control character;
- values whose JSON shape or text does not fit their type.

## If something goes wrong

Everything is written into new archives before the head moves. A refusal,
an error or a crash before the head moves leaves the store as it was plus
unreferenced archives, which the next `froe compact` removes, and with
`--data-store` possibly unreferenced records; rerun the batch. A crash
after the head moved leaves the new head published; `froe journal` and
`froe get --revision` show both revisions.
