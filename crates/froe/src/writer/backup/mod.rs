//! Backup, restore, and journal recovery.
//!
//! * **Backup** deep-copies the source repository's head — the super-root,
//!   so the content root *and* every checkpoint — into a target store,
//!   read-only on the source (no lock) and read-write on the target.
//! * **Restore** does the same with the roles swapped: the backup is the
//!   read-only source, and its head is copied into a new or existing store and
//!   becomes the new head.
//! * **Recover-journal** rebuilds `journal.log` when it is missing or
//!   unusable by scanning every data segment for candidate super-roots
//!   (nodes with both a `root` and a `checkpoints` child), verifying the
//!   newest one is fully traversable, and rewriting the journal with the
//!   surviving candidates oldest first — ordered by the timestamp in
//!   each segment's info record — so the consistent head is the last
//!   line.
//!
//! All three run under the target's repository lock, so they can never
//! race a running AEM instance, and all leave the store in a state a
//! subsequent AEM start consumes cleanly.

use std::collections::HashSet;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::error::{CommittedChange, Error, Result};
use crate::progress::{DiscardedProgress, ProgressObserver, Step, WorkUnit};
use crate::segment::identifier::SegmentIdentifier;
use crate::segment::record::RecordIdentifier;
use crate::store::{ArchiveSet, Repository};
use crate::writer::compaction::deep_copy_tree_across_stores_with_progress;
use crate::writer::repository_lock::RepositoryLock;
use crate::writer::segment_builder::GarbageCollectionGeneration;
use crate::writer::store_writer::{WritableRepository, require_node};

mod consistency;
mod recover;
mod scan;
mod target;
#[cfg(test)]
mod test_support;
mod unchanged;

pub(crate) use consistency::*;
pub use recover::*;
pub(crate) use scan::*;

/// Copies the source repository's head into `target_directory`,
/// overwriting the target's head with the copied super-root. The target
/// must be outside the source repository and is created when absent.
/// A verified match requires a complete destination journal tip and leaves
/// the destination head, archives and journal untouched. The source journal
/// must end at a complete, resolved revision.
/// To inspect and accept a different source tip explicitly, use [`CopySource`].
pub fn backup(source_directory: &Path, target_directory: &Path) -> Result<()> {
    backup_with_progress(source_directory, target_directory, &mut DiscardedProgress)
}

/// Backs up exactly like [`backup`], reporting the source scan and the
/// destination verification or node copy to `observer`.
pub fn backup_with_progress(
    source_directory: &Path,
    target_directory: &Path,
    observer: &mut dyn ProgressObserver,
) -> Result<()> {
    CopySource::open_with_journal_limit(source_directory, 0, observer)?.backup_to_with_progress(
        target_directory,
        SourceHeadPolicy::RequireNewest,
        observer,
    )
}

/// Restores a backup into a new or existing store. The backup's head is copied
/// into `target_directory` and becomes the new head. The target's earlier
/// revisions remain in the journal until later compaction reclaims them.
/// The target must be outside the backup repository.
/// Requires a complete, resolved source journal tip. To inspect and accept
/// an incomplete or fallback head explicitly, use [`CopySource`].
pub fn restore(backup_directory: &Path, target_directory: &Path) -> Result<()> {
    restore_with_progress(backup_directory, target_directory, &mut DiscardedProgress)
}

/// Restores exactly like [`restore`], reporting the backup scan and the
/// node copy to `observer`.
pub fn restore_with_progress(
    backup_directory: &Path,
    target_directory: &Path,
    observer: &mut dyn ProgressObserver,
) -> Result<()> {
    CopySource::open_with_journal_limit(backup_directory, 0, observer)?.restore_to_with_progress(
        target_directory,
        SourceHeadPolicy::RequireNewest,
        observer,
    )
}

/// Which source revision may replace the target's head.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceHeadPolicy {
    /// Require a complete, resolved source journal tip before replacement.
    RequireNewest,
    /// Accept the resolved head even when the tip is incomplete or newer
    /// journal entries were skipped.
    AllowOlder,
}

impl SourceHeadPolicy {
    /// Whether this snapshot may replace existing output, including an
    /// existing backup, restore destination, Parquet export or digest.
    #[must_use]
    pub fn permits_replacement(self, source: &Repository) -> bool {
        self == Self::AllowOlder || source.has_complete_journal_tip()
    }
}

