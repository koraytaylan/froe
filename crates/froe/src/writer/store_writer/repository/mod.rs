//! `WritableRepository`: the lock-holding session a caller writes
//! records, segments, and journal entries through.

use super::archive_certificate::{
    ExpectedBinaryReferences, ExpectedGraph, certify_archives_in_parallel,
    stored_segment_generation, validate_exact_archive_trailers,
};
use super::archive_numbering::{next_physical_archive_number, validate_cleanup_archive_number};
use super::file_identity::{preserve_file_metadata, sync_directory_strict};
use super::providers::{
    ArchiveSegmentsProvider, BaseSourceCertification, CertifiedReclaimSources,
    read_blob_identifiers, seed_references_from_archive,
};
use super::reclaim::{
    ArchiveRewritePolicy, mark_one_archive, plan_archive_sweep, reject_duplicate_active_segments,
    unique_active_segment_locations,
};
use super::reclaim::{ReclaimPolicy, ReclaimRule};
use super::session::{
    DEFAULT_MAXIMUM_ARCHIVE_SIZE, FinalizedSessionCertificate, PreparedSegment, SessionSegment,
    SessionSegmentWrite, SharedSegment, WriteState, session_cache_budget_bytes,
};
use super::startup::{check_and_update_manifest, initialize_archives_for_writing};
#[cfg(test)]
use super::sweep::probe_archive_sweep_phase_boundary;
use super::sweep::sweep_one_archive;
use super::sweep_plan::ArchiveSweepOutcome;
use super::sweep_plan::{
    ArchiveSweepDisposition, GenerationReclaimRequest, PlannedArchiveSweep, RETAINED_GENERATIONS,
    SegmentSweepOutcome, sorted_sweep_plan,
};
use crate::cache::BoundedCache;
use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::content::template::{Template, read_template};
use crate::content::value::read_string;
use crate::error::{Error, Result};
use crate::journal::JournalReader;
use crate::segment::identifier::SegmentIdentifier;
use crate::segment::parsed_segment::ParsedSegment;
use crate::segment::record::{RecordIdentifier, RecordType};
use crate::segment::view::SegmentView;
use crate::tar_archive::archive::TarArchiveReader;
use crate::tar_archive::file_name::ArchiveFileName;
use crate::writer::compaction::CompactionKind;
use crate::writer::record_writer::{ChildNodesToWrite, RecordWriter, SegmentSink};
use crate::writer::repository_lock::RepositoryLock;
use crate::writer::segment_builder::{BuiltSegment, GarbageCollectionGeneration};
use crate::writer::tar_writer::TarArchiveWriter;
use std::collections::HashMap;
use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

mod existing;
mod head;
use existing::OpenMode;
mod reclaim_session;
#[cfg(test)]
mod segment_tests;
mod writes;

pub(in crate::writer::store_writer) use head::*;
pub(crate) use reclaim_session::*;

/// A read-write segment store session holding the repository lock.
pub struct WritableRepository {
    pub(super) directory: PathBuf,
    pub(super) repository_lock: Arc<RepositoryLock>,
    pub(super) maximum_archive_size: u64,
    /// Archives that existed before this session, newest first. Their order
    /// is fixed until retirement, which also clears the parsed segment cache.
    pub(super) base_archives: Vec<TarArchiveReader>,
    /// Locators for segments written in this session — metadata only. The
    /// payloads live in the archives on disk; see [`SessionSegment`].
    pub(super) session_segments: RwLock<HashMap<SegmentIdentifier, SessionSegment>>,
    /// Recently written segments, kept for read-back under a byte budget.
    ///
    /// The budget is at least one archive's worth, so every segment in the
    /// archive still being written is resident and read-back never has to
    /// reach into the open writer. Rotated archives are served from their
    /// mappings in [`Self::session_archives`] instead.
    pub(super) session_segment_cache: RwLock<BoundedCache<SegmentIdentifier, SharedSegment>>,
    /// Archives this session finished and reopened, so their segments stay
    /// readable through a mapping rather than through retained buffers.
    pub(super) session_archives: RwLock<Vec<TarArchiveReader>>,
    /// Exact physical write order, including the archive rotation boundary
    /// for every session segment. Cleanup certification must preserve this
    /// order because later reverse-order marking is semantically significant.
    pub(super) session_segment_writes: RwLock<Vec<SessionSegmentWrite>>,
    /// Parsed base segments and their archive positions, under the same byte
    /// budget the read path uses. A hit looks up the bytes in one mapping.
    ///
    /// It was an unbounded `HashMap`, which made every base segment a
    /// compaction touched resident for the whole run: a deep copy reads
    /// every reachable segment, so the cache grew to a fraction of the live
    /// store. A miss searches the archive indexes and parses the mapped bytes.
    pub(super) parsed_segment_cache:
        RwLock<BoundedCache<SegmentIdentifier, (usize, Arc<ParsedSegment>)>>,
    pub(super) write_state: Mutex<WriteState>,
    /// Tracks whether a new archive file was created on disk since the last
    /// directory fsync preceding a journal append.
    pub(super) directory_needs_sync: std::sync::atomic::AtomicBool,
    /// Cleanup checkpoint commits seal and validate their archive on disk
    /// before making the new head durable in the journal.
    pub(super) seal_archive_before_head: bool,
    /// Exact metadata inherited by every archive created by a prepared
    /// cleanup session. Normal write sessions retain their existing
    /// create-time behavior.
    pub(super) cleanup_archive_metadata: Option<std::fs::Metadata>,
    #[cfg(test)]
    pub(super) finalized_session_semantic_validations: std::sync::atomic::AtomicUsize,
}

