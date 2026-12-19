//! Planning and the lock boundary.
//!
//! `plan_reindex` is read-only and lockless: it opens the store read-only,
//! selects, and counts what each definition would produce **without writing
//! anything**. That is what an operator confirms.
//!
//! `PreparedReindex::prepare` is the lock boundary, and it follows
//! compaction's open protocol step for step — not approximately, and not by
//! reimplementation: every gate it calls is the one compaction calls, widened
//! for this module by task 0715.
//!
//! The order matters, and the safety case says why:
//!
//! 1. `validate_repository_shape`, then the two pre-lock identity gates.
//! 2. `RepositoryLock::acquire`, then `validate_path_identity`.
//! 3. **Both gates again**, because the path can change between the lockless
//!    check and the lock.
//! 4. Check snapshot ownership before the counting walk, then replan from disk.
//!    **No record identity from the lockless plan
//!    survives**, which is what makes the preview safe to show and unsafe to
//!    use.
//! 5. The directory fingerprint and the certified archive number.
//! 6. `validate_metadata_source_apply_identity`, which refuses a store whose
//!    newest active archive could not be re-owned under `open_prepared`'s
//!    `preserve_file_metadata` — that runs inside `flush`, so without this
//!    gate the failure would surface only after every record was written.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::error::{Error, Result};
use crate::index::inventory::IndexInventory;
use crate::progress::{DiscardedProgress, ProgressObserver};
use crate::store::Repository;
use crate::writer::content_edit::DataStore;
use crate::writer::index::ReindexOptions;
use crate::writer::index::counter_builder::CounterBuilder;
use crate::writer::index::lucene_data_store;
use crate::writer::index::plan::{
    NoWorkReason, ReindexAction, ReindexPlan, ReindexWarning, work_directory_estimate,
};
use crate::writer::index::property_collector::{
    CollectedEntries, CollectedReferences, EntrySink, PropertyCollector, ReferenceCollector,
};
use crate::writer::index::selection::{IndexingState, SelectionOptions, select};
use crate::writer::maintenance::{
    DirectoryFingerprint, available_filesystem_bytes, canonical_repository_directory,
    directory_fingerprint, validate_apply_environment, validate_apply_identity,
    validate_metadata_source_apply_identity, validate_repository_shape,
};
use crate::writer::repository_lock::RepositoryLock;

/// The prefix a run's own subdirectory carries, so residue is recognizable
/// as froe's rather than as something the operator put there.
pub(crate) const RUN_DIRECTORY_PREFIX: &str = "froe-reindex-";

/// Plans a reindex without acquiring the lock or changing a byte.
pub fn plan_reindex(directory: &Path, options: &ReindexOptions) -> Result<ReindexPlan> {
    plan_reindex_with_progress(directory, options, &mut DiscardedProgress)
}

/// Plans exactly like [`plan_reindex`], reporting the counting walk — the
/// slow part — to `observer`.
pub fn plan_reindex_with_progress(
    directory: &Path,
    options: &ReindexOptions,
    observer: &mut dyn ProgressObserver,
) -> Result<ReindexPlan> {
    let directory = canonical_repository_directory(directory)?;
    validate_repository_shape(&directory)?;
    let repository = Repository::open_regular_head(&directory)?;
    let data_store = lucene_data_store::open(&repository, options.data_store())?;
    let mut plan = build_plan(
        &directory,
        &repository,
        options,
        data_store.as_ref(),
        observer,
    )?;
    if let Some(warning) = crate::writer::maintenance::apply_warning(&repository) {
        plan.warnings.push(ReindexWarning::ApplyPreflight(warning));
    }
    Ok(plan)
}

