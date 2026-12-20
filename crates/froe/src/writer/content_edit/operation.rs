//! The operation: plan lockless, prepare under `repo.lock`, apply with one
//! head move — the skeleton plans 0007 and 0010 established, and the
//! mutation table of plan 0011's safety case.
//!
//! 1. [`plan_edit`] opens the store read-only and runs the whole batch into
//!    memory ([`StagedSegments`]): every refusal, every change, every index
//!    entry the batch would add or remove. It creates no lock file and
//!    writes no byte. That is the dry run.
//! 2. [`PreparedEdit::prepare`] runs compaction's gates, takes the lock,
//!    runs the gates again, and **replans from disk**: no record identity
//!    from the lockless plan survives, so the preview is safe to show and
//!    unsafe to use. `--expect-head` is checked against the locked head.
//! 3. [`PreparedEdit::apply`] rechecks the directory fingerprint and the
//!    lock's path identity, writes the batch into fresh archives — with a
//!    data store named, its new records first, each fsynced before the
//!    segment naming it is written (`write-registration-and-blobs.md`
//!    §6.5) — verifies
//!    the new records through the open session, publishes with one
//!    `compare_and_set_head` and one flush, and verifies again from a fresh
//!    reopen. A failure before the flush leaves the store as it was plus
//!    unreferenced archives; a failure after it is reported, never
//!    repaired.

pub(super) mod review;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::error::Error;
use crate::segment::record::RecordIdentifier;
use crate::store::Repository;
use crate::writer::content_edit::model::Operation;
use crate::writer::content_edit::pipeline::{NewBinaries, StagedBatch, StagedSegments, stage};
use crate::writer::content_edit::problem::{EditError, EditProblem, EditResult};
use crate::writer::content_edit::session::values::{
    DEFAULT_USER, GeneratedValue, SessionValues, host_now,
};
use crate::writer::content_edit::tree::{
    BinaryFiles, ChangeScope, DataStore, DataStoreOptions, track_blob_identifiers,
    uses_external_blob_store,
};
use crate::writer::maintenance::{
    DirectoryFingerprint, canonical_repository_directory, directory_fingerprint,
    validate_apply_environment, validate_apply_identity, validate_metadata_source_apply_identity,
    validate_repository_shape,
};
use crate::writer::record_writer::RecordWriter;
use crate::writer::repository_lock::RepositoryLock;
use crate::writer::segment_builder::GarbageCollectionGeneration;
use crate::writer::store_writer::{WritableRepository, verify_publication};

/// Fired once the lock is held and the batch replanned under it.
const AFTER_LOCK: &str = "content-edit.after-lock";
/// Fired once a batch has written its data-store records, fsynced, and
/// before the head moves.
const AFTER_DATA_STORE_WRITE: &str = "content-edit.after-data-store-write";
/// Fired after every record is written and verified, before the head moves.
const BEFORE_HEAD_PUBLISH: &str = "content-edit.before-head-publish";
/// Fired between `compare_and_set_head`, which changes nothing on disk, and
/// the flush that seals the archive and appends the journal line.
const AFTER_HEAD_PUBLISH_BEFORE_FLUSH: &str = "content-edit.after-head-publish-before-flush";
/// Fired after publication, before the store is read back.
const BEFORE_APPLIED_VERIFICATION: &str = "content-edit.before-applied-verification";

#[cfg(test)]
fn probe(cutpoint: &str) -> crate::error::Result<()> {
    crate::writer::fault_injection::fail_if_armed(cutpoint)?;
    crate::writer::fault_injection::crash_if_armed(cutpoint);
    Ok(())
}

#[cfg(not(test))]
#[inline]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the sibling this stands in for can fail, and the caller is the same either way"
)]
fn probe(cutpoint: &str) -> crate::error::Result<()> {
    let _ = cutpoint;
    Ok(())
}

