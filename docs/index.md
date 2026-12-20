# Oak indexes in froe

Everything here is **read-only**. `froe index` opens a store exactly as
`froe summary` does: no repository lock is taken, no manifest is written, and
no file is created — except the one `definitions --output` names, which is
created outside the store or refused. All three subcommands are therefore
safe against a running Oak instance, under the never-modify-in-place file
protocol the rest of froe's read path relies on.

## 1. The three things an index is

**A definition.** An `oak:QueryIndexDefinition` node under `/oak:index`, or
under any content node — Oak allows nested definitions, and froe lists them.
The definition's `type` — `property`, `reference`, `counter`, `lucene`,
`elasticsearch`, `disabled`, `ordered` — decides everything else about it.

**A lane.** A definition with an `async` property is maintained by a
background indexer rather than inside the commit that changes content. The
lane's state lives on `/:async`: `<lane>` is the checkpoint the next run
resumes from, `<lane>-LastIndexedTo` a date, `<lane>-lease` a lease held only
while a run is in progress, `<lane>-temp` a list of checkpoints the indexer
intends to release. A definition without `async` is synchronous and always
corresponds to the head.

**Storage.** Hidden children of the definition node. The property family
writes `:index` (and the reference index also `:references` and
`:weakreferences`); the counter writes `:index`; Lucene writes `:data` and,
with a suggester, `:suggest-data`. Oak also keeps `:status` and
`:index-definition` beside them, which are bookkeeping rather than data.

`docs/analysis/index-definitions.md`, `index-property-storage.md` and
`index-lucene-storage.md` specify all three against the Java, and are the
ground truth froe is written from.

## 2. `froe index list`

```console
$ froe index list /path/to/segmentstore
/oak:index/uuid
  type              property
  reindex           false (count 1)
  estimated entries 1,500
  counters          4
/oak:index/lucene
  type              lucene
  lane              async
  lane checkpoint   95521dd3-c005-4b45-a901-0754c7315904
  indexed up to     2026-09-14T06:24:27.689Z
  reindex           false (count 1)
  size              1.8 MiB (1916418)
  lucene files      9
```

`--index PATH` narrows the listing and is repeatable. A path naming no
definition in the store is refused by name, for all three subcommands: a run
that silently listed nothing would read as an index that exists and is empty.

Fields worth knowing:

* **estimated entries** is what the type's own information provider computes,
  which is not a count. For a property index it is Oak's own estimate. For
  Lucene it is the **document count**: the sum over the index's segments of
  documents minus deletions, read out of the commit file's table of
  contents, which is how Oak's own count over a directory computes it.
* **estimated nodes**, shown for a counter definition, is the approximate
  descendant count at the content root. It is a *sampling* estimate, and it
  counts only what Oak's visible-editor wrap passes — no hidden child, so no
  `:index` subtree. It is not comparable with a node count of the store, and
  froe never presents it as one.
* **counters** is how many randomized `:count_<uuid>` approximate counters the
  storage carries. They are not a fault; they are how Oak estimates. They are
  also why comparing two indexes built from identical content needs
  `froe digest --exclude-property-prefix :count_`.
* **lane checkpoint** marked `(dangling)` means `/:async` resumes from a
  checkpoint `/checkpoints` no longer holds. Oak does not fail on this: it
  logs a warning and reindexes from the missing state, which for a Lucene
  index means its writer appends every document again to the retained
  `:data`, doubling the index with no error anywhere.

Warnings go to standard error, never to standard output. A definition froe
cannot model at all is *listed* with the reason rather than ending the run:
one malformed definition must never kill a listing.

`list` lists every definition Oak's indexer maintains. Where Oak's index
path service lists the nested ones — its `nodetype` index declares
`oak:QueryIndexDefinition` — `list` takes its answer. Where it does not
(the default Oak store's case, and Sling's) or cannot (a `nodetype` index
disabled or missing, which the path service refuses outright), `list`
finds them by walking the visible tree as Oak's `IndexUpdate` does — under
every node's `oak:index` child, never inside a hidden node — lists them
after the path service's own, and says so on standard error. The walk
holds one level's pending children per open ancestor, like the reindex's
own walks, and costs a pass over the visible content, so a `list` on a
large default store takes as long as reading it.

`definitions` and `check` refuse it **unnarrowed**, because they reproduce an
Oak printer and an Oak checker, both of which walk that path service: falling
back silently would make froe's output differ from Oak's on precisely the
store where they must agree. A `--index` run of either succeeds, because a
caller who names the paths never consults the path service and its nodetype
precondition is never evaluated — which is how oak-run behaves when it is
given `--index-paths`. The refusal says so.

## 3. `froe index definitions`

```console
$ froe index definitions /path/to/segmentstore --index /oak:index/uuid
{
  "/oak:index/uuid": {
    "jcr:primaryType": "nam:oak:QueryIndexDefinition",
    "propertyNames": ["nam:jcr:uuid"],
    "unique": true,
    "info": "Oak index for UUID lookup (direct lookup of nodes with the mixin 'mix:referenceable').",
    "type": "property",
    "reindex": false,
    "reindexCount": 1
  }
}
```

This is `oak-run index --index-definitions-file` and Oak's own
`IndexDefinitionUpdater` format, to the byte: the same key order, the same
type codes, the same two-space pretty-printing, hidden *properties* such as
`:version` included and hidden *children* excluded. Applying such a file
**replaces the whole definition node**, so the fidelity is the point rather
than a nicety.

`--output FILE` **refuses an existing file** rather than truncating it, and
refuses any path inside the store directory. This is deliberately unlike
`froe digest --output`, which truncates: a digest is a throwaway rendering
taken before and after an operation, while a definitions file is an artifact
an operator keeps and re-imports. The file carries the printer's bytes
exactly and ends at the closing brace, with no trailing newline, because that
is where Oak's printer ends.

