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
        │ parse (model.rs, format/) — typed values, paths normalized, no store access
        ▼
plan_edit (lockless: read-only store + StagedSegments in memory; --dry-run stops here)
PreparedEdit::prepare (gates, repo.lock, gates again, REPLAN from disk, fingerprint)
        │ both run pipeline::stage over their own segment target:
        ▼
EditTree::resolve — operations in order against an overlay of the head (tree.rs)
        │ test / --expect-head; per-operation refusals (hooks::check_operation)
        │ session-layer effects: :childOrder, :source-path, autocreation, addMixin,
        │ workspace copy (tree/session.rs, tree/structure.rs, tree/binary.rs)
        ▼
write #1: changed content nodes bottom-up, each once; untouched records by identity
        │ → ContentChange list (Node scope, or Subtree for added/removed/moved/copied)
        ▼
changes::for_each_node_change — one walk expanding every subtree change into nodes,
        │ before states from the stored head, after states from the written records
        ├─► Hooks::check: §3.12 predicates, TypeEditor, NameValidator (hooks/)
        └─► index_maintenance::maintain: per synchronous definition, before/after keys
              with plan 0007's key derivation; mirror/unique/reference updates,
              uniqueness and reference integrity, :count_* draws, empty :index
        ▼
write #2: an overlay over the new content root, writing only /oak:index storage,
          then the super-root
        ▼
verify through the session → CAS → flush (close) → reopen and verify (operation.rs)
```

The checks read the **written** records rather than an in-memory model: the
before state of every node is the stored one, the after state is exactly the
bytes that would be published, so a hook or index rule can never judge a
state other than the one Oak would see. The dry run writes the same records
into memory over the read-only store (`StagedSegments`) and runs the same
sequence, so a dry run and an apply cannot disagree about a refusal or an
index entry. The root is written twice (once per pass); every other node at
most once.

`remove-node`, `move` and `copy` of a subtree always walk that subtree once —
the refusal scan must see a contained access-control policy, versionable node
or `oak:index` anywhere in it (`PermissionHook` and `VersionHook` recurse) —
and the same walk yields the per-node changes the index stage consumes. A
`move` yields removal plus addition, plus the moved node's `:source-path`. Per
node, the index keys follow `PropertyIndexEditor`'s diff (keys of the indexed
properties that changed, their intersection dropped), so — like Oak — a node
whose two indexed properties share a value loses that key when one of them
changes; the generated-batch equivalence test avoids that Oak quirk rather
than asserting it away.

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
├── mod.rs                    public API
├── model.rs, format/         Operation, TypedValue, NodeSpec; the JSON-lines format
├── snapshot.rs               node_at, node_spec: what `froe get` prints
├── problem.rs                EditProblem / EditError: every refusal typed, rule and path named
├── tree.rs                   EditTree overlay, operation dispatch, overlay reads
│   ├── tree/session.rs       addChild, addMixin, setMixins, autocreation, :childOrder updates
│   ├── tree/structure.rs     move (:source-path), rename, order-before, workspace copy
│   ├── tree/binary.rs        binaries streamed from files/base64; external-blob-store refusal
│   ├── tree/internal.rs      raw-segment overlay access for index storage
│   └── tree/write.rs         bottom-up write, ContentChange, WrittenBinary
├── node_types.rs             compiled registry under /jcr:system/jcr:nodeTypes
├── changes.rs                subtree changes expanded into per-node changes
├── hooks.rs, hooks/          §3.12 predicates, TypeEditor, NameValidator
├── index_selection.rs        IndexUpdate.isIncluded
├── index_maintenance.rs, index_maintenance/   selection, key deltas, storage, references
├── pipeline.rs               stage(): resolve → write → hooks → indexes → write; StagedSegments
└── operation.rs              plan_edit, PreparedEdit, apply, cutpoints, verification
crates/froe/src/writer/fault_injection/content_edit.rs   process-death and error cutpoints
crates/froe-cli/src/content_edit.rs   apply / set / remove / move / copy
crates/froe-cli/tests/interop/phase_content_edit.rs      the Oak oracle phase
docs/analysis/write-content-edits.md  Oak commit-hook chain specification (task 1102)
docs/content-edits.md                 operator documentation and edit-format reference
```

### Mutation and publication order

Cutpoints are named `content-edit.<boundary>` and armed by task 1110; the regressions named here are the tests that task adds.

