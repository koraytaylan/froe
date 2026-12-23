# Safety case: parallel compaction

`froe compact` copies and verifies a node tree with up to eight threads
(`5cd2bc64` and the corrections that follow it). This is the safety case that
[`high-risk-changes.md`](high-risk-changes.md) requires. It covers only what the
threads changed. Planning, locking, journal rewriting and reclamation keep the
design described there and in [`compact.md`](compact.md).

## Scope and retention

* The copy must carry the same content as a sequential copy: every node,
  property, stable identifier, retained checkpoint and external binary
  reference. Only an expired checkpoint, or a subtree the operator chose to
  purge, may be absent.
* Record placement is not preserved. Two runs can write different archives.
* Until the journal names the copy, every file of the old store stays
  byte-identical.

## Authoritative state

One process holds `repo.lock` for the whole run. The workers read segments that
do not change and append to one sink. The sink has one lock; everything it
records about an archive (length, index, graph, binary references) changes under
that lock. No worker publishes anything. The thread that started the walk
publishes the head after every worker has ended.

## Order of writes

A segment must follow every segment it references, because recovery and
reclamation read an archive prefix as complete. One writer gave that order for
free. With several writers it rests on these rules:

1. A worker shows a rewritten node to the others only after its segment reached
   the sink (`graph_walk/worker.rs`).
2. A suspended node with a child that is finished but not yet shown cannot
   become complete in another worker.
3. The value, template and rewritten-value memos obey rule 1
   (`record_writer/reuse.rs`).
4. After an append fails, its archive takes no more segments: the file position
   no longer agrees with the index. Closing the archive removes the partial
   entry first (`tar_writer.rs`). Each refusal names the first cause, because the
   refusal of a second worker can be the error that is reported.
5. After an archive cannot be finished, the session takes no more segments and
   publishes no head (`store_writer/repository/writes.rs`, `publication.rs`).

## Mutation and fault table

| Boundary / cutpoint | Preconditions | Published or durable change | Returned error | Abrupt exit | Reconciliation |
| --- | --- | --- | --- | --- | --- |
| Segment append during the copy (`archive.fifth-segment-appended`) | Lock held; plan repeated under the lock | Segments of a generation nothing names | Journal unchanged. The partial entry is removed; the archive is closed with an index of its complete entries, or left empty if it has none. If the disk has no room for the index either, the archive has no index. `a_write_that_fails_among_several_workers_leaves_a_store_that_compacts`, `a_first_write_that_fails_leaves_a_store_that_compacts`, `a_failed_write_ends_the_archive_but_keeps_what_precedes_it` | Journal and old files unchanged; the new archive has no index. `a_crash_while_several_workers_write_leaves_the_old_head` | With an index, or empty: the next run compacts. Without an index, after a crash or an error: the next run refuses until index repair is authorized, then compacts |
| Change to the next archive | The full archive is written | Index, graph and catalogue of the full archive | The session refuses each later segment and head, and starts no archive. The archive can have no index. `a_failed_rotation_ends_the_session_before_another_archive_starts` | The archive has no index. No test stops the process here; on disk this is the state that the crash during an append leaves | Index repair, as for an archive without an index above |
| Copy complete, session verification | Every worker ended without error | None | Journal unchanged. `the_session_check_refuses_a_defective_copy` | As for the append | Next run retires the unnamed generation |
| Finished archives, pre-publication check (`cleanup.before-compacted-head-publication`) | Session verification passed | Archives complete and synced | Journal unchanged. `the_pre_publication_check_refuses_a_copy_the_session_check_passed`, `an_error_before_publication_leaves_the_original_store_intact` | `a_crash_before_publication_leaves_the_original_store_intact` | Next run retires the unnamed generation |
| Head published, final verification | Reclamation complete | Journal names the copy | Error names the defect. `the_final_check_refuses_a_defective_published_head` calls the check on a defective head; it does not run a compaction | Unchanged by the threads | See `compact.md` |

The append row was also exercised on real full disks, with small HFS+ and APFS
images on macOS and 60 KB to 2.5 MB free. In each of eight runs the journal did
not change and the next `froe compact` succeeded. With 60 KB free on HFS+, the
code before the partial entry was removed left a store that the next run
refused. `froe compact --yes` authorizes index repair by itself, so these runs
do not show whether an index was missing.

## Guard table

Each guard was disabled alone in an isolated copy of the source with its own
target directory, and the tests were run. The results are the observed ones.