/// How a batch is applied.
#[derive(Clone, Debug)]
pub struct EditOptions {
    /// Refuse unless the head is this record.
    pub expect_head: Option<RecordIdentifier>,
    /// The session user id Oak would write for `jcr:createdBy`,
    /// `jcr:lastModifiedBy` and `jcr:lockOwner` (`write-session-semantics.md`
    /// §1.8): [`DEFAULT_USER`] unless given.
    pub user: String,
    /// The instant every autocreated date gets, in milliseconds since the
    /// epoch; `None` reads the host clock once, when the batch is planned
    /// (and again when it is replanned under the lock).
    pub now: Option<i64>,
    /// The zone autocreated dates are written in, in minutes east of UTC.
    pub time_zone_offset_minutes: i32,
    /// The `FileDataStore` new binaries of at least 16 512 bytes go to
    /// (`write-registration-and-blobs.md` §6.8). Without one, binaries stay
    /// in segments, and a store whose archives show external references
    /// refuses new binary content. A store configured with a data store
    /// that holds no external reference yet looks like an inline one: name
    /// the data store for it, or froe keeps new binaries in segments, which
    /// Oak reads as well.
    pub data_store: Option<DataStoreOptions>,
    /// Whether a change on a versionable node creates a new version
    /// (`write-versioning.md` §5.1): `true` unless `--no-auto-version`,
    /// which saves as Oak's plain session does and refuses what a
    /// checked-in node forbids.
    pub auto_version: bool,
    /// Generated values to reuse, in draw order. An unused or incompatible
    /// value refuses the batch. By default these are partial overrides,
    /// so missing values are drawn afresh. Use [`plan_replay`] and
    /// [`PreparedEdit::prepare_replay`] to require a complete log.
    pub generated: Vec<GeneratedValue>,
}

impl Default for EditOptions {
    fn default() -> Self {
        EditOptions {
            expect_head: None,
            user: DEFAULT_USER.to_owned(),
            now: None,
            time_zone_offset_minutes: 0,
            data_store: None,
            auto_version: true,
            generated: Vec::new(),
        }
    }
}

impl EditOptions {
    /// These options with the host clock read into `now` when none is
    /// given.
    #[must_use]
    pub fn with_clock_read(mut self) -> Self {
        self.now.get_or_insert_with(host_now);
        self
    }

    /// The session's user and clock, the host clock read now when no
    /// instant is given.
    fn session_values(&self) -> EditResult<SessionValues> {
        let now = self.now.unwrap_or_else(host_now);
        let Some(text) = crate::java::format_iso8601(now, self.time_zone_offset_minutes) else {
            return Err(EditError::refused(EditProblem::PreconditionFailed {
                path: "/".to_owned(),
                details: format!(
                    "the instant {now} cannot be written as a JCR date (its year is outside \
                     ±9999)"
                ),
            }));
        };
        Ok(SessionValues::new(&self.user, text))
    }
}

/// The resolved change set: what the batch would do, and whether it does
/// anything at all.
#[derive(Clone, Debug)]
pub struct EditPlan {
    /// A lockless preview can succeed even when this host cannot apply it.
    pub apply_warning: Option<String>,
    /// The canonical store directory.
    pub directory: PathBuf,
    /// The batch, staged.
    pub staged: StagedBatch,
    /// Whether the store's archives show an external blob store; new
    /// binary content then needs a named data store.
    pub external_blob_store: bool,
}

impl EditPlan {
    /// Whether the batch changes nothing (every operation a no-op).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.staged.head_after.is_none()
    }
}

fn check_expected_head(head: RecordIdentifier, options: &EditOptions) -> EditResult<()> {
    match options.expect_head {
        Some(expected) if expected != head => {
            Err(EditError::refused(EditProblem::PreconditionFailed {
                path: "/".to_owned(),
                details: format!("head is {head}, not the expected {expected}"),
            }))
        }
        _ => Ok(()),
    }
}

/// Where new binaries go: `data_store` when one is named, nowhere when the
/// store uses an external blob store and none is, else segments.
fn new_binaries(external_blob_store: bool, data_store: Option<&DataStore>) -> NewBinaries<'_> {
    match data_store {
        Some(data_store) => NewBinaries::DataStore(data_store),
        None if external_blob_store => NewBinaries::Refused,
        None => NewBinaries::Segments,
    }
}