| Boundary / cutpoint | Preconditions | Published or durable change | Returned-error state and named regression | Abrupt-exit state and named regression | Reconciliation |
| --- | --- | --- | --- | --- | --- |
| Lockless plan (`--dry-run` stops here) | batch parsed; store opened read-only | none: no lock file created, no byte written | unchanged — `a_dry_run_writes_nothing_and_creates_no_lock` | unchanged — not applicable, nothing is created | rerun |
| Lock and replan (`content-edit.after-lock`) | repository-shape check passed | `repo.lock` created or opened and locked, as every mutating command does | unchanged, lock released — `a_precondition_that_fails_under_the_lock_moves_nothing` | unchanged; a stale lock is handled as `compact` handles it — `an_edit_killed_while_holding_the_lock_leaves_the_store_unchanged` | rerun |
| Records appended (`content-edit.before-head-publish`): content spine, binaries, index records, super-root | every operation replanned against the locked head; every `test` and `--expect-head` re-evaluated; refusals, node-type checks, reference integrity and uniqueness passed; fingerprint rechecked; new subtrees verified through the session | segments in a fresh archive above every physical archive number, unreferenced by the journal | old head plus an unreferenced archive — `an_injected_error_before_head_publish_leaves_the_head_unmoved` (a refusal found by the hooks or the index stage is caught one step earlier, at prepare: `an_edit_failing_before_publication_leaves_the_head_unmoved`) | same — `an_edit_killed_before_publication_leaves_only_an_unreferenced_archive` | `froe compact` reclaims the archive; rerun applies afresh |
| Head publication (`compare_and_set_head`, then `flush`; `content-edit.after-head-publish-before-flush`) | as above | `compare_and_set_head` changes nothing on disk; `flush` fsyncs the archive, syncs the directory, then appends one journal line naming the new head | old head: a returned error restores the session's head before the store closes, so `close` publishes nothing — `a_flush_failure_reports_which_heads_are_possible`. A failure inside `flush` itself is `WritableRepository::flush`'s, shared with every writer | the old head, byte-identical, when the death precedes the journal line; never a third state — `an_edit_killed_during_flush_reopens_at_the_old_or_new_head` | `froe get --revision` on either head, or `froe journal`, shows which; rerun with `--expect-head` is safe |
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

Each guard was neutralized once by plan 0012's task 1211: in an isolated
copy, only that guard was disabled, the in-crate suites
`writer::content_edit` and `writer::fault_injection::content_edit` ran, and
the failure is quoted from the run's log. The regressions are in-crate
tests under `crates/froe/src/writer/` (`content_edit/operation_tests.rs`,
`content_edit/operation_guard_tests.rs`, `content_edit/hooks/tests.rs`,
`content_edit/format/tests.rs`, `content_edit/index_maintenance/tests.rs`,
`fault_injection/content_edit.rs`). A row whose quote names a different
refusal is defence in depth and says so.

