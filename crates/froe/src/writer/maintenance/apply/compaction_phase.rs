//! The compaction a run performs before its mutations: what it rewrites,
//! what it leaves in `gc.log`, and the state the store must be in
//! afterwards.

use super::{
    Arc, ArchiveRewritePolicy, CompactionKind, CompactionPlan, Error, GarbageCollectionGeneration,
    JournalRewriteOutcome, MaintenanceTask, Path, ProgressObserver, ReclaimRule, RecordIdentifier,
    Repository, RepositoryLock, Result, Step, WorkUnit, WritableRepository, analyze_journal,
    compaction_target_generation, final_expected_retained_lines, inject_final_retained_root_fault,
    publish_compacted_journal, read_optional_regular_file, remove_checkpoints,
    retained_compacted_head_line, scan_raw_journal, sync_directory_strict, verify_exact_super_root,
    verify_retained_journal_lines, verify_retained_journal_roots,
};
use crate::writer::maintenance::planning::VerifiedHead;
use crate::writer::store_writer::archive_file_bytes;

/// What the compaction phase of a merged run did.
#[derive(Clone, Debug)]
pub(in crate::writer::maintenance) struct CompactionPhaseOutcome {
    /// The head the copy published. Equals the plan's current head only when
    /// no compaction ran.
    pub(in crate::writer::maintenance) head_after: RecordIdentifier,
    /// The generation the copy wrote into.
    pub(in crate::writer::maintenance) target_generation: GarbageCollectionGeneration,
    /// Distinct node records the copy rewrote.
    pub(in crate::writer::maintenance) copied_nodes: u64,
    /// Retirement already completed at publication if the append would
    /// have exceeded the journal byte limit.
    pub(in crate::writer::maintenance) journal_retirement: Option<JournalRewriteOutcome>,
    /// What the reclaim pass that follows the copy did.
    pub(in crate::writer::maintenance) sweep: crate::writer::store_writer::SegmentSweepOutcome,
    /// The exact `gc.log` line this cycle appended.
    pub(in crate::writer::maintenance) garbage_collection_entry: String,
}

/// Deep-copies the head into a fresh generation and reclaims what the copy
/// supersedes, in one writable session under the held lock.
///
/// The ordering inside is the whole safety argument. The copy is purely
/// additive — it appends fresh archives and touches no existing byte — so a
/// failure or a refusal anywhere before the head moves leaves the store
/// exactly as it was, minus some orphan archives a later run retires. Only
/// once the copy is committed and the head published does anything get
/// unlinked, and by then every segment the new head reaches lives in the
/// generation the sweep is about to retain.
#[allow(
    clippy::too_many_lines,
    reason = "the copy, the head commit, the reclaim pass and the cycle record are one ordered sequence whose adjacency is the safety argument"
)]
pub(in crate::writer::maintenance) fn apply_compaction_phase(
    directory: &Path,
    plan: &CompactionPlan,
    repository_lock: &Arc<RepositoryLock>,
    kind: CompactionKind,
    rewrite_policy: ArchiveRewritePolicy,
    observer: &mut dyn ProgressObserver,
) -> Result<CompactionPhaseOutcome> {
    repository_lock.validate_path_identity(directory)?;
    let certified_archive_number =
        plan.checkpoint_archive_number
            .ok_or_else(|| Error::InvalidFormat {
                details: "the compaction phase has no certified output archive number".to_owned(),
            })?;
    let mut store = WritableRepository::open_prepared(
        directory,
        Arc::clone(repository_lock),
        certified_archive_number,
    )?;
    // Publication updates the session head only on success. Closing a
    // failed copy therefore cannot append the unpublished revision.
    let outcome =
        run_compaction_session(directory, &mut store, plan, kind, rewrite_policy, observer);
    let closed = store.close();
    let session = outcome?;
    closed?;
    sync_directory_strict(directory)?;

    // Oak reads `gc.log` to find the previous cycle when it tail-compacts, so
    // a completed cycle must record itself. The exact bytes are kept, because
    // the line carries a timestamp and the final verification proves the file
    // grew by *these* bytes rather than by something that merely looks alike.
    let archive_bytes_after = archive_file_bytes(directory)?;
    let garbage_collection_entry = crate::writer::compaction::garbage_collection_log_entry(
        archive_bytes_after,
        session
            .archive_bytes_before
            .saturating_sub(archive_bytes_after),
        session.target_generation,
        session.copied_nodes,
        session.new_head,
    );
    crate::writer::compaction::append_garbage_collection_log_entry(
        directory,
        &garbage_collection_entry,
    )?;
    sync_directory_strict(directory)?;

    Ok(CompactionPhaseOutcome {
        head_after: session.new_head,
        target_generation: session.target_generation,
        copied_nodes: session.copied_nodes,
        journal_retirement: session.journal_retirement,
        sweep: session.sweep,
        garbage_collection_entry,
    })
}