/// The named data store, checked against the store, hashing only.
fn open_data_store(
    repository: &Repository,
    options: &EditOptions,
) -> EditResult<Option<DataStore>> {
    options
        .data_store
        .as_ref()
        .map(|data_store| DataStore::open(data_store, repository.archives()))
        .transpose()
}

/// An empty replay log means no draws are allowed, unlike no overrides.
#[derive(Clone, Copy)]
enum GeneratedValues {
    Overrides,
    CompleteLog,
}

/// The plan of a batch over an open read-only store, written into memory;
/// data-store ids are computed, no record written.
fn plan_over(
    directory: &Path,
    repository: &Repository,
    operations: &[Operation],
    options: &EditOptions,
    generated: GeneratedValues,
    data_store: Option<&DataStore>,
    review: Option<&mut review::Builder>,
) -> EditResult<(EditPlan, BinaryFiles)> {
    crate::writer::store_writer::WritableRepository::require_current_head(repository)?;
    let head = repository.head_record_identifier();
    check_expected_head(head, options)?;
    let staged_segments = StagedSegments::new(repository);
    let external = data_store.map_or_else(
        || uses_external_blob_store(repository.archives()),
        |store| store.has_external_references,
    );
    let generation = GarbageCollectionGeneration {
        generation: 0,
        full_generation: 0,
        is_compacted: false,
    };
    let mut session = options.session_values()?.with_pins(&options.generated);
    session.show_test_values = review.as_ref().is_some_and(|builder| builder.show_values);
    let staged = stage(
        &staged_segments,
        head,
        operations,
        new_binaries(external, data_store),
        &session,
        options.auto_version,
        &mut || Ok(RecordWriter::new(staged_segments.sink(), generation)),
    )?;
    if matches!(generated, GeneratedValues::CompleteLog) {
        session.check_replay()?;
    }
    if let Some(review) = review {
        review.capture(&staged_segments, &staged, &session.binary_files, data_store)?;
    }
    let plan = EditPlan {
        apply_warning: None,
        directory: directory.to_owned(),
        staged,
        external_blob_store: external,
    };
    Ok((plan, session.binary_files))
}

/// Plans a batch without taking the lock or writing a byte: the dry run.
pub fn plan_edit(
    directory: &Path,
    operations: &[Operation],
    options: &EditOptions,
) -> EditResult<EditPlan> {
    plan(
        directory,
        operations,
        options,
        GeneratedValues::Overrides,
        None,
    )
}

/// Like [`plan_edit`], requiring [`EditOptions::generated`] to cover
/// every draw, even when the supplied log is empty.
pub fn plan_replay(
    directory: &Path,
    operations: &[Operation],
    options: &EditOptions,
) -> EditResult<EditPlan> {
    plan(
        directory,
        operations,
        options,
        GeneratedValues::CompleteLog,
        None,
    )
}

fn plan(
    directory: &Path,
    operations: &[Operation],
    options: &EditOptions,
    generated: GeneratedValues,
    review: Option<&mut review::Builder>,
) -> EditResult<EditPlan> {
    let options = &options.clone().with_clock_read();
    let directory = canonical_repository_directory(directory)?;
    validate_repository_shape(&directory)?;
    let repository = Repository::open_regular_head(&directory)?;
    let data_store = open_data_store(&repository, options)?;
    plan_over(
        &directory,
        &repository,
        operations,
        options,
        generated,
        data_store.as_ref(),
        review,
    )
    .map(|(mut plan, _)| {
        plan.apply_warning = crate::writer::maintenance::apply_warning(&repository);
        plan
    })
}

/// A batch planned under the repository lock, ready to apply.
pub struct PreparedEdit {
    directory: PathBuf,
    operations: Vec<Operation>,
    options: EditOptions,
    plan: EditPlan,
    fingerprint: DirectoryFingerprint,
    certified_archive_number: u32,
    repository_lock: Arc<RepositoryLock>,
    data_store: Option<DataStore>,
    binary_files: BinaryFiles,
}