/// The plan, from a store already open read-only.
fn build_plan(
    directory: &Path,
    repository: &Repository,
    options: &ReindexOptions,
    data_store: Option<&DataStore>,
    observer: &mut dyn ProgressObserver,
) -> Result<ReindexPlan> {
    crate::writer::store_writer::WritableRepository::require_current_head(repository)?;
    let super_root = repository.head();
    let inventory =
        IndexInventory::collect(repository, &super_root).map_err(index_error_to_store_error)?;
    let selection = select(
        repository,
        &super_root,
        &inventory,
        &SelectionOptions {
            requested_paths: options.requested_paths().to_vec(),
            from_head: options.from_head(),
            has_binary_text_policy: options.binary_text_policy().is_some(),
        },
    )?;

    let mut actions = Vec::with_capacity(selection.selected.len());
    let mut peak_estimate = 0u64;
    for selected in &selection.selected {
        let action = plan_one(repository, selected, options, data_store, observer)?;
        if let ReindexAction::Rebuild { entry_bytes, .. } = &action {
            peak_estimate = peak_estimate.max(work_directory_estimate(
                *entry_bytes,
                options.sort_budget_bytes() as u64,
            ));
        }
        if let ReindexAction::RebuildLucene {
            stored_bytes,
            indexed_bytes,
            ..
        } = &action
        {
            peak_estimate =
                peak_estimate.max(crate::writer::index::plan::lucene_work_directory_estimate(
                    *stored_bytes,
                    *indexed_bytes,
                    options.sort_budget_bytes() as u64,
                ));
        }
        actions.push(action);
    }

    let mut warnings: Vec<ReindexWarning> = selection
        .refused
        .into_iter()
        .map(|refusal| ReindexWarning::Skipped { refusal })
        .collect();

    let work_directory = options.work_directory().path();
    // Residue: a refusal in a directory the operator named, a warning under
    // the default. A subdirectory whose lock file is held belongs to a live
    // run and is neither.
    for residue in run_directory_residue(&work_directory)? {
        if options.work_directory().is_operator_named() {
            return Err(Error::InvalidFormat {
                details: format!(
                    "{} is left over from an earlier froe reindex; remove it, or name a \
                     different --work-directory",
                    residue.display()
                ),
            });
        }
        warnings.push(ReindexWarning::ResidueUnderDefaultWorkDirectory { directory: residue });
    }

    if peak_estimate > 0
        && let Some(available) = available_filesystem_bytes(&work_directory)
        && available < peak_estimate
    {
        warnings.push(ReindexWarning::WorkDirectoryMayBeTooSmall {
            directory: work_directory.clone(),
            estimated_bytes: peak_estimate,
            available_bytes: available,
        });
    }

    Ok(ReindexPlan {
        directory: directory.to_path_buf(),
        actions,
        warnings,
        work_directory,
        work_directory_estimate_bytes: peak_estimate,
    })
}

/// One definition's action, counted rather than built.
fn plan_one(
    repository: &Repository,
    selected: &crate::writer::index::selection::SelectedIndex,
    options: &ReindexOptions,
    data_store: Option<&DataStore>,
    observer: &mut dyn ProgressObserver,
) -> Result<ReindexAction> {
    let path = selected.definition.path.clone();

    if let IndexingState::ResetForReplay { lane } = &selected.state {
        let definition =
            crate::content::node::NodeState::new(repository, selected.definition_record);
        let removable = removable_hidden_children(&definition)?;
        if removable.is_empty() {
            return Ok(ReindexAction::NothingToDo {
                path,
                reason: NoWorkReason::NoRemovableHiddenChild,
            });
        }
        return Ok(ReindexAction::Reset {
            path,
            lane: lane.clone(),
            hidden_children: removable,
        });
    }

    let Some(state_record) = selected.state_root else {
        return Ok(ReindexAction::NothingToDo {
            path,
            reason: NoWorkReason::NoRemovableHiddenChild,
        });
    };
    let state_root = crate::content::node::NodeState::new(repository, state_record);
    // The walks start at the definition's owner, as the rebuild's do.
    let owner = crate::content::node::NodeState::new(
        repository,
        selected.owner_root.unwrap_or(state_record),
    );

    if selected.definition.index_type.as_ref() == Some(&crate::index::IndexType::Lucene) {
        return plan_lucene(
            repository,
            selected,
            (&state_root, &owner),
            options,
            data_store,
            observer,
        );
    }

    let (entries, entry_bytes) = match selected.definition.index_type.as_ref() {
        Some(crate::index::IndexType::Counter) => {
            let builder = CounterBuilder::new(&selected.definition);
            let hits = builder.count_hits(&owner)?;
            // A counter writes one node per credited path; its "entries" are
            // those nodes, and it spills nothing.
            (hits.credited_nodes as u64, 0)
        }
        Some(crate::index::IndexType::Reference) => {
            let (collected, _) = ReferenceCollector::collect(&owner, &EntrySink::Count, observer)?;
            match collected {
                CollectedReferences::Counted {
                    strong,
                    weak,
                    bytes,
                } => (strong + weak, bytes),
                CollectedReferences::Sorted(_) => {
                    unreachable!("the counting sink never sorts")
                }
            }
        }
        _ => {
            let (collected, _) = PropertyCollector::collect_below(
                &state_root,
                &owner,
                &selected.definition,
                &EntrySink::Count,
                observer,
            )?;
            match collected {
                CollectedEntries::Counted { entries, bytes } => (entries, bytes),
                CollectedEntries::Sorted(_) => unreachable!("the counting sink never sorts"),
            }
        }
    };

    let _ = options;
    Ok(ReindexAction::Rebuild {
        path,
        state: selected.state.clone(),
        entries,
        entry_bytes,
    })
}