struct CompactionSessionOutcome {
    new_head: RecordIdentifier,
    journal_retirement: Option<JournalRewriteOutcome>,
    target_generation: GarbageCollectionGeneration,
    copied_nodes: u64,
    sweep: crate::writer::store_writer::SegmentSweepOutcome,
    archive_bytes_before: u64,
}

#[allow(
    clippy::too_many_lines,
    reason = "the copy, verification, head commit, and reclaim pass form one ordered durability sequence"
)]
fn run_compaction_session(
    directory: &Path,
    store: &mut WritableRepository,
    plan: &CompactionPlan,
    kind: CompactionKind,
    rewrite_policy: ArchiveRewritePolicy,
    observer: &mut dyn ProgressObserver,
) -> Result<CompactionSessionOutcome> {
    if store.head() != plan.current_head {
        return Err(Error::InvalidFormat {
            details: format!(
                "the compaction phase expected head {}, but strict writable open selected {}",
                plan.current_head,
                store.head()
            ),
        });
    }

    let base_generation = store
        .segment_generation(store.head().segment)
        .ok_or_else(|| Error::InvalidFormat {
            details: format!(
                "the head segment {} carries no generation triple",
                store.head().segment
            ),
        })?;
    let target_generation = compaction_target_generation(base_generation, kind);

    // Refuse a damaged source before the copy appends anything, so a retry
    // against a pre-existing defect does not durably append another full copy
    // before failing. The proof travels to the reclaim pass below.
    let certified_sources = store.preflight_reclaim_sources_with_progress(observer)?;

    let archive_bytes_before = archive_file_bytes(directory)?;
    let omitted_checkpoints: std::collections::BTreeSet<String> =
        plan.checkpoints.names.iter().cloned().collect();
    // The confirmed purge, as the subtree roots the copy declines to enter.
    // Empty when none was selected, which makes this exactly the plain copy.
    let omitted_subtree_records: std::collections::HashSet<RecordIdentifier> = plan
        .version_history_purge
        .as_ref()
        .map(|purge| purge.omitted_records.iter().copied().collect())
        .unwrap_or_default();
    let context_dependent_records: std::collections::HashSet<RecordIdentifier> = plan
        .version_history_purge
        .as_ref()
        .map(|purge| purge.context_dependent_records.iter().copied().collect())
        .unwrap_or_default();
    let subtree_omissions = crate::writer::compaction::SubtreeOmissions {
        omitted_subtree_records: &omitted_subtree_records,
        context_dependent_records: &context_dependent_records,
    };
    let (new_head, copied_nodes) = crate::progress::observe(
        observer,
        &Step::new("copying nodes into a fresh generation", WorkUnit::Nodes),
        |observer| {
            crate::writer::compaction::deep_copy_within_store(
                store,
                target_generation,
                plan.current_head,
                crate::writer::compaction::CopyOmissions {
                    checkpoints: &omitted_checkpoints,
                    subtrees: &subtree_omissions,
                },
                crate::parallel::graph_walk_worker_count(),
                observer,
            )
        },
    )?;

    #[cfg(test)]
    let new_head = copy_defects::inject(store, target_generation, new_head, Boundary::AfterCopy)?;

    // The one window in which a defective copy costs nothing: the fresh
    // segments are readable through the open session, the head has not
    // moved, the journal has not been touched, and not one source archive
    // has been unlinked. A refusal here leaves the store exactly as it was
    // plus some orphan output a later run retires as residue — whereas the
    // first full walk after the sweep, where verification used to happen,
    // would discover the same defect only once the generation that could
    // repair it is gone.
    verify_compacted_copy(store, new_head, observer)?;
    #[cfg(test)]
    let new_head = copy_defects::inject(
        store,
        target_generation,
        new_head,
        Boundary::AfterVerification,
    )?;
    #[cfg(test)]
    probe_compacted_copy_publication_boundary("cleanup.before-compacted-head-publication")?;

    let journal_retirement =
        store.publish_compacted_head(plan.current_head, new_head, |line, recertify| {
            publish_compacted_journal(directory, plan, line, recertify)
        })?;

    let sweep = crate::progress::observe(
        observer,
        &Step::new("reclaiming old generations", WorkUnit::Archives),
        |_observer| {
            store.reclaim_old_generations_with(
                crate::writer::store_writer::GenerationReclaimRequest {
                    rule: ReclaimRule {
                        reference: target_generation,
                        kind,
                        retained_generations: crate::writer::store_writer::RETAINED_GENERATIONS,
                    },
                    rewrite_policy,
                    certified_sources: Some(&certified_sources),
                    expected: None,
                },
            )
        },
    )?;

    Ok(CompactionSessionOutcome {
        new_head,
        journal_retirement,
        target_generation,
        copied_nodes,
        sweep,
        archive_bytes_before,
    })
}