/// Whether a backup needed to publish a revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackupOutcome {
    /// The source snapshot was copied and the destination head advanced.
    Copied,
    /// The current destination head already holds the verified snapshot.
    Unchanged,
}

#[derive(Clone, Copy)]
enum CopyOperation {
    Backup,
    Restore,
}

/// The read-only source of a backup or restore. Hold this across confirmation
/// so the copy uses exactly the archives and head the caller inspected, even
/// when the source journal advances in the meantime.
pub struct CopySource {
    repository: Repository,
    identity: target::DirectoryIdentity,
    expected_target: Option<target::Expectation>,
}

impl CopySource {
    /// Open the source with the same regular-file checks as [`backup`],
    /// retaining the full journal for inspection.
    pub fn open_with_progress(
        directory: &Path,
        observer: &mut dyn ProgressObserver,
    ) -> Result<Self> {
        Self::open_with_journal_limit(directory, usize::MAX, observer)
    }

    /// Open the source retaining at most the newest `limit` journal entries
    /// for inspection. Use zero for a head-only copy. Resolution, validation
    /// and the entry count always cover the entire journal.
    pub fn open_with_journal_limit(
        directory: &Path,
        limit: usize,
        observer: &mut dyn ProgressObserver,
    ) -> Result<Self> {
        let directory = std::fs::canonicalize(directory)?;
        let identity = target::directory_identity(&directory)?;
        let repository = Repository::open_regular_with_journal_limit(&directory, limit, observer)?;
        // A complete journal line can name an ordinary node. Deep copy
        // preserves that shape, so check the same required roots as the
        // maintenance health gate before even inspecting a destination.
        require_node(repository.head(), "super-root")?;
        require_node(repository.content_root()?, "content root")?;
        if let Some(checkpoints) = repository.head().child_node("checkpoints")? {
            require_node(checkpoints, "checkpoint container")?;
            let mut entries = checkpoints.child_node_cursor()?;
            while let Some((name, checkpoint)) = entries.next_entry()? {
                require_node(checkpoint, "checkpoint")?;
                let snapshot =
                    checkpoint
                        .child_node("root")?
                        .ok_or_else(|| Error::InvalidFormat {
                            details: format!(
                                "checkpoint {name} has no snapshot \"root\" child node"
                            ),
                        })?;
                require_node(snapshot, "checkpoint snapshot root")?;
            }
        }
        Ok(Self {
            repository,
            identity,
            expected_target: None,
        })
    }

    /// Bind subsequent copies to the destination directory and head observed
    /// now, including their absence. Call before prompting. No lock is held
    /// while the operator decides. A change requires a new confirmation.
    pub fn guard_target(
        &mut self,
        target: &Path,
        observer: &mut dyn ProgressObserver,
    ) -> Result<()> {
        target::validate_location(target, self.repository.directory(), &self.identity)?;
        self.expected_target = Some(target::Expectation::capture(target, observer)?);
        Ok(())
    }

    /// Inspect [`Repository::head_journal_entry`] and
    /// [`Repository::has_complete_journal_tip`] before deciding to copy.
    /// A torn suffix can require confirmation even when the count of
    /// [`Repository::skipped_journal_entries`] is zero.
    #[must_use]
    pub fn repository(&self) -> &Repository {
        &self.repository
    }

    /// Back up this snapshot under the given source revision policy.
    pub fn backup_to_with_progress(
        &self,
        target: &Path,
        policy: SourceHeadPolicy,
        observer: &mut dyn ProgressObserver,
    ) -> Result<()> {
        self.backup_to_with_outcome(target, policy, observer)
            .map(drop)
    }

    /// Like [`Self::backup_to_with_progress`], reporting whether the
    /// selected snapshot was already present at the destination head.
    pub fn backup_to_with_outcome(
        &self,
        target: &Path,
        policy: SourceHeadPolicy,
        observer: &mut dyn ProgressObserver,
    ) -> Result<BackupOutcome> {
        let lock = self.lock_target(target, policy)?;
        // Inspect under the same lock that will guard a copy. Writable
        // startup can upgrade manifests and recover archives, so defer
        // it until we know that the backup actually needs a write.
        if let Some(current) = self.inspect_target(target, observer)?
            && unchanged::matches_backup(&self.repository, &current, observer)?
        {
            lock.validate_path_identity(target)?;
            return Ok(BackupOutcome::Unchanged);
        }
        let destination = WritableRepository::open_locked(target, observer, lock)?;
        self.copy_repository_head(destination, CopyOperation::Backup, observer)?;
        Ok(BackupOutcome::Copied)
    }