/// The Lucene arm of the plan: a counting walk that analyzes nothing.
///
/// The two byte totals are the proxies the safety case names, and the plan
/// reports them beside the figure implementation derives from them rather
/// than instead of it.
fn plan_lucene(
    repository: &Repository,
    selected: &crate::writer::index::selection::SelectedIndex,
    (state_root, owner): (
        &crate::content::node::NodeState<'_>,
        &crate::content::node::NodeState<'_>,
    ),
    options: &ReindexOptions,
    data_store: Option<&DataStore>,
    observer: &mut dyn ProgressObserver,
) -> Result<ReindexAction> {
    let path = &selected.definition.path;
    lucene_data_store::refuse_without_data_store(repository, data_store, path)?;
    let definition_node =
        crate::content::node::NodeState::new(repository, selected.definition_record);
    if data_store.is_some() {
        // The async indexer hands its directories the deleted-blob
        // collector's callback, which marks every file it writes while the
        // collector's flag is up.
        let existing = definition_node.child_node(crate::index::lucene::INDEX_DATA_CHILD_NAME)?;
        let content_root = repository.content_root()?;
        if let Some(marked) =
            lucene_data_store::active_deletion_marking(&content_root, path, existing.as_ref())?
        {
            return Err(lucene_data_store::refusal(
                lucene_data_store::ACTIVE_DELETION_RULE,
                path,
                marked,
            ));
        }
    }
    let mut warnings = Vec::new();
    // Selection read these already and refused what it could not carry; the
    // read here is against the **state root**, which is where the rebuild
    // resolves its node types from.
    let rules = crate::index::lucene::documents::rules::IndexingRules::read(
        &definition_node,
        &selected.definition.path,
        state_root,
        &mut warnings,
    )
    .map_err(index_error_to_store_error)?;
    let estimate = crate::writer::index::lucene_reindex::estimate_lucene_index(
        owner,
        &selected.definition,
        &rules,
        observer,
    )?;
    Ok(ReindexAction::RebuildLucene {
        path: selected.definition.path.clone(),
        state: selected.state.clone(),
        rules: rules.rules.len(),
        documents: estimate.documents,
        stored_bytes: estimate.stored_bytes,
        indexed_bytes: estimate.indexed_bytes,
        binary_text_policy: render_binary_text_policy(options),
    })
}

/// The policy in force, for the plan line.
fn render_binary_text_policy(options: &ReindexOptions) -> String {
    let Some(policy) = options.binary_text_policy() else {
        return "none".to_owned();
    };
    if policy.extracts() {
        return match policy.pre_extracted_text_directory() {
            None => "Oak's own extraction".to_owned(),
            Some(directory) => format!(
                "Oak's own extracted text under {}, with Oak's extraction for missing entries",
                directory.display(),
            ),
        };
    }
    let fallback = match policy.fallback() {
        crate::index::lucene::documents::binaries::BinaryTextFallback::Marker => {
            "the extraction-error marker"
        }
        crate::index::lucene::documents::binaries::BinaryTextFallback::Skip => {
            "none: a binary contributes no field"
        }
    };
    match policy.pre_extracted_text_directory() {
        None => fallback.to_owned(),
        Some(directory) => format!(
            "{} for a binary Oak's own extracted text under {} does not cover",
            fallback,
            directory.display()
        ),
    }
}

/// The hidden children a reindex would remove: every one not flagged
/// `retainNodeInReindex`.
fn removable_hidden_children(
    definition: &crate::content::node::NodeState<'_>,
) -> Result<Vec<String>> {
    let mut removable = Vec::new();
    for (name, child) in definition.child_node_entries()? {
        if !name.starts_with(':') {
            continue;
        }
        if crate::index::strict_boolean(child.property("retainNodeInReindex")?.as_ref()) {
            continue;
        }
        removable.push(name);
    }
    Ok(removable)
}