/// What an applied batch did.
#[derive(Clone, Debug)]
pub struct EditOutcome {
    /// The head before.
    pub head_before: RecordIdentifier,
    /// The head after: equal to `head_before` when nothing changed.
    pub head_after: RecordIdentifier,
    /// The batch as applied.
    pub staged: StagedBatch,
}

impl EditOutcome {
    /// Whether the head moved.
    #[must_use]
    pub fn moved_the_head(&self) -> bool {
        self.head_before != self.head_after
    }
}

impl PreparedEdit {
    /// Takes the lock, runs every gate, and replans the batch from disk.
    /// Pins the SHA-256 of each file the batch reads. Applying the batch
    /// refuses any different content read from those paths.
    pub fn prepare(
        directory: &Path,
        operations: Vec<Operation>,
        options: EditOptions,
    ) -> EditResult<Self> {
        Self::prepare_with(
            directory,
            operations,
            options,
            GeneratedValues::Overrides,
            None,
        )
    }

    /// Like [`Self::prepare`], refusing a missing generated value while
    /// planning under the lock, before any repository or data store writes.
    pub fn prepare_replay(
        directory: &Path,
        operations: Vec<Operation>,
        options: EditOptions,
    ) -> EditResult<Self> {
        Self::prepare_with(
            directory,
            operations,
            options,
            GeneratedValues::CompleteLog,
            None,
        )
    }

    fn prepare_with(
        directory: &Path,
        operations: Vec<Operation>,
        options: EditOptions,
        generated: GeneratedValues,
        review: Option<&mut review::Builder>,
    ) -> EditResult<Self> {
        // One instant for the plan shown and the batch applied.
        let options = options.with_clock_read();
        let directory = canonical_repository_directory(directory)?;
        validate_repository_shape(&directory)?;
        validate_apply_environment(&directory)?;
        validate_apply_identity(&directory)?;

        let repository_lock = Arc::new(RepositoryLock::acquire(&directory)?);
        validate_repository_shape(&directory)?;
        validate_apply_environment(&directory)?;
        validate_apply_identity(&directory)?;
        repository_lock.validate_path_identity(&directory)?;

        let repository = Repository::open_regular_head(&directory)?;
        // Fail before staging the batch or walking the index. Retain the
        // final gate, which selects the metadata sources again from disk.
        crate::writer::maintenance::check_snapshot_metadata(&repository)?;
        let data_store = open_data_store(&repository, &options)?;
        let (plan, mut binary_files) = plan_over(
            &directory,
            &repository,
            &operations,
            &options,
            generated,
            data_store.as_ref(),
            review,
        )?;
        binary_files.seal();
        drop(repository);
        probe(AFTER_LOCK)?;
        let fingerprint = directory_fingerprint(&directory)?;
        let certified_archive_number =
            crate::writer::store_writer::next_cleanup_archive_number(&directory)?;
        validate_metadata_source_apply_identity(&directory)?;
        Ok(Self {
            directory,
            operations,
            options,
            plan,
            fingerprint,
            certified_archive_number,
            repository_lock,
            data_store,
            binary_files,
        })
    }

    /// The plan this run will apply, replanned under the lock.
    #[must_use]
    pub fn plan(&self) -> &EditPlan {
        &self.plan
    }

    fn recheck_before_mutation(&self) -> EditResult<()> {
        if directory_fingerprint(&self.directory)? != self.fingerprint {
            return Err(EditError::Store(Error::InvalidFormat {
                details: format!(
                    "{} changed between planning and applying; refusing before any record \
                     is written",
                    self.directory.display()
                ),
            }));
        }
        self.repository_lock
            .validate_path_identity(&self.directory)?;
        Ok(())
    }

