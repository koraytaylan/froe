# Architecture — Plan 0011

## 0011 — Surgical Content Edits

Requires plans 0006 and 0007 merged (index model, property-family entry derivation, approximate counters, the prepare/apply skeleton) and the template property order `write_node` enforces since plan 0010's task 1009 (`docs/storage-format.md` §4).

## Invariants

- Every byte published is one Oak's own commit of the same batch would publish, modulo the randomized `:count_*` values; otherwise the batch is refused before the head moves.
- One batch moves the head at most once; a refused, failed or no-op batch never moves it.
- No existing archive byte is modified; every untouched record is preserved by identity; every checkpoint, `/:async` and every lane checkpoint is unchanged.
- Asynchronous index state is never written; synchronous property-family index content after the batch equals plan 0007's rebuild of the edited content.
- Mutation happens only under `repo.lock`, against state replanned under that lock.

## State

- **Durable:** the segment store directory — `data*.tar` archives (append-only new archives), `journal.log` (one appended line per applied batch), `repo.lock` while held.
- **Transient:** the edit tree, per-definition entry deltas and the open writer session, all in memory and discarded on error.
- **Read-only inputs:** the edit file (or standard input) and any binary source files it names.

## Untrusted inputs

- **The edit file:** parsed strictly (unknown fields, hidden names, `..` segments, type/value mismatches refused with the line named); it names paths and values only, never code.
- **Binary source paths:** opened read-only, streamed, never followed into the store directory; a path resolving inside the store is refused.
- **The store itself:** may be damaged or adversarial; every record read is bounds-checked as everywhere in froe, and verification after writing reads through the same checked reader.

### What Oak does, and what froe must therefore do

A JCR save becomes one Oak commit: the session's transient changes are a `NodeBuilder` diff against the head, and `SegmentNodeStore.merge` runs the repository's `CommitHook` chain over that diff before a compare-and-set of the head. Under Sling and AEM the chain is, broadly, the versioning hook, the validators (name, namespace, type, conflict, privilege, access control, user, reference), the synchronous `IndexUpdate` editor for every definition without an `async` property, and the permission hook. Asynchronous definitions are not in the chain: `AsyncIndexUpdate` later diffs the lane's checkpoint against the head and indexes the difference, whoever wrote it.

froe performs the same diff-then-hook-then-publish sequence offline. Task 1102 pins the exact chain at the Oak commit the interop image runs (1.90.0) and assigns each hook one of three dispositions:

| Disposition | Hooks (subject to 1102's specification) |
|---|---|
| **Reproduce** over the changed nodes | `TypeEditor` checks, `ReferenceEditor` integrity, `NameValidator`, synchronous property-family `IndexUpdate` (mirror, unique, node type, reference, `:count_*`), `:childOrder` maintenance |
| **Leave to the lane** | Lucene, counter and async property definitions — the lane replays checkpoint→head |
| **Refuse by name** | version, access-control, permission, user and lock hooks; hybrid Lucene `:property-index`; `valuePattern`; mounts; hidden items |

A batch that would make any refuse-disposition hook act is refused before the lock is taken (and again under it), with the hook and path named. That is how the plan stays exact: every byte froe publishes is one Oak would have published, or the batch does not run.

### Data flow

```
edits.jsonl / one-shot flags
        │ parse (model.rs, format.rs) — typed values, paths normalized, no store access
        ▼
EditBatch ── plan (lockless, --dry-run stops after printing) ──────────────┐
        │                                                                 │
        │ prepare: repository-shape check, take repo.lock, REPLAN from disk│
        ▼                                                                 │
EditTree (path trie of resolved operations against the locked head)       │
        │ evaluate `test` preconditions and --expect-head                 │
        │ refuse-disposition scan (hooks.rs)                              │
        │ node-type validation of every changed node (node_types.rs)      │
        ▼                                                                 │
ContentChange { before, after } per changed node ── diff is the input ────┘
        │                                         to the index stage
        ├─► spine rewrite of /root (tree.rs, structure.rs, binary.rs)
        │     each touched node written once; untouched records by identity
        │
        ├─► index deltas (index_maintenance.rs)
        │     for each synchronous property-family definition:
        │       entries(before) − entries(after) → removals
        │       entries(after) − entries(before) → additions
        │     reference integrity, uniqueness, :count_* adjustment
        │     spine rewrite of /oak:index/<definition>/:index …
        ▼
one super-root rewrite (root + oak:index changes together) → verify → CAS → flush → reopen verify
```

The diff is computed from the edit tree, not by walking the store: an operation on one node yields one `ContentChange`; `remove-node`, `move` and `copy` of a subtree yield one change per node in that subtree *only when* a synchronous definition can index a node there (its path filter and `declaringNodeTypes` decide; the `nodetype` index usually can, so its cost is the subtree size). The entry derivation is plan 0007's `property_collector` applied to one node's before and after state, so a rebuild and an incremental edit cannot disagree about what a node contributes.

### Edit format

JSON lines, one operation per line, the property value encoding identical to what `froe get` prints:

```json
{"op":"test","path":"/content/site/en","property":"jcr:title","equals":{"type":"STRING","value":"Home"}}
{"op":"set","path":"/content/site/en/jcr:content","property":"jcr:title","value":{"type":"STRING","value":"Welcome"}}
{"op":"set","path":"/content/site/en/jcr:content","property":"cq:tags","value":{"type":"STRING","values":["a","b"]}}
{"op":"set","path":"/content/dam/x.png/jcr:content/renditions/original/jcr:content","property":"jcr:data","value":{"type":"BINARY","file":"./x.png"}}
{"op":"remove-property","path":"/content/site/en/jcr:content","property":"legacy"}
{"op":"add-node","path":"/content/site/en/new","primaryType":"cq:Page","children":{"jcr:content":{"primaryType":"cq:PageContent","properties":{"jcr:title":{"type":"STRING","value":"New"}}}}}
{"op":"move","from":"/content/site/en/old","to":"/content/site/archive/old"}
{"op":"copy","from":"/content/site/en","to":"/content/site/de"}
{"op":"order-before","path":"/content/site/en/new","before":"about"}
{"op":"remove-node","path":"/content/site/en/obsolete"}
```

Operations apply in order to the evolving in-memory tree; a later operation sees an earlier one's effect, exactly as successive `Session` calls before one `save()` do. The batch is one commit: all or nothing.

### Modules

```
crates/froe/src/writer/content_edit/
├── mod.rs                public API: EditBatch, plan, PreparedEdit, apply, EditOutcome
├── model.rs              Operation, TypedValue, BinarySource, Precondition
├── format.rs             JSON-lines parser/printer; round-trip with `froe get`
├── tree.rs               EditTree: path trie, overlay reads, bottom-up spine rewrite
├── structure.rs          move, copy (uuid regeneration + in-subtree reference remap), rename, order-before, :childOrder
├── binary.rs             BINARY values from files/base64 through write_binary_stream
├── hooks.rs              refuse-disposition scan; NameValidator; ReferenceEditor integrity
├── node_types.rs         registry reader over /jcr:system/jcr:nodeTypes; TypeEditor checks
├── index_maintenance.rs  per-definition entry deltas; mirror/unique/reference incremental writers; :count_*
├── plan.rs               lockless plan and dry-run report
├── prepared.rs           prepare under the lock: replan, fingerprint, gates
├── apply.rs              write, verify, CAS, flush, reopen-verify; fault cutpoints
└── tests.rs
crates/froe-cli/src/content_edit.rs   get / set / remove / move / copy / apply commands
docs/analysis/write-content-edits.md  Oak commit-hook chain specification (task 1102)
docs/content-edits.md                 operator documentation and edit-format reference
```

### Mutation and publication order

| # | Boundary | State visible after a returned error | After process death |
|---|---|---|---|
| 1 | lockless plan, `--dry-run` | unchanged; nothing created | unchanged |
| 2 | `repo.lock` acquired; replan; fingerprint | unchanged; lock released | unchanged; stale lock handled as every mutating command handles it |
| 3 | records written into a fresh archive above every physical archive number | unchanged head; unreferenced archive at the head's generation | same; the next `compact` reclaims it |
| 4 | in-session verification of new subtrees | as 3 | as 3 |
| 5 | `compare_and_set_head` (in memory) | as 3 | as 3 |
| 6 | `flush`: archives fsynced, then one journal append, directory fsynced | old or new head, reported with durability uncertainty when the append's fsync failed | old or new head; never a third state |
| 7 | reopen and verify | new head; verification failure reported with the old head named for `froe` recovery | new head |

No step mutates an existing archive's bytes; the old head and every checkpoint stay readable throughout, and the previous content remains reachable through `journal.log` until a `froe compact` retires it.

### Task graph

```
1101 safety case ─────────────────────────────────────────────┐
1102 hook-chain specification ──┬──────────────┐              │
1103 edit model + format ──┬─────┼──────────────┼───┐          │
1104 get command ◄─────────┘     │              │   │          │
1105 edit tree + spine ◄─── 1103 │              │   │          │
1106 structure ops ◄── 1105, 1102│              │   │          │
1107 binaries ◄── 1105           │              │   │          │
1108 node types + hooks ◄── 1105, 1102          │   │          │
1109 sync index maintenance ◄── 1105, 1106, 1102│   │          │
1110 prepare/apply + faults ◄── 1101, 1106, 1107, 1108, 1109   │
1111 CLI commands ◄── 1104, 1110                               │
1112 interop proof ◄── 1111                                    │
1114 operator documentation ◄── 1111                           │
1113 freeze + review ◄── 1112, 1114 ◄──────────────────────────┘
```

### Safety case

Written by task 1101 before any mutating code lands, in the form plans 0007 and 0010 use, and filled by tasks 1110 (fault table, guards) and 1113 (interoperability record, verification report, known gaps, review).

#### Scope and retention

_To be written by task 1101._

#### Authoritative state

_To be written by task 1101._

#### Mutation and publication order

The table under `### Mutation and publication order` above is this section; task 1101 adds the named regression for each row.

#### Interruption prefixes

_To be written by task 1101._

#### Observed outcomes

_To be written by task 1101._

#### Resources

_To be written by task 1101._

#### Guards

_Filled by task 1110._

#### Fault and subprocess tests

_Filled by task 1110._

#### Interoperability

_Filled by task 1113._

#### Verification report

_Filled by task 1113._

#### Known gaps

_Filled by task 1113._

#### Review

_Filled by task 1113._
