# Architecture — Plan 0011

## 0011 — Surgical Content Edits

Requires plans 0006 and 0007 merged (index model, property-family entry derivation, approximate counters, the prepare/apply skeleton) and the template property order `write_node` enforces since plan 0010's task 1009 (`docs/storage-format.md` §4).

## Invariants

- Every byte published is one Oak's own commit of the same batch would publish, modulo the randomized `:count_*` values; otherwise the batch is refused before the head moves.
- One batch moves the head at most once; a refused, failed or no-op batch never moves it.
- No existing archive byte is modified; every untouched record is preserved by identity; every checkpoint, `/:async` and every lane checkpoint is unchanged.
- Asynchronous index state is never written; synchronous property-family index content after the batch equals plan 0007's rebuild of the edited content, outside `:count_*`.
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
| **Reproduce** over the changed nodes | `TypeEditor` checks, `ReferenceEditor` integrity, `NameValidator`, `ConflictValidator` (as a refusal of `rep:MergeConflict`), synchronous property-family `IndexUpdate` (mirror, unique, node type, reference, `:count_*`, empty `:index` creation), `:childOrder` and `:source-path` maintenance |
| **Leave to the lane** | async Lucene, counter and property definitions, and pure-NRT Lucene (read-only in a synchronous commit) — the lane replays checkpoint→head |
| **Refuse by name** | `VersionHook`, `VersionablePathHook`, `NamespaceEditor`, `AtomicCounterEditor`, the security validators and `PermissionHook`, user/token/external-identity validators; hybrid Lucene `:property-index`; synchronous counter; pending `reindex`; nested `oak:index`; `valuePattern`; mounts; hidden items an operation names |