    /// Applies the batch: write, verify, publish, reopen and verify.
    ///
    /// Check [`EditError::Store`] for [`Error::PublicationUncertain`] or
    /// [`Error::CommittedButVerificationFailed`] before considering a retry.
    pub fn apply(self) -> EditResult<EditOutcome> {
        if self.plan.is_empty() {
            self.write_unpublished_binaries()?;
            return Ok(EditOutcome {
                head_before: self.plan.staged.head_before,
                head_after: self.plan.staged.head_before,
                staged: self.plan.staged.clone(),
            });
        }
        self.recheck_before_mutation()?;
        WritableRepository::upgrade_manifest_atomically_if_version_one(&self.directory)?;
        let (store, journal_lines_before) = WritableRepository::open_prepared_with_count(
            &self.directory,
            self.repository_lock.clone(),
            self.certified_archive_number,
        )?;
        let head_before = store.head();
        // The pipeline can write intermediate super-roots before the
        // final record number is known. Reserve five decimal digits: even
        // the nine-byte table entries alone limit a 256 KiB segment to
        // fewer than 30,000 sequential records.
        store.check_journal_capacity(RecordIdentifier::new(head_before.segment, 99_999))?;
        let published = self.write_and_publish(&store, head_before);
        if published.is_err() {
            let current = store.head();
            if current != head_before {
                store.compare_and_set_head(current, head_before);
            }
        }
        let closed = store.close();
        let staged = published?;
        let head_after = staged.head_after.unwrap_or(head_before);
        verify_publication(closed, head_before, head_after, || {
            probe(BEFORE_APPLIED_VERIFICATION)?;
            verify_after_reopen(&self.directory, head_after, &staged, journal_lines_before)
        })?;
        Ok(EditOutcome {
            head_before,
            head_after,
            staged,
        })
    }

    /// Storage-only plans normally skip session replay. An external record
    /// read by a test or explicit assignment can change independently of the repository lock.
    /// Repeat just these plans against a fresh data-store view so a stale
    /// planning shadow cannot satisfy the check. Earlier operations may have
    /// supplied either side of the comparison.
    fn recheck_external_inputs(&self) -> EditResult<()> {
        self.recheck_before_mutation()?;
        let repository = Repository::open_regular_head(&self.directory)?;
        let options = EditOptions {
            expect_head: Some(self.plan.staged.head_before),
            generated: self.plan.staged.generated.clone(),
            ..self.options.clone()
        };
        let data_store = open_data_store(&repository, &options)?;
        let (replayed, _) = plan_over(
            &self.directory,
            &repository,
            &self.operations,
            &options,
            GeneratedValues::CompleteLog,
            data_store.as_ref(),
            None,
        )?;
        if !replayed.is_empty()
            || replayed.staged.created_binaries != self.plan.staged.created_binaries
        {
            return Err(EditError::Store(Error::InvalidFormat {
                details: "the storage-only plan changed while rechecking external binary inputs"
                    .to_owned(),
            }));
        }
        Ok(())
    }

    /// A batch that changes nothing still ran its `createBinary` calls:
    /// Oak's data store keeps their records and its tracker their ids,
    /// though no commit references them. Writes those, and no segment.
    fn write_unpublished_binaries(&self) -> EditResult<()> {
        if self.binary_files.read_external_record() {
            self.recheck_external_inputs()?;
        }
        let (Some(data_store), false) = (
            self.data_store.as_ref(),
            self.plan.staged.created_binaries.is_empty(),
        ) else {
            return self.binary_files.recheck();
        };
        self.recheck_before_mutation()?;
        self.binary_files.recheck_comparisons(&self.operations)?;
        let writing = data_store.writing();
        let mut created = Vec::new();
        for operation in &self.operations {
            created.extend(crate::writer::content_edit::tree::create_binaries(
                operation,
                &writing,
                &self.binary_files,
            )?);
        }
        if created != self.plan.staged.created_binaries {
            return Err(EditError::Store(Error::InvalidFormat {
                details: "the batch created other binaries under the lock than the plan \
                          shown"
                    .to_owned(),
            }));
        }
        let repository = Repository::open_regular_head(&self.directory)?;
        let head = repository.head_record_identifier();
        if let Ok(root) = crate::writer::content_edit::system::content_root(&repository, head) {
            let _tracked = track_blob_identifiers(
                &self.directory,
                &root,
                created.iter().map(String::as_str),
                self.options.session_values()?.instant().0,
            );
        }
        probe(AFTER_DATA_STORE_WRITE)?;
        Ok(())
    }