## 4. `froe index check`

```console
$ froe index check /path/to/segmentstore
/oak:index/uuid: consistent against the head (2,857 entries, 8,256 nodes)
/oak:index/counter: no applicable check for type counter
/oak:index/lucene: consistent at level 1 (9 blobs, 1.8 MiB)
```

### 4.1 The exit codes

| Code | Meaning |
| --- | --- |
| `0` | Every index with an applicable check ran and was consistent. |
| `3` | At least one index is inconsistent. |
| `4` | None is inconsistent, but at least one index with an applicable check could not be run. |

3 and 4 rather than 1 or 2, because the binary already returns 1 for a
runtime failure and leaves 2 to the argument parser: an inconsistent index
must not look like a store that would not open. oak-run's
`--index-consistency-check` has no such contract; a runbook needs one.

A definition whose *type* has no applicable check — the counter, the
disabled, the Elasticsearch and the unknown — is reported per definition and
**does not reach exit 4**. Every store carries a counter, so if it did, no
unnarrowed run could ever exit 0 and a runbook gating on the command would
never pass.

Exit 4 is for a check that exists and could not be run: a dangling or absent
lane checkpoint, a budget refusal, or a definition the inventory could not
model. It is deliberately not exit 3, because reporting an index as
inconsistent when its lane cannot be resolved would send an operator to
reindex something that may be perfectly correct.

### 4.2 What it checks, per type

**The property family** — `property`, including unique and node-type indexes,
and `reference` — is checked against the state it indexes: the head for a
synchronous definition, the lane's checkpoint for an asynchronous one.
Checking an asynchronous index against the head would report every commit
since its checkpoint as a missing entry, so the checkpoint is not an
optimization but the only state the comparison means anything against.

Two halves:

* The **entry half** walks the stored index and asks whether each entry
  agrees with the content it names. A *stale* entry names a node that does
  not exist; a *mismatched* entry names a node that does not carry the key
  under any of the definition's property names; a *duplicate* is a unique key
  holding more than one path, which Oak refuses commits on. All three are
  unambiguous damage, and any of them means exit 3.
* The **covered-node half** walks the content the definition covers and asks
  whether an entry names each node. Its findings are reported and are
  **never** part of the verdict. A covered node no entry names may be an
  entry the index lost — or a node Oak never indexed, and froe cannot tell
  which. This is not hypothetical: a pristine Oak 1.90.0 store written by
  Sling has eighteen of them under `/oak:index/nodetype` — the `lucene`
  definition's `indexRules` subtree and the `rep:permissionStore` nodes.

  Oak itself says why. Its editor *does* cover those nodes: the interop
  suite creates a node under each through Oak's own index update and the
  entry appears every time. What those eighteen record is the commit that
  wrote them — one that ran before Oak's index hook was in the chain — and
  nothing will add their entries later, because nothing will change
  `jcr:primaryType` on a node that already has it. A healthy store keeps
  them forever, which is why they are an observation.
  `docs/analysis/index-property-storage.md` §13 invariant 7 has the
  evidence.

**Lucene** gets Oak's **level 1** (`IndexConsistencyChecker.BLOBS_ONLY`): every
binary property under the definition subtree, hidden children included, is
streamed to its end and its length compared with the length it declares. It
proves the index data is readable and complete.

Beside it, froe now reads the index's **table of contents** — `segments_N`,
each segment's `.si`, and the compound file's entries — and reports whether
the directory is a coherent set of Lucene files: every file the segments name
is present and every present file is named, every codec header is valid, and
each segment's deletion count is within its document count. An unregistered
codec name is reported rather than refused, because the files are coherent
and it is Oak that would fail at open.

That is still short of Oak's **level 2**, which is Lucene's own `CheckIndex`
reading the postings, and which needs a JVM. The interop suite gets that
verdict from `CheckIndex` itself.

The Lucene check is deliberately independent of the lane: it reads the
definition subtree at the head and needs no lane state, so a dangling lane
never makes a Lucene definition uncheckable.

**The counter** has no applicable check. Its storage is a sampled hash map
whose contents are a function of a random seed and the order Oak happened to
visit nodes in; there is no state to compare it against that would mean
anything.

### 4.3 What it does not prove

Query-time semantics. A consistent index is one whose stored entries agree
with the content it indexes; whether Oak's query planner would *choose* it,
and what a query through it would return, is a different question this
command does not ask.

### 4.4 The work budget

The check derives a node budget per definition rather than taking one from a
flag, from the counter index's own estimate at each of that definition's
included paths — `/` when the definition has no path filter, and always `/`
for a `reference` definition, whose editor Oak builds with no path filter at
all, so its `includedPaths` bound a budget while the walk covers the store.

The arithmetic is the counter's summed maximum-bound estimate multiplied by
**8**, with a floor of **100,000** nodes. Both numbers are deliberately
generous rather than tight, and the reason is worth stating plainly: nothing
in this repository measures how far the counter's sampling estimate runs from
a true count on a real store, and a factor presented as though it had been
measured would be worse than none. The budget's job is to stop a walk that
has clearly gone wrong — a path filter that matched the whole store when it
was meant to match a branch — not to be a performance budget.

Two cases take the **unbudgeted** form instead of a limit, because the
estimate is not a count at all: the store has no counter index, or has one
with no data node (Oak answers `-1`); and an included path the sampling
counter never recorded (Oak answers a placeholder, `0` or `2000`). A limit
invented for either would refuse a healthy store at a number nothing
justifies.

A budget refusal names the definition, and the remedy is to narrow `--index`
past it.

## 5. `froe index reindex`

Both reindex and import report ownership problems during `--dry-run`
while keeping the plan available for inspection. A preview does not
test lock acquisition or directory sync support. The writer checks the
current metadata under the lock before planning and again before writing.