/// Walks the fresh copy through the open writable session, before the head
/// moves and before a single unlink, so a copy defect refuses the run while
/// recovery is trivial. The walk is the same full node-tree proof the final
/// verification performs — every record, stable identifier, and inline
/// binary block, plus the super-root's shape — read through the session's
/// own segment view rather than a reopen, because the copy is not published
/// yet and exists nowhere else.
fn verify_compacted_copy(
    store: &WritableRepository,
    compacted_head: RecordIdentifier,
    observer: &mut dyn ProgressObserver,
) -> Result<()> {
    crate::progress::observe(
        observer,
        &Step::new("verifying the compacted copy", WorkUnit::Nodes),
        |observer| {
            crate::writer::maintenance::planning::verify_exact_super_root_shared(
                store,
                compacted_head,
                observer,
            )
        },
    )
}

#[cfg(test)]
mod copy_defects;
#[cfg(test)]
use copy_defects::Boundary;

#[cfg(test)]
std::thread_local! {
    static INJECTED_PUBLICATION_ERROR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The durability boundary between a verified copy and its publication,
/// for the fault probes: everything before it is additive and disposable,
/// everything after it is the published store.
#[cfg(test)]
fn probe_compacted_copy_publication_boundary(cutpoint: &str) -> Result<()> {
    if INJECTED_PUBLICATION_ERROR.with(|flag| flag.replace(false)) {
        return Err(std::io::Error::other("injected early compaction failure").into());
    }
    crate::writer::fault_injection::fail_if_armed(cutpoint)?;
    crate::writer::fault_injection::crash_if_armed(cutpoint);
    Ok(())
}

/// `gc.log` records completed compaction cycles and nothing else.
///
/// A run that did not compact must leave it byte-identical; a run that did
/// must have appended exactly the one line describing the cycle it
/// completed, and changed nothing already in the file.
pub(crate) fn verify_gc_log_delta(
    directory: &Path,
    gc_log_before: Option<&[u8]>,
    compaction_outcome: Option<&CompactionPhaseOutcome>,
) -> Result<()> {
    let gc_log_after = read_optional_regular_file(&directory.join("gc.log"))?;
    match compaction_outcome {
        None => {
            if gc_log_before != gc_log_after.as_deref() {
                return Err(Error::InvalidFormat {
                    details: "a run that did not compact changed gc.log, which is reserved for completed compaction cycles"
                        .to_owned(),
                });
            }
        }
        Some(compaction) => {
            let before = gc_log_before.unwrap_or_default();
            let after = gc_log_after.as_deref().unwrap_or_default();
            let expected = compaction.garbage_collection_entry.as_bytes();
            let needs_separator = !before.is_empty() && !before.ends_with(b"\n");
            let expected_len = before.len() + usize::from(needs_separator) + expected.len();
            let tail = after.get(before.len()..);
            let valid = after.len() == expected_len
                && after.starts_with(before)
                && if needs_separator {
                    tail.is_some_and(|rest| rest.starts_with(b"\n") && &rest[1..] == expected)
                } else {
                    tail == Some(expected)
                };
            if !valid {
                return Err(Error::InvalidFormat {
                    details: "the completed compaction did not append exactly its own gc.log entry"
                        .to_owned(),
                });
            }
        }
    }

    Ok(())
}

/// What a finished run must be able to prove about the store it leaves.
pub(crate) struct AppliedState<'state> {
    pub(crate) directory: &'state Path,
    pub(crate) expected_head_after: RecordIdentifier,
    pub(crate) compaction_outcome: Option<&'state CompactionPhaseOutcome>,
    pub(crate) options: &'state crate::writer::maintenance::options::CompactionOptions,
    pub(crate) plan: &'state CompactionPlan,
    pub(crate) observer: &'state mut dyn ProgressObserver,
}