    fn write_and_publish(
        &self,
        store: &WritableRepository,
        head_before: RecordIdentifier,
    ) -> EditResult<StagedBatch> {
        check_expected_head(head_before, &self.options)?;
        if head_before != self.plan.staged.head_before {
            return Err(EditError::Store(Error::InvalidFormat {
                details: "the head moved while the edit held the lock, which means the lock \
                          did not hold"
                    .to_owned(),
            }));
        }
        let generation = store.writing_generation()?;
        let data_store = self.data_store.as_ref().map(DataStore::writing);
        // The apply replays its plan's draws, so what was shown and
        // confirmed is what is published.
        let mut session = self
            .options
            .session_values()?
            .with_pins(&self.plan.staged.generated);
        session.binary_files = self.binary_files.clone();
        let staged = stage(
            store,
            head_before,
            &self.operations,
            new_binaries(self.plan.external_blob_store, data_store.as_ref()),
            &session,
            self.options.auto_version,
            &mut || Ok(store.record_writer(generation)),
        )?;
        if staged.generated != self.plan.staged.generated {
            return Err(EditError::Store(Error::InvalidFormat {
                details: "the batch generated other values under the lock than the plan \
                          shown; refusing before any record is published"
                    .to_owned(),
            }));
        }
        if staged.created_binaries != self.plan.staged.created_binaries {
            return Err(EditError::Store(Error::InvalidFormat {
                details: "the batch created other binaries under the lock than the plan \
                          shown; refusing before any record is published"
                    .to_owned(),
            }));
        }
        // Every record a `createBinary` call wrote, in call order, as
        // `DataStoreBlobStore.writeBlob` hands each to the tracker — one a
        // later value replaced before the save included.
        let records: Vec<&str> = staged
            .created_binaries
            .iter()
            .map(String::as_str)
            .filter(|identifier| !identifier.starts_with("0x"))
            .collect();
        if !records.is_empty() {
            // `DataStoreBlobStore.updateTracker` logs a failure and carries
            // on: the tracker is garbage collection's, not the commit's.
            if let Ok(root) = crate::writer::content_edit::system::content_root(store, head_before)
            {
                let _tracked = track_blob_identifiers(
                    &self.directory,
                    &root,
                    records.iter().copied(),
                    session.instant().0,
                );
            }
            probe(AFTER_DATA_STORE_WRITE)?;
        }
        let Some(head_after) = staged.head_after else {
            return Ok(staged);
        };
        verify_before_publication(store, head_after, &staged)?;
        probe(BEFORE_HEAD_PUBLISH)?;
        if !store.compare_and_set_head(head_before, head_after) {
            return Err(EditError::Store(Error::InvalidFormat {
                details: "the head moved while the edit held the lock".to_owned(),
            }));
        }
        probe(AFTER_HEAD_PUBLISH_BEFORE_FLUSH)?;
        Ok(staged)
    }
}

/// Every changed path resolves from `head` to the record the batch wrote,
/// each arrived subtree verifies, and each changed node reads back.
fn verify_published(
    provider: &dyn crate::content::provider::SegmentProvider,
    head: RecordIdentifier,
    staged: &StagedBatch,
) -> crate::error::Result<()> {
    let root = crate::content::node::NodeState::new(provider, head)
        .child_node("root")?
        .ok_or_else(|| Error::InvalidFormat {
            details: "the new head has no content root".to_owned(),
        })?;
    for change in &staged.changes {
        // The index pass rewrites the root after the content pass, so the
        // root's own record is the published one, not the content pass's.
        if change.path.is_root() {
            continue;
        }
        let reached = crate::writer::content_edit::snapshot::node_at(root, &change.path)?
            .map(|node| node.record_identifier());
        if reached != change.after {
            return Err(Error::InvalidFormat {
                details: format!(
                    "the new head reaches {reached:?} at {}, not the {:?} the batch wrote",
                    change.path, change.after
                ),
            });
        }
        if let Some(after) = change.after {
            if change.scope == ChangeScope::Subtree {
                crate::tooling::check::verify_node_tree(provider, after)?;
            } else {
                crate::content::node::NodeState::new(provider, after)
                    .verify_properties_shallow(false)?;
            }
        }
    }
    Ok(())
}