/// froe-named subdirectories of `directory` that no live run holds.
fn run_directory_residue(directory: &Path) -> Result<Vec<PathBuf>> {
    let Ok(entries) = std::fs::read_dir(directory) else {
        // A work directory that does not exist yet has no residue; the run
        // creates it.
        return Ok(Vec::new());
    };
    let mut residue = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.starts_with(RUN_DIRECTORY_PREFIX) || !entry.file_type()?.is_dir() {
            continue;
        }
        // A subdirectory whose lock file is held belongs to a live run.
        if RepositoryLock::acquire(&entry.path()).is_err() {
            continue;
        }
        residue.push(entry.path());
    }
    residue.sort();
    Ok(residue)
}

/// A reindex planned under the repository lock, ready to apply.
pub struct PreparedReindex {
    // Informational only. A listing error must not change the reindex decision.
    checkpoint_names: Result<Vec<String>>,
    pub(crate) directory: PathBuf,
    pub(crate) options: ReindexOptions,
    pub(crate) plan: ReindexPlan,
    pub(crate) fingerprint: DirectoryFingerprint,
    pub(crate) certified_archive_number: u32,
    pub(crate) repository_lock: Arc<RepositoryLock>,
    /// The data store `options` names, checked against the store.
    pub(crate) data_store: Option<DataStore>,
}

impl PreparedReindex {
    /// Takes the lock, replans from disk and runs every gate.
    pub fn prepare(directory: &Path, options: ReindexOptions) -> Result<Self> {
        Self::prepare_with_progress(directory, options, &mut DiscardedProgress)
    }

    /// Prepares exactly like [`PreparedReindex::prepare`], reporting the
    /// counting walk to `observer`.
    pub fn prepare_with_progress(
        directory: &Path,
        options: ReindexOptions,
        observer: &mut dyn ProgressObserver,
    ) -> Result<Self> {
        let directory = canonical_repository_directory(directory)?;
        validate_repository_shape(&directory)?;
        validate_apply_environment(&directory)?;
        validate_apply_identity(&directory)?;

        let repository_lock = Arc::new(RepositoryLock::acquire(&directory)?);
        // The path may have changed between the lockless checks and the
        // lock, so every one of them runs again against the locked state.
        validate_repository_shape(&directory)?;
        validate_apply_environment(&directory)?;
        validate_apply_identity(&directory)?;
        repository_lock.validate_path_identity(&directory)?;

        // Replanned from disk: no record identity from a lockless plan
        // survives this point.
        let repository = Repository::open_regular_head(&directory)?;
        // Fail before staging the batch or walking the index. Retain the
        // final gate, which selects the metadata sources again from disk.
        crate::writer::maintenance::check_snapshot_metadata(&repository)?;
        let data_store = lucene_data_store::open(&repository, options.data_store())?;
        let plan = build_plan(
            &directory,
            &repository,
            &options,
            data_store.as_ref(),
            observer,
        )?;
        let fingerprint = directory_fingerprint(&directory)?;
        let certified_archive_number =
            crate::writer::store_writer::next_cleanup_archive_number(&directory)?;
        // Last, and before anything is written: `preserve_file_metadata`
        // runs inside `flush`, so a store this gate would refuse fails only
        // after every record is on disk without it.
        validate_metadata_source_apply_identity(&directory)?;

        let checkpoint_names = repository.checkpoints().map(|entries| {
            let mut names: Vec<_> = entries.into_iter().map(|(name, _)| name).collect();
            names.sort_unstable();
            names
        });
        drop(repository);
        Ok(Self {
            checkpoint_names,
            directory,
            options,
            plan,
            fingerprint,
            certified_archive_number,
            repository_lock,
            data_store,
        })
    }

    /// Names of checkpoints in the locked snapshot. Reindex leaves these
    /// unchanged. Presence alone does not establish which records they retain.
    pub fn checkpoint_names(&self) -> std::result::Result<&[String], &Error> {
        self.checkpoint_names.as_deref()
    }

    /// The plan this run will apply, replanned under the lock.
    #[must_use]
    pub fn plan(&self) -> &ReindexPlan {
        &self.plan
    }