| Guard and production caller | Named regression | Neutralization | Observed failing result |
| --- | --- | --- | --- |
| Result of a node goes to another worker only after publication (`Worker::resolve_elsewhere`) | `every_node_of_a_shared_graph_finishes_once_after_its_children` | Deliver at once | "a node completes after every child" (panic); 3 tests fail |
| Hold on a suspended node with an unpublished child (`Worker::suspend`) | same, and `a_shared_copy_equals_a_serial_copy` | No hold | "a node completes after every child" (panic); 5 tests fail |
| Publish before a worker waits (`holds_anything_back`) | `a_very_deep_chain_completes_without_recursion`, `a_shared_copy_equals_a_serial_copy` | Do not publish | "an acyclic graph completes"; the copy "could not finish every node it reached" |
| Count of workers after a failed thread start (`one_worker_fewer`) | `a_walk_completes_with_the_threads_that_start` | Keep the count | The test does not end in 150 s |
| Stop of all workers after a panic (`StopOnUnwind`) | `a_panic_in_any_worker_reaches_the_caller` | Ignore the panic | The test does not end in 150 s |
| Epoch follows the segment sequence (`CopyVisitor::publication_epoch`) | `segments_of_a_tangled_copy_follow_those_they_reference` | New epoch at each call | A segment "was written before" one "which it references" |
| Memo scope for each position (`CopyVisitor::memo_scope`) | `omissions_apply_only_where_a_serial_copy_applies_them` | One scope for all | Assertion on the copy fails |
| A waiting node keeps no children (`DetachedNode`) | `waiting_nodes_do_not_keep_their_children_and_idle_workers_receive_work` | The engine of `5cd2bc64` | "261256 children were kept at once" |
| Purge does not apply in a checkpoint (`CopyPlace::WithinCheckpoint`) | `omissions_apply_only_where_a_serial_copy_applies_them` | Apply it | Assertion on the copy fails |
| Scope of the filtered container (`FILTERED_CONTAINER_SCOPE`) | `a_filtered_checkpoint_container_is_no_other_nodes_copy` | No separate scope | Assertion on the retained checkpoints fails |
| A node is checked once, before its children (`WalkVisitor::check`) | `every_node_of_a_shared_graph_finishes_once_after_its_children` | Check at each enumeration | "checked once, even after a wait" |
| All workers stop after an error (`Worker::run`) | `a_failure_in_any_worker_ends_the_walk_with_its_error` | Drop the error | The walk reports a cycle instead of the error |
| A worker's segment lookup never serves another segment (`SegmentLookup::pack`) | `segments_that_share_a_slot_keep_their_own_indices`, `segments_of_a_tangled_copy_follow_those_they_reference` | Do not compare the segment | An index differs; a record "does not exist in segment" |
| Known segments need no shared lock (`SharedMemo::pack`) | `a_known_segment_needs_no_turn_at_the_shared_lock` | Always use the lock | "answered while the lock was taken": timeout |
| Cyclic copy names its record (`deep_copy_within_store`) | `a_copy_of_a_cyclic_tree_names_the_cycle` | No serial verification | The error does not name `/root/loop` |
| Shared memos hide records of an open segment (`RecordReuse::insert`) | `a_record_reaches_other_writers_only_after_its_segment`, `a_shared_copy_equals_a_serial_copy` | Publish at once | A segment "was written before" one "which it references" |
| Value memo is shared (`copy_visitors`) | `the_workers_of_a_copy_share_the_records_they_wrote` | Private memo | "the template and the short value": count differs |
| Template memo is shared | same | Private memo | Records of the two copies differ |
| Rewritten-value memo is shared | same | Private memo | Records of the two copies differ |
| No append after a failed append (`write_checksummed_segment`) | `a_write_that_fails_among_several_workers_leaves_a_store_that_compacts`, `a_failed_write_ends_the_archive_but_keeps_what_precedes_it` | Accept it | The next run refuses: the archive index names another segment than its entry |
| The partial entry is removed (`TarArchiveWriter::close`) | `a_failed_write_ends_the_archive_but_keeps_what_precedes_it`, `a_first_write_that_fails_leaves_a_store_that_compacts` | Keep it | The file lengths differ; the store "has no valid index and no recoverable segment" |
| An archive without a segment gets no index (`TarArchiveWriter::close`) | `a_first_write_that_fails_leaves_a_store_that_compacts` | Write the index | The store "has no valid index and no recoverable segment" |
| No head after a failed archive change (`prepare_segments`) | `a_failed_rotation_ends_the_session_before_another_archive_starts` | Publish it | "the head is not durable": the flush succeeds |
| No append after a failed archive change (`persist_locked`) | `a_failed_rotation_ends_the_session_before_another_archive_starts` | Accept it | "the session is over": the write succeeds |
| Serial error after a failed shared verification (`verify_node_tree_shared`) | `a_shared_verification_reports_the_serial_error` | Report the shared error | The two errors differ |
| Shared verifier refuses a cycle | `reusable_node_tree_verifier_never_caches_a_cyclic_subtree` | Accept it | "the shared walk refuses": it returned a count |
| Shared verifier reads every binary block | `node_tree_verifier_materializes_long_inline_binary_blocks` | Read records only | "the shared walk refuses": it returned a count |
| Shared verifier resolves stable identifiers | `node_tree_verifier_resolves_preserved_stable_identifiers` | Do not resolve | "the shared walk refuses": it returned a count |
| Session verification (`run_compaction_session`) | `the_session_check_refuses_a_defective_copy` | Skip it | The later check refuses instead, with its own text |
| Pre-publication check (`validate_finalized_session`) | `the_pre_publication_check_refuses_a_copy_the_session_check_passed` | Ignore its result | "nothing was published": the journal changed |
| Final verification (`verify_applied_state`) | `the_final_check_refuses_a_defective_published_head` | Skip it | "the published head is defective": no error |
| Worker count of a walk (`graph_walk_worker_count`) | `a_graph_walk_uses_the_machine_up_to_its_limit` | Always one | The count differs |
| The copy uses all workers | `a_compaction_walks_five_times_with_every_worker` | One worker | The list of walks differs |

