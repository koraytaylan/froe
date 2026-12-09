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
| `--output json` | Print the outcome as one JSON object: the heads, the changes, each maintained index's added and removed entries, the lanes, the binaries, and every generated value. |
| `--user ID` | The session user Oak would write for `jcr:createdBy`, `jcr:lastModifiedBy` and `jcr:lockOwner`. Default `admin`. |
| `--now DATE` | The instant every autocreated date gets, as a JCR date (`2024-01-31T12:00:00.000+01:00`); its zone becomes the default zone. Default: the host clock, read once per plan. |
| `--time-zone ZONE` | The zone autocreated dates are written in: `UTC`, `Z` or `±hh:mm`. Default `UTC`, or the zone of `--now`. |
| `--data-store DIR` | The `FileDataStore` root (its `path`) new binaries of at least 16 512 bytes go to — see [Binaries in a data store](#binaries-in-a-data-store). |
| `--data-store-min-record-length N` | With `--data-store`: content up to `N` bytes gets an in-memory `0x…` id instead of a record (the data store's `minRecordLength`). Default `4096`. |
| `--data-store-length-in-id true\|false` | With `--data-store`: whether ids end in `#<length>` (`encodeLengthInId`); must agree with the ids the store already holds. Default `true`. |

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
- access-control content (policies, ACLs,
  ACEs) — including a moved, copied or removed subtree that merely contains
  it — authorizables, users, groups and tokens, and external identity
  properties;
- versionable nodes changed, moved, copied or removed, version properties,
  and edits under a checked-in node;
- a commit Oak's index stage fails, named by Oak's exception
  (`IndexUpdate` rule): a multi-valued `reindex`, a `corrupt` that is not a
  date, an `async` naming no single lane, a duplicate key found by a
  rebuild, a property definition without `propertyNames`, a `valuePattern`
  Java cannot compile, and a hybrid definition without `indexRules`, whose
  owner arrives with the batch, whose storage lacks `head` or `entry`, or
  whose unique value another node already holds;
- a synchronous Lucene definition `froe index reindex` does not reproduce,
  or whose binaries carry a `jcr:mimeType` (`R-sync-lucene`); a hybrid
  definition with a relative `sync` property (`R-hybrid-aggregate`) or a
  rule construct `froe index reindex` does not read (`R-hybrid-definition`);
- `rep:MergeConflict`;
- a node type check `TypeEditor` would fail, a name `NameValidator` would
  reject, a removal of a node that is still referenced, and a duplicate
  unique key;
- what Oak's session refuses: a protected item set, supplied or removed, a
  property no definition matches, a single value over a multi-valued one,
  a failing conversion, a lock on a node that is not lockable or already
  locked, an unlock of a node that is not locked (`Session` rule);
- conversions Oak leaves unspecified (`DOUBLE` to `DECIMAL`, a `DECIMAL`
  whose long value overflows, binary content froe does not hold), value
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

Each registration is its own commit, as Oak's registry calls are: the
registrations come first in a batch, each sees the ones before it, and the
content operations after them see what they registered. Oak's failures are
reported by their codes (`NS-1`…`NS-5`, `NT-33`…`NT-35`, `PRIV-1`,
`PRIV-41`…`PRIV-53`) or by the exception the API throws
(`NamespaceRegistry`, `NodeTypeManager`, `CndImporter`, `PrivilegeManager`).
A CND's namespace declaration Oak refuses is skipped, as `CndImporter`
skips it.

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