| Guard and production callers | Named regression | Neutralization | Observed failing result |
| --- | --- | --- | --- |
| The dry run opens the store read-only, without the lock, and writes into memory (`plan_edit` → `plan_over`, `StagedSegments`) | `a_dry_run_writes_nothing_and_creates_no_lock` | `plan_edit` plans through `PreparedEdit::prepare` (the lock-taking path) instead | `assertion left == right failed: a dry run changed the store directory` — the directory gained `repo.lock`. |
| `--expect-head` checked against the head planned under the lock (`plan_over` → `check_expected_head`, from `PreparedEdit::prepare`) | `a_precondition_that_fails_under_the_lock_moves_nothing` | The `check_expected_head` call in `plan_over` is skipped | `a stale expected head was accepted` |
| Directory fingerprint and lock path identity rechecked before the first write (`PreparedEdit::apply` → `recheck_before_mutation`) | `a_store_changed_between_prepare_and_apply_is_refused_before_any_write` | `recheck_before_mutation` returns `Ok(())` | The apply is still refused, by the store writer's prepared-cleanup certification: `invalid segment-tar data: physical archive data99999a.tar has number 99999 at or above the certified checkpoint output number 1; refusing prepared cleanup` — defence in depth; the guard's contribution is refusing before the store is opened, naming the change. |
| The head found under the lock equals the planned head, and the head publish is a compare-and-set (`write_and_publish`) | `a_head_other_than_the_planned_one_under_the_lock_is_refused` (new, task 1211: no batch moves the head under the lock, so the test plants another planned head) | `head_before != self.plan.staged.head_before` is ignored | `an apply over another head than the planned one was published: EditOutcome { head_before: …, head_after: … }` — a batch planned against one head published over another. |
| Session head restored on any failure before `close` (`PreparedEdit::apply`) | `a_flush_failure_reports_which_heads_are_possible` (also `an_injected_error_before_head_publish_leaves_the_head_unmoved`, which passes: before the publish there is nothing to restore) | The `if published.is_err()` restore is skipped | `assertion left == right failed: journal.log changed` — `close` flushed the new head and appended its journal line although the apply returned an error. |
| Hook refusal predicates over the written records: `rep:MergeConflict` (`Hooks::check_node`) | `each_refusal_predicate_fires_by_name` | The `rep:MergeConflict` mixin test is `false` | `{"op":"set-mixins","path":"/content/page","mixins":["rep:MergeConflict"]}` — `left: "accepted"`, `right: "R-merge-conflict"` |
| `TypeEditor` over every changed node (`Hooks::check_written`) | `type_editor_checks_definitions_mandatory_items_and_constraints` (and eight more, among them `a_typeless_child_of_a_node_validated_in_full_fails_constraint_one`, `value_constraints_run_java_regular_expressions_and_ranges`, `type_editor_judges_what_a_restore_writes`) | The per-node `type_editor.check` call is skipped | `{"op":"add-node","path":"/content/n","primaryType":"my:strict","children":{"body":{"primaryType":"nt:folder"}}}` — `left: "accepted"`, `right: "TypeEditor constraint 21"` |
| `NameValidator` over every changed node (same caller) | `name_validator_checks_prefixes_indexes_and_path_elements` (and `content_using_a_prefix_before_its_registration_fails_as_oak_does`, `version_labels_get_oaks_name_checks`, `a_later_operation_of_the_batch_uses_the_new_prefix`) | `self.names.check` returns `Ok(())` | `{"op":"set","path":"/content/page","property":"zz:x",…}` — `left: "accepted"`, `right: "NameValidator name 1"` |
| Uniqueness of an incrementally maintained unique key (`index_maintenance::maintain` → `property` editor `leave`) | `a_duplicate_unique_key_and_a_dangling_reference_are_refused` (also `an_edit_failing_before_publication_leaves_the_head_unmoved`, `a_segment_whose_commit_fails_refuses_the_batch_even_if_a_later_one_repairs_it`, `property_indexes_cover_frozen_copies`) | `entries.len() > 1` is ignored | `left: "accepted"`, `right: "IndexUpdate constraint 30"` — a second node with the same `jcr:uuid` was accepted. |
| Reference integrity (`index_maintenance::maintain` → `references` editor `check_integrity`) | `a_duplicate_unique_key_and_a_dangling_reference_are_refused` (also `version_removal`, `reusing_a_still_referenced_version_fails_referential_integrity`) | `check_integrity` returns `Ok(())` | `left: "accepted"`, `right: "ReferenceEditor constraint integrity 1"` — a referenced node was removed. |
| Before-publication and reopen verification: the new head reaches every record the batch wrote (`verify_published`, from `verify_before_publication` and `verify_after_reopen`) | `a_head_that_does_not_reach_the_written_records_fails_verification` (new, task 1211: `a_failed_applied_state_verification_reports_rather_than_repairs` injects an error at the boundary and does not reach the check) | `verify_published` returns `Ok(())` | `a record the head does not reach verified: ()` |
| The reopen finds exactly one new journal line (`verify_after_reopen`) | `a_reopen_finding_other_than_one_new_journal_line_fails_verification` (new, task 1211) | The journal-line comparison is ignored | `a journal without the edit's line verified: ()` |
| Malformed input: unknown fields (`format::decode` → `Fields::finish`, every operation decoder) | `unknown_and_duplicate_fields_are_refused` (also `access_control_operations_print_and_parse_back`, `user_management_operations_print_and_parse_back`, `generated_values_are_read_from_entries_and_from_an_outcome`) | `Fields::finish` returns `Ok(())` | `{"op":"remove-acl","path":"/content","extra":1}` parsed rather than refused. |
| Malformed input: duplicate keys (`format::json` → `Reader::object`) | `unknown_and_duplicate_fields_are_refused` | The duplicate-key test is ignored | `left: UnknownField`, `right: DuplicateKey("path")` — still refused, the leftover duplicate reported as an unknown field: defence in depth; the guard's contribution is naming the duplicate. |
| Malformed input: nesting over 256 levels (`format::json` → `Reader::value`) | `nesting_beyond_the_bound_is_refused` | The depth test is ignored | `left: MalformedJson { offset: 258, details: "expected a JSON value" }`, `right: TooDeep` — refused only because the test's input is unterminated; a deeper well-formed document would be parsed recursively. |
| Malformed input: a line over 64 MiB (`format::json` → `parse_json`; `format::decode` → `read_lines` stops reading at the bound) | `a_line_beyond_the_bound_is_refused_as_too_long` (new, task 1211) | `parse_json`'s length test is ignored; separately, `read_lines`' test; then both | `parse_json`'s: `left: (1, WrongShape { expected: "an object" })`, `right: (1, LineTooLong)` — a line one byte over was parsed. `read_lines`' alone: no failure — `parse_json` refuses the truncated read as `LineTooLong` on the same line, so the reader's own test is redundant with it (its contribution is bounding the read, which the `take` limit does either way). Both: the same `WrongShape` failure. |
| Malformed input: item names (`format::decode` → `checked_name`) | `invalid_paths_and_names_are_refused` (also `version_operations_print_and_parse_back`) | `checked_name` accepts every name | `called Result::unwrap_err() on an Ok value: Rename { path: ContentPath("/a"), name: "b/c" }` |
| Protected `/jcr:system` subtrees, by the paths an operation names (`hooks::check_operation` → `system::check_operation_paths`) | `protected_subtrees_and_the_permission_store_are_refused`, `each_refusal_predicate_fires_by_name` | The `is_protected` test is ignored | `{"op":"set","path":"/jcr:system/jcr:nodeTypes/x",…}` — `left: "other: operation 1: no node at /jcr:system/jcr:nodeTypes/x"`, `right: "R-system-protected"` |
| The permission store, by the paths an operation names (same caller) | `protected_subtrees_and_the_permission_store_are_refused`, `each_refusal_predicate_fires_by_name`, `the_permission_store_stays_closed_to_operations` | The `is_permission_store` test is ignored | `{"op":"set","path":"/jcr:system/rep:permissionStore/x",…}` — `left: "other: operation 1: no node at /jcr:system/rep:permissionStore"`, `right: "R-permission-store"`; and in `the_permission_store_stays_closed_to_operations` a removal inside the store failed only by the session's `Session` rule, not an `R-` rule. |
| Protected `/jcr:system` subtrees, at the commit (`Hooks::check_node` → `system::check_changed_node`) | `content_below_a_protected_child_the_session_adds_is_refused_at_the_commit` (new, task 1211) | The `is_protected` test of `check_changed_node` is ignored | `expected a refusal, the batch was accepted` — content below a newly added `jcr:activities` was committed. |
| The permission store, at the commit (same caller) | `every_change_at_or_below_the_permission_store_is_refused_at_the_commit` (new, task 1211; no session batch reaches it — each one naming the store is refused by its paths first — so the test calls the check directly) | The `is_permission_store` test of `check_changed_node` is ignored | `a change in the permission store passed the commit's check: ()` |