/// Reopens the store from disk and proves the exact newly selected head
/// and every readable retained journal root through fresh mappings.
///
/// All old archive mappings and writable caches are out of scope here.
/// The reopen, the head verification, and the journal analysis each
/// report a step of their own, so no step wraps this phase.
pub(crate) fn verify_applied_state(state: &mut AppliedState<'_>) -> Result<RecordIdentifier> {
    let AppliedState {
        directory,
        expected_head_after,
        compaction_outcome,
        options,
        observer,
        plan,
    } = state;
    let directory = *directory;
    let expected_head_after = *expected_head_after;
    let final_repository = Repository::open_regular_with_progress(directory, observer)?;
    let head_after = final_repository.head_record_identifier();
    if head_after != expected_head_after {
        return Err(Error::InvalidFormat {
            details: format!(
                "cleanup expected final head {expected_head_after}, but fresh reopen selected {head_after}"
            ),
        });
    }
    verify_exact_super_root(&final_repository, head_after, observer)?;
    let final_raw_journal = scan_raw_journal(directory)?;
    let mut final_journal_analysis = analyze_journal(
        &final_repository,
        &final_raw_journal,
        &mut VerifiedHead::without_certificates(&final_repository, head_after),
        options.journal_revision_retention,
        observer,
    )?;
    inject_final_retained_root_fault(&mut final_journal_analysis.retained_record_ids);
    if let Some(compaction) = &compaction_outcome {
        if final_raw_journal.lines().len() != 1 {
            return Err(Error::InvalidFormat {
                details: format!(
                    "a completed compaction left {} journal lines instead of one",
                    final_raw_journal.lines().len()
                ),
            });
        }
        retained_compacted_head_line(&final_raw_journal, compaction.head_after)?;
    } else {
        verify_retained_journal_roots(
            &plan.journal.retained_record_ids,
            &final_journal_analysis.retained_record_ids,
        )?;
        if options.contains(MaintenanceTask::Journal)
            && final_journal_analysis.plan.removed_lines != 0
        {
            return Err(Error::InvalidFormat {
                details: format!(
                    "journal cleanup left {} removable physical lines after its atomic rewrite",
                    final_journal_analysis.plan.removed_lines
                ),
            });
        }
        let expected_retained_lines =
            final_expected_retained_lines(&plan.journal.retained_raw_lines);
        verify_retained_journal_lines(&final_raw_journal, &expected_retained_lines)?;
    }

    Ok(head_after)
}