/// The segment sink wiring a [`RecordWriter`] into a store.
pub struct StoreSink<'store> {
    pub(super) store: &'store WritableRepository,
}

impl SegmentSink for StoreSink<'_> {
    fn write_segment(&mut self, segment: BuiltSegment) -> Result<()> {
        self.store.persist_segment(segment)
    }
}

impl SegmentProvider for WritableRepository {
    fn segment(&self, segment_identifier: SegmentIdentifier) -> Result<SegmentView<'_>> {
        if let Some((structure, bytes)) = self
            .session_segment_cache
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&segment_identifier)
        {
            return Ok(SegmentView {
                structure,
                bytes: crate::segment::view::SegmentBytes::Shared(bytes),
            });
        }
        // A session segment the cache no longer holds. It is on disk in one
        // of this session's archives, so re-read it there rather than keeping
        // every written byte resident against the chance of this lookup.
        if self
            .session_segments
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(&segment_identifier)
        {
            return self.reread_session_segment(segment_identifier);
        }
        self.base_segment(segment_identifier)
    }

    fn string(&self, record_identifier: RecordIdentifier) -> Result<Arc<str>> {
        read_string(self, record_identifier).map(Arc::from)
    }

    fn template(&self, record_identifier: RecordIdentifier) -> Result<Arc<Template>> {
        read_template(self, record_identifier).map(Arc::new)
    }
}