This command rebuilds the indexes Oak has
flagged, offline, from the state Oak's own editors would have indexed —
without an Oak runtime, and without the hours of blocked startup Oak's own
synchronous reindex costs on a large store.

> **Beta.** The rebuild is proven against Oak's own reindex of the same
> store, and the adversarial review that freezes that evidence has run —
> it is recorded in
> [plan 0007](plans/0007-property-index-reindex/ARCHITECTURE.md) and
> [plan 0010](plans/0010-lucene-offline-reindex/ARCHITECTURE.md), with the
> known gaps it could not close. `v0.12.0` is the first release to ship
> this command, and that review is its own, so the label stays for one
> release. Take a backup first, and compare with `froe index check`
> afterwards.

```
froe index reindex REPOSITORY [--index PATH]… [--dry-run] [--yes]
                   [--work-directory DIRECTORY] [--from-head]
                   [--binary-text oak|marker|skip]
                   [--pre-extracted-text-directory DIRECTORY]
                   [--sort-budget-mebibytes N]
                   [--data-store DIR [--data-store-min-record-length BYTES]
                                     [--data-store-length-in-id BOOL]]
```

The repository must be offline: no Oak instance may be running against it.
The run takes the repository lock from planning through publication and
moves the head exactly once, appending one journal line.

### 5.1 What it rebuilds, and from what

| `type` | What is written | Indexed from |
| --- | --- | --- |
| `property` | `:index/<key>/<path…>` with `match = true` — Oak's `ContentMirrorStoreStrategy` | the head, or the definition's lane checkpoint |
| `property` with a strict `BOOLEAN` `unique = true` | `:index/<key>` with `entry` holding the absolute path — `UniqueEntryStoreStrategy` | the same |
| `reference` | `:references` and `:weakreferences`, keyed by the referenced identifier unencoded | the same |
| `counter` | `:index`, one node per counted path carrying `:cnt` | the same |
| `lucene` | `:data`, one Lucene 4.7.2 compound segment and the commit over it | **the definition's lane checkpoint**, always — §5.9 |

A definition with no `async` property is rebuilt from the head. One that
names a lane is rebuilt from **that lane's checkpoint**, not the head:
an asynchronous index is exactly as current as its lane, and indexing the
head would move it forward silently, past entries Oak's own lane has not
reached.

**A nested definition** — one under a content node's `oak:index`, such as
`/content/site/oak:index/search` — is rebuilt as Oak's own cycle rebuilds
it. Oak creates its editors at the **owner**, the node holding that
`oak:index`, and every editor's root path is `/`
([`write-index-lifecycle.md` §4.1](analysis/write-index-lifecycle.md)).
So froe walks the owner's subtree of the same state (the head or the
lane's checkpoint), evaluates `includedPaths` and `excludedPaths` on
owner-relative paths, writes owner-relative paths — `:index/<key>/a` and
`entry = ["/a"]` for `/content/site/a`, a Lucene document's `:path`,
`:ancestors` and `:depth` — counts from the owner, and resolves node types
and the disabler's `supersedes` against the whole repository, as Oak does.
The lane bookkeeping is the same as for a root definition — `:status`,
`reindexCount`, `:index-definition`, and nothing on `/:async`, whose state
is keyed by lane rather than by index path — and the rebuilt definition is
written at its own path and nowhere else. The interop suite's
`lucene_reindex` phase holds a nested Lucene rebuild against Oak's own.

An unnamed run finds the flagged definitions the way Oak's cycle does.
`IndexUpdate` never asks the index path service: it consults the
`oak:index` child of every visible node its diff enters, so a nested
definition flagged `reindex = true` is rebuilt whatever the `nodetype`
index declares. froe walks the head's visible tree the same way — every
`oak:index` child, hidden nodes never entered, one level's pending children
held per open ancestor — and selects what it finds flagged; the walk is one
pass over the visible content, and a run that names its definitions with
`--index` never makes it. The `lucene_reindex` interop phase holds an
unnamed run against Oak's own lane on Sling's store, whose path service
lists no nested definition.

Everything else is refused by name rather than approximated —
`elasticsearch`, `disabled`, `ordered`, an unknown type, a definition
carrying a composite mount's index data, a path filter Oak cannot construct,
a definition node whose parent is not named `oak:index` (Oak consults
definitions nowhere else), a nested definition on a lane whose checkpoint
does not hold its owner (Oak's lane would enter the owner as an addition
with the retained index, so there is no rebuilt state to match), a node
that is not an `oak:QueryIndexDefinition`, a lane mid-run at
`/:async/async-reindex`, and a multi-valued `reindexCount`. A `valuePattern`, Lucene `valueRegex` or
`isRegexp` property name is evaluated with Java's `java.util.regex`
semantics; a definition holding one Java cannot compile is refused, naming
the `PatternSyntaxException`, whether or not any value would reach it —
Oak compiles each while it builds the definition's editor, unguarded, so
its own cycle cannot reindex that definition either. A Lucene definition
with a setting Oak cannot convert while it builds the definition — text
where a number belongs, an `int` setting past `int`, a multi-valued setting,
an unknown `compatVersion` — is refused naming Oak's exception, and whether
Oak's own cycle would skip it (an `IllegalStateException`, which leaves its
`reindex` flag set) or fail on it
([`lucene-oak-documents.md` §1.3](analysis/lucene-oak-documents.md)).
A content edit treats such a synchronous or hybrid definition as Oak's
commit does: a multi-valued setting skips the definition for the commit,
any other conversion failure refuses the commit naming the exception.
A definition you
name with `--index` is always answered: rebuilt, or refused with the reason. Without `--index`, every
definition flagged `reindex = true` is considered, exactly as Oak's own
cycle considers them.