    /// Restore this snapshot under the given source revision policy.
    pub fn restore_to_with_progress(
        &self,
        target: &Path,
        policy: SourceHeadPolicy,
        observer: &mut dyn ProgressObserver,
    ) -> Result<()> {
        let lock = self.lock_target(target, policy)?;
        if self.expected_target.is_some() {
            self.inspect_target(target, observer)?;
        }
        let destination = WritableRepository::open_locked(target, observer, lock)?;
        self.copy_repository_head(destination, CopyOperation::Restore, observer)
    }

    fn lock_target(&self, target: &Path, policy: SourceHeadPolicy) -> Result<RepositoryLock> {
        let source = &self.repository;
        if !policy.permits_replacement(source) {
            return Err(Error::InvalidFormat {
                details: format!(
                    "refusing to copy source head {} because the journal tip is unresolved or incomplete (skipped journal entries: {}, unparsed journal tail: {})",
                    source.head_journal_entry().revision_text,
                    source.skipped_journal_entries(),
                    source.has_unparsed_journal_tail()
                ),
            });
        }
        target::validate_location(target, source.directory(), &self.identity)?;
        target::create_and_lock(target, &self.identity, self.expected_target.as_ref())
    }

    fn inspect_target(
        &self,
        target: &Path,
        observer: &mut dyn ProgressObserver,
    ) -> Result<Option<Repository>> {
        let current = target::open_if_populated(target, observer)?;
        if let Some(expected) = &self.expected_target {
            expected.validate_head(current.as_ref())?;
        }
        Ok(current)
    }

    fn copy_repository_head(
        &self,
        target: WritableRepository,
        operation: CopyOperation,
        observer: &mut dyn ProgressObserver,
    ) -> Result<()> {
        let (operation, writer_identifier) = match operation {
            CopyOperation::Backup => ("backup", "b"),
            CopyOperation::Restore => ("restore", "r"),
        };
        let source = &self.repository;
        let original = target.head();
        let head_before = target.persisted_head();
        if let Err(error) = copy_head_between(
            source,
            source.head_record_identifier(),
            &target,
            writer_identifier,
            observer,
        ) {
            target.replace_head(original);
            let _ = target.close();
            return Err(error);
        }
        // finish_commit already synced the journal. A trailer write failure
        // cannot undo the copy, even if the new archive needs recovery.
        let head_after = target.head();
        target
            .close()
            .map_err(|source_error| Error::CommittedButCloseFailed {
                change: Box::new(CommittedChange {
                    head_before,
                    head_after,
                    receipt: format!(
                        "{operation} (source revision {})",
                        source.head_journal_entry().revision_text
                    ),
                }),
                source: Box::new(source_error),
            })
    }
}

/// Deep-copies `source_head` from `source` into `target`, advances the
/// target head, and flushes. Copied segments carry the source head's
/// exact garbage collection generation triple, never the target's — Oak
/// stamps `sourceHead.getSegmentId().getGcGeneration()` verbatim, and a
/// later Java cleanup pass reclaims by generation distance, so an
/// invented triple could make it delete segments the head still needs.
///
/// Both callers cross a store boundary, so the copy must carry every
/// binary block rather than re-linking bulk segments where they lie. That
/// re-linking is correct only within one store: it is what keeps a bulk
/// segment reachable across a compaction, and it is meaningless when the
/// target is a different directory, where the reference resolves to
/// nothing. Getting it wrong is silent — the target opens, serves its
/// whole content tree, and holds no binary content.
pub(crate) fn copy_head_between(
    source: &Repository,
    source_head: RecordIdentifier,
    target: &WritableRepository,
    writer_identifier: &str,
    observer: &mut dyn ProgressObserver,
) -> Result<()> {
    let expected = target.head();
    // A bulk copy can spill whole archives before finish_commit learns
    // the final record number. Try the shortest possible number now,
    // leaving the exact check (including the separator) at publication.
    target.check_journal_capacity(RecordIdentifier::new(expected.segment, 0))?;
    let generation = source_head_generation(source, source_head)?;
    let mut writer = target.record_writer_with_identifier(generation, writer_identifier);
    let (new_head, _) = crate::progress::observe(
        observer,
        &Step::new("copying nodes", WorkUnit::Nodes),
        |observer| {
            deep_copy_tree_across_stores_with_progress(source, &mut writer, source_head, observer)
        },
    )?;
    if !target.finish_commit(expected, new_head, writer)? {
        return Err(Error::InvalidFormat {
            details: "the target head moved while copying the repository".to_owned(),
        });
    }
    Ok(())
}