    /// Rechecks the fingerprint and the path identity, immediately before
    /// the destructive step.
    ///
    /// The fingerprint deliberately skips `repo.lock`, so only the identity
    /// check catches a replaced lock file — which is why both run.
    pub(crate) fn recheck_before_mutation(&self) -> Result<()> {
        let current = directory_fingerprint(&self.directory)?;
        if current != self.fingerprint {
            return Err(Error::InvalidFormat {
                details: format!(
                    "{} changed between planning and applying; refusing before any \
                     index record is written",
                    self.directory.display()
                ),
            });
        }
        self.repository_lock.validate_path_identity(&self.directory)
    }
}

impl PreparedReindex {
    /// Applies the prepared reindex.
    ///
    /// Check for [`Error::PublicationUncertain`] or
    /// [`Error::CommittedButVerificationFailed`] before considering a retry.
    pub fn apply(self) -> Result<crate::writer::index::apply::ReindexOutcome> {
        crate::writer::index::apply::apply_prepared(&self, &mut DiscardedProgress)
    }

    /// Applies exactly like [`PreparedReindex::apply`], reporting each step
    /// to `observer`. Reporting cannot alter the mutation sequence: the
    /// observer is told what has already been done and never decides
    /// anything.
    pub fn apply_with_progress(
        self,
        observer: &mut dyn ProgressObserver,
    ) -> Result<crate::writer::index::apply::ReindexOutcome> {
        crate::writer::index::apply::apply_prepared(&self, observer)
    }
}

/// Prepares under the lock and applies immediately.
///
/// The non-interactive convenience. An interactive caller should use
/// [`plan_reindex`] and [`PreparedReindex`], so it can show the plan and
/// take a confirmation while the lock is held.
pub fn reindex(
    directory: &Path,
    options: ReindexOptions,
) -> Result<crate::writer::index::apply::ReindexOutcome> {
    reindex_with_progress(directory, options, &mut DiscardedProgress)
}

/// Prepares and applies exactly like [`reindex`], reporting both phases.
pub fn reindex_with_progress(
    directory: &Path,
    options: ReindexOptions,
    observer: &mut dyn ProgressObserver,
) -> Result<crate::writer::index::apply::ReindexOutcome> {
    PreparedReindex::prepare_with_progress(directory, options, observer)?
        .apply_with_progress(observer)
}