### 5.2 `--from-head`

Consulted only when a definition's lane checkpoint is dangling, or its lane
is absent from `/:async`. A definition whose lane resolves ignores it.

For a mirror or unique index it is the explicit choice to index the head
instead. That is safe: the lane's own replay re-inserts the same entries,
leaving `match` and `entry` unchanged, and only the randomized `:count_*`
estimates drift.

For a **counter** and for a **Lucene** definition it authorizes a
**reset**: the hidden children are removed, nothing is built, every visible
property but `reindex` is left alone, and Oak's own next cycle rebuilds
from scratch. See §5.9.

### 5.3 The work directory

The sort spills to disk so a rebuild's memory does not grow with the number
of indexed nodes. `--work-directory` says where; the default is the system
temporary directory, **which on many Linux systems is a tmpfs held in
memory** — name a directory on disk for a large store.

The run creates one subdirectory there, named from the store's path and
locked for the run's duration, so runs against different stores never
collide and a live run is never mistaken for residue. It is removed on
return, whatever the outcome.

A froe-named subdirectory left behind by a run that was killed is
**refused** in a directory you named — it is your directory, and froe does
not delete what it did not create in it — and only **warned about** under
the default. The remedy either way: remove the subdirectory and rerun.

`--sort-budget-mebibytes` raises how much stays resident before spilling.
Higher is faster and uses more memory.

**The figure the plan prints is a proxy, and for a Lucene definition it is
a proxy resting on two other proxies.** A property index spills entries
froe can count and size exactly, so its figure is the entry bytes plus the
fan-in times the budget — a reduction pass writes merged runs before
unlinking the inputs it merged, so that much more is on disk transiently.

A Lucene definition has no such count. What the counting walk can produce
without analyzing anything is two byte totals: the bytes of values the
rules mark **stored**, and the bytes of values they mark **indexed**. The
figure is their sum times three, plus the same fan-in term:

* once for the spilled postings, doc values and norms, which coexist with
  the segment until `finish` drains them;
* once for the assembled segment;
* once for the compound copy, which holds the segment's files a second
  time while it is written.

Nothing in this repository measures bytes per token or bytes per posting,
and both are workload statistics rather than format facts — a stated
figure would be worse than a named proxy. The multiplier is the structural
count above and not a measurement, and the plan line says so.

### 5.4 What the plan prints, and what the summary reports

`--dry-run` plans read-only, takes no lock and writes nothing. Otherwise the
plan is printed under the lock, before the confirmation, so what you approve
is what will run:

```
reindex plan for /var/aem/segmentstore
  rebuild /oak:index/uuid from the head: 51,204 entries, 2.1 MiB to sort
  rebuild /oak:index/lucene-fulltext from lane async's checkpoint c-91f3: 4 indexing rules, 812,406 documents, 96.4 MiB stored and 1.1 GiB indexed, binary text the extraction-error marker under /var/aem/pre-extracted
  nothing to do for /oak:index/counter: it has no hidden child to remove
  warning: /oak:index/old-lucene cannot be rebuilt natively: it is hybrid — `async` lists `sync` beside its lane — and Oak keeps a synchronous :property-index for it that froe does not build
  work directory /var/tmp (3.6 GiB as a proxy for one definition's spill)
  the index records this run replaces stay live through every checkpoint that references them, and are reclaimed only by a later `froe compact`
```

The work-directory figure is **a proxy and says so**. For a property index
it is the entry bytes plus the fan-in times the budget; for a Lucene
definition it rests on the two byte totals above — §5.3 records the basis
for both. It is not an upper bound, and it is not measured.

A run without `--yes` reads its confirmation from standard input, including
a pipe. If no answer is available it cancels, naming the flag. The summary
afterwards is built from what happened, not from the plan:

```
  /oak:index/uuid: 51,204 entries, 51,204 distinct keys, 68,391 index nodes
  /oak:index/lucene-fulltext: 812,406 documents, 913,022 nodes visited, 1.4 GiB in 5 index files
reindexed 2 indexes; head 8f3c….0000002a -> 2b91….0000010c
2 checkpoints present: …, …. Reindex did not check which checkpoints retain replaced index records.
```

### 5.5 What a run refuses, after it has started

Refusals land during the apply rather than the plan when they cannot
be known until the entries are read or the segment is written:

A **duplicate unique key** — two distinct nodes carrying the same value for
a definition with `unique = true`. Oak's own commit refuses to create the
second, so a store holding both is one Oak could not have produced, and froe
will not write an index asserting otherwise. The refusal names the key and
the paths, and lands before anything is published.

An **entry budget** exhaustion from the publication tail, which verifies the
subtree it just built against the content it indexes under a budget of the
collected entry count plus one. Reaching it means the written index holds
more entries than the walk produced, which is a bug rather than a data
condition; the head does not move, and the run should be reported.

With `--data-store`, a Lucene rebuild writes no record for a **file
Lucene wrote and deleted** before its commit — a compound segment's
per-format files. Oak's async indexer writes through
`CopyOnWriteDirectory`, which uploads each closed file on a copier thread
and skips it only when Lucene deleted it first, so whether such a record
and its tracker line exist is thread scheduling; froe writes the schedule
in which the copier reaches each such file after Lucene deleted it, one
Oak's own `IndexCopier` produces (`tests/fixtures/lucene-incremental/copier`).

### 5.6 Lucene definitions

A `lucene` definition is rebuilt natively — froe makes the documents from
the definition's own rules, analyzes them with Oak's own chain, writes one
compound segment and copies it into `:data`. No oak-run, no JVM.