/// The garbage collection generation triple of the source head's segment,
/// from the archive index or — for a recovered archive without index
/// metadata — the segment header itself.
pub(crate) fn source_head_generation(
    source: &Repository,
    source_head: RecordIdentifier,
) -> Result<GarbageCollectionGeneration> {
    for archive in source.archives() {
        if let Some(entry) = archive.index_entry(source_head.segment) {
            return Ok(GarbageCollectionGeneration {
                generation: entry.generation,
                full_generation: entry.full_generation,
                is_compacted: entry.is_compacted,
            });
        }
    }
    let view = source.segment(source_head.segment)?;
    Ok(GarbageCollectionGeneration {
        generation: view.structure.generation,
        full_generation: view.structure.full_generation,
        is_compacted: view.structure.is_compacted,
    })
}

#[cfg(test)]
mod tests {
    use super::{CopySource, SourceHeadPolicy, backup, restore};
    use crate::content::node::PropertyValues;
    use crate::content::property::PropertyValue;
    use crate::progress::DiscardedProgress;
    use crate::store::Repository;
    use crate::writer::backup::test_support::{
        TestDirectory, assert_content, populate, populate_with_bulk_binary,
    };
    use crate::writer::store_writer::WritableRepository;

    #[test]
    fn copies_refuse_invalid_content_and_checkpoint_roots_before_touching_targets() {
        let source = TestDirectory::new("missing-roots");
        let target = TestDirectory::new("missing-roots-target");
        let absent = TestDirectory::new("missing-roots-absent");
        populate(&target.path);
        let journal = target.path.join("journal.log");
        let before = std::fs::read(&journal).unwrap();
        for (head, reason) in super::test_support::malformed_heads(&source) {
            std::fs::write(
                source.path.join("journal.log"),
                format!("{head} root 123\n"),
            )
            .unwrap();
            for copy in [backup, restore] {
                let error = copy(&source.path, &target.path).unwrap_err();
                assert!(error.to_string().contains(reason), "{error}");
                assert_eq!(std::fs::read(&journal).unwrap(), before);
                assert!(copy(&source.path, &absent.path).is_err());
                assert!(!absent.path.exists());
            }
        }
    }

    #[test]
    fn a_full_journal_allows_verification_but_no_copy_or_retry_archives() {
        use crate::journal::MAX_JOURNAL_BYTES;
        use std::fs;
        use std::io::{Seek as _, SeekFrom, Write as _};

        let original = TestDirectory::new("full-journal-original");
        let target = TestDirectory::new("full-journal-target");
        let changed = TestDirectory::new("full-journal-changed");
        populate(&original.path);
        backup(&original.path, &target.path).unwrap();
        populate_with_bulk_binary(&changed.path);

        // Preserve the complete newest line. Bound line lengths in the padding
        // so a reverse scan never needs to assemble one enormous field.
        let path = target.path.join("journal.log");
        let entries = fs::read(&path).unwrap();
        let mut file = fs::File::create(&path).unwrap();
        let padding = MAX_JOURNAL_BYTES - entries.len() as u64 - 22;
        for end in (65_536..padding).step_by(65_536).chain([padding]) {
            file.seek(SeekFrom::Start(end - 1)).unwrap();
            file.write_all(b"\n").unwrap();
        }
        file.write_all(&entries).unwrap();
        drop(file);

        let listing = || {
            let mut names: Vec<_> = fs::read_dir(&target.path)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            names.sort_unstable();
            names
        };
        let before = listing();
        backup(&original.path, &target.path).expect("unchanged backups need no journal space");
        for copy in [backup, backup, restore] {
            let error = copy(&changed.path, &target.path).expect_err("no room for a revision");
            assert!(
                error.to_string().contains("appending to journal.log"),
                "{error}"
            );
            assert_eq!(
                listing(),
                before,
                "no bulk archive should have been started"
            );
            assert_eq!(fs::metadata(&path).unwrap().len(), MAX_JOURNAL_BYTES - 22);
        }
    }