fn index_error_to_store_error(error: crate::index::IndexError) -> Error {
    match error {
        crate::index::IndexError::Record(source) => source,
        other => Error::InvalidFormat {
            details: other.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::PreparedReindex;
    use crate::writer::index::ReindexOptions;
    use crate::writer::maintenance::gate_observation::{recorded, reset};
    use crate::writer::store_writer::WritableRepository;

    struct TestDirectory {
        path: std::path::PathBuf,
    }

    impl TestDirectory {
        fn repository(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "froe-reindex-gates-{name}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create the test directory");
            WritableRepository::open(&path)
                .expect("bootstrap")
                .close()
                .expect("close the bootstrap");
            Self { path }
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    /// A reindex's `prepare` runs the same open protocol compaction's does.
    ///
    /// The second user of task 0706's seam, and the reason it exists: a
    /// `prepare` that dropped a gate would plan correctly and apply
    /// correctly against a healthy store, and only fail to refuse an
    /// unhealthy one — an absence nothing downstream can observe. Asserting
    /// the wiring directly is the only way to pin it.
    #[test]
    fn a_prepare_runs_the_whole_open_protocol() {
        let directory = TestDirectory::repository("open-protocol");
        reset();
        let prepared = PreparedReindex::prepare(&directory.path, ReindexOptions::new())
            .expect("prepare against a healthy store");

        let calls = recorded();
        let gates: Vec<&str> = calls.iter().map(|(gate, _)| *gate).collect();
        for expected in [
            "validate_repository_shape",
            "validate_apply_environment",
            "validate_apply_identity",
            "check_snapshot_metadata",
            "validate_metadata_source_apply_identity",
        ] {
            assert!(
                gates.contains(&expected),
                "{expected} was not called during prepare: {gates:?}"
            );
        }

        // Before *and* again after the lock: a check that ran only before it
        // proves nothing about the state the apply will act on.
        for repeated in [
            "validate_repository_shape",
            "validate_apply_environment",
            "validate_apply_identity",
        ] {
            assert!(
                gates.iter().filter(|gate| **gate == repeated).count() >= 2,
                "{repeated} must run before and again after the lock: {gates:?}"
            );
        }

        let canonical =
            std::fs::canonicalize(&directory.path).expect("canonicalize the repository");
        for (gate, seen) in &calls {
            assert_eq!(
                seen,
                &canonical,
                "{gate} received {} rather than the canonicalized directory",
                seen.display()
            );
        }
        drop(prepared);
    }

    #[test]
    fn run_directory_residue_matches_randomized_suffix_and_ignores_symlinks() {
        let root = std::env::temp_dir().join(format!("froe-residue-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let work = root.join("work");
        let target = root.join("target");
        std::fs::create_dir_all(&work).expect("create work");
        std::fs::create_dir_all(&target).expect("create target");

        let real_residue = work.join("froe-reindex-0123456789abcdef-fedcba9876543210");
        std::fs::create_dir_all(&real_residue).expect("create residue");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, work.join("froe-reindex-symlink"))
            .expect("create symlink");

        let found = super::run_directory_residue(&work).expect("residue scan");
        assert_eq!(found, vec![real_residue]);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn run_directory_uses_0700_randomized_names_and_refuses_existing_targets() {
        use std::os::unix::fs::PermissionsExt as _;

        use crate::writer::index::apply::{RunDirectory, create_exclusive_dir_0700};

        let root =
            std::env::temp_dir().join(format!("froe-run-dir-hardening-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (work, store) = (root.join("work"), root.join("store"));
        std::fs::create_dir_all(&store).expect("create store");

        let first = RunDirectory::create_in(&work, &store).expect("first run dir");
        let second = RunDirectory::create_in(&work, &store).expect("second run dir");
        assert_ne!(first.path, second.path);
        let mode = std::fs::symlink_metadata(&first.path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);

        let existing = root.join("existing-dir");
        std::fs::create_dir_all(&existing).expect("existing dir");
        assert_eq!(
            create_exclusive_dir_0700(&existing)
                .expect_err("existing dir")
                .kind(),
            std::io::ErrorKind::AlreadyExists
        );

        let symlink = root.join("symlink-target");
        std::os::unix::fs::symlink(&existing, &symlink).expect("symlink");
        assert_eq!(
            create_exclusive_dir_0700(&symlink)
                .expect_err("symlink")
                .kind(),
            std::io::ErrorKind::AlreadyExists
        );

        first.remove();
        second.remove();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn plan_reindex_and_empty_apply_reject_symlinked_archive_and_journal() {
        use super::{PreparedReindex, ReindexOptions, plan_reindex};

        let directory = TestDirectory::repository("reindex-symlink-tar");
        let outside = TestDirectory::repository("reindex-symlink-outside");

        // Empty-plan apply path: prepare on a healthy store, then swap journal.log to a symlink.
        let prepared = PreparedReindex::prepare(&directory.path, ReindexOptions::new())
            .expect("prepare empty reindex");
        assert!(prepared.plan().is_empty());
        let external_journal = outside.path.join("journal.log");
        std::fs::copy(directory.path.join("journal.log"), &external_journal).expect("copy journal");
        std::fs::remove_file(directory.path.join("journal.log")).expect("remove journal");
        std::os::unix::fs::symlink(&external_journal, directory.path.join("journal.log"))
            .expect("symlink journal");

        let error = prepared
            .apply()
            .expect_err("empty-plan reindex apply must reject symlinked journal.log");
        assert!(
            error.to_string().contains("not a regular file"),
            "unexpected error: {error}"
        );

        let error = plan_reindex(&directory.path, &ReindexOptions::new())
            .expect_err("plan_reindex must reject symlinked journal.log");
        assert!(
            error.to_string().contains("not a regular file"),
            "unexpected error: {error}"
        );

        // Also verify symlinked data00000a.tar is rejected on plan_reindex.
        let directory_tar = TestDirectory::repository("reindex-symlink-data-tar");
        let external_tar = outside.path.join("data00000a.tar");
        std::fs::copy(directory_tar.path.join("data00000a.tar"), &external_tar).expect("copy tar");
        std::fs::remove_file(directory_tar.path.join("data00000a.tar")).expect("remove tar");
        std::os::unix::fs::symlink(&external_tar, directory_tar.path.join("data00000a.tar"))
            .expect("symlink tar");

        let error = plan_reindex(&directory_tar.path, &ReindexOptions::new())
            .expect_err("plan_reindex must reject symlinked data*.tar");
        assert!(
            error.to_string().contains("not a regular file"),
            "unexpected error: {error}"
        );
    }
}