/// Runs the compaction phase when one was selected, returning what it
/// removed, what it did, and the head the run must end at.
pub(crate) fn run_compaction_phase(
    directory: &Path,
    plan: &CompactionPlan,
    options: &crate::writer::maintenance::options::CompactionOptions,
    repository_lock: &Arc<RepositoryLock>,
    observer: &mut dyn ProgressObserver,
) -> Result<(u64, Option<CompactionPhaseOutcome>, RecordIdentifier)> {
    let mut expected_head_after = plan.current_head;
    let mut compaction_outcome: Option<CompactionPhaseOutcome> = None;
    let removed_checkpoints = if let Some(kind) = plan.effective_compaction_kind {
        // The head moves exactly once, and the checkpoints this run retires
        // are simply never carried into the fresh generation. Removing them
        // from the live head first would move the head twice, append a second
        // journal line, and strand records at a generation this same run then
        // reclaims — inside a session archive the reclaim pass never sweeps.
        let outcome = apply_compaction_phase(
            directory,
            plan,
            repository_lock,
            kind,
            options.archive_rewrite_policy,
            observer,
        )?;
        expected_head_after = outcome.head_after;
        let omitted = plan.checkpoints.names.len() as u64;
        compaction_outcome = Some(outcome);
        omitted
    } else if plan.checkpoints.names.is_empty() {
        0
    } else {
        let (removed, head_after_checkpoints) = crate::progress::observe(
            observer,
            // No total: the removal is one indivisible commit, so there
            // is nothing to count up to and a declared total would stand
            // at zero for the whole phase.
            &Step::new("removing checkpoints", WorkUnit::Checkpoints),
            |_observer| -> Result<(u64, RecordIdentifier)> {
                repository_lock.validate_path_identity(directory)?;
                let checkpoint_archive_number =
                    plan.checkpoint_archive_number
                        .ok_or_else(|| Error::InvalidFormat {
                            details: "checkpoint cleanup has no certified output archive number"
                                .to_owned(),
                        })?;
                let store = WritableRepository::open_prepared(
                    directory,
                    Arc::clone(repository_lock),
                    checkpoint_archive_number,
                )?;
                let head_before = store.head();
                let removed = remove_planned_checkpoints(&store, plan);
                if removed.is_err() {
                    let current = store.head();
                    if current != head_before {
                        store.compare_and_set_head(current, head_before);
                    }
                }
                let head_after_checkpoints = store.head();
                let closed = store.close();
                let removed = removed?;
                closed?;
                sync_directory_strict(directory)?;
                Ok((removed, head_after_checkpoints))
            },
        )?;
        expected_head_after = head_after_checkpoints;
        removed
    };

    Ok((removed_checkpoints, compaction_outcome, expected_head_after))
}

