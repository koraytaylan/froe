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

Task 1211 neutralized each guard once: in an isolated copy, only that guard
was disabled (a switch on the guard's own condition, so one build served
every run), the in-crate suites around it ran (`writer::content_edit`, and
for the Lucene rows `index::lucene` and
`writer::content_edit::index_maintenance`), and the failure is quoted from
the run's log. Plan 0011's guards — among them `R-system-protected`,
`R-permission-store`, `R-merge-conflict` and malformed input — are in its
own table. A rule raised at
many sites (`R-ac-api`, `R-um-api`, `R-user-validator`, `R-ac-validator`,
`R-external-blob-store`, `R-analysis-undecidable`) is neutralized at the
named site, or at the call that runs every check of it. A row whose quote
names a different refusal is defence in depth and says so. Regressions
marked *new* were written by task 1211, because no existing test failed
with the guard disabled.

| Guard and production callers | Named regression | Neutralization | Observed failing result |
| --- | --- | --- | --- |
| A `--generated` value must fit its kind: a lower-case UUID, a JCR date or epoch milliseconds, a 64-bit integer (a counter seed included), a 21-character node name, a 16-digit hex salt, a 32-digit hex `uniqueKey` (`format::decode::generated::decode_entry` → `misfit`) | `generated_values_are_read_from_entries_and_from_an_outcome` | `misfit` answers fit for every value | `called Result::unwrap_err() on an Ok value: [GeneratedValue { path: ContentPath("/n"), property: "jcr:uuid", kind: Identifier, value: "not-a-uuid" }]` |
| A pinned value that does not fit where the batch uses it refuses the replay (`SessionValues::check_pins`, the conflict) | `a_replay_creates_the_same_authorizable` | The recorded conflict is ignored | `the replay was accepted` (`creation.rs:409`) — the first conflicting pin, a node name moved to another path, was replayed. |
| A pinned value the batch never uses refuses the replay (`SessionValues::check_pins`, the unused entry) | `a_replay_creates_the_same_authorizable` | The unused-entry test is ignored | `expected a pinned-value refusal, got Ok(StagedBatch { … })` |
| The apply writes exactly the values the confirmed plan showed (`write_and_publish`, comparing `staged.generated` with the plan's) | `values_generated_under_the_lock_other_than_the_plans_are_refused` (*new*: the apply replays the plan's draws, so the test removes the plan's random `jcr:uuid`) | The comparison is ignored | `values the plan did not show were published: EditOutcome { head_before: …, head_after: … }` — a fresh `jcr:uuid` the plan never showed was published. |
| The same comparison covers every value the review found drawn outside the log (plan 0012 review, F3): the approximate counters' `counter-seed`, each Lucene file's `unique-key` and `jcr:lastModified` (`SessionValues::with_counter_random`, `unique_key`, `epoch_time`) | `a_replay_writes_the_counters_and_index_files_byte_for_byte` (*new*) | The pinned counter seed is ignored (a fresh seed drawn) | `Store(InvalidFormat { details: "the batch generated other values under the lock than the plan shown; refusing before any record is published" })` — the apply drew other counters than its plan. |
| The apply creates exactly the binaries the confirmed plan showed (`write_and_publish`, comparing `staged.created_binaries` with the plan's; `write_unpublished_binaries` for a batch that changes nothing) | `binaries_created_under_the_lock_other_than_the_plans_are_refused` (*new*, F4) | The comparison is ignored | `a binary the plan never showed was created: EditOutcome { head_before: …, head_after: … }` — a file changed after the plan was published as its new content. |
| The dry run's `StagedSegments` refused to read back a bulk segment it wrote (`binary segment … was written by the dry run and not kept in memory`) | `a_binary_past_one_bulk_segment_is_read_back_and_extracted`, `an_index_file_past_one_bulk_segment_is_read_by_the_next_commit`, `a_dry_run_keeps_binary_content_out_of_memory_and_reads_it_back` (*new*, F1) | Spilled segments are not read back | `R-store: froe does not index /content/large/jcr:data as Oak does: … segment … not found in any archive`; `the batch commits: Store(InputOutput(… SegmentNotFound …))` — **removed: reproduced.** Bulk segments are spilled to an owner-only temporary file and read back. |
| `R-ac-workspace`: no permission root for workspace `default` (same caller) | `a_missing_permission_root_is_refused` | The missing-root test is ignored | `expected a refusal, the batch was accepted` |
| `R-ac-api`, at the site refusing a target that is itself access-control content (`access_control::policies::check_target_node`) | `the_session_api_refuses_what_its_calls_throw` | `defines_access_control_content` is ignored | `{"op":"add-ace","path":"/content/acl/rep:policy",…}: OakAccessControl0005: Access control policy within access control content` — `left: "R-ac-validator"`, `right: "R-ac-api"`: refused by the validator at the commit instead — defence in depth; the guard's contribution is Oak's API exception rather than its validator's. |
| `R-ac-not-controllable`: a `rep:policy` child without the mixin (`access_control::policies::read_policy`) | `a_policy_child_without_the_mixin_is_not_controllable` | The colliding-child test is ignored | `left: "R-ac-validator"`, `right: "R-ac-not-controllable"` — defence in depth, as above. |
| `R-ac-principal`: a principal-based edit for a principal that is not a system user below `/home/users/system/sling` (`access_control::principal::system_user`) | `principal_operations_refuse_what_oak_does_not_offer` (*strengthened*: a principal with no user at all is refused whatever the type test does; the test now also asserts a regular `rep:User` with the principal below the root is refused) | The `rep:SystemUser` type test (and the missing-root test) is ignored | `expected a refusal, the batch was accepted` — a principal policy was written for a regular user. |
| `R-ac-validator`: `PolicyValidator`'s and `AccessControlValidator`'s codes (`pipeline` → `access_control::validator::validate`, every commit) | `the_pipeline_refuses_what_the_validators_refuse` | The `validate` call is skipped | `expected a refusal, the batch was accepted` |
| `R-user-validator`: `UserValidator`'s, `ExternalIdentityValidator`'s and the token provider's codes (`pipeline` → `users::validators::validate`, every commit) | `an_authorizable_is_removed_with_its_subtree_but_never_admin`, `paths_outside_the_roots_are_refused`, `external_identities_are_protected`, `the_admin_cannot_be_removed_even_in_a_folder`, `tokens_are_the_token_provider_s` | The `validate` call is skipped | `expected a refusal, the batch was accepted` (each of the five) |
| `R-um-api`, at `checkValidId`'s existing ID (`users::creation::check_valid_id`) | `identifiers_and_principals_are_unique` | The committed-ID lookup answers none | `left: "IndexUpdate"`, `right: "R-um-api"` — the commit's unique `uuid` index refuses it instead: defence in depth; the guard's contribution is Oak's `AuthorizableExistsException`. |
| `R-um-duplicate`: an ID or principal created twice in one batch (`users::creation::check_valid_id`, `check_valid_principal`) | `identifiers_and_principals_are_unique` | The live-creation lookups answer none | `left: "IndexUpdate"`, `right: "R-um-duplicate"` — defence in depth, as above; the guard names the creation and the property. |
| `R-um-path`: an intermediate path cut inside a supplementary character (`users::creation`) | removed: reproduced — the cut keeps a lone surrogate as a Java-only name settled as Oak's commit settles it (`tree::java_names`), pinned by `users::tests::java_names` (stored `?abc` as the only child, `OakConstraint0021` among several, the disconnected object after a root flush, the lookup flushes — a second creation's `OakConstraint0001`, a later write's leaf rebuild, an emptied second folder's `OakConstraint0027` over a map root — and a flush inside `setProperty`; expected values from the image) and `a_pair_splitting_a_character_names_a_node_only_java_holds` | — | — |
| `R-um-java-order`: two entries of one name and hash in one leaf of an authorizable root's child map, a cut folder's and a namesake's, merged from a branch | removed: reproduced — `entries_of_one_name_merged_into_a_leaf_order_a_stored_value_first` (the image's `OakConstraint0021` at `/home/users/?abc/cut`, TIE1–TIE6) and `a_merged_leaf_keeps_both_entries_in_record_order` (saved, both entries kept, the stored value's record first and found, as the image's TIES2 draw): `tree::oak_map::leaf` orders tied entries by record identifier (stored first, new in write order), `RecordWriter::order_segments_after` draws the commit's segments after the stored values' and in order, `tree::write` writes the tied root's children in storage order; `MapRecord.getEntry`'s interpolation search is `content::map::interpolation_search` | — | — |
| `R-um-hash-order`: a member set whose `HashMap` would treeify a bucket (`users::membership::update_members`, the members-list chunks, `calls::write_impersonators`) | removed: reproduced — the tree-bin order is pinned by `members_that_treeify_a_bucket_follow_the_tree_bin_order`, `overflow_chunks_that_treeify_a_bucket_follow_the_tree_bin_order` and `impersonators_that_treeify_a_bucket_follow_the_tree_bin_order` (expected values from the image's JDK 21.0.10) | — | — |
| `R-um-member-tiebreak`: overflow nodes tie after the session changed `rep:membersList` (`users::membership`) | removed: reproduced — `a_tie_between_overflow_nodes_follows_the_session_child_order` (the session builder's `getChildNodeNames()` order since the last root flush; a group lookup by ID flushes) | — | — |
| `R-copy-version-storage` (`pipeline::versioning::check_copy_source`) | removed: reproduced — `copies_out_of_version_storage_fail_as_oak_fails_or_copy` asserts the labels node is copied | — | — |
| `R-version-restore`: a restore needing a chained restore of a versioned child whose node is gone (`version::restore::restore_children`) | removed: reproduced — `version::tests::chained` (the chained restore, `OakVersion0004`, a removed history's `NullPointerException`) | — | — |
| `R-version-op-order`: an explicit version operation after a content operation (`version::operations::check_operation_order`) | removed: reproduced — `a_version_operation_after_content_commits_after_the_save` (a save boundary; automatic versioning per phase) | — | — |
| `R-lock`: a version operation on a locked node (`version::operations`) | removed: reproduced — Oak's `checkNotLocked` (`LockException`) in `version::operations::check_not_locked`, asserted by `only_checkout_and_restore_honour_a_lock` and `a_deep_lock_on_a_lockable_ancestor_locks_the_versionable` | — | — |
| `R-type-constraint`: a constraint pattern past the regex port's bounds (`TypeEditor`'s value-constraint check) | `constraints_froe_cannot_decide_are_refused_by_rule` (*new*) | `ConstraintError::Unsupported` passes the value | `left: "accepted"`, `right: "R-type-constraint"` |
| `R-external-blob-store`, a `BINARY` range over an external id without `#length` and no data store (same check) | `constraints_froe_cannot_decide_are_refused_by_rule` (*new*) | `ConstraintError::ExternalBlobStore` passes the value | `left: "accepted"`, `right: "R-external-blob-store"` |
| `R-external-blob-store`, new binary content into a store with an external blob store and no `--data-store` (`tree::binary`, `NewBinaries::Refused`) | `a_file_binary_is_streamed_and_reported`, `a_batch_writes_its_records_and_a_store_with_references_then_needs_the_data_store` | The refusal test is ignored | `a new binary was accepted`; `a new binary was accepted without the data store: EditOutcome { … }` |
| `R-external-blob-store`, a `--data-store` whose id form or records do not match the store (`DataStore::open` → `check_existing`) | `the_configuration_is_checked_against_the_store` (also the data-store batch test above) | `check_existing` accepts every store | `a mismatched id form was accepted: ()` |
| `R-no-primary`: the repository scan meets a typeless node whose candidate defaults disagree — removed: reproduced (the scan's registry iterates in the in-memory `HashMap` order `system::compile` records) | `a_scan_takes_the_first_default_in_the_in_memory_registrys_hash_order`, `within_one_bucket_a_types_own_definition_precedes_a_merged_one`, `property_definition_lists_iterate_in_the_in_memory_hash_order` (property lists, and every commit that changes the types, read the same order); interop R-5 | — | — |
| `R-privilege-depth`: a stored aggregation deeper than 1024 (`system::privileges::is_circular`, `resolve_aggregates`) | `a_stored_aggregation_past_the_depth_bound_is_refused` (*new*) | The depth test is ignored at both | `expected a refusal, got Ok(())` — the 1034-deep chain was followed to its end. |
| A duplicate key found by a rebuild in the batch (`index_maintenance::rebuild`, `IndexUpdate` constraint 30) | `f4_a_rebuild_that_reaches_a_unique_key_twice_fails`, `f4_a_rebuild_duplicate_lists_the_paths_in_oaks_traversal_order`, `f4_a_rebuild_reports_the_first_duplicate_in_oaks_key_set_order` | `first_duplicate_in_order` answers none | `left: "other the unique index key \"same\" names 2 nodes (/content/a, /content/b), which Oak refuses to commit"` and `expected a refusal, got Err(Store(DuplicateUniqueKey { … }))` — the index writer's own check refuses it as a store error: defence in depth; the guard's contribution is Oak's failure with Oak's path order. |
| `R-java-stack-depth`: a Lucene `function` nested past 1000 (`index_maintenance::fulltext`, `hybrid`) | `a_function_nested_past_the_bound_is_refused_as_a_question_of_java_stack_depth` (also `a_synchronous_definition_builds_functions_dynamic_boost_and_similarity_tags`) | `is_nesting_beyond_bound` is ignored at both | `left: "IndexUpdate IllegalArgumentException"`, `right: "R-java-stack-depth …"` — reported as an Oak failure froe cannot vouch for. |
| `R-merge-scheduling`, the suggester's near-real-time last merge whose order against `close` changes the bytes (`index::lucene::incremental::merge::maybe_merge`) | removed: produces Oak's **merge-thread-ahead** interleaving (`merge`'s "merge thread's schedule": the last merge, and every merge its completion finds, commits before `close`; `SerialMergeScheduler`'s bytes, `Race.java`'s `delay=0` order) — `deletes_reaching_the_merge_and_the_rest_follow_the_merge_thread` (`s6`), `a_segment_the_merge_empties_is_dropped_from_it` (`s3`), `a_merge_whose_segments_the_deletes_all_empty_writes_nothing` (`s4`), `a_merge_the_last_one_s_completion_finds_runs_ahead_of_close` (*new*, image fixture `s8`: the cascade `_j`, `_k`), all byte for byte against the image | — | — |
| Review fix: the NRT cascade of merges before the last, merging segments left out of the policy (`merge_policy::tiered`/`log`) | `merging_segments_are_left_out_as_lucene_leaves_them` (*new*); the suggester byte comparisons `s1`–`s7` | `tiered` keeps the merging segments eligible | `left: 2`, `right: 1`; and `s5 close 22: invalid segment-tar data: merge segment _a is gone` — the running merge's segment chosen again |
| Review fix: `mergePolicy` read as `ConfigUtil` reads a string and matched with `equalsIgnoreCase` (`fulltext_incremental::merge_policy_of`, `MergePolicyKind::from_definition`) | `the_policy_name_is_compared_as_java_equals_ignore_case_does`, `the_policy_is_any_single_value_read_as_its_string`, `a_multi_valued_policy_fails_as_config_util_does` (*new*; cases checked against JDK 21.0.10 in the image) | ASCII case folding | `failed: mıtigated` — `left: Tiered`, `right: CommitMitigating` (both tests) |
| Review fix: `suggestUpdateFrequencyMinutes` read as `Math.toIntExact(getValue(LONG))` (`suggest_maintenance::frequency_minutes`) | `the_frequency_is_read_as_config_util_reads_an_int`, `the_frequency_fails_where_math_to_int_exact_and_get_value_throw` (*new*) | The property is not read (the default 10) | `left: Ok(10)`, `right: Ok(5)` for the string `"5"` |
| Review fix: `EdgeNGramTokenFilter` gives an empty token no gram (`incremental::suggester::edge_grams`) | `an_empty_token_gives_no_gram_and_passes_its_increment_on` (*new*; `Edge.java` in the image printed `[a] 3`, `[ab] 0`) | The empty-token check is dropped | `left: ["", "a", "ab", ""]`, `right: ["a", "ab"]` |
| Review fix: `dirListing` in Oak's concurrent-set order (`writer::index::lucene_directory::listing`, `java_hash::concurrent_set`) | `lucene_file_names_iterate_as_jdk_21_does`, `colliding_names_iterate_as_jdk_21_does_through_tree_bins` (*new*; JDK 21 orders from `ChmProbe.java` in the image), `a_fresh_directory_lists_its_files_in_hash_order` (`SugProbe` `s1/5`), `an_unchanged_set_keeps_the_stored_order` | `fresh_order` sorts by name | `left: ["_0.cfe", "_0.cfs", "_0.si", "segments.gen", "segments_1"]`, `right: ["_0.cfe", "_0.si", "_0.cfs", "segments_1", "segments.gen"]` |
| `R-merge-scheduling`, a merge found after a flush before `close` (`index::lucene::incremental::session::relieve`) | removed: produces Oak's **merge-thread-ahead** interleaving (the merge, its `_mergeInit` applying the buffered deletes and pruning the packets — `BufferedUpdatesStream` modelled packet by packet — and every merge its completion finds, commit before Oak's next call) — `a_merge_found_after_a_flush_runs_ahead_of_the_writer` (*new*, image fixture `ram/ahead`: files and per-call delete bytes of the image's `ConcurrentMergeScheduler(1, 1)` with the caller waiting for the merge thread, identical to `SerialMergeScheduler`'s; the plain scheduler's run wrote the other order) | — | — |
| `R-external-blob-store`, a Lucene index file in a store with an external blob store and no `--data-store` (`index_maintenance::suggest_maintenance::external_directory_guards`, every `:data`/`:suggest-data` write) | `an_unnamed_external_blob_store_refuses_lucene_files` (*new*) | The unnamed-store test is ignored | `expected a refusal, got Ok(())` — the files were written into segments, where Oak's `BlobStoreBlobFactory` puts them in the blob store. |
| `R-lucene-transient-upload`: with `--data-store`, a file Lucene deletes before the commit would be a record | removed: produces Oak's **copier-after-delete** interleaving (`writer::index::lucene_data_store`'s "copier's schedule": the copy-on-write copier reaches each such file after Lucene deleted it — no record, no tracker line; the same schedule `lucene_directory::listing` replays) — `a_deleted_file_a_record_would_hold_gets_no_record` (*new*: the reported uploads equal the image's own `IndexCopier` held until `IndexWriter.close`, `copier/EXPECTED.txt` `lazy`; the `eager` run shows the other outcome) | — | — |
| `R-lucene-active-deletion`: with `--data-store`, a Lucene `:data` file marked `unsafeForActiveDeletion` on any index path Oak's `IndexPathService` lists (same caller, `writer::index::lucene_data_store::active_deletion_marking`) | `a_store_marked_unsafe_for_active_deletion_is_refused` (*new*) | The marking found is dropped | `expected a refusal, got Ok(())` |
| `R-lucene-active-deletion`, the index paths cannot be listed (node-type index unusable), so a raised flag leaves no mark (same function) | `a_store_whose_index_paths_oak_cannot_list_is_refused` (*new*) | The unusable branch answers no marking | `expected a refusal, got Ok(())` |
| `R-external-blob-store`, offline: `froe index reindex`'s Lucene arm and `froe index import` in a store whose archives reference external binaries **without `--data-store`** (`writer::index::lucene_data_store::refuse_without_data_store`, from `prepared::plan_lucene` and `lucene_import::plan::build_plan`); with it the files are reproduced — `a_reindex_writes_every_lucene_file_through_the_data_store`, `a_cycle_uploads_its_definitions_in_its_reindex_map_order`, `an_import_uploads_in_its_lane_map_and_listing_order` | `a_reindex_in_a_store_with_an_external_blob_store_needs_its_data_store`, `an_import_writes_every_lucene_file_through_the_data_store` (*new*, through `plan_reindex`/`reindex` and `plan_lucene_import`/`lucene_import`) | The reference test answers false | `expected a refusal` at both entry points of both commands |
| `R-lucene-transient-upload`, offline: `froe index reindex --data-store`, a compound segment's per-format file a record would hold (`lucene_reindex::rebuild_lucene_index_into`) | removed: produces Oak's **copier-after-delete** interleaving, as on the content-edit path — `a_compound_part_a_record_would_hold_gets_none` (*new*: records and tracker lines for the `:data` files alone, in the image's `lazy` upload order) | — | — |
| `R-lucene-active-deletion`, offline: `froe index reindex --data-store` over a marked `:data` file or index paths Oak cannot list — the async indexer takes the collector's callback; the importer's `BlobDeletionCallback.NOOP` never marks (`prepared::plan_lucene`) | `a_store_whose_index_paths_oak_cannot_list_refuses_the_reindex` (*new*) | The plan's check is skipped | `expected a refusal` |
| `R-lucene-ram-flush` (`index::lucene::incremental::session::decided`) | `a_flush_the_reference_size_decides_is_refused`, `an_apply_all_the_reference_size_decides_is_counted_and_refused` | `decided` accepts parting decisions | `expected the refusal, got Ok(SessionOutcome { written: {"_0.cfe": …` |
| `R-merge-mitigated` (`index::lucene::incremental::merge_policy::find_merges`) | `the_mitigated_policy_refuses_only_the_merges_the_clock_decides` | The below-20-segments refusal is skipped | `the clock decides: [[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]]` — a merge selected where the clock decides. |
| `R-tika-undecidable` (`index::lucene::documents::extraction`) | `a_parse_the_consumer_heap_decides_is_refused` (*new*: an AFM `StartCharMetrics` count the heap decides) | An undecidable parse is indexed as `TextExtractionError` | `accepted` |
| `R-tika-config`: a definition with its own `tika/config.xml` (`index::lucene::documents::binaries`) | `a_definition_with_its_own_tika_configuration_is_refused` (*new*) | `PropertyPlan::Refused` extracts nothing | `accepted` |
| `R-tika-gap` (formerly `index::lucene::documents::extraction`) | none could reach it | An unsupported parse indexed as `TextExtractionError` | **Removed because unreachable.** Neutralized, no regression failed: no production code constructed `ExtractionError::Unsupported` (OneNote's `Fault::Refused` was made only from an `Unsupported` halt; MIF's "Unsupported MIF File" is `Halt::failed`, Tika's own exception), and the rule's other site, `TextExtractor::new` behind the canonical text-type test, cannot fail. The variant, `Halt::unsupported`, `Fault::Refused` and the rule were then deleted; the text-path call is an `expect`. |
| `R-analysis-undecidable`, at the n-gram tokenizer's buffer past what the heap is vouched for (`analysis::custom::tokenizers::ngram`) | `an_analyzer_the_consumer_heap_decides_is_refused` (*new*) | The buffer bound is ignored | `accepted` — a 32 Mi-unit buffer allocated where Oak's outcome is its JVM's heap. |
| `R-analysis-undecidable`, at a Hunspell affix condition past the regular-expression port's bounds (`language::hunspell::dictionary`, now `BuildError::Undecidable`; `custom::filters::language_filters::read_through`) | `an_affix_condition_past_the_bound_is_refused_as_undecidable` (*new*) | The bound answers the former `BuildError::Configuration` | `the hunspellstem factory's inform answered the regular expression exceeds froe's nesting bound, past which Java's outcome depends on its JVM: …` — `read_through` now proves no other configuration error reaches `inform`, so the neutralized build panics there instead of refusing. |
| A default stop set every `(Version)` analyzer constructor names is carried (`analyzers::stop_sets::file_units`, formerly an `AnalysisError::Unsupported` refusal, now an `expect`) | `every_default_stop_set_is_carried` (*new*) | The Thai recipe names a path the port does not carry | `the default stop set org/apache/lucene/analysis/th/missing.txt is carried` (panic), in that test and in `analyzers_language_match_the_image`. |
| Every `org.tartarus.snowball.ext.*Stemmer` the bundle holds is a ported program, so `inform` never meets the build's unknown-language answer (`language_filters::read_through`, formerly a refusal) | `every_snowball_class_of_the_bundle_is_a_ported_program` (*new*) | `program("Kp")` answers none | `Kp` (the assertion), and `every_embedded_program_parses`: `embedded`. |
| `R-hyphenation-xml` (`analysis::custom::filters::compound::hyphenation`) | `external_subsets_behind_other_urls_open_as_in_the_image` (also `grammars_load_as_in_the_image`, `grammar_structure_matches_the_image`, `grammar_versions_and_encodings_match_the_image`) | An XML read froe does not reproduce is skipped | `http://localhost/x` — `left: "OK"`, `right: "unsupported"`; and `23 of 2280 differ: nested-03 image java.net.UnknownHostException: rel%20ease port OK` |
| `x-JISAutoDetect` reads settle (`hyphenation::load`, `xml::decode::remember`; formerly the `R-hyphenation-xml` refusal after 16 runs and for reads that would not settle, now an assertion): what each cut-dependent reader's reads gave is kept by its occurrence in the parse | `each_cut_dependent_reader_keeps_what_its_reads_gave`, `a_reader_whose_reads_gave_what_it_was_decoded_with_cannot_diverge` (*new*) | The decoding looked up for occurrence 0 whatever the occurrence | `left: Some([1])`, `right: Some([2])` |
| External DTD text holds no reference, conditional section or open markup at its end (`xml::subset::EXTERNAL_TEXT`; formerly the `R-hyphenation-xml` refusals of a parameter entity reference naming the declared entity, one in an entity value outside the internal subset, and an external subset ending inside a declaration or ignored section, now `unreachable!`/assertions) | `external_dtd_text_meets_no_reference` (*new*: every file, directory listing and module image resource of the image and the bundled DTD as the external subset and a parameter entity, XML 1.0 and 1.1) | The reference hook also notes references made in the internal subset | `pe10 file:///opt/java/openjdk/NOTICE: … The markup declarations contained or pointed to by the document type declaration must be well-formed.` (and every other `pe` context) |
| No parse reads past the bytes the image's data carries, and a partly carried file is read with `UTF8Reader` without a text declaration (`xml::loads::raise`, `xml::decode::decode_carried`, `xml::entities::switch_entity_encoding`, `xml::input::at_end`; formerly the `R-hyphenation-xml` refusals of "a file the image's data carries in part", now `unreachable!`/assertions). `ImageFiles` now carries whole a file with markup before its stop (four resources) | `partly_carried_resources_hold_no_markup_before_their_stop` (*new*), with `image_files_load_as_in_the_image` | The image data as carried before (`freetype.md` partly) | `/opt/java/openjdk/legal/java.desktop/freetype.md: markup before its stop at 11466` |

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

That run left three refusals that both sides make but name differently.
A follow-up fixed each one with evidence from the image:

- **`R-refused-permission-store`.** Every item below
  `/jcr:system/rep:permissionStore` is protected by `rep:PermissionStore`
  and `rep:Permissions`. froe now lets the session refuse these first
  (`ConstraintViolationException`), as Oak does, for each of the 15
  operations the image was checked against. `R-permission-store`
  (Constraint 41) remains only where Oak's own first failure is the
  validator: removing the store, or changing its own type or mixins.
  Regression:
  `access_control::tests::store_operations::the_session_fails_first_and_the_validator_judges_the_rest`.
- **`I-5c`.** The image measured 1 497 recursion levels on a 512 KiB stack
  and 14 734 on 4 MiB, and larger stacks only ran longer. The recursion has
  no bound, so this is Oak's own failure and not a stack-depth decision.
  froe reports `java.lang.StackOverflowError`.
- **`L19`.** froe reports `ReadyOnlyBuilderException`, Oak's exact class.

The same follow-up removed two decided refusals, because Oak's results in
both cases are deterministic, and froe now reproduces them:

- **`R-ac-root`.** The permission diff now follows `MapRecord.compare`
  order (`content::map::compare`). Of two removals keyed `""`, the
  repository policy's survives.
- **`R-ac-collision`.** froe now promotes the first collision child in
  `getChildNodeNames` order and re-attaches the others below it.

The regressions for both use expectations taken from the image:
`removing_a_hash_node_promotes_its_first_collision_child_as_oak_does` and
`losing_principals_at_the_root_and_the_repository_together_keeps_the_later_removal`.
Both rules have left the guard table, and interop cases `A12` and `A13`
cover them.

The content_edit rerun, on a fresh `generate`, passed in 1 592 s:

| Measure | Result |
| --- | --- |
| Cases | 259: 178 saved by both, 81 refused by both, one `R-version-op-order` |
| Findings | none |
| Digest lines identical | 12 815 |
| Synchronous Lucene enumerated lines identical | 1 037 |
| Data-store lines identical | 8 489 |

**Combined pass on develop `137b06b`.** This pass included every review
fix so far. It took four runs, each from a fresh `generate`. Each of the
first three found one difference, and each was fixed with a regression
(details in `docs/interop.md`):

- **`U16`.** A user-manager lookup is a query, and a query flushes a
  session that has pending changes (`MutableRoot.getQueryEngine`). The
  flush gives the tied overflow node the stored child order.
- **`LI-large-segment`.** With `suggestUpdateFrequencyMinutes` 0, every
  commit of the batch rebuilds the suggester, even though froe's clock
  reads one instant for the whole batch.
- **`FDS-2`.** The reindex commit's `:index-definition` has no `seed`; Oak
  gets it from its own later heartbeat commit. The new harness case
  `FDS-3` makes one more commit on the froe side too.

The fourth run passed in 1 586 s:

| Measure | Result |
| --- | --- |
| Cases | 284: 195 saved by both, 89 refused by both; plus FDS-1 to FDS-3 |
| Findings | none |
| Digest lines identical | 16 217 |
| Synchronous Lucene enumerated lines identical | 414 403 |
| Incremental directory files equal to Oak's | 73 |
| Data-store lines identical | 9 013 |
| `R-lucene-transient-upload` refusals | 0 |

FDS-2's exemption for files that vary now covers only the digits of each
`.si`'s `timestamp` diagnostic. That value is Oak's flush-time
`System.currentTimeMillis()`, which Oak stores only inside the file.
`segments_N`, `.cfs`, `.cfe` and every other `.si` byte equal Oak's.

### Review

The frozen range is `a07ba1d..6166e59`. It runs from the seven
specifications to the commit that recorded the 2026-12-10 `interop_full`
pass. One independent pass reviewed it against the pinned Oak 1.90.0
sources. **The review's own report is not in the repository.** This
section reconstructs it from the commits that fixed its findings and from
the guard table above. The findings are numbered F1 to F5, and F5 has two
parts. The record does not show whether the pass found anything it did not
number.

**F1 — the dry run's binaries.** The dry run's `StagedSegments` did not
keep the bulk segments it wrote. A batch that read back a large binary or
index file it had written could not be planned. Fixed in `a3ae42c`: bulk
segments spill to an owner-only, unlinked temporary file and are read back
from it, so memory stays bounded. Regressions:
`a_spilled_bulk_segment_reads_back_and_leaves_no_file`,
`a_dry_run_keeps_binary_content_out_of_memory_and_reads_it_back`,
`a_binary_past_one_bulk_segment_is_read_back_and_extracted` and
`an_index_file_past_one_bulk_segment_is_read_by_the_next_commit`.

**F2 — Lucene files and the data store.** With `--data-store`, Lucene
index files did not follow `DataStoreBlobStore.writeBlob`'s rule. Fixed in
`f8892de5`. Every index file, whatever its size, is written by that rule:
a `0x` id up to the minimum record length, a record past it. The files are
reported after the content's binaries, in Lucene's close order, so the
blob-id tracker lists them as Oak's copier uploads them. The directory
reader also opens external chunks. Regressions:
`every_lucene_file_goes_to_the_data_store_whatever_its_size` and
`a_file_past_the_minimum_record_length_is_a_record_read_back_from_the_store`.
The same commit added three refusals, `R-external-blob-store` for Lucene
writes, `R-lucene-transient-upload` and `R-lucene-active-deletion`, with
`an_unnamed_external_blob_store_refuses_lucene_files` and
`a_store_marked_unsafe_for_active_deletion_is_refused`. `e769fe5`
finished the follow-ups. It puts the index files in tracker order after
the session's binaries of the same save, extends
`R-lucene-active-deletion` to every path Oak's `IndexPathService` lists,
and refuses offline reindex and import in a store with external binaries
and no data store. `d67810e` later removed `R-lucene-transient-upload`.
froe now writes Oak's copier-after-delete interleaving, regression
`a_deleted_file_a_record_would_hold_gets_no_record`.

**F3 — values drawn outside the log.** Three kinds of value were drawn
without being recorded: the approximate counters' random draws, each
Lucene file's `uniqueKey`, and `jcr:lastModified`. So a plan, its apply
and a `--generated` replay could write different bytes. Fixed in
`a3ae42c`. The counters draw from one `java.util.Random` seeded by a
generated `counter-seed`, and the Lucene values are generated values under
the batch clock. Regressions:
`a_replay_writes_the_counters_and_index_files_byte_for_byte` and
`a_seeded_counter_replays`. The guard table's row "plan 0012 review, F3"
records the apply's comparison of those values.

**F4 — when binaries are written.** Data-store records were not written
when the operation created the value, as `ValueFactory.createBinary` does.
Fixed in `a3ae42c`. Each new binary's record is written as its operation
creates it, every created id is tracked in creation order, and the apply
refuses binaries its plan did not show. A batch that changes nothing still
writes its binaries. Regressions:
`every_created_binary_leaves_its_record_and_tracker_line` and
`binaries_created_under_the_lock_other_than_the_plans_are_refused`.

**F5 — two messages.** Both fixed in `f8892de5`. (a) The
index-lifecycle failure F-3 (`write-index-lifecycle.md` §8) now carries
`, definition <AbstractNodeState.toString>`, as Oak's message does.
Regression: `f3_names_the_definition_as_oak_prints_it`. (b) The hybrid
unique check names the first violated key in `HashSetValuedHashMap`
order, as the pinned image does. Regression:
`a_hybrid_unique_check_reports_the_first_violated_key_in_oaks_order`.

**The Lucene merge, suggester and `dirListing` fixes** (`99622bc`, the
"Review fix" rows of the guard table):

- The suggester's near-real-time merge cascade before the last merge now
  leaves the merging segments out of the policy, as Lucene does.
  Regressions: `merging_segments_are_left_out_as_lucene_leaves_them` and
  `a_merge_whose_init_applies_the_commit_s_deletes_is_written`. That
  commit kept the last merge's race with `close` as a refusal.
  `d67810e` replaced the refusal with Oak's merge-thread-ahead
  interleaving, regression
  `deletes_reaching_the_merge_and_the_rest_follow_the_merge_thread`.
- `mergePolicy` is read as `ConfigUtil` reads a string and compared with
  `equalsIgnoreCase`. Regressions:
  `the_policy_name_is_compared_as_java_equals_ignore_case_does`,
  `the_policy_is_any_single_value_read_as_its_string` and
  `a_multi_valued_policy_fails_as_config_util_does`.
- `suggestUpdateFrequencyMinutes` is read as
  `Math.toIntExact(getValue(LONG))`. Regressions:
  `the_frequency_is_read_as_config_util_reads_an_int` and
  `the_frequency_fails_where_math_to_int_exact_and_get_value_throw`.
- `EdgeNGramTokenFilter` gives an empty token no gram. Regression:
  `an_empty_token_gives_no_gram_and_passes_its_increment_on`.
- `dirListing` is written in the order Oak's `OakDirectory` set iterates,
  JDK 21's `ConcurrentHashMap.newKeySet()`. Regressions:
  `a_fresh_directory_lists_its_files_in_hash_order`,
  `an_unchanged_set_keeps_the_stored_order` and
  `new_files_join_the_reopened_set_and_deleted_ones_leave_it`. The
  set-order tests the guard table names,
  `lucene_file_names_iterate_as_jdk_21_does` and
  `colliding_names_iterate_as_jdk_21_does_through_tree_bins`, were
  replaced when `98b15b5` rebuilt `java_hash` clean-room. The
  `concurrent_set_*` tests in `java_hash/probe_tests.rs` now carry the
  order.

**Other fixes after the freeze.** The same close-out reproduced Java and
segment-store orders that the range had refused as decided refusals. These
include tree-bin member orders, the scan's default type, version locks and
chained restores, the unique-key report order, cut authorizable paths,
root flushes, namesake map entries, and Oak's own exceptions for three
refusals. The commits run from `9f00e18` to `5119c20`. Each removed rule
is a "removed: reproduced" row of the guard table, with its regression.
The interop runs of the close-out found further differences, each
recorded with its fix and regression under Verification report:
`U-refused-copy`, `U16`, `LI-large-segment` and `FDS-2`.

**Found against Oak after the 2026-12-10 chain:**

- **`PropertyIndexCleaner` (`a61154d`, harness).** On a 600 s timer, Oak's
  cleaner switched the hybrid `froeSync` bucket once case `L17-values` had
  filled it. Under host load, the case-running Sling outlived the timer,
  and the comparison saw five lines that froe, by design, leaves to the
  lane. The compared Slings now boot with `propIndexCleanerIntervalInSecs`
  set to 0. Each boot checks through the web console that the setting
  holds and that the scheduler has no cleaner job. No froe code changed:
  the cleaner is a timer, not a commit hook (`docs/interop.md`,
  `content_edit`).
- **In-commit reindex document order (`067802e`).** `FulltextIndexEditor`
  adds a node's document when it leaves the node, and a commit's reindex
  diffs against an empty state. So Oak numbers the documents post-order,
  children in stored order. froe walked pre-order by name, and the
  nested definition's `_0.cfs` (`LD-nested-start`) held the same documents
  in another order. Regression:
  `the_post_order_walk_leaves_each_node_after_its_children_in_storage_order`.
- **Offline reindex document order (`a75b6a2`).** `froe index reindex`
  walked pre-order by name. `lucene_reindex` had re-keyed its comparison by
  `:path`, which hid the difference. The walk is now post-order, and the
  enumeration comparison requires the same document-number order.
  Regressions:
  `documents_are_numbered_as_the_editor_leaves_each_node_in_storage_order`
  and `the_comparison_refuses_the_same_documents_in_another_order`, plus
  the new interop cases `LO-start`, `LO-subtree` and `LO-reindex`.
- **Reindex `:status` uid (`c0e9841`).** `ReindexOperations.apply` removes
  `:status` before the rebuild, so `configureUniqueId` draws a fresh
  `uid`. froe kept the first build's. Found by `LO-reindex`. Regression:
  `a_rebuild_of_a_built_definition_draws_a_new_uid`.
- **Nested definitions in `froe index import` (known gap; found in the
  record review; fix in progress).** The import plan accepts a nested
  asynchronous Lucene definition. The apply then installs the rebuilt
  definition as `/oak:index/<last path element>`, and the original stays
  unchanged (`lucene_import::plan::plan_one`,
  `lucene_import::apply::rewrite_the_spine`). Reachable through
  `froe index dump` → `froe index import` of a nested definition, since the
  dump lists nested definitions. Found by reading the code; no test covers
  it yet.

Two later `content_edit` runs passed (`docs/interop.md`). The second, at
`f7bfba5`, includes every fix above except the import gap. `lucene_reindex`
also passed with the document-order comparison. The full `interop_full`
chain has not been rerun since 2026-12-10.