    #[test]
    fn plain_copies_refuse_to_replace_a_target_with_an_older_source_head() {
        let source = TestDirectory::new("unresolved-source");
        let target = TestDirectory::new("unresolved-target");
        populate(&source.path);
        let journal = source.path.join("journal.log");
        let revision = Repository::open(&source.path)
            .expect("read source")
            .head_journal_entry()
            .revision_text
            .clone();
        std::fs::write(journal, format!("{revision} root 123\ninvalid root 456\n"))
            .expect("append an invalid revision");

        for copy in [backup, restore] {
            let error = copy(&source.path, &target.path).expect_err("must refuse fallback");
            assert!(error.to_string().contains(&revision), "{error}");
            assert!(!target.path.exists(), "refusal precedes opening the target");
        }
    }

    #[test]
    fn head_only_copy_source_resolves_and_counts_unretained_entries() {
        let source = TestDirectory::new("head-only-source");
        let target = TestDirectory::new("head-only-copy");
        populate(&source.path);
        let head = Repository::open(&source.path)
            .unwrap()
            .head_record_identifier();
        std::fs::write(
            source.path.join("journal.log"),
            format!("{head} root 1\n{head} root 2\ninvalid root 3\n"),
        )
        .unwrap();

        let full = CopySource::open_with_progress(&source.path, &mut DiscardedProgress).unwrap();
        assert_eq!(full.repository().journal_entries().len(), 3);
        let source =
            CopySource::open_with_journal_limit(&source.path, 0, &mut DiscardedProgress).unwrap();
        let repository = source.repository();
        assert_eq!(repository.journal_entries(), []);
        assert_eq!(repository.journal_entry_count(), 3);
        assert_eq!(repository.skipped_journal_entries(), 1);
        assert!(!repository.has_complete_journal_tip());
        assert_eq!(
            repository.head_journal_entry(),
            full.repository().head_journal_entry()
        );
        assert_eq!(repository.head_record_identifier(), head);
        source
            .backup_to_with_progress(
                &target.path,
                SourceHeadPolicy::AllowOlder,
                &mut DiscardedProgress,
            )
            .unwrap();
        assert_content(&target.path, "Backup Source");
    }

    #[test]
    fn restore_copies_the_inspected_snapshot_even_if_the_source_advances() {
        let source = TestDirectory::new("snapshot-source");
        let target = TestDirectory::new("snapshot-target");
        populate(&source.path);
        let snapshot = CopySource::open_with_progress(&source.path, &mut DiscardedProgress)
            .expect("open source");
        assert_eq!(snapshot.repository().skipped_journal_entries(), 0);

        // A second open after confirmation would pick up this change.
        let writer = WritableRepository::open(&source.path).expect("writer");
        assert_eq!(
            crate::writer::remove_all_checkpoints(&writer).expect("remove checkpoint"),
            1
        );
        writer.close().expect("close");
        let advanced = Repository::open(&source.path).expect("new source");
        assert!(advanced.checkpoints().expect("checkpoints").is_empty());
        snapshot
            .restore_to_with_progress(
                &target.path,
                SourceHeadPolicy::RequireNewest,
                &mut DiscardedProgress,
            )
            .expect("restore the previous snapshot");
        let restored = Repository::open(&target.path).expect("target");
        assert_eq!(restored.checkpoints().expect("checkpoints").len(), 1);
    }

    #[test]
    fn backup_copies_content_and_checkpoints() {
        let source = TestDirectory::new("backup-source");
        let target = TestDirectory::new("backup-target");
        populate(&source.path);

        backup(&source.path, &target.path).expect("backup");

        assert_content(&target.path, "Backup Source");
        let repository = Repository::open(&target.path).expect("reader");
        assert_eq!(
            repository.checkpoints().expect("checkpoints").len(),
            1,
            "checkpoints are copied with the head"
        );
        // The source is untouched and still readable.
        assert_content(&source.path, "Backup Source");
    }

