# Architecture — Plan 0012

## Invariants

1. **Oak is the oracle.** A batch froe accepts leaves the store as Oak's own JCR calls for the same batch would, modulo values Oak draws at random or from the clock, which froe draws the same way and reports. A batch froe refuses is one Oak rejects, or one listed under SCOPE's decided refusals.
2. **One head move per batch**, written and verified on plan 0011's prepare/apply skeleton; nothing is published before every save boundary's checks have passed.
3. **Every byte written is specified.** Each area implements its specification section by section; a behaviour the specification does not cover is refused, never guessed.
4. **Identity preservation.** Untouched records keep their identity, as in plan 0011.

## State

- **Durable:** the published head; new archives; with `--data-store`, new data-store records (written before the head moves, content-addressed, idempotent, safe to leave unreferenced).
- **Transient:** the session overlay per save boundary, the generated-value log, the Java hash-order emulation state.

## Untrusted inputs

The batch file (format limits of plan 0011, plus CND text and regular expressions — regex compilation is bounded in pattern length and matching in depth; a match's work is not bounded, so a catastrophically backtracking pattern runs as long as the JDK's would, as Oak's commit does — `java-regex.md` §9), the store's content (node types, privileges and definitions read from the store are validated before use), data-store directories (no symlink following outside the root).

## Data flow

```
parse batch ─► split into save boundaries ─► for each boundary:
    session overlay (protected checks, conversion, autocreate, child order)
    ─► commit hooks over the boundary's diff, in Oak's order:
       VersionHook · TypeEditor/NameValidator/… · AtomicCounterEditor ·
       IndexUpdate (incremental, reindex, nested, hybrid) ·
       VersionablePathHook · PermissionHook · validators
    ─► boundary root becomes the next boundary's base
─► final root ─► prepare/apply (plan 0011) ─► data-store files first, head last
```

## Modules

- `crates/froe/src/regex/` — the `java.util.regex` engine (1201).
- `crates/froe/src/java_hash.rs` (or under `writer/content_edit/`) — Java `String.hashCode`, `HashMap`/`HashSet` iteration order (1202).
- `writer/content_edit/session/` — save boundaries, protection, autocreate, mixins, primary type, locks, counters, constraints (1202).
- `writer/content_edit/index_maintenance/` — lifecycle (1203).
- `writer/content_edit/system/` — `/jcr:system`, registration (1204); `tree/data_store.rs` (1205).
- `writer/content_edit/version/` (1206), `access_control/` (1207), `users/` (1208).

## Task graph

```
1201 regex ─► 1202 session structure ─► 1213 session values ─┬─► 1203 index lifecycle ─┐
                                                            ├─► 1204 registration ───┴─► 1206 versioning ─► 1207 access control ─► 1208 users ─┐
                                                            └─► 1205 data store ────────────────────────────────────────────────────────────────┤
                                                                                                    1209 cli+docs ◄─────────────────────────────┘
                                                                                                    ─► 1210 interop ─► 1211 guards ─► 1212 chain, review, records
```

## Safety case

Plan 0011's safety case (its `ARCHITECTURE.md`) holds unchanged for publication, locking, recovery and the mutation table. This plan adds:

- **Data-store writes** precede the head move and are content-addressed: a crash leaves at most unreferenced records, which Oak's data-store garbage collection removes; a record already present is not rewritten. Cutpoint `content-edit.after-data-store-write`.
- **Larger commits:** a reindex inside a batch, version storage and permission-store writes widen what one head move publishes; the dry run reports each, and the reopen verification covers them.
- **Guards** introduced by this plan, and plan 0011's, are each neutralized once (task 1211) and the observed failure recorded here.

### Guards

| Guard and production callers | Named regression | Neutralization | Observed failing result |
| --- | --- | --- | --- |

### Verification report

**`interop_full` chain (task 1212, 2026-12-10, pinned Sling 14 / Oak 1.90.0
image by digest).** A fresh `generate` (158 s, 52 945-node baseline), then
all 21 phases in `interop_full`'s order, each its own process on the
recorded fixture; every phase passed (per-phase seconds and counts in
`docs/interop.md`, "Recorded chain"). `content_edit` now includes
versioning case 19 (both directions) and the administrator move
(`OakConstraint0027`): 252 cases, 12 796 in-scope digest lines identical
on the first run.

That run's log showed one refusal froe named differently from Oak:
`U-refused-copy`, Oak `OakConstraint0030` (unique `principalName` index),
froe `UserValidator` 21. froe ran `AccessControlValidator`,
`UserValidator` and `PrivilegeValidator` before the synchronous indexes;
Oak runs the security validators after `IndexUpdate` and
`VersionablePathHook` (`write-content-edits.md` §1.6). Fixed in
`pipeline.rs` (their verdict is raised after the index pass), regression
`users::tests::validators::a_copied_user_meets_the_unique_index_before_the_validator`;
the interop case now asserts both codes. Rerun on a fresh `generate`:
`content_edit` passed in 1 554 s, 252 cases (173 saved, 78 refused by
both, one `R-version-op-order`), no finding, 12 805 digest lines, 1 037
synchronous Lucene enumeration lines and 8 483 data-store lines identical.

Refusals both sides make whose wording still differs (recorded, not
changed here): `R-refused-permission-store` — a `set` on
`/jcr:system/rep:permissionStore` fails Oak's session property-definition
check, while froe's operation-level `R-permission-store` (Constraint 41)
answers first; `I-5c` — Oak's `StackOverflowError` on a copy into itself,
froe's decided cycle refusal; `L19` — Oak's `ReadyOnlyBuilderException`,
named by froe as its supertype `UnsupportedOperationException`.

### Review