fn verify_before_publication(
    store: &WritableRepository,
    head: RecordIdentifier,
    staged: &StagedBatch,
) -> crate::error::Result<()> {
    verify_published(store, head, staged)
}

/// The reopen: one more journal line, the published head, every change
/// resolving through records read with none of the session's caches.
fn verify_after_reopen(
    directory: &Path,
    head: RecordIdentifier,
    staged: &StagedBatch,
    journal_lines_before: usize,
) -> crate::error::Result<()> {
    let repository = Repository::open_regular_head(directory)?;
    let journal_lines = repository.journal_entry_count();
    if journal_lines != journal_lines_before + 1 {
        return Err(Error::InvalidFormat {
            details: format!(
                "the edit left {journal_lines} journal lines where it found \
                 {journal_lines_before}, and an edit appends exactly one"
            ),
        });
    }
    if repository.head_record_identifier() != head {
        return Err(Error::InvalidFormat {
            details: format!(
                "the reopened store's head is {} rather than the {head} just published",
                repository.head_record_identifier()
            ),
        });
    }
    verify_published(&repository, head, staged)
}

/// Prepares under the lock and applies immediately.
pub fn apply_edit(
    directory: &Path,
    operations: Vec<Operation>,
    options: EditOptions,
) -> EditResult<EditOutcome> {
    PreparedEdit::prepare(directory, operations, options)?.apply()
}

#[cfg(test)]
#[path = "operation_guard_tests.rs"]
mod guard_tests;

#[cfg(test)]
mod tests {
    use super::{EditOptions, PreparedEdit, apply_edit};
    use crate::writer::content_edit::fixture::operations;
    use crate::writer::content_edit::operation_tests::{Scratch, write_edit_fixture};

    const SET_TITLE: &str = r#"{"op":"set","path":"/content/page","property":"jcr:title","value":{"type":"String","value":"Welcome"}}"#;

    #[test]
    fn content_edit_upgrades_version_one_manifest_atomically_when_writing() {
        let scratch = Scratch::new("v1-manifest-upgrade");
        write_edit_fixture(&scratch.0);
        let manifest_path = scratch.0.join("manifest");
        std::fs::write(&manifest_path, b"custom.property=kept\nstore.version=1\n")
            .expect("install version-1 manifest");

        let outcome =
            apply_edit(&scratch.0, operations(&[SET_TITLE]), EditOptions::default()).unwrap();
        assert!(outcome.moved_the_head());
        assert_eq!(
            crate::store::read_manifest_store_version(&manifest_path).expect("read manifest"),
            2
        );
        let text = std::fs::read_to_string(&manifest_path).expect("read manifest text");
        assert!(
            text.contains("custom.property=kept"),
            "custom property must be preserved: {text}"
        );
    }

    #[test]
    fn noop_content_edit_does_not_upgrade_version_one_manifest() {
        let scratch = Scratch::new("v1-manifest-noop");
        write_edit_fixture(&scratch.0);
        let manifest_path = scratch.0.join("manifest");
        let v1_bytes = b"custom.property=kept\nstore.version=1\n";
        std::fs::write(&manifest_path, v1_bytes).expect("install version-1 manifest");

        let noop = operations(&[
            r#"{"op":"set","path":"/content/page","property":"jcr:title","value":{"type":"String","value":"Home"}}"#,
        ]);
        let prepared =
            PreparedEdit::prepare(&scratch.0, noop, EditOptions::default()).expect("prepare");
        assert!(prepared.plan().is_empty());
        let outcome = prepared.apply().expect("apply noop");
        assert!(!outcome.moved_the_head());
        assert_eq!(
            std::fs::read(&manifest_path).expect("manifest bytes"),
            v1_bytes
        );
    }
}