The check before old generations are reclaimed calls
`validate_finalized_session`, as the pre-publication check does. Its wiring is
proved only by the count of walks, not by a defect of its own. That count also
is the only proof that a compaction runs the final verification. With one
processor there is no parallel walk to count, so there the test proves neither.

## Resources

* **Time.** Each distinct node is copied once, or once for each scope in which
  its omissions differ: at most three (content, checkpoints, the filtered
  container). A walk is linear in nodes and child references. A node that waited
  for another worker enumerates its children twice, but is checked once. Each
  worker remembers the indices of 4,096 segments, so most references need no
  lock that all workers share. A compaction makes five
  walks with all workers; `a_compaction_walks_five_times_with_every_worker`
  counts them.
* **Memory.** The exact memo grows with the number of distinct nodes, as before.
  The three memos of written records have the budget of one sequential copy for
  all workers together (72 MiB). Each worker adds read caches of at most
  72 MiB, one open segment and its unpublished results. A waiting node costs a
  constant, plus one entry for each child it still waits for;
  `waiting_nodes_do_not_keep_their_children_and_idle_workers_receive_work`
  bounds this.
* **Files and disk.** One archive is open for writing, as before. The copy can be
  larger than a sequential copy; `compact.md` gives the measured figures.
* **Exhaustion.** A full disk ends the run as a returned error at the first
  boundary of the table. If the machine cannot start a thread, the walk
  continues with those that started, and with none it runs on the caller.

Figures measured on 2026-12-23 on one 16-processor macOS machine that other work
loaded heavily. They support the text; no test depends on them.

| Store | One thread | Eight threads |
| --- | --- | --- |
| 303,032 nodes, 2,000 distinct repeated strings | 24.6 MB | 25.6 MB |
| 303,032 nodes, 20,000 | 26.4 MB | 30.0 MB |
| 303,032 nodes, 60,000 | 30.5 MB | 34.2 MB |
| 1,010,102 nodes, 60,000 | 87.4 MB | 92.2 MB |
| 1.36 million nodes, AEM-like content | 1,925.4 MB | 1,929.7 MB |
| 20,000 parents of one 4,000-entry map and a deep chain: peak memory | 473 MiB | 500 MiB |

On the AEM-like store, the divided memos of `5cd2bc64` gave a smaller copy
(1,912.4 MB) and used less processor time (41 to 45 s; 50 to 52 s with shared
memos, 53 s with one thread). A short value that another worker wrote saves one
record but can add a 16-byte reference to the segment. The shared memo is still
the right choice: its result stays near that of a sequential copy, while divided
memos made stores with many repeated values up to 78 percent larger.

A copy of 5,000 parents that share one map of 4,000 entries, twenty million
references in all, took 13 to 15 s of processor time with eight threads before
each worker remembered segment indices, and 6 to 8 s after; one thread needs
5.5 s. The elapsed time of a whole compaction was not measured reliably, because
the machine was never quiet.

## Oak interoperability

On the same machine, the pinned Sling image of [`interop.md`](interop.md) wrote
the source store and booted on the stores that froe compacted. These phases
passed with the corrected code: `compact`, `compact_tail`,
`compact_convergence`, `version_history_purge`, `checkpoint_removal`, `cleanup`
and `repair`.

## Review record

`5cd2bc64` had an automated review after it was committed: four passes, briefed
by the author on concurrency, storage, evidence, and behavior. That is not a
review by a second person. It found seven items: the append after a failed
write, the divided memos, the memory of waiting nodes, unarmed verification
guards, the absence of this document, the absence of a proof that threads share
the work, and inaccurate text. The corrections are in the commits that add this
document and in those just before it.

Those corrections (`5cd2bc64..9a71b3b3`) had a second automated review: three
passes, on the engine, on storage failures, and on tests and wording, also
briefed by the author. It found no lost data and no wrong copy. It found that an
archive whose first segment failed blocked the store, that this document
promised too much after a full disk, that a head could be published after a
failed archive change, that the shared lock made some copies slower than with
one thread, and three smaller points. The commits after `9a71b3b3` correct them
and have not had an independent review.

Not exercised: a run of the tests on Windows (CI only builds there), a store
from a production AEM instance, true power loss, and a full disk on Linux.