"The definition's own rules" includes the two shapes AEM's own definitions
are written in, and both reach a node's document from **outside** the node:
a **relative** property definition such as `jcr:content/jcr:title`, whose
value lives on a child and whose fields carry the relative path as their
name; and an **aggregate**, whose matched nodes contribute their text to
the aggregating node's `:fulltext` — and to `fullnode:<path>` beside it for
a `relativeNode` include. The aggregate a node takes is the one declared
for **its own** type (the primary type or mixin its rule was found under),
not the rule's: an `aggregates/nt:base` aggregates nothing for an
`nt:unstructured` node an inherited `nt:base` rule covers. Every child of
`aggregates/<type>` with a `STRING` `path` is an include, and an include's
`primaryType` matches a mixin too. An aggregated node whose own **node type**
declares an aggregate is followed in turn, at most five levels deep
whatever `reaggregateLimit` says — Oak 1.90.0 never compares a stored
limit — and the type is looked up in the definition's own `aggregates`
list, so an aggregate declared for a type no indexing rule covers is still
entered. What `excludeFromAggregation` leaves out is
decided by the **rule covering that node**, which is a different question
and a different lookup.

**In a store with a data store, `--data-store` names it.** With a blob
store bound, Oak's async indexer writes every Lucene index file through
`BlobStoreBlobFactory` into that store, at every size
([`index-lucene-storage.md`](analysis/index-lucene-storage.md) §4), and so
does froe with `--data-store DIR` — the same flag, settings and checks as
`froe apply --data-store`: content up to
`--data-store-min-record-length` (4096 by default) becomes an in-memory
`0x` id, longer content a record in the `FileDataStore` layout, fsynced
before the head moves, and each record's id is appended to the blob-id
tracker beside the segment store, in the order Oak uploads them — each
definition's files as Lucene closes them, the definitions of one cycle in
its reindex map's order. `--binary-text oak` reads the content's own
external binaries from that store too.

**`--binary-text` is required for every Lucene definition**, whether it
indexes a binary or not:

```console
$ froe index reindex /var/aem/segmentstore --binary-text oak
$ froe index reindex /var/aem/segmentstore --binary-text marker \
    --pre-extracted-text-directory /var/aem/pre-extracted
```

What each choice reproduces:

* `oak` extracts the text as Oak 1.90.0 does in the pinned image: its
  Tika parsers, `maxExtractLength`, the extracted-text cache (keyed by the
  blob's content identity, so an inline segment blob is parsed every
  time), the `Content-Type` and charset a property's earlier values leave
  for its later ones, and `TextExtractionError` wherever Oak's extraction
  threw. A parse whose outcome in the image depends on the JVM rather than
  the binary — its stack, heap, the 60 s extraction timeout, a PDFBox
  hang, an earlier parse's static state — is refused by name
  (`R-tika-undecidable`), as is a definition with its own
  `tika/config.xml` (`R-tika-config`). Oak's 60 s timeout is assumed not reached: froe
  cannot tell how long the image's parse of a binary would take.
* `skip` and `marker` extract nothing. Oak indexes **nothing** for a type
  Tika does not support, which `skip` reproduces; where Tika threw it
  indexes the marker `TextExtractionError`, which `marker` reproduces.
  Neither reproduces a *successful* extraction.
* `--pre-extracted-text-directory` is consulted first, as Oak's
  `ExtractedTextCache` consults it: text in Oak's own pre-extracted store
  is text Oak extracted. A missing entry uses the selected `--binary-text`
  policy. A read error, invalid UTF-8, or an unexpected file type in the
  store stops the rebuild before the head moves (`R-pre-extracted-text`).
  The error names the binary property, blob identity and failing store path.
  The dry run estimates the rebuild without reading individual text records.
  An **inline** segment blob is never in the store. The
  store is keyed by a blob's content identity, which an inlined value has
  none of.
* A binary on a node with **no `jcr:mimeType`** is never indexed whatever
  you choose, because Oak's own extraction stops there first.

**The codec is not a refusal.** An explicit `codec` property is taken as
Oak takes it, and without one a definition is `oakCodec` only when it is
fulltext-enabled — a rule with a node aggregate, or with a property
definition that is indexed and either `analyzed` or `nodeScopeIndex`;
anything else is Lucene's `Lucene46`. `oakCodec`, `Lucene46` and Oak's
`compressingCodec` are written as Lucene writes them; `Lucene40` to
`Lucene45`, which Lucene 4.7.2 keeps for reading, fail the run once a
document reaches the writer, as Lucene's own writer throws; and a name
nothing registers is refused naming `Codec.forName`'s
`IllegalArgumentException`, as Oak fails to build the definition.

**What is refused, by name, before anything is written:**

* any Lucene definition in a store whose archives reference external
  binaries when no `--data-store` names its blob store
  (`R-external-blob-store`): there Oak's Lucene provider writes every
  index file into that blob store, and froe does not write them into
  segments instead;
* with `--data-store`, a store whose node-type index Oak's index path
  service cannot read, or a Lucene `:data` file marked
  `unsafeForActiveDeletion` (`R-lucene-active-deletion`): the async
  indexer marks every file it writes while the deployment's deleted-blob
  collector is flagged, a flag held in the JVM and not in the store;
* `similarityTags`, `useInSimilarity`, `dynamicBoost`, `function` — each
  writes a field this version does not produce;
* `compatVersion 1`, which names its analyzed fields without the `full:`
  prefix, and a definition with no `indexRules` at all, which Oak reads the
  same way;
* `maxFieldLength = 0`, which in Lucene 4.7.2 leaves every analyzed field
  silently empty;
* two rules assigning **different doc-value types to one `:dv` field
  name** — Oak keeps whichever type arrived first and drops the later
  documents, by traversal order; froe refuses at load instead, which is a
  recorded departure;
* an `nt:base` rule carrying a `nullCheckEnabled` property definition,
  which Oak's own rule validation throws on;