fn remove_planned_checkpoints(store: &WritableRepository, plan: &CompactionPlan) -> Result<u64> {
    if store.head() != plan.current_head {
        return Err(Error::InvalidFormat {
            details: format!(
                "cleanup expected checkpoint base head {}, but strict writable open selected {}",
                plan.current_head,
                store.head()
            ),
        });
    }
    let removed = remove_checkpoints(store, &plan.checkpoints.names)?;
    if removed != plan.checkpoints.names.len() as u64 {
        return Err(Error::InvalidFormat {
            details: format!(
                "cleanup planned to remove {} checkpoints, but the locked head contained {removed}",
                plan.checkpoints.names.len()
            ),
        });
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::{CompactionPhaseOutcome, verify_gc_log_delta};
    use crate::segment::generation::GarbageCollectionGeneration;
    use crate::segment::identifier::SegmentIdentifier;
    use crate::segment::record::RecordIdentifier;
    use crate::writer::store_writer::SegmentSweepOutcome;
    use std::path::PathBuf;

    struct TestDirectory {
        path: PathBuf,
    }

    impl TestDirectory {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "froe-compaction-phase-{name}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create test directory");
            Self { path }
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    fn outcome(entry: &str) -> CompactionPhaseOutcome {
        CompactionPhaseOutcome {
            head_after: RecordIdentifier::new(SegmentIdentifier::new(0, 0), 0),
            target_generation: GarbageCollectionGeneration {
                generation: 2,
                full_generation: 2,
                is_compacted: true,
            },
            copied_nodes: 1,
            journal_retirement: None,
            sweep: SegmentSweepOutcome::default(),
            garbage_collection_entry: entry.to_owned(),
        }
    }

    #[test]
    fn verify_gc_log_delta_accepts_missing_and_present_trailing_newlines_and_rejects_malformed() {
        let directory = TestDirectory::new("gc-log-delta");
        let gc_log = directory.path.join("gc.log");
        let entry = "200,30,2,2,2,6,def:1\n";
        let outcome = outcome(entry);

        // Pre-existing gc.log without trailing newline gets a separating newline.
        let before_no_nl = b"100,20,1,1,1,5,abc:0";
        std::fs::write(&gc_log, format!("100,20,1,1,1,5,abc:0\n{entry}")).expect("write gc.log");
        verify_gc_log_delta(&directory.path, Some(before_no_nl), Some(&outcome))
            .expect("missing trailing newline before must accept separating newline");

        // Pre-existing gc.log with trailing newline appends directly.
        let before_with_nl = b"100,20,1,1,1,5,abc:0\n";
        std::fs::write(&gc_log, format!("100,20,1,1,1,5,abc:0\n{entry}")).expect("write gc.log");
        verify_gc_log_delta(&directory.path, Some(before_with_nl), Some(&outcome))
            .expect("trailing newline before must accept direct append");

        // Missing gc.log before accepts direct creation with entry.
        std::fs::write(&gc_log, entry).expect("write gc.log");
        verify_gc_log_delta(&directory.path, None, Some(&outcome))
            .expect("empty/missing gc.log before must accept entry");

        // Malformed deltas fail:
        // 1) Missing separating newline when before lacked one (even if concatenated without \n).
        std::fs::write(&gc_log, format!("100,20,1,1,1,5,abc:0{entry}")).expect("write gc.log");
        assert!(verify_gc_log_delta(&directory.path, Some(before_no_nl), Some(&outcome)).is_err());

        // 2) Double newline when before already ended with newline.
        std::fs::write(&gc_log, format!("100,20,1,1,1,5,abc:0\n\n{entry}")).expect("write gc.log");
        assert!(
            verify_gc_log_delta(&directory.path, Some(before_with_nl), Some(&outcome)).is_err()
        );

        // 3) Wrong entry content.
        std::fs::write(&gc_log, "100,20,1,1,1,5,abc:0\nwrong\n").expect("write gc.log");
        assert!(verify_gc_log_delta(&directory.path, Some(before_no_nl), Some(&outcome)).is_err());

        // 4) Mutated prefix.
        std::fs::write(&gc_log, format!("999,20,1,1,1,5,abc:0\n{entry}")).expect("write gc.log");
        assert!(verify_gc_log_delta(&directory.path, Some(before_no_nl), Some(&outcome)).is_err());
    }

    #[test]
    fn early_failure_after_compacted_writes_closes_store_so_archive_stays_indexed() {
        struct ResetHook;
        impl Drop for ResetHook {
            fn drop(&mut self) {
                super::INJECTED_PUBLICATION_ERROR.with(|flag| flag.set(false));
            }
        }

        let directory = TestDirectory::new("early-failure-indexed");
        {
            let store = crate::writer::store_writer::WritableRepository::open(&directory.path)
                .expect("bootstrap");
            crate::writer::commit::create_checkpoint(&store, 10_000_000, &[])
                .expect("create checkpoint");
            store.close().expect("close bootstrap");
        }

        let options = crate::writer::maintenance::options::CompactionOptions::default()
            .with_compaction(crate::writer::compaction::CompactionKind::Full);
        let plan =
            crate::writer::maintenance::plan_compaction(&directory.path, &options).expect("plan");

        let lock = std::sync::Arc::new(
            crate::writer::repository_lock::RepositoryLock::acquire(&directory.path)
                .expect("acquire lock"),
        );
        let _reset = ResetHook;
        super::INJECTED_PUBLICATION_ERROR.with(|flag| flag.set(true));
        let error = super::apply_compaction_phase(
            &directory.path,
            &plan,
            &lock,
            crate::writer::compaction::CompactionKind::Full,
            crate::writer::store_writer::ArchiveRewritePolicy::default(),
            &mut crate::progress::DiscardedProgress,
        )
        .expect_err("injected failure must abort apply_compaction_phase");
        assert!(
            error
                .to_string()
                .contains("injected early compaction failure")
        );
        drop(lock);

        assert!(
            directory.path.join("data00001a.tar").exists(),
            "compacted writes must have created data00001a.tar before the failure"
        );
        let repository = crate::store::Repository::open(&directory.path)
            .expect("repository reopens after early compaction failure");
        assert_eq!(repository.head_record_identifier(), plan.current_head);
        assert!(
            !repository
                .archives()
                .iter()
                .any(crate::tar_archive::archive::TarArchiveReader::is_recovered),
            "closing WritableRepository on error must leave newly written archives indexed"
        );
        drop(repository);

        let replan = crate::writer::maintenance::plan_compaction(&directory.path, &options)
            .expect("subsequent plan_compaction must not be blocked by an indexless archive");
        assert_eq!(replan.current_head, plan.current_head);
    }
}