impl WritableRepository {
    fn base_segment(&self, segment_identifier: SegmentIdentifier) -> Result<SegmentView<'_>> {
        let cached = self
            .parsed_segment_cache
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&segment_identifier);
        if let Some((archive_position, structure)) = cached
            && let Some(bytes) = self
                .base_archives
                .get(archive_position)
                .and_then(|archive| archive.segment_data(segment_identifier))
        {
            return Ok(SegmentView {
                structure,
                bytes: bytes.into(),
            });
        }

        #[cfg(test)]
        segment_tests::BASE_SEGMENT_ARCHIVE_SEARCHES.with(|counter| counter.set(counter.get() + 1));
        let (archive_position, bytes) = self
            .base_archives
            .iter()
            .enumerate()
            .find_map(|(position, archive)| {
                archive
                    .segment_data(segment_identifier)
                    .map(|bytes| (position, bytes))
            })
            .ok_or(Error::SegmentNotFound { segment_identifier })?;
        let structure = Arc::new(ParsedSegment::parse(segment_identifier, bytes)?);
        self.parsed_segment_cache
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                segment_identifier,
                (archive_position, Arc::clone(&structure)),
            );
        Ok(SegmentView {
            structure,
            bytes: bytes.into(),
        })
    }

    /// Opens (or bootstraps) a segment store for writing.
    pub fn open(directory: &Path) -> Result<Self> {
        Self::open_with_progress(directory, &mut crate::progress::DiscardedProgress)
    }

    /// Opens exactly like [`WritableRepository::open`], reporting the
    /// archive scan to `observer`. Every mutating command goes through
    /// this open before it can do anything, and on a large store the scan
    /// is the first thing that makes the operator wait.
    pub fn open_with_progress(
        directory: &Path,
        observer: &mut dyn crate::progress::ProgressObserver,
    ) -> Result<Self> {
        std::fs::create_dir_all(directory)?;
        Self::open_store(directory, observer, OpenMode::BootstrapAllowed)
    }

    fn open_store(
        directory: &Path,
        observer: &mut dyn crate::progress::ProgressObserver,
        mode: OpenMode,
    ) -> Result<Self> {
        // Deliberate deviation from Java's open order, which opens the
        // journal writer (creating `journal.log`) *before* taking the
        // lock: the lock comes first here, so an open that loses the
        // lock race leaves nothing behind but the directory and
        // `repo.lock` itself — and the documented lock-first contract
        // holds. The ordering has no on-disk consequence in the success
        // path.
        Self::open_with_lock(
            directory,
            observer,
            mode,
            RepositoryLock::acquire(directory)?,
        )
    }

    /// Carry the backup target lock from comparison into writable startup.
    pub(crate) fn open_locked(
        directory: &Path,
        observer: &mut dyn crate::progress::ProgressObserver,
        lock: RepositoryLock,
    ) -> Result<Self> {
        lock.validate_path_identity(directory)?;
        Self::open_with_lock(directory, observer, OpenMode::BootstrapAllowed, lock)
    }

    fn open_with_lock(
        directory: &Path,
        observer: &mut dyn crate::progress::ProgressObserver,
        mode: OpenMode,
        lock: RepositoryLock,
    ) -> Result<Self> {
        let repository_lock = Arc::new(lock);
        // Authorize the exact base before writable startup can change files.
        let approved = mode.validate(directory)?;
        let allow_bootstrap = matches!(mode, OpenMode::BootstrapAllowed);
        let journal_path = directory.join("journal.log");
        let journal = match JournalReader::open(&journal_path, true) {
            Ok(reader) => Some(reader.validated()?),
            Err(Error::InputOutput(error))
                if allow_bootstrap && error.kind() == std::io::ErrorKind::NotFound =>
            {
                None
            }
            Err(error) => return Err(error),
        };

        // Writing needs collision-safe segment identifiers; without the
        // operating system entropy source there is no safe way to write.
        crate::writer::identifier_generator::verify_entropy_source()?;

        check_and_update_manifest(directory)?;

        let base_archives = initialize_archives_for_writing(directory, observer)?;
        let next_archive_number = next_physical_archive_number(directory, &base_archives)?;

        // Bind before creating/opening `journal.log` for writing: a populated
        // store whose journal is missing or unresolvable must be refused
        // without creating a 0-byte `journal.log` on disk.
        let persisted = match journal {
            Some(journal) => journal.first_record(|segment| {
                base_archives
                    .iter()
                    .any(|archive| archive.contains_segment(segment))
            })?,
            None => None,
        };
        if persisted.is_none()
            && base_archives
                .iter()
                .any(|archive| archive.segment_count() > 0)
        {
            return Err(Error::InvalidFormat {
                details: format!(
                    "{} has segment archives but no journal revision resolves; refusing to \
                     bootstrap an empty head over existing content — run recover-journal \
                     first",
                    directory.display()
                ),
            });
        }

        if approved.is_some() && persisted != approved {
            return Err(Error::InvalidFormat {
                details: "the selected head changed during writable startup".to_owned(),
            });
        }
        let journal_file = open_journal_append(&journal_path, allow_bootstrap)?;

        let store = Self {
            directory: directory.to_owned(),
            repository_lock,
            maximum_archive_size: DEFAULT_MAXIMUM_ARCHIVE_SIZE,
            base_archives,
            session_segments: RwLock::new(HashMap::new()),
            session_segment_cache: RwLock::new(BoundedCache::new(session_cache_budget_bytes(
                DEFAULT_MAXIMUM_ARCHIVE_SIZE,
            ))),
            session_archives: RwLock::new(Vec::new()),
            session_segment_writes: RwLock::new(Vec::new()),
            parsed_segment_cache: RwLock::new(BoundedCache::new(
                crate::store::SEGMENT_CACHE_BUDGET_BYTES,
            )),
            seal_archive_before_head: false,
            cleanup_archive_metadata: None,
            #[cfg(test)]
            finalized_session_semantic_validations: std::sync::atomic::AtomicUsize::new(0),
            write_state: Mutex::new(WriteState {
                journal_file,
                tar_writer: None,
                next_archive_number,
                // Placeholder until binding below.
                head: RecordIdentifier::new(SegmentIdentifier::new(0, 0), 0),
                persisted_head: None,
                rotation_failed: false,
            }),
            directory_needs_sync: std::sync::atomic::AtomicBool::new(false),
        };

        if let Some(head) = persisted {
            let mut state = store.lock_write_state();
            state.head = head;
            state.persisted_head = Some(head);
        } else {
            let head = store.write_initial_node()?;
            let mut state = store.lock_write_state();
            state.head = head;
            state.persisted_head = None;
        }
        Ok(store)
    }

    /// Opens an existing, already-validated repository while sharing a lock
    /// held by a larger maintenance transaction.
    ///
    /// Unlike [`Self::open`], this strict path has no archive-normalization,
    /// manifest-rewrite, journal-creation, directory-creation, recovery, or
    /// bootstrap side effects. Cleanup uses it only after those operations
    /// have been independently planned and authorized. The caller must keep
    /// its own clone of `repository_lock` alive for the complete transaction.
    pub(crate) fn open_prepared(
        directory: &Path,
        repository_lock: Arc<RepositoryLock>,
        certified_next_archive_number: u32,
    ) -> Result<Self> {
        Self::open_prepared_with_count(directory, repository_lock, certified_next_archive_number)
            .map(|(store, _)| store)
    }

    /// Return the journal count from the same locked snapshot as the head.
    /// Callers checking a single append still count independently after reopen.
    pub(in crate::writer) fn open_prepared_with_count(
        directory: &Path,
        repository_lock: Arc<RepositoryLock>,
        certified_next_archive_number: u32,
    ) -> Result<(Self, usize)> {
        if !directory.is_dir() {
            return Err(Error::InvalidFormat {
                details: format!("{} is not a repository directory", directory.display()),
            });
        }

        validate_cleanup_archive_number(directory, certified_next_archive_number)?;
        let archive_file_names = crate::store::list_archive_file_names(directory)?;
        crate::store::check_manifest(
            directory,
            crate::store::ArchivePresence::of(&archive_file_names),
        )?;
        crate::writer::identifier_generator::verify_entropy_source()?;

        let journal_path = directory.join("journal.log");
        let journal_file = open_journal_append(&journal_path, false).map_err(|source| {
            if source.kind() == std::io::ErrorKind::NotFound {
                Error::InvalidFormat {
                    details: format!(
                        "journal file {} does not exist; cleanup never bootstraps a store",
                        journal_path.display()
                    ),
                }
            } else {
                Error::InputOutput(source)
            }
        })?;

        // Preserve every on-disk generation exactly as planned. The normal
        // writer open deliberately repairs/deletes here; doing that behind a
        // cleanup task's back would violate task isolation and dry-run.
        let (base_archives, archive_metadatas) = crate::store::open_regular_archives_no_follow(
            directory,
            &archive_file_names,
            &mut crate::progress::DiscardedProgress,
        )?;
        let cleanup_archive_metadata = archive_metadatas.into_iter().next().ok_or_else(|| {
            Error::InvalidFormat {
                details: format!(
                    "{} has no active source archive from which cleanup can inherit file metadata",
                    directory.display()
                ),
            }
        })?;

        let journal =
            JournalReader::from_file(journal_file.try_clone()?, &journal_path)?.validated()?;
        let count = journal.summary.count;
        let persisted = journal
            .first_record(|segment| {
                base_archives
                    .iter()
                    .any(|archive| archive.contains_segment(segment))
            })?
            .ok_or_else(|| Error::InvalidFormat {
                details: format!(
                    "no journal revision in {} resolves; cleanup never bootstraps or rolls back",
                    directory.display()
                ),
            })?;

        let store = Self {
            directory: directory.to_owned(),
            repository_lock,
            maximum_archive_size: DEFAULT_MAXIMUM_ARCHIVE_SIZE,
            base_archives,
            session_segments: RwLock::new(HashMap::new()),
            session_segment_cache: RwLock::new(BoundedCache::new(session_cache_budget_bytes(
                DEFAULT_MAXIMUM_ARCHIVE_SIZE,
            ))),
            session_archives: RwLock::new(Vec::new()),
            session_segment_writes: RwLock::new(Vec::new()),
            parsed_segment_cache: RwLock::new(BoundedCache::new(
                crate::store::SEGMENT_CACHE_BUDGET_BYTES,
            )),
            seal_archive_before_head: true,
            cleanup_archive_metadata: Some(cleanup_archive_metadata),
            #[cfg(test)]
            finalized_session_semantic_validations: std::sync::atomic::AtomicUsize::new(0),
            write_state: Mutex::new(WriteState {
                journal_file,
                tar_writer: None,
                next_archive_number: Some(certified_next_archive_number),
                head: persisted,
                persisted_head: Some(persisted),
                rotation_failed: false,
            }),
            directory_needs_sync: std::sync::atomic::AtomicBool::new(false),
        };
        Ok((store, count))
    }

    pub(super) fn lock_write_state(&self) -> std::sync::MutexGuard<'_, WriteState> {
        self.write_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The store directory.
    #[must_use]
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// Closes the session: flush (journal line before trailers, like
    /// Oak), then finalize the open archive with its trailer entries, and
    /// fsync the directory so newly created archive files and the journal
    /// are durably linked.
    pub fn close(self) -> Result<()> {
        self.flush()?;
        let mut state = self.lock_write_state();
        if let Some(tar_writer) = state.tar_writer.take() {
            drop(state);
            self.close_archive_writer(tar_writer)?;
        } else {
            drop(state);
        }
        if self.seal_archive_before_head {
            #[cfg(test)]
            crate::writer::fault_injection::fail_if_armed("store.close-before-directory-sync")?;
            sync_directory_strict(&self.directory)?;
        } else {
            crate::writer::compaction::fsync_directory(&self.directory);
        }
        Ok(())
    }

    /// Bootstraps the initial head of a fresh store: a node whose only
    /// child is an empty node named `root`, in generation `(0, 0, false)`.
    pub(super) fn write_initial_node(&self) -> Result<RecordIdentifier> {
        let generation = GarbageCollectionGeneration {
            generation: 0,
            full_generation: 0,
            is_compacted: false,
        };
        let mut writer = RecordWriter::new(StoreSink { store: self }, generation);
        let empty_child = writer.write_node(None, &[], &ChildNodesToWrite::Zero, &[])?;
        let head = writer.write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: "root".to_owned(),
                node: empty_child,
            },
            &[],
        )?;
        // Both bootstrap nodes still fit in the first segment. Refuse
        // before persisting it: without a durable predecessor an orphan
        // bootstrap archive would prevent the next open from retrying.
        self.check_journal_capacity(head)?;
        writer.finish()?;
        Ok(head)
    }

    /// A record writer whose segments persist into this store, stamped
    /// with the given generation.
    #[must_use]
    pub fn record_writer(
        &self,
        generation: GarbageCollectionGeneration,
    ) -> RecordWriter<StoreSink<'_>> {
        RecordWriter::new(StoreSink { store: self }, generation)
    }

    /// A record writer stamping its segments with the given writer
    /// identifier (recorded in each segment's info string): `sys` for
    /// commits, `c` for compaction, `b` for backup, `r` for restore.
    #[must_use]
    pub fn record_writer_with_identifier(
        &self,
        generation: GarbageCollectionGeneration,
        writer_identifier: &str,
    ) -> RecordWriter<StoreSink<'_>> {
        RecordWriter::with_writer_identifier(
            StoreSink { store: self },
            generation,
            writer_identifier,
        )
    }

    /// Atomically upgrades a `store.version=1` manifest to version 2 while
    /// preserving the existing properties and file metadata.
    pub(crate) fn upgrade_manifest_atomically_if_version_one(directory: &Path) -> Result<()> {
        crate::writer::maintenance::manifest::upgrade_manifest_atomically(directory)
    }
}