    #[test]
    fn a_backup_carries_binary_content_that_lived_in_a_bulk_segment() {
        // Compaction shares bulk-segment blocks by reference rather than
        // copying them, because within one store a reference from the new
        // generation is exactly what keeps a bulk segment alive. Backup
        // used the same copy, and a reference into the *source's* bulk
        // segments resolves to nothing in the target — so the backup came
        // out holding the whole content tree and none of the binary.
        //
        // Nothing caught it, because the damage is invisible to everything
        // short of reading the bytes back: the target opens, its node and
        // property structure is complete, and a consistency check that
        // only resolves binary records rather than reading them passes.
        let source = TestDirectory::new("backup-bulk-source");
        let target = TestDirectory::new("backup-bulk-target");
        let content = populate_with_bulk_binary(&source.path);

        backup(&source.path, &target.path).expect("backup");

        // Read the binary back out of the target *alone*. Opening the
        // source anywhere in this assertion would let the missing blocks
        // resolve through it and hide the defect.
        let repository = Repository::open(&target.path).expect("open the backup");
        let resource = repository
            .content_root()
            .expect("content root")
            .child_node("file")
            .expect("read")
            .expect("the file node is present");
        let data = resource
            .property("jcr:data")
            .expect("read")
            .expect("jcr:data is present");
        let PropertyValues::Single(PropertyValue::Binary(binary)) = &data.values else {
            panic!("jcr:data did not decode as a single binary: {data:?}");
        };
        let crate::content::value::BinaryValue::Inline {
            record_identifier, ..
        } = binary
        else {
            panic!("expected an inline binary, got {binary:?}");
        };
        let copied = crate::content::value::read_binary_content(&repository, *record_identifier)
            .expect("the backup holds every block of the binary");
        assert_eq!(
            copied.len(),
            content.len(),
            "the backup holds the whole binary, not a prefix of it"
        );
        assert!(
            copied == content,
            "the binary in the backup is byte-identical to the source's"
        );
    }

    #[test]
    fn restore_overwrites_the_target_head() {
        let backup_store = TestDirectory::new("restore-backup");
        let target = TestDirectory::new("restore-target");
        populate(&backup_store.path);

        // The target starts as a different, bootstrapped store.
        {
            let store = WritableRepository::open(&target.path).expect("bootstrap target");
            store.close().expect("close");
        }
        restore(&backup_store.path, &target.path).expect("restore");
        assert_content(&target.path, "Backup Source");
    }

    #[test]
    fn backup_stamps_the_source_head_generation_verbatim() {
        let source = TestDirectory::new("backup-generation-source");
        let target = TestDirectory::new("backup-generation-target");
        populate(&source.path);
        // Advance the source's generation so the stamp is distinguishable
        // from a fresh target's (0, 0, false).
        {
            let mut store = WritableRepository::open(&source.path).expect("open");
            crate::writer::compaction::compact(
                &mut store,
                crate::writer::compaction::CompactionKind::Full,
            )
            .expect("compact");
            store.close().expect("close");
        }
        let source_head_generation = {
            let repository = Repository::open(&source.path).expect("reader");
            let head_segment = repository.head_record_identifier().segment;
            repository
                .archives()
                .iter()
                .find_map(|archive| archive.index_entry(head_segment))
                .map(|entry| (entry.generation, entry.full_generation, entry.is_compacted))
                .expect("head segment is indexed")
        };
        assert_ne!(
            source_head_generation.0, 0,
            "compaction advanced the source generation"
        );

        backup(&source.path, &target.path).expect("backup");

        let repository = Repository::open(&target.path).expect("target reader");
        let head_segment = repository.head_record_identifier().segment;
        let stamped = repository
            .archives()
            .iter()
            .find_map(|archive| archive.index_entry(head_segment))
            .map(|entry| (entry.generation, entry.full_generation, entry.is_compacted))
            .expect("target head segment is indexed");
        assert_eq!(
            stamped, source_head_generation,
            "the source head's generation triple is stamped verbatim"
        );
    }

    #[test]
    fn backup_and_restore_refuse_identical_source_and_target_directories() {
        let store = TestDirectory::new("same-dir-backup-restore");
        populate(&store.path);

        let backup_err = backup(&store.path, &store.path)
            .expect_err("backup into the same directory must be refused");
        assert!(
            backup_err.to_string().contains("same repository"),
            "{backup_err}"
        );
        let restore_err = restore(&store.path, &store.path)
            .expect_err("restore into the same directory must be refused");
        assert!(
            restore_err.to_string().contains("same repository"),
            "{restore_err}"
        );

        #[cfg(unix)]
        {
            let alias = TestDirectory::new("same-dir-alias-parent");
            std::fs::create_dir_all(&alias.path).expect("create alias parent");
            let link = alias.path.join("store-link");
            std::os::unix::fs::symlink(&store.path, &link).expect("create directory symlink");
            assert!(
                backup(&store.path, &link).is_err(),
                "backup through symlink to the same directory must be refused"
            );
            assert!(
                restore(&link, &store.path).is_err(),
                "restore through symlink to the same directory must be refused"
            );
        }

        assert_content(&store.path, "Backup Source");
    }