Task 1102 pinned the chain (`docs/analysis/write-content-edits.md` §3, against Oak 1.90.0 and the image's `org.apache.sling.jcr.oak.server` 1.4.4); this table summarizes it, and §3.12 there is authoritative for the predicates.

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

The diff is computed from the edit tree, not by walking the store: an operation on one node yields one `ContentChange`. `remove-node`, `move` and `copy` of a subtree always walk that subtree once — the refusal scan must see a contained access-control policy, versionable node or `oak:index` anywhere in it (`PermissionHook` and `VersionHook` recurse), and `copy` rebuilds every node — and the same walk yields the per-node changes the reached synchronous definitions index. A `move` yields removal plus addition for the index editors, plus the moved node's `:source-path`. The entry derivation is plan 0007's `property_collector` applied to one node's before and after state, so a rebuild and an incremental edit cannot disagree about what a node contributes.

### Edit format

JSON lines, one operation per line, the property value encoding identical to what `froe get` prints:

```json
{"op":"test","path":"/content/site/en/jcr:content","property":"jcr:title","equals":{"type":"String","value":"Home"}}
{"op":"set","path":"/content/site/en/jcr:content","property":"jcr:title","value":{"type":"String","value":"Welcome"}}
{"op":"set","path":"/content/site/en/jcr:content","property":"cq:tags","value":{"type":"String","values":["a","b"]}}
{"op":"set","path":"/content/dam/x.png/jcr:content/renditions/original/jcr:content","property":"jcr:data","value":{"type":"Binary","value":{"file":"./x.png"}}}
{"op":"remove-property","path":"/content/site/en/jcr:content","property":"legacy"}
{"op":"add-node","path":"/content/site/en/new","primaryType":"cq:Page","children":{"jcr:content":{"primaryType":"cq:PageContent","properties":{"jcr:title":{"type":"String","value":"New"}}}}}
{"op":"move","from":"/content/site/en/old","to":"/content/site/archive/old"}
{"op":"copy","from":"/content/site/en","to":"/content/site/de"}
{"op":"order-before","path":"/content/site/en/new","before":"about"}
{"op":"remove-node","path":"/content/site/en/obsolete"}
```

The full grammar — type names, value encodings, binary sources, refusals — is `docs/content-edits.md`.

Operations apply in order to the evolving in-memory tree; a later operation sees an earlier one's effect, exactly as successive `Session` calls before one `save()` do. The batch is one commit: all or nothing.

### Modules

```
crates/froe/src/writer/content_edit/
├── mod.rs                public API: EditBatch, plan, PreparedEdit, apply, EditOutcome
├── model.rs              Operation, TypedValue, BinarySource, Precondition
├── format.rs             format errors; format/json.rs (bounded reader), format/decode.rs, format/print.rs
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

Cutpoints are named `content-edit.<boundary>` and armed by task 1110; the regressions named here are the tests that task adds.

| Boundary / cutpoint | Preconditions | Published or durable change | Returned-error state and named regression | Abrupt-exit state and named regression | Reconciliation |
| --- | --- | --- | --- | --- | --- |
| Lockless plan (`--dry-run` stops here) | batch parsed; store opened read-only | none: no lock file created, no byte written | unchanged — `a_dry_run_writes_nothing_and_creates_no_lock` | unchanged — not applicable, nothing is created | rerun |
| Lock and replan (`content-edit.after-lock`) | repository-shape check passed | `repo.lock` created or opened and locked, as every mutating command does | unchanged, lock released — `a_precondition_that_fails_under_the_lock_moves_nothing` | unchanged; a stale lock is handled as `compact` handles it — `an_edit_killed_while_holding_the_lock_leaves_the_store_unchanged` | rerun |
| Records appended (`content-edit.before-head-publish`): content spine, binaries, index records, super-root | every operation replanned against the locked head; every `test` and `--expect-head` re-evaluated; refusals, node-type checks, reference integrity and uniqueness passed; fingerprint rechecked; new subtrees verified through the session | segments in a fresh archive above every physical archive number, unreferenced by the journal | old head plus an unreferenced archive — `an_edit_failing_before_publication_leaves_the_head_unmoved` | same — `an_edit_killed_before_publication_leaves_only_an_unreferenced_archive` | `froe compact` reclaims the archive; rerun applies afresh |
| Head publication (`compare_and_set_head`, then `flush`; `content-edit.after-head-publish-before-flush`) | as above | `compare_and_set_head` changes nothing on disk; `flush` fsyncs the archive, syncs the directory, then appends one journal line naming the new head | old or new head; a failed journal fsync is reported as durability uncertainty naming both heads — `a_flush_failure_reports_which_heads_are_possible` | old or new head, never a third state — `an_edit_killed_during_flush_reopens_at_the_old_or_new_head` | `froe get --revision` on either head, or `froe journal`, shows which; rerun with `--expect-head` is safe |
| Applied-state verification (`content-edit.before-applied-verification`) | head published and durable | none | reports the mismatch with both heads named — `a_failed_applied_state_verification_reports_rather_than_repairs` | not applicable: the head is durable before this boundary | rerun the check; restore the previous head from `journal.log` if needed |

No boundary modifies an existing archive's bytes, and every checkpoint and the previous head stay readable throughout.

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

Written by task 1101 before any mutating code lands, in the form plans 0007 and 0010 use; tasks 1110 (guards, fault tests) and 1113 (interoperability record, verification report, known gaps, review) fill the remaining subsections.

#### Scope and retention

**Default-safe work.** A batch changes exactly the nodes and properties its operations name; the `:childOrder`, `:source-path` (on `move`), and — on `copy`, which rebuilds the subtree as `WorkspaceDelegate.copy` does — fresh `jcr:uuid`, remapped in-subtree references, dropped hidden, version and lock properties and added autocreated items that its structural operations imply; the empty `:index` Oak creates for a selected `property` definition that lacks one; the synchronous property-family index entries those changes imply; and the `:count_*` properties Oak's editor adjusts for them. Nothing in the batch format can name anything else, and every hook whose effects froe does not reproduce refuses the batch instead (task 1102's table).

**What survives unconditionally.**

- Every record the batch does not change, **by identity** (a moved node is changed — it gains `:source-path` — while its descendants are shared) — so the content digest outside the changed paths and `/oak:index` is identical before and after, a testable invariant (`digest_repository_excluding` over the changed paths and the reached definitions).
- Every checkpoint and the whole of `/:async`, lane checkpoints included. Asynchronous definitions — those `IndexUpdate.isIncluded` leaves out of a synchronous commit — are never written: their lanes index the edit from the checkpoint→head difference on their next cycle.
- Every index definition the batch's changes cannot reach, and within a reached definition every visible property and child: maintenance touches only the definition's index storage (`:index`, `:references`/`:weakreferences`) and its `:count_*` properties. The `:count_*` values are drawn with froe's own entropy at Oak's `adjustCountSync` call sites — task 1102's open question 1, decided here: Oak's values are random too, and plan 0007 found that a definition with no counters stops being chosen by Oak's planner.
- `journal.log` history and every existing archive.

**What is made unreachable from the new head.** The replaced spine records and the replaced index records. They stay reachable through the previous journal entry — and through any checkpoint taken before the batch — until `froe compact` retires them.

**No opt-in side effects.** There are no flags that widen what a batch may change. `--dry-run` writes nothing; `--yes` only answers the confirmation; `--expect-head` only narrows.

#### Authoritative state

The lockless plan is advisory: it prints what the batch would do, and nothing from it survives into the apply. `PreparedEdit::prepare` runs the repository-shape check, takes `repo.lock`, and then, against the locked head:

1. replans every operation from disk, resolving paths afresh;
2. re-evaluates every `test` operation and `--expect-head`;
3. re-reads the node-type registry from `/jcr:system/jcr:nodeTypes` and the definition set from `/oak:index`, and repeats every refusal, node-type check, reference-integrity and uniqueness check;
4. fingerprints the store directory.

`apply` rechecks the fingerprint and the path identity before the first append. No record identity from the lockless plan is used after the replan — a test asserts the plan's identities are dropped (`no_record_identity_from_the_lockless_plan_survives_the_replan`).

#### Mutation and publication order

The table under `### Mutation and publication order` above is this section, cited by heading rather than copied so that a later edit cannot leave two versions; each row names its regression.

#### Interruption prefixes

For a returned error and for abrupt death at every boundary, the store is in exactly one of two states: **the old head**, possibly with an unreferenced archive at the head's generation, or **the new head**, with every new subtree verified before publication. There is no third state. `compare_and_set_head` is an in-memory move and `flush` fsyncs the archive and directory before the single journal append, so the cutpoints on either side of the compare-and-set observe the same on-disk prefix. A returned error after the journal append reports the new head as published, with the durability uncertainty of a failed fsync stated; a process that dies cannot report, so the next `froe journal` or `froe get` shows which head is current, and a rerun with `--expect-head` set to the old head refuses rather than applying twice.

#### Observed outcomes

`EditOutcome` is built from observed operations, never from the plan:

- the head before and after (equal, and `NothingToDo`, when every operation was a no-op — the head is not moved);
- per operation kind, the nodes added, changed and removed and the properties set and removed;
- per binary written, its length and checksum;
- per reached synchronous definition, the index entries added and removed;
- the asynchronous definitions whose lanes will index the change on their next cycle, by name;
- the archive the records were written to.

#### Resources

- **Memory.** The edit tree is proportional to the operations times their path depth. Each rewritten many-child node holds its child list while it is written (`ChildNodesToWrite::Many`) — the one fan-out-proportional term. Index deltas hold, per reached definition, the changed nodes times their keys. The node-type registry is read once.
- **Subtree walks.** `remove-node`, `move` and `copy` walk the affected subtree once, always: the refusal scan needs it (task 1102's correction — a contained policy, versionable node or `oak:index` refuses the batch), and the walk carries depth-proportional state. The index stage reuses the same walk. The worst case is a `remove-node` or `copy` of a large subtree under the `nodetype` index: one walk, entries and (for `copy`) new node records proportional to the subtree's nodes, stated in the dry-run report before confirmation.
- **Binaries** are streamed from file in 4 KiB blocks and never buffered whole; inline base64 is bounded by the 64 MiB line limit.
- **Disk.** New records only: the spine, the binaries and the changed index records, in one new archive.
- **Exhaustion** before the head moves (`ENOSPC`, an allocation failure surfacing as an error) leaves the old head and at most an unreferenced archive, as the table's third row states.

#### Guards

| Guard and production callers | Named regression | Neutralization | Observed failing result |
| --- | --- | --- | --- |

_Rows added by task 1110 as each guard lands._

#### Fault and subprocess tests

| Cutpoint | Fault model | Named test | Asserted prefix |
| --- | --- | --- | --- |

_Rows added by task 1110 as each cutpoint is armed._

#### Interoperability

_Filled by task 1113._

#### Verification report

_Filled by task 1113._

#### Known gaps

_Filled by task 1113._

#### Review

_Filled by task 1113._