pub(in crate::writer) fn require_node(node: NodeState<'_>, role: &str) -> Result<()> {
    let identifier = node.record_identifier();
    let segment = node.provider().segment(identifier.segment)?;
    if segment.structure.record_type(identifier.record_number) != Some(RecordType::Node) {
        return Err(Error::InvalidFormat {
            details: format!("{role} {identifier} does not resolve to a node record"),
        });
    }
    Ok(())
}

// NodeState is lazy. Check both record types and resolve both templates
// before trusting the head, without walking the content tree.
fn validate_head(head: NodeState<'_>) -> Result<()> {
    require_node(head, "super-root")?;
    let root = head
        .child_node("root")?
        .ok_or_else(|| Error::InvalidFormat {
            details: format!(
                "super-root {} has no \"root\" child node",
                head.record_identifier()
            ),
        })?;
    require_node(root, "content root")?;
    root.template()?;
    Ok(())
}

pub(super) struct UncommittedManifestUpgrade {
    pub(super) path: PathBuf,
    pub(super) committed: bool,
}

impl Drop for UncommittedManifestUpgrade {
    fn drop(&mut self) {
        if !self.committed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Opens `journal_path` for appending without following symlinks, verifying
/// the opened descriptor is a regular file.
pub(super) fn open_journal_append(journal_path: &Path, create: bool) -> std::io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true).append(true);
    if create {
        options.create(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(journal_path)?;
    if !file.metadata()?.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("{} is not a regular file", journal_path.display()),
        ));
    }
    Ok(file)
}