    #[test]
    fn backup_and_restore_refuse_descendants_before_creating_directories() {
        let source = TestDirectory::new("nested-copy-source");
        populate(&source.path);
        let existing = source.path.join("existing");
        std::fs::create_dir(&existing).unwrap();
        let missing = source.path.join("new");
        let archive = source.path.join("data12345a.tar");
        for copy in [backup, restore] {
            for target in [
                archive.clone(),
                existing.clone(),
                missing.join("nested"),
                missing.join("..").join("..").join("outside"),
            ] {
                let error = copy(&source.path, &target).expect_err("must refuse nested target");
                assert!(
                    error.to_string().contains("inside the repository"),
                    "{error}"
                );
            }
            assert!(!archive.exists());
            assert!(!missing.exists());
            assert_eq!(std::fs::read_dir(&existing).unwrap().count(), 0);
            assert_content(&source.path, "Backup Source");
        }
    }

    #[cfg(unix)]
    #[test]
    fn backup_and_restore_refuse_aliased_descendants() {
        let source = TestDirectory::new("nested-copy-alias-source");
        let aliases = TestDirectory::new("nested-copy-aliases");
        populate(&source.path);
        std::fs::create_dir(&aliases.path).unwrap();
        let existing = source.path.join("existing");
        std::fs::create_dir(&existing).unwrap();
        let alias = aliases.path.join("alias");
        std::os::unix::fs::symlink(&existing, &alias).unwrap();
        let missing = source.path.join("missing");
        let dangling = aliases.path.join("dangling");
        std::os::unix::fs::symlink(&missing, &dangling).unwrap();
        for copy in [backup, restore] {
            for target in [
                alias.clone(),
                alias.join("..").join("data12345a.tar"),
                dangling.clone(),
            ] {
                let error = copy(&source.path, &target).expect_err("must refuse aliased target");
                assert!(
                    error.to_string().contains("inside the repository"),
                    "{error}"
                );
            }
            assert!(!missing.exists());
            assert!(!source.path.join("data12345a.tar").exists());
            assert_eq!(std::fs::read_dir(&existing).unwrap().count(), 0);
            assert_content(&source.path, "Backup Source");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn missing_target_through_data_volume_alias_cannot_create_a_source_archive() {
        use super::target::directory_identity;
        let source = TestDirectory::new("copy-firmlink");
        populate(&source.path);
        let canonical = source.path.canonicalize().unwrap();
        let alias =
            std::path::Path::new("/System/Volumes/Data").join(canonical.strip_prefix("/").unwrap());
        if directory_identity(&alias).ok() != Some(directory_identity(&source.path).unwrap()) {
            return; // TMPDIR is outside the firmlinked volume on this host.
        }
        for copy in [backup, restore] {
            let target = alias.join("data12345a.tar");
            assert!(copy(&source.path, &target).is_err());
            assert!(!target.exists());
            assert_content(&source.path, "Backup Source");
        }
    }

    fn populate_with_dangling_descendant(directory: &std::path::Path) {
        populate(directory);
        {
            let store = WritableRepository::open(directory).expect("reopen source");
            let old_root = store
                .head_node()
                .child_node("root")
                .expect("read root")
                .expect("root exists")
                .record_identifier();
            let generation = store.writing_generation().expect("generation");
            let mut writer = store.record_writer(generation);
            // Keep the root readable through preflight. Only traversal
            // after the target opens should discover the missing child.
            let root = writer
                .write_node(
                    None,
                    &[],
                    &crate::writer::ChildNodesToWrite::One {
                        name: "dangling".into(),
                        node: old_root,
                    },
                    &[],
                )
                .unwrap();
            let new_head = writer
                .write_node(
                    None,
                    &[],
                    &crate::writer::record_writer::ChildNodesToWrite::One {
                        name: "root".to_owned(),
                        node: root,
                    },
                    &[],
                )
                .expect("write new super-root");
            writer.finish().expect("finish");
            store.replace_head(new_head);
            store.close().expect("close");
        }
        std::fs::remove_file(directory.join("data00000a.tar"))
            .expect("remove data00000a.tar to trigger mid-copy failure");
    }

    fn assert_cleanly_openable_without_indexless_archives(directory: &std::path::Path) {
        let journal_len = std::fs::metadata(directory.join("journal.log"))
            .expect("journal.log metadata")
            .len();
        assert!(
            journal_len > 0,
            "journal.log must not be 0 bytes after closing target"
        );
        let repository = Repository::open(directory).expect("target remains cleanly openable");
        assert!(
            !repository.archives().is_empty(),
            "target must contain at least one archive"
        );
        for archive in repository.archives() {
            assert!(
                !archive.is_recovered(),
                "archive {} must have a valid index",
                archive.file_name()
            );
        }
    }

    #[test]
    fn failed_backup_on_fresh_and_existing_targets_closes_and_leaves_no_indexless_archives() {
        let source = TestDirectory::new("failed-backup-source");
        populate_with_dangling_descendant(&source.path);

        let fresh_target = TestDirectory::new("failed-backup-fresh-target");
        let fresh_err = super::backup_with_progress(
            &source.path,
            &fresh_target.path,
            &mut crate::progress::DiscardedProgress,
        )
        .expect_err("backup from store with missing segment must fail");
        assert!(fresh_err.to_string().contains("segment"), "{fresh_err}");
        assert_cleanly_openable_without_indexless_archives(&fresh_target.path);

        let existing_target = TestDirectory::new("failed-backup-existing-target");
        populate(&existing_target.path);
        let existing_err = super::backup_with_progress(
            &source.path,
            &existing_target.path,
            &mut crate::progress::DiscardedProgress,
        )
        .expect_err("backup into existing store with missing source segment must fail");
        assert!(
            existing_err.to_string().contains("segment"),
            "{existing_err}"
        );
        assert_cleanly_openable_without_indexless_archives(&existing_target.path);
        assert_content(&existing_target.path, "Backup Source");
    }

    #[test]
    fn failed_restore_on_fresh_and_existing_targets_closes_and_leaves_no_indexless_archives() {
        let source = TestDirectory::new("failed-restore-source");
        populate_with_dangling_descendant(&source.path);

        let fresh_target = TestDirectory::new("failed-restore-fresh-target");
        let fresh_err = super::restore_with_progress(
            &source.path,
            &fresh_target.path,
            &mut crate::progress::DiscardedProgress,
        )
        .expect_err("restore from backup with missing segment must fail");
        assert!(fresh_err.to_string().contains("segment"), "{fresh_err}");
        assert_cleanly_openable_without_indexless_archives(&fresh_target.path);

        let existing_target = TestDirectory::new("failed-restore-existing-target");
        populate(&existing_target.path);
        let existing_err = super::restore_with_progress(
            &source.path,
            &existing_target.path,
            &mut crate::progress::DiscardedProgress,
        )
        .expect_err("restore into existing store with missing source segment must fail");
        assert!(
            existing_err.to_string().contains("segment"),
            "{existing_err}"
        );
        assert_cleanly_openable_without_indexless_archives(&existing_target.path);
        assert_content(&existing_target.path, "Backup Source");
    }

    #[cfg(unix)]
    #[test]
    fn backup_rejects_symlinked_source_archive_and_journal() {
        let source_archive = TestDirectory::new("backup-symlink-archive-source");
        populate(&source_archive.path);
        let archive_path = source_archive.path.join("data00000a.tar");
        let displaced_archive = source_archive.path.join("outside.tar");
        std::fs::rename(&archive_path, &displaced_archive).expect("move archive outside");
        std::os::unix::fs::symlink(&displaced_archive, &archive_path).expect("symlink archive");

        let target_archive = TestDirectory::new("backup-symlink-archive-target");
        let archive_err = super::backup(&source_archive.path, &target_archive.path)
            .expect_err("backup must reject symlinked source archive");
        assert!(
            matches!(archive_err, crate::error::Error::InvalidFormat { .. }),
            "expected InvalidFormat, got {archive_err:?}"
        );

        let source_journal = TestDirectory::new("backup-symlink-journal-source");
        populate(&source_journal.path);
        let journal_path = source_journal.path.join("journal.log");
        let displaced_journal = source_journal.path.join("outside.journal");
        std::fs::rename(&journal_path, &displaced_journal).expect("move journal outside");
        std::os::unix::fs::symlink(&displaced_journal, &journal_path).expect("symlink journal");

        let target_journal = TestDirectory::new("backup-symlink-journal-target");
        let journal_err = super::backup(&source_journal.path, &target_journal.path)
            .expect_err("backup must reject symlinked source journal");
        assert!(
            matches!(journal_err, crate::error::Error::InvalidFormat { .. }),
            "expected InvalidFormat, got {journal_err:?}"
        );
    }
}