#### Fault and subprocess tests

| Cutpoint | Fault model | Named test | Asserted prefix |
| --- | --- | --- | --- |

| `content-edit.after-lock` | process death | `an_edit_killed_while_holding_the_lock_leaves_the_store_unchanged` | every original file byte-identical, head unchanged, lock released |
| `content-edit.before-head-publish` | returned error | `an_injected_error_before_head_publish_leaves_the_head_unmoved` | original files byte-identical, head unchanged, new archives unreferenced and retired by a later `compact` |
| `content-edit.before-head-publish` | process death | `an_edit_killed_before_publication_leaves_only_an_unreferenced_archive` | original files byte-identical, head unchanged |
| `content-edit.after-head-publish-before-flush` | returned error | `a_flush_failure_reports_which_heads_are_possible` | old head (session head restored before close); orphans retired by `compact` |
| `content-edit.after-head-publish-before-flush` | process death | `an_edit_killed_during_flush_reopens_at_the_old_or_new_head` | old head, original files byte-identical |
| `content-edit.before-applied-verification` | returned error | `a_failed_applied_state_verification_reports_rather_than_repairs` | new head published and kept; `froe check` passes |

The tests run the child as a re-executed test binary (`fault_injection::test_support`), as plans 0007 and 0010 do.

#### Interoperability