pub(super) fn create_exclusive_manifest_staging(directory: &Path) -> Result<(PathBuf, File)> {
    for counter in 0..1000u16 {
        let path = directory.join(format!("manifest.cleaning.{counter:03}"));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.custom_flags(libc::O_NOFOLLOW);
        }
        match options.open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    Err(Error::InvalidFormat {
        details: "all numbered names for manifest.cleaning (000-999) are occupied".to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::provider::SegmentProvider;
    use crate::store::Repository;
    use crate::writer::record_writer::ChildNodesToWrite;
    use crate::writer::store_writer::test_support::*;

    #[test]
    fn a_full_unresolvable_journal_leaves_bootstrap_retryable() {
        let directory = TestDirectory::new("bootstrap-capacity");
        std::fs::create_dir_all(&directory.path).unwrap();
        let journal = directory.path.join("journal.log");
        let file = File::create(&journal).unwrap();
        file.set_len(crate::journal::MAX_JOURNAL_BYTES).unwrap();
        let result = WritableRepository::open(&directory.path);
        assert!(
            matches!(result, Err(Error::InvalidFormat { details }) if details.contains("maximum size"))
        );
        assert_eq!(
            file.metadata().unwrap().len(),
            crate::journal::MAX_JOURNAL_BYTES
        );
        assert!(!directory.path.join("data00000a.tar").exists());
        // A corrected journal must suffice, with no archive cleanup or
        // recovery command needed.
        file.set_len(0).unwrap();
        drop(file);
        WritableRepository::open(&directory.path)
            .unwrap()
            .close()
            .unwrap();
        Repository::open_regular(&directory.path)
            .unwrap()
            .content_root()
            .unwrap();
    }

    #[test]
    fn writes_survive_reopening_through_both_stores() {
        let directory = TestDirectory::new("reopen");
        {
            let store = WritableRepository::open(&directory.path).expect("bootstrap");
            store.close().expect("close");
        }
        {
            let store = WritableRepository::open(&directory.path).expect("reopen for write");
            let generation = store.writing_generation().expect("generation");
            let mut writer = store.record_writer(generation);
            let child = writer
                .write_node(Some("nt:unstructured"), &[], &ChildNodesToWrite::Zero, &[])
                .expect("child");
            let root = writer
                .write_node(
                    None,
                    &[],
                    &ChildNodesToWrite::One {
                        name: "content".to_owned(),
                        node: child,
                    },
                    &[],
                )
                .expect("root");
            let head = writer
                .write_node(
                    None,
                    &[],
                    &ChildNodesToWrite::One {
                        name: "root".to_owned(),
                        node: root,
                    },
                    &[],
                )
                .expect("super root");
            writer.finish().expect("finish");
            let previous = store.head();
            assert!(
                store.compare_and_set_head(previous, head),
                "compare and set succeeds"
            );
            store.close().expect("close");
        }
        let repository = Repository::open(&directory.path).expect("reader opens");
        let content = repository
            .node_at_path("/content")
            .expect("resolve")
            .expect("present");
        let template = content.template().expect("template");
        assert_eq!(template.primary_type.as_deref(), Some("nt:unstructured"));
        assert_eq!(
            repository.journal_entries().len(),
            2,
            "bootstrap plus one commit"
        );
    }

    #[test]
    fn every_written_segment_starts_with_a_segment_info_record() {
        let directory = TestDirectory::new("segment-info");
        let store = WritableRepository::open(&directory.path).expect("open fresh store");
        store.close().expect("close");

        let repository = Repository::open(&directory.path).expect("reader opens");
        let mut data_segments_seen = 0usize;
        for segment_identifier in repository.segment_identifiers() {
            if segment_identifier.is_bulk_segment() {
                continue;
            }
            data_segments_seen += 1;
            let view = repository.segment(segment_identifier).expect("segment");
            let first_record = view
                .structure
                .record_table()
                .first()
                .expect("a data segment has records")
                .record_number;
            let info = crate::content::value::read_string(
                &repository,
                crate::segment::record::RecordIdentifier::new(segment_identifier, first_record),
            )
            .expect("record 0 is a readable string");
            // The exact shape backup timestamp parsing and Java-side
            // diagnostics rely on: {"wid":"...","sno":N,"t":T}.
            assert!(
                info.starts_with("{\"wid\":\""),
                "unexpected info record {info:?}"
            );
            assert!(
                info.contains("\",\"sno\":"),
                "unexpected info record {info:?}"
            );
            assert!(info.contains(",\"t\":"), "unexpected info record {info:?}");
            assert!(info.ends_with('}'), "unexpected info record {info:?}");
        }
        assert!(
            data_segments_seen > 0,
            "a bootstrapped store must hold at least one data segment"
        );
    }

    #[test]
    fn the_lock_excludes_concurrent_writers() {
        let directory = TestDirectory::new("exclusion");
        let store = WritableRepository::open(&directory.path).expect("first open");
        assert!(
            WritableRepository::open(&directory.path).is_err(),
            "a second writable session must be refused"
        );
        store.close().expect("close");
    }

    #[cfg(unix)]
    #[test]
    fn writable_open_rejects_symlinked_journal_log() {
        let directory = TestDirectory::new("symlinked-journal");
        let outside = directory.path.join("outside-journal.log");
        std::fs::write(&outside, b"untouched\n").expect("write outside target");
        std::os::unix::fs::symlink(&outside, directory.path.join("journal.log"))
            .expect("create journal.log symlink");

        assert!(
            WritableRepository::open(&directory.path).is_err(),
            "WritableRepository::open must reject a symlinked journal.log"
        );
        assert!(
            WritableRepository::open_with_progress(
                &directory.path,
                &mut crate::progress::DiscardedProgress,
            )
            .is_err(),
            "WritableRepository::open_with_progress must reject a symlinked journal.log"
        );
        assert_eq!(
            std::fs::read(&outside).expect("read outside target"),
            b"untouched\n",
            "symlinked journal.log target must not be modified"
        );
    }

    #[test]
    fn populated_store_missing_journal_refuses_without_creating_empty_journal() {
        let directory = TestDirectory::new("missing-journal-populated");
        {
            let store = WritableRepository::open(&directory.path).expect("bootstrap");
            store.close().expect("close");
        }
        let journal_path = directory.path.join("journal.log");
        std::fs::remove_file(&journal_path).expect("remove journal.log");

        let error = WritableRepository::open(&directory.path)
            .err()
            .expect("populated store missing journal.log must be refused");
        assert!(
            error.to_string().contains("recover-journal"),
            "unexpected error: {error}"
        );
        assert!(
            !journal_path.exists() && std::fs::symlink_metadata(&journal_path).is_err(),
            "refusal must not create an empty journal.log on disk"
        );
    }

    #[cfg(unix)]
    #[test]
    fn open_prepared_rejects_symlinked_journal_log() {
        let directory = TestDirectory::new("open-prepared-symlink-journal");
        {
            let store = WritableRepository::open(&directory.path).expect("bootstrap");
            store.close().expect("close");
        }
        let journal_path = directory.path.join("journal.log");
        let outside = directory.path.join("outside-journal.log");
        std::fs::write(&outside, b"untouched\n").expect("write outside");
        std::fs::remove_file(&journal_path).expect("remove journal.log");
        std::os::unix::fs::symlink(&outside, &journal_path).expect("symlink journal.log");

        let lock = Arc::new(RepositoryLock::acquire(&directory.path).expect("acquire lock"));
        let result = WritableRepository::open_prepared(&directory.path, lock, 1);
        assert!(
            result.is_err(),
            "open_prepared must reject a symlinked journal.log"
        );
        assert_eq!(
            std::fs::read(&outside).expect("read outside"),
            b"untouched\n"
        );
    }

    #[test]
    fn upgrade_manifest_atomically_if_version_one_refuses_oversized_manifest() {
        let directory = TestDirectory::new("repo-upgrade-oversized-manifest");
        {
            let store = WritableRepository::open(&directory.path).expect("bootstrap");
            store.close().expect("close");
        }
        let mut oversized = vec![b'#'; 1024 * 1024 + 1];
        let prefix = b"store.version=1\n";
        oversized[..prefix.len()].copy_from_slice(prefix);
        std::fs::write(directory.path.join("manifest"), oversized)
            .expect("write oversized manifest");

        let error = WritableRepository::upgrade_manifest_atomically_if_version_one(&directory.path)
            .expect_err("oversized manifest must be refused");
        assert!(
            matches!(error, Error::InvalidFormat { .. }),
            "expected InvalidFormat, got {error:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn upgrade_manifest_atomically_if_version_one_refuses_symlinked_manifest() {
        let directory = TestDirectory::new("repo-upgrade-symlink-manifest");
        {
            let store = WritableRepository::open(&directory.path).expect("bootstrap");
            store.close().expect("close");
        }
        let outside = directory.path.join("outside-manifest");
        std::fs::write(&outside, b"store.version=1\n").expect("write outside manifest");
        let manifest_path = directory.path.join("manifest");
        std::fs::remove_file(&manifest_path).expect("remove manifest");
        std::os::unix::fs::symlink(&outside, &manifest_path).expect("symlink manifest");

        let error = WritableRepository::upgrade_manifest_atomically_if_version_one(&directory.path)
            .expect_err("symlinked manifest must be refused");
        assert!(
            matches!(error, Error::InvalidFormat { .. }),
            "expected InvalidFormat, got {error:?}"
        );
        assert_eq!(
            std::fs::read(&outside).expect("read outside"),
            b"store.version=1\n",
            "symlink target must not be modified"
        );
    }

    #[cfg(unix)]
    #[test]
    fn open_prepared_rejects_symlinked_archive_path() {
        let directory = TestDirectory::new("open-prepared-symlink-archive");
        {
            let store = WritableRepository::open(&directory.path).expect("bootstrap");
            store.close().expect("close");
        }
        let archive_path = directory.path.join("data00000a.tar");
        let target_path = directory.path.join("outside-archive.bak");
        std::fs::rename(&archive_path, &target_path).expect("move archive outside");
        std::os::unix::fs::symlink(&target_path, &archive_path).expect("symlink archive");

        let lock = Arc::new(RepositoryLock::acquire(&directory.path).expect("acquire lock"));
        let Err(error) = WritableRepository::open_prepared(&directory.path, lock, 1) else {
            panic!("open_prepared must reject a symlinked archive path");
        };
        assert!(
            matches!(error, Error::InvalidFormat { .. }),
            "expected InvalidFormat, got {error:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn open_prepared_rejects_symlinked_higher_generation_and_zero_byte_archives() {
        // Case 1: 0-byte higher-generation symlink alongside valid data00000a.tar.
        let directory = TestDirectory::new("open-prepared-symlink-0byte-b");
        {
            let store = WritableRepository::open(&directory.path).expect("bootstrap");
            store.close().expect("close");
        }
        let empty_target = directory.path.join("empty-target.bak");
        std::fs::write(&empty_target, b"").expect("create 0-byte target");
        std::os::unix::fs::symlink(&empty_target, directory.path.join("data00000b.tar"))
            .expect("symlink 0-byte higher-generation archive");

        let lock = Arc::new(RepositoryLock::acquire(&directory.path).expect("acquire lock"));
        let Err(error) = WritableRepository::open_prepared(&directory.path, lock, 1) else {
            panic!("open_prepared must reject a 0-byte symlinked higher-generation archive");
        };
        assert!(
            matches!(error, Error::InvalidFormat { .. }),
            "expected InvalidFormat, got {error:?}"
        );

        // Case 2: non-empty corrupt/non-winning higher-generation symlink alongside valid data00000a.tar.
        let directory2 = TestDirectory::new("open-prepared-symlink-nonempty-b");
        {
            let store = WritableRepository::open(&directory2.path).expect("bootstrap");
            store.close().expect("close");
        }
        let non_winning_target = directory2.path.join("corrupt-target.bak");
        std::fs::write(&non_winning_target, b"not a valid tar index").expect("write target");
        std::os::unix::fs::symlink(&non_winning_target, directory2.path.join("data00000b.tar"))
            .expect("symlink non-winning higher-generation archive");

        let lock2 = Arc::new(RepositoryLock::acquire(&directory2.path).expect("acquire lock"));
        let Err(error2) = WritableRepository::open_prepared(&directory2.path, lock2, 1) else {
            panic!("open_prepared must reject a non-winning symlinked higher-generation archive");
        };
        assert!(
            matches!(error2, Error::InvalidFormat { .. }),
            "expected InvalidFormat, got {error2:?}"
        );
    }
}