* a definition with no `async`, and a **hybrid** one whose `async` lists
  `sync`, or any `sync` or `unique` property definition: Oak keeps a
  synchronous `:property-index` for those that froe does not build;
* a definition **parked on the `async-reindex` lane** — the lane an
  out-of-band reindex moves a definition onto. No ordinary indexing cycle
  maintains it there, and froe does not move it back, so a rebuild would
  leave an index nothing updates; the lane's own next cycle diffs from a
  missing state and *appends* to what is already there. Restore the lane
  the definition belongs on first. A property-family definition parked
  there is still rebuilt, from the head: its replay is idempotent where a
  fulltext one is not;
* an analyzer whose answer depends on the consumer JVM or deployment
  (`R-analysis-undecidable`: heap, stack, the deployment's file system, a
  class's failing initialiser) or a hyphenation grammar whose XML reaches
  what varies or what the parser port does not follow
  (`R-hyphenation-xml`). Token payloads are written as Lucene writes them,
  and a document whose inversion throws an `IllegalArgumentException` (a
  negative position increment, offsets going backwards, a payload
  encoder's `NumberFormatException`) stays in the segment marked deleted,
  with the postings Lucene had already inverted. Every `analyzers` node is
  built as Oak builds it — by `class`, or from tokenizer, char-filter and filter
  factories — and one Oak fails to build, a malformed Hunspell dictionary
  or a factory without `affix` included, fails the run with Oak's
  exception.

A `tika` child's `maxExtractLength` and `mimeTypes` are read as Oak reads
them under `--binary-text oak`; with `skip` or `marker` nothing in it is
read.

One refusal lands at document time rather than at load: **a `DATE`
property value that does not parse**. One such value anywhere in the
indexed subtree refuses the run, naming the path, the property and the
value — which is what Oak does too, its own commit failing there.

**The suggester.** `:suggest-data` is removed and never rebuilt; Oak's own
suggester schedule rebuilds it on the lane's next cycle.

**A killed run leaves more behind than a property reindex does.** Its
froe-named subdirectory under the work directory can hold a *complete
assembled segment*, not only spill files. The next run refuses that residue
in a directory you named and warns about it under the default; the remedy
is the same — remove the subdirectory and rerun. A dead run's segment is
never mistaken for a live one's: each attempt assembles into a fresh
directory.

### 5.7 What a reindex costs

Reindex writes new records. A later `froe compact` can reclaim old records
once nothing references them. A checkpoint can retain replaced records if
its snapshot contains them. For example, a checkpoint created before an
index existed cannot retain that index.

The summary lists checkpoints from the locked snapshot. It does not walk
each checkpoint to establish which index records it references. Keep any
checkpoint still needed for recovery or by an active indexing lane.

### 5.8 The approximate counters, and why froe writes them

A property index carries hidden `:count_*` properties on its `:index` node
and on each key node. They are Oak's **approximate counter**, and they are
what Oak's query planner prices the index with: `getCountSync` answers `-1`
when a node carries none, and an index Oak cannot price loses to a full
traversal.

froe's rebuild writes them, by running Oak's own algorithm
(`ApproximateCounter.adjustCountSync`) with froe's own entropy. The *bytes*
cannot match Oak's — the name is a fresh UUID, the presence is two random
gates and the value depends on the draws, so two Oak reindexes of one tree
disagree on them too — but the behaviour does, which is what the planner
reads.

> **This changed.** froe's first reindex wrote none, on the reasoning that
> their absence is a state Oak reads without complaint. It is — and then Oak
> stops choosing the index. The interop suite's query probe caught it: over
> Oak's own rebuild of the fixture Oak planned
> `property uuid … estimatedCost: 3102.0`, and over froe's rebuild of the
> same entries it planned `traverse allNodes (warning: slow)`. An index that
> is correct and no longer used is the worst outcome a maintenance command
> can have, because nothing reports it.

A consequence worth knowing when you compare two stores: **any** comparison
of two rebuilds must exclude `:count_*`, froe's against froe's as much as
froe's against Oak's. That is what `froe digest --exclude-property-prefix`
is for.

### 5.9 Why a counter and a Lucene definition are reset rather than rebuilt

A definition whose lane cannot be resolved is refused without
`--from-head`, naming the lane and the checkpoint. With it, a counter and a
Lucene definition are **reset**: froe removes the definition's hidden
children, builds nothing, leaves every visible property alone except
`reindex`, which it raises, and Oak's own next cycle rebuilds from scratch.

froe does not rebuild either of them itself, and for the same kind of
reason. Oak's replay after a lost checkpoint doubles every counter on the
lane whether or not froe ran, so a rebuilt counter would be wrong. And its
fulltext editor re-enters reindex mode on a missing before state at the
root, where its index writer's reindex branch **appends** every document to
whatever `:data` still holds — doubling the index. A definition with **no
hidden child** is the case Oak rebuilds from scratch, so removing them is
what makes the next cycle produce a correct index.

The flag is not optional either. `IndexUpdate.shouldReindex` has two
triggers: the `reindex` flag, and a definition *absent from the before
state's* `/oak:index` with no hidden child. A definition your store already
holds is never absent, so without the flag Oak rebuilds nothing — and the
reset would be an index removed with nothing to restore it.

> **This changed twice.** The first version removed the hidden children and
> left the flag alone; the interop suite's counter-reset scenario found
> that Oak then rebuilt nothing. The second refused the counter outright,
> on a measurement — 129 reindex attempts with no commit, for the counter
> or for any other index on the lane — that turned out to be a symptom of
> froe's own defect: the definition froe rewrote carried its properties in
> an order Oak's own `getProperties` cannot read (`storage-format.md` §4),
> so Oak's conflict merge threw on it and the lane's commit failed every
> cycle. With the writer corrected, Oak rebuilds on the first cycle. Both
> scenarios now run in the interop suite: `property_reindex` for the
> counter and `lucene_reindex` for the Lucene definition, each ending in
> Oak's own from-scratch rebuild, the counter's canonical and the Lucene
> definition's enumerated against a froe rebuild of the same state.

## 6. `froe index dump`

Lucene index data out of the repository and onto the filesystem, in the
layout oak-run's importer reads.

> **Beta.** Byte identity with Oak's own dumper is proven by the interop
> suite, and the review that freezes that evidence is recorded in
> [plan 0008](plans/0008-lucene-index-transport/ARCHITECTURE.md).
> `v0.12.0` is the first release to ship this command, so the label stays
> for one release.

```
froe index dump REPOSITORY --output DIRECTORY [--index PATH]…
```

**Read-only, and testably so.** The dump opens the store exactly as
`froe summary` does — no lock, no manifest write — and writes nothing inside
it. The regression that holds it to that compares a file snapshot of the
store before and after, `repo.lock` included, and a second test runs a dump
while another process holds the lock.

**Which definitions.** Unnarrowed, the dump takes every `lucene`
definition Oak's index path service lists, as oak-run's `--index-dump`
does (`IndexHelper.getIndexPaths` falls back to that service when no
`--index-paths` is given): nested definitions such as
`/content/site/oak:index/search` included when the nodetype index declares
`oak:QueryIndexDefinition`. When it does not — the default store's case,
and Sling's — only `/oak:index`'s children are dumped, as oak-run dumps
them; when it cannot answer, the dump also warns on standard error that the
non-root definitions were not enumerated. This is the one place froe keeps
the path service's set where `froe index list` walks: the dump reproduces
oak-run's, and `list` shows the nested definitions to name.
`--index` takes a definition's **full path**, nested or not, and resolves
it directly without consulting the path service, as oak-run's
`--index-paths` does. A nested definition's folder is named the way
oak-run names it — the last three path elements with `oak:index` dropped,
so `/content/site/oak:index/search` gives `site_search` — and its
`index-details.txt` carries the full path.

### 6.1 What it writes

```
<output>/index-dumps/
├── index-definitions.json      every dumped definition, in the out-of-band variant
├── indexer-info.properties     the checkpoint the data was taken at
└── <base name>/                one per definition; `/oak:index/lucene` gives `lucene`
    ├── index-details.txt       the JCR path and the directory-name mapping
    ├── data/                   `:data`
    └── suggest-data/           `:suggest-data`, when there is one
```

`<output>/index-dumps` is the directory to hand to
`froe index import --input` or to oak-run's `--index-import-dir`: both scan
its direct children for `index-details.txt`.

A mount-decorated `:data` — a composite store's other mount — is **reported
and skipped**, never copied into a directory claiming to be this mount's.

### 6.2 The one-checkpoint rule

`indexer-info.properties` names **one** checkpoint for the whole directory,
while whether an index can be imported is a question about each definition
separately. So froe writes the file only when every dumped definition is
asynchronous, on the same lane, and that lane's checkpoint resolves in the
store.

Otherwise the files are still written — they are a backup, and worth having
— but the properties file is not, and the dump says which of four reasons
applied: the selection spans several lanes, a definition is synchronous, the
lane's checkpoint is dangling, or the lane has no state on `/:async`. Such a
directory cannot be imported by oak-run either; oak-run warns the same way
when the checkpoint is `head`.

**The remedy is to dump one lane at a time with `--index`.** A definition
you name that is not a `lucene` definition, or names nothing at all, is
refused by name rather than quietly producing an empty dump.

### 6.3 An interrupted dump

An existing dump is **never** written over, and a partially populated
`index-dumps` is refused just as a complete one is: completing an
interrupted dump would leave a directory that is part one dump and part
another, which looks importable and is not.

Each file is streamed to a froe-named temporary and renamed into place, so
a file under its real name was written whole. A returned error removes its
temporary; abrupt death leaves it. Either way the remedy is the same —
**delete the output directory and rerun**.

## 7. `froe index import`

Lucene index data built out of band, installed back into a **stopped**
store.

> **Beta.** The round trip and the guards are covered by froe's own tests,
> the comparison against Oak's own importer is proven by the interop
> suite, and the review that freezes that evidence is recorded in
> [plan 0008](plans/0008-lucene-index-transport/ARCHITECTURE.md) with its
> known gaps. `v0.12.0` is the first release to ship this command, so the
> label stays for one release.

```
froe index import REPOSITORY --input DIRECTORY [--index PATH]… [--dry-run] [--yes]
                  [--data-store DIR [--data-store-min-record-length BYTES]
                                    [--data-store-length-in-id BOOL]]
```

`--input` is a `<…>/index-dumps` directory: the one `froe index dump`
wrote, or the one an oak-run out-of-band build produced.

In a store with a data store, `--data-store` names it, as for
`froe apply` and `froe index reindex`: Oak's importer writes every
file through `BlobStoreBlobFactory` into the deployment's blob store, and
so does froe — an in-memory `0x` id up to the minimum record length, a
record above it, each record's id appended to the blob-id tracker in the
order `IndexImporter` writes them: lanes in its `HashMap`'s order, then
each lane's index directories, their directories and their files in the
order the platform lists them. A store whose archives reference external
binaries is refused without it (`R-external-blob-store`). The importer
writes a plain directory — no copier, no deletion callback — so neither
the transient-file nor the active-deletion refusal of a reindex applies.

The flow is `froe compact`'s. `--dry-run` plans read-only without the lock
and prints what a run would do. Otherwise the run prepares under the lock,
prints the plan, asks while still holding the lock, applies, and prints a
summary built from what happened rather than from what was intended.

### 7.1 The state rule, and why it replaces bring-up-to-date

oak-run's importer brings an imported index up to date by replaying every
commit made since the index was built, against a **live** repository. froe
is an offline tool and has no editors to replay with, so it requires
instead that **there is nothing to catch up on**: the checkpoint named in
`indexer-info.properties` must resolve to the same state the definition's
lane will resume from.

Concretely, per definition: the root of the directory's checkpoint must be
the *same record* as the root of the checkpoint `/:async/<lane>` names. A
directory built at any other state is refused, naming both checkpoints and
both roots, and telling you to rebuild at the lane's own checkpoint.

That is a precondition, not a check. It is what lets froe install bytes it
did not compute and cannot verify semantically: the index is current
because the state it was built at is the state the lane is at.

**`indexer-info.properties` names one checkpoint for the whole directory**,
so import one lane at a time — one dump, one import, per lane — exactly as
you dump one lane at a time.

### 7.2 Building the index out of band, at the right checkpoint

1. Stop AEM. It stays stopped from here through the import: a **running
   lane releases its previous checkpoint after every cycle**, so a
   checkpoint name read from a live store can be gone by the time the
   build finishes.
2. Read the lane's checkpoint from the stopped store:

   ```
   froe index list REPOSITORY
   ```

   which prints each definition's lane and the checkpoint that lane will
   resume from, or read `/:async/<lane>` directly with
   `froe node REPOSITORY /:async`.
3. Build with oak-run, passing that checkpoint name to `--checkpoint`.
4. `froe index dump REPOSITORY --output BACKUP` — the old index data, so
   the import is reversible.
5. `froe index import REPOSITORY --input BUILD/index-dumps`
6. `froe index check REPOSITORY` — the blobs resolve and the table of
   contents is coherent.
7. Start AEM and watch the lane: it must resume without logging a reindex.

### 7.3 The definitions file must agree with the store

`index-definitions.json` is mandatory, and froe compares it against the
store's own definitions before it copies anything. **froe imports index
*data*, never a definition change**: make definition changes through
oak-run or AEM first.

The comparison is Oak's own — the one its index-information provider
performs over visible clones, which keep hidden properties and drop hidden
child nodes — extended by the properties an out-of-band build legitimately
rewrites. These are accepted, each in the one direction it happens:

| Difference | Accepted when |
| --- | --- |
| `reindexCount` | always; the file's value is one above the store's for a froe dump and two for an oak-run build |
| `refresh` | only on the file's side, where the lane revert sets it |
| `seed` | only when the store lacks one; two *different* seeds are drift, because the counters they drive would disagree |
| `corrupt`, `indexImportState` | only when the store has them and the file does not, which is the usual reason for an out-of-band build |
| a `facets` subtree | only when the file has it and the store does not, since the build's document maker persists it |

Anything else — a changed visible property, a removed visible child — is
drift, and the refusal names the first difference.

### 7.4 What it refuses

* **A synchronous Lucene definition.** oak-run's own importer never
  completes that case: its catch-up step skips the `sync` lane and leaves
  the definition on `async = temp-sync`. There is no Oak behaviour to
  match and no oracle to prove against.
* **A hybrid definition** — one whose property definitions carry `sync` or
  `unique`, or whose rules carry `sync` under a definition-level
  `nodeTypeIndex`. Oak keeps the synchronous half in the
  hidden child `:property-index`, maintained by its incremental editor, and
  froe builds none.
* **A directory that is not a coherent Lucene index** — no commit file, a
  file a segment names that is absent, a file no segment names, or a header
  that does not read. Refused before a byte is copied.
* **A named `--index` path with no directory in the input**, by name.

Nothing is refused for being **nested**. oak-run's importer addresses a
definition by its index path, and so does froe: a definition under a
content node's `oak:index` — which `froe index dump --index` dumps — is
imported at that path, and the import writes nothing anywhere else. The
reopen check requires each definition's path to resolve to the very record
the import wrote, so an index installed at any other path cannot pass it.
The interop suite's `lucene_import` phase imports a nested definition Oak
built, both from froe's own dump and from an out-of-band build. Note that
on Oak 1.90.0 as Sling 14 ships it, the lane maintains a nested Lucene
definition but the query planner never offers it — not even to a statement
that names it with `OPTION(INDEX NAME …)` — so importing one changes no
query's answer.

### 7.5 What it changes, and what it does not

Per imported definition, at its own path: `:data` (and any other mapped index directory)
replaced, `:status` replaced with a node carrying a fresh `uid`,
`:index-definition` replaced with a visible clone of the updated
definition, `:version` written, `reindex` cleared, `reindexCount` set to
the file's value plus one, `corrupt` and `indexImportState` removed when
present, and `:disableIndexesOnNextCycle` written when the definition's
`supersedes` names an index that is still active — which is where Oak's
own importer writes it. froe raises that flag and never acts on it:
disabling a superseded index changes which index answers a query, and that
is a decision for a running Oak and for you.

Every pre-existing hidden child is dropped, as Oak's own definition updater
drops them when it installs the file's node wholesale. **A stored
`:suggest-data` goes and is never re-imported** — Oak's own Lucene writer
rebuilds the suggestions whenever their `lastUpdated` is missing, so the
suggester is absent only until the next cycle.

**No checkpoint is released.** oak-run's importer releases the one
`indexer-info.properties` names as its fourth step; froe does not, because
the only checkpoint it accepts is a lane's, and the lane owns it.

**The store grows by the index size.** The replaced records stay live
through every checkpoint that references them and are reclaimed only by a
`froe compact` run after those are released.

## 8. What is not here yet

| Subcommand | Plan |
| --- | --- |
| A Lucene reindex proved against a live Oak, end to end | 0010, task 1009 |

The read-only set grows in place; the mutating commands get their own
sections, with the confirmation and locking rules the rest of froe's
maintenance commands follow.