The `content_edit` interop phase (`docs/interop.md`) passed on 2026-12-09
against the pinned `apache/sling:14` image (Oak 1.90.0), in 734 s: froe's
`apply` and Oak's own JCR commit of the same batch — every operation, all
twelve value types — render identically over the edited subtree, the
synchronous `interopTitle`, `uuid`, `nodetype` and `reference` index entries
included (`:count_*` and checkpoints excluded, the copy's fresh identifier
matched through the copy); Oak booted on froe's result reported no reindex
and no index failure, answered four statements with the rows it answered
over its own commit, and its async lane found the edited title by fulltext;
five refused batches left the head unmoved. The phase ran alone after a fresh
`generate`, not inside a full `interop_full` chain.

#### Verification report

- `cargo test --workspace`: every suite passes, including 57 `content_edit`
  unit tests (overlay, structural operations, binaries, hooks, index
  maintenance with a 40-batch incremental-equals-rebuild equivalence test,
  operation on disk), 6 fault-cutpoint tests in child processes, and 8
  command-line tests (`get`, the dry run, each one-shot command confirmed,
  refused and cancelled edits, and a `get` → edit → `apply` → `get` round
  trip).
- `cargo clippy --workspace --all-targets --all-features -D warnings`,
  `cargo doc -D warnings`, `cargo fmt --check`, the 1,000-line gate and
  `git diff --check`: clean.
- The interop phase above.

#### Known gaps

- **Guard neutralization** was performed by plan 0012's task 1211; see
  Guards.
- **Refusals broader than Oak**, by design (invariant 1): any change to a
  versionable node (not only checked-in ones); removal of a node with a
  `jcr:uuid` while the reference index carries an `entryCount`; removing a
  mixin whose definitions match any item; a move or rename of a node copied
  in the same batch; a `copy` after an operation on its source or target
  parent; value constraints other than `NAME`, `PATH`, `BOOLEAN` and the
  reference types; autocreated time, user and child-node items.
  **Closed by plan 0012.** None of these refusals remains. Each is now either
  reproduced or refused with the failure Oak itself raises. The refusals
  left in `docs/content-edits.md` are plan 0012's decided ones (stack depth,
  heap, deployment and similar), and none of them covers a case above.
- **Oak's diff-based quirks are reproduced, not repaired**: a node whose two
  indexed properties share a value loses that key when one changes; a strong
  reference added in the commit that moves its target is not indexed.
- ~~A dry run buffers what it writes in memory, binaries included.~~
  Resolved after the plan: streamed binaries fill 256 KiB bulk segments as
  Oak's `internalWriteStream` does, and the dry run's `StagedSegments` drops
  bulk segments (nothing after the content write reads binary bytes), so a
  dry run holds node and index records only
  (`a_dry_run_keeps_no_binary_content_in_memory`,
  `streamed_values_fill_bulk_segments_like_materialized_ones`).
- ~~`scripts/interop-fixture.sh` does not list `content_edit`.~~ Resolved
  after the plan: it is one of the script's single phases.

#### Review

An independent adversarial review of the implementation (commits `bc06ae9`,
`006c547`, `9b63593`), checked against the pinned Oak source, found four
defects, all fixed in `b7f0223` with regressions:

1. A move or rename of a node copied earlier in the batch lost the
   `:source-path` Oak writes (the copy is base state to the session after
   Oak's copy commit) — now refused.
2. A node removed and re-placed at its own path was reported as a removal
   plus an addition, so a reference added to its unchanged identifier went
   unindexed — subtree changes are now expanded the way Oak's diff reports
   them.
3. Removing a mixin whose residual definitions match an item was let
   through — now refused.
4. A rename took a hidden child as the next sibling — siblings are now the
   visible children, as `parent.getNodes()` returns them.

The review found the storage strategies, counters, key derivation,
uniqueness and integrity checks, copy semantics, child-order rules,
chained source paths and the publication sequence consistent with Oak.
