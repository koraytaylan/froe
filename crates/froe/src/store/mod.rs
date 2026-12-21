//! The repository: opening a segment store directory read-only.
//!
//! Opening follows the read-only path of Oak's file store:
//!
//! 1. validate the `manifest` (a store without one but with archives is
//!    the legacy pre-tar format and is rejected; versions above 2 are
//!    newer than this reader);
//! 2. discover the `data*.tar` archives, keeping only the highest file
//!    generation letter of each archive number, and open them all —
//!    archives without a valid index (such as the one a live repository
//!    is currently writing) are recovered by scanning in memory;
//! 3. scan `journal.log` backwards for the newest revision whose segment
//!    exists, which becomes the head.
//!
//! The repository never takes the repository lock and never writes, so it
//! can safely open a live repository or a backup (like Oak it memory-maps
//! archives, relying on the store's never-modify-in-place file protocol —
//! see [`crate::tar_archive::archive`]). It implements
//! [`SegmentProvider`] with bounded caches for parsed segments, strings,
//! and templates — the hot metadata of any traversal.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

use crate::cache::{BoundedCache, CacheWeight};
use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::content::template::{CachedTemplate, Template, read_template};
use crate::content::value::read_string;
use crate::error::{Error, Result};
use crate::journal::{JournalEntry, JournalLine, JournalReader, JournalScan};
use crate::progress::{DiscardedProgress, ProgressObserver, Step, WorkUnit};
use crate::segment::identifier::SegmentIdentifier;
use crate::segment::parsed_segment::ParsedSegment;
use crate::segment::record::RecordIdentifier;
use crate::segment::view::SegmentView;
use crate::tar_archive::archive::TarArchiveReader;
use crate::tar_archive::file_name::group_file_generations_newest_first;

mod archives;
mod manifest;

pub use archives::*;
pub(crate) use manifest::*;

/// Cache budgets, in bytes.
///
/// Bytes rather than entries: a parsed segment's resident size follows the
/// number of records the segment happens to hold, which spans two orders of
/// magnitude across real stores. The previous entry caps held about 120 MB
/// of parsed segments on a typical AEM store and about 1.4 GB on a dense
/// one — the same configuration, an order of magnitude apart. These figures
/// are what the process actually holds, whatever the segments look like.
pub(crate) const SEGMENT_CACHE_BUDGET_BYTES: usize = 192 * 1024 * 1024;

pub(crate) const STRING_CACHE_BUDGET_BYTES: usize = 48 * 1024 * 1024;

pub(crate) const TEMPLATE_CACHE_BUDGET_BYTES: usize = 48 * 1024 * 1024;

/// A read-only segment store repository.
pub struct Repository {
    pub(crate) directory: PathBuf,
    pub(crate) require_regular_files: bool,
    /// Open archives, newest archive number first — the probe order for
    /// segments duplicated across archives.
    pub(crate) archives: Vec<TarArchiveReader>,
    /// Segment identifier to position in [`Self::archives`], resolved
    /// newest-archive-wins.
    pub(crate) segment_locations: HashMap<SegmentIdentifier, usize>,
    /// Retained lines in newest-first order, capped by the journal byte limit.
    journal_snapshot: Box<[u8]>,
    journal_entries: OnceLock<Vec<JournalEntry>>,
    // Only full scans expose journal_entry_count. The head-only view
    // keeps the inner provider private and exposes no history or count.
    journal_entries_scanned: usize,
    has_unparsed_journal_tail: bool,
    has_complete_journal_tip: bool,
    head_entry: JournalEntry,
    /// Position of the entry that supplied the head in the full journal.
    head_entry_index: usize,
    /// The resolved head: the record identifier of the super-root node.
    pub(crate) head_record_identifier: RecordIdentifier,
    pub(crate) parsed_segment_cache: RwLock<BoundedCache<SegmentIdentifier, Arc<ParsedSegment>>>,
    pub(crate) string_cache: RwLock<BoundedCache<RecordIdentifier, Arc<str>>>,
    pub(crate) template_cache: RwLock<BoundedCache<RecordIdentifier, CachedTemplate>>,
}

impl Repository {
    /// Opens the segment store in `directory` read-only.
    pub fn open(directory: &Path) -> Result<Self> {
        Self::open_with_progress(directory, &mut DiscardedProgress)
    }

    /// Opens the segment store in `directory` read-only, reporting the
    /// archive scan — the part that takes real time on a large store — to
    /// `observer`.
    pub fn open_with_progress(
        directory: &Path,
        observer: &mut dyn ProgressObserver,
    ) -> Result<Self> {
        Self::open_with_journal_limit(directory, usize::MAX, observer)
    }

    /// Opens the store like [`Self::open_with_progress`], retaining at most
    /// the newest `limit` entries for [`Self::journal_entries`] and
    /// [`Self::iter_journal_entries`]. Use zero to discard all entries.
    /// Validation, head resolution and the journal count always cover the
    /// entire journal, even when the head lies beyond the retained entries.
    pub fn open_with_journal_limit(
        directory: &Path,
        limit: usize,
        observer: &mut dyn ProgressObserver,
    ) -> Result<Self> {
        Self::open_with_progress_mode(directory, observer, false, JournalScan::Full { limit })
    }

    /// Regular-file open for writers that need a head and count, but no history.
    pub(crate) fn open_regular_head(directory: &Path) -> Result<Self> {
        Self::open_regular_with_journal_limit(directory, 0, &mut DiscardedProgress)
    }

    /// Opens the segment store in `directory` read-only while verifying every
    /// `.tar` archive and `journal.log` is a regular file opened with
    /// `O_NOFOLLOW` on Unix.
    pub(crate) fn open_regular(directory: &Path) -> Result<Self> {
        Self::open_regular_with_progress(directory, &mut DiscardedProgress)
    }

    /// Opens the segment store in `directory` read-only, exactly like
    /// [`Self::open_regular`], reporting the archive scan to `observer`.
    pub(crate) fn open_regular_with_progress(
        directory: &Path,
        observer: &mut dyn ProgressObserver,
    ) -> Result<Self> {
        Self::open_regular_with_journal_limit(directory, usize::MAX, observer)
    }

    /// Opens the store like [`Self::open_with_journal_limit`], also checking
    /// that archives and `journal.log` are regular files (with `O_NOFOLLOW`
    /// on Unix).
    pub fn open_regular_with_journal_limit(
        directory: &Path,
        limit: usize,
        observer: &mut dyn ProgressObserver,
    ) -> Result<Self> {
        Self::open_with_progress_mode(directory, observer, true, JournalScan::Full { limit })
    }

    fn open_with_progress_mode(
        directory: &Path,
        observer: &mut dyn ProgressObserver,
        require_regular_files: bool,
        scan: JournalScan,
    ) -> Result<Self> {
        if !directory.is_dir() {
            return Err(Error::InvalidFormat {
                details: format!("{} is not a directory", directory.display()),
            });
        }

        let archives = if require_regular_files {
            open_regular_archives_no_follow_with_progress(directory, observer)?
        } else {
            let archive_file_names = list_archive_file_names(directory)?;
            check_manifest(directory, ArchivePresence::of(&archive_file_names))?;
            open_archives_newest_valid_first(directory, &archive_file_names, observer)?
        };

        // Reserved up front from the archives' own entry counts. Growing a
        // map of this size by doubling holds the old and new tables at once
        // at every rehash, so the peak was half again the steady size for a
        // total that is knowable before the first insert.
        let expected_segments: usize = archives.iter().map(TarArchiveReader::segment_count).sum();
        let mut segment_locations = HashMap::with_capacity(expected_segments);
        for (archive_position, archive) in archives.iter().enumerate() {
            for segment_identifier in archive.segment_identifiers() {
                segment_locations
                    .entry(segment_identifier)
                    .or_insert(archive_position);
            }
        }

        let mut reader =
            JournalReader::open(&directory.join("journal.log"), require_regular_files)?;
        let mut snapshot = Vec::with_capacity(
            reader
                .byte_len()
                .min(scan.retention_limit().saturating_mul(64)),
        );
        let (summary, selection, entry) = reader.select_head(
            scan,
            |record| segment_locations.contains_key(&record.segment),
            |bytes| {
                if !snapshot.is_empty() {
                    snapshot.push(b'\n');
                }
                snapshot.extend_from_slice(bytes);
            },
        )?;
        let head_entry_index = selection.invalid_revisions + selection.missing_revisions;
        let (head_record_identifier, head_entry) =
            selection
                .record
                .zip(entry)
                .ok_or_else(|| Error::InvalidFormat {
                    details: format!(
                        "no journal revision in {} references an existing segment; \
                     cannot open a read-only store from an empty journal",
                        directory.display()
                    ),
                })?;

        Ok(Self {
            directory: directory.to_owned(),
            require_regular_files,
            archives,
            segment_locations,
            journal_snapshot: snapshot.into_boxed_slice(),
            journal_entries: OnceLock::new(),
            journal_entries_scanned: summary.count,
            has_unparsed_journal_tail: summary.has_unparsed_tail,
            has_complete_journal_tip: summary.tip_selection(selection).has_complete_tip,
            head_entry,
            head_entry_index,
            head_record_identifier,
            parsed_segment_cache: RwLock::new(BoundedCache::new(SEGMENT_CACHE_BUDGET_BYTES)),
            string_cache: RwLock::new(BoundedCache::new(STRING_CACHE_BUDGET_BYTES)),
            template_cache: RwLock::new(BoundedCache::new(TEMPLATE_CACHE_BUDGET_BYTES)),
        })
    }

    /// The directory this repository was opened from.
    #[must_use]
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// The open archives, newest archive number first.
    #[must_use]
    pub fn archives(&self) -> &[TarArchiveReader] {
        &self.archives
    }

    /// The retained journal entries, newest first. Materializes the slice
    /// on first access. See [`Self::open_with_journal_limit`].
    #[must_use]
    pub fn journal_entries(&self) -> &[JournalEntry] {
        self.journal_entries
            .get_or_init(|| self.iter_journal_entries().collect())
    }

    /// Decode the retained journal entries one at a time, newest first,
    /// from the snapshot taken at open.
    pub fn iter_journal_entries(&self) -> impl Iterator<Item = JournalEntry> + '_ {
        self.journal_snapshot
            .split(|b| *b == b'\n')
            .filter_map(JournalLine::parse)
            .map(|line| line.entry())
    }

    /// Number of entries in the entire journal, including any beyond the limit.
    #[must_use]
    pub fn journal_entry_count(&self) -> usize {
        self.journal_entries_scanned
    }

    /// Whether any nonempty line without a space follows the newest
    /// journal entry. Such a line may be a torn write.
    #[must_use]
    pub fn has_unparsed_journal_tail(&self) -> bool {
        self.has_unparsed_journal_tail
    }

    /// Whether a copy or content mutation would use a fallback revision.
    /// Includes a torn suffix which the journal parser could not turn into
    /// an entry, even when the newest complete entry resolved.
    #[must_use]
    pub fn head_requires_confirmation(&self) -> bool {
        self.skipped_journal_entries() != 0 || self.has_unparsed_journal_tail()
    }

    /// Whether the pinned journal tip is complete and its revision resolves.
    /// Includes line termination and the historical two-field journal form.
    #[must_use]
    pub fn has_complete_journal_tip(&self) -> bool {
        self.has_complete_journal_tip
    }

    /// The exact journal entry that supplied the head, including its timestamp.
    #[must_use]
    pub fn head_journal_entry(&self) -> &JournalEntry {
        &self.head_entry
    }

    /// Newer journal entries with invalid record identifiers or missing
    /// segments. Lines without a space yield no entry and are not counted.
    #[must_use]
    pub fn skipped_journal_entries(&self) -> usize {
        self.head_entry_index
    }

    /// The record identifier of the current head (the super-root node).
    #[must_use]
    pub fn head_record_identifier(&self) -> RecordIdentifier {
        self.head_record_identifier
    }

    /// The number of segments across all archives (duplicates counted
    /// once).
    #[must_use]
    pub fn segment_count(&self) -> usize {
        self.segment_locations.len()
    }

    /// Whether any archive contains the given segment.
    #[must_use]
    pub fn contains_segment(&self, segment_identifier: SegmentIdentifier) -> bool {
        self.segment_locations.contains_key(&segment_identifier)
    }

    /// All segment identifiers, in archive probe order. A segment served by
    /// two archives is yielded once per archive.
    pub fn segment_identifiers(&self) -> impl Iterator<Item = SegmentIdentifier> + '_ {
        self.archives
            .iter()
            .flat_map(TarArchiveReader::segment_identifiers)
    }

    /// Every segment identifier exactly once, in archive probe order.
    ///
    /// A store-wide scan that must not process a segment twice uses this
    /// rather than accumulating its own seen-set: the location map that
    /// settles duplicates is already built, so the deduplication is free
    /// where the caller's would have been one entry per segment.
    pub fn distinct_segment_identifiers(&self) -> impl Iterator<Item = SegmentIdentifier> + '_ {
        self.archives
            .iter()
            .enumerate()
            .flat_map(move |(position, archive)| {
                archive.segment_identifiers().filter(move |identifier| {
                    self.segment_locations.get(identifier) == Some(&position)
                })
            })
    }

    /// Returns the exact stored bytes of a segment from the active archive
    /// selection without parsing its header or record tables.
    ///
    /// This is the read-only escape hatch used by last-resort diagnostics:
    /// callers can still inspect a segment whose structure is corrupt enough
    /// that [`SegmentProvider::segment`] cannot construct a [`SegmentView`].
    pub fn segment_bytes(&self, segment_identifier: SegmentIdentifier) -> Result<&[u8]> {
        let archive_position = *self
            .segment_locations
            .get(&segment_identifier)
            .ok_or(Error::SegmentNotFound { segment_identifier })?;
        self.archives[archive_position]
            .segment_data(segment_identifier)
            .ok_or(Error::SegmentNotFound { segment_identifier })
    }

    /// The node state at an arbitrary node record.
    #[must_use]
    pub fn node(&self, record_identifier: RecordIdentifier) -> NodeState<'_> {
        NodeState::new(self, record_identifier)
    }

    /// The head node state: the *super-root*, whose children are `root`
    /// (the content tree) and, when checkpoints exist, `checkpoints`.
    #[must_use]
    pub fn head(&self) -> NodeState<'_> {
        self.node(self.head_record_identifier)
    }

    /// The content root — the node JCR paths are relative to.
    pub fn content_root(&self) -> Result<NodeState<'_>> {
        self.head()
            .child_node("root")?
            .ok_or_else(|| Error::InvalidFormat {
                details: "the super-root has no \"root\" child node".to_owned(),
            })
    }

    /// Resolves a content path such as `/content/dam` from the content
    /// root. `/` resolves to the content root itself.
    pub fn node_at_path(&self, path: &str) -> Result<Option<NodeState<'_>>> {
        let mut current = self.content_root()?;
        for name in path.split('/').filter(|name| !name.is_empty()) {
            match current.child_node(name)? {
                Some(child) => current = child,
                None => return Ok(None),
            }
        }
        Ok(Some(current))
    }

    /// The repository's checkpoints as `(name, checkpoint node)` pairs.
    /// Each checkpoint node has `created` and `timestamp` properties, a
    /// `properties` child with caller-supplied metadata, and a `root`
    /// child holding the content snapshot.
    pub fn checkpoints(&self) -> Result<Vec<(String, NodeState<'_>)>> {
        match self.head().child_node("checkpoints")? {
            None => Ok(Vec::new()),
            Some(checkpoints) => checkpoints.child_node_entries(),
        }
    }

    fn cached_template(&self, record_identifier: RecordIdentifier) -> Result<CachedTemplate> {
        load_through_cache(&self.template_cache, &record_identifier, || {
            read_template(self, record_identifier).map(CachedTemplate::new)
        })
    }
}

/// A read-only content view that stops scanning the journal once the head
/// resolves. The file size limit applies to the entire journal. The short
/// line budget applies to the scanned suffix only. For history, counts or
/// validation of older entries use [`Repository`].
#[derive(Debug)]
pub struct RepositoryHead(Repository);

impl RepositoryHead {
    /// Open the store read-only and report the archive scan to `observer`.
    pub fn open_with_progress(
        directory: &Path,
        observer: &mut dyn ProgressObserver,
    ) -> Result<Self> {
        Repository::open_with_progress_mode(directory, observer, false, JournalScan::HeadOnly)
            .map(Self)
    }

    /// The segment provider for queries against this snapshot.
    #[must_use]
    pub fn provider(&self) -> &dyn SegmentProvider {
        &self.0
    }

    /// The exact entry that supplied the head, including its timestamp.
    #[must_use]
    pub fn head_journal_entry(&self) -> &JournalEntry {
        self.0.head_journal_entry()
    }

    /// Newer entries with invalid identifiers or missing segments.
    #[must_use]
    pub fn skipped_journal_entries(&self) -> usize {
        self.0.skipped_journal_entries()
    }

    /// Whether a nonempty line without a space follows the newest entry.
    #[must_use]
    pub fn has_unparsed_journal_tail(&self) -> bool {
        self.0.has_unparsed_journal_tail()
    }

    /// The selected super-root.
    #[must_use]
    pub fn head(&self) -> NodeState<'_> {
        self.0.head()
    }

    /// The root of the content tree.
    pub fn content_root(&self) -> Result<NodeState<'_>> {
        self.0.content_root()
    }

    /// Resolve a path relative to the content root.
    pub fn node_at_path(&self, path: &str) -> Result<Option<NodeState<'_>>> {
        self.0.node_at_path(path)
    }

    /// The repository's checkpoints as name and node pairs.
    pub fn checkpoints(&self) -> Result<Vec<(String, NodeState<'_>)>> {
        self.0.checkpoints()
    }

    /// Read an explicit revision or another node record in this snapshot.
    #[must_use]
    pub fn node(&self, record: RecordIdentifier) -> NodeState<'_> {
        self.0.node(record)
    }
}

impl SegmentProvider for Repository {
    fn segment(&self, segment_identifier: SegmentIdentifier) -> Result<SegmentView<'_>> {
        let bytes = self.segment_bytes(segment_identifier)?;
        let structure =
            load_through_cache(&self.parsed_segment_cache, &segment_identifier, || {
                ParsedSegment::parse(segment_identifier, bytes).map(Arc::new)
            })?;
        Ok(SegmentView {
            structure,
            bytes: bytes.into(),
        })
    }

    fn string(&self, record_identifier: RecordIdentifier) -> Result<Arc<str>> {
        load_through_cache(&self.string_cache, &record_identifier, || {
            read_string(self, record_identifier).map(Arc::from)
        })
    }

    fn template(&self, record_identifier: RecordIdentifier) -> Result<Arc<Template>> {
        Ok(self.cached_template(record_identifier)?.template)
    }

    fn template_property_slot(
        &self,
        record_identifier: RecordIdentifier,
        name: &str,
    ) -> Result<(Arc<Template>, Option<usize>)> {
        let cached = self.cached_template(record_identifier)?;
        let slot = cached.property_slot(name);
        Ok((cached.template, slot))
    }
}

impl std::fmt::Debug for Repository {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "Repository({}, {} archives, {} segments)",
            self.directory.display(),
            self.archives.len(),
            self.segment_locations.len()
        )
    }
}

/// Loads `key` from `cache`, filling a miss from `load` without holding the
/// lock across the derivation — a miss re-reads mapped bytes, never waits
/// on another thread's decode of a different key.
pub(crate) fn load_through_cache<Key, Value>(
    cache: &RwLock<BoundedCache<Key, Value>>,
    key: &Key,
    load: impl FnOnce() -> Result<Value>,
) -> Result<Value>
where
    Key: Copy + Eq + std::hash::Hash,
    Value: Clone + CacheWeight,
{
    if let Some(cached) = cache
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(key)
    {
        return Ok(cached);
    }
    let value = load()?;
    cache
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(*key, value.clone());
    Ok(value)
}

/// Opens a single `.tar` archive read-only while verifying it is a regular
/// file, using `O_NOFOLLOW` on Unix, and verifying `(dev, ino)` identity
/// between `symlink_metadata` and the opened file descriptor.
pub(crate) fn open_regular_archive_no_follow(path: &Path) -> Result<TarArchiveReader> {
    let link_metadata = std::fs::symlink_metadata(path)?;
    if !link_metadata.file_type().is_file() {
        return Err(Error::InvalidFormat {
            details: format!("archive {} is not a regular file", path.display()),
        });
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    let file_metadata = file.metadata()?;
    if !file_metadata.file_type().is_file() {
        return Err(Error::InvalidFormat {
            details: format!("archive {} is not a regular file", path.display()),
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if link_metadata.dev() != file_metadata.dev() || link_metadata.ino() != file_metadata.ino()
        {
            return Err(Error::InvalidFormat {
                details: format!(
                    "archive {} changed file identity while opening",
                    path.display()
                ),
            });
        }
    }
    TarArchiveReader::open_file(path, &file)
}

#[cfg(all(test, unix))]
mod tests {
    use std::path::PathBuf;

    use super::Repository;
    use crate::writer::store_writer::WritableRepository;

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("froe-store-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn limited_journal_keeps_only_the_requested_prefix_and_resolves_an_older_head() {
        let store = TempDir::new("limited-journal");
        WritableRepository::open(&store.path)
            .unwrap()
            .close()
            .unwrap();
        let path = store.path.join("journal.log");
        let original = std::fs::read_to_string(&path).unwrap();
        let journal = format!("{}invalid root 2\r\ntorn\n", original.repeat(4096));
        std::fs::write(&path, journal).unwrap();
        let limited = |limit| {
            Repository::open_with_journal_limit(
                &store.path,
                limit,
                &mut crate::progress::DiscardedProgress,
            )
            .unwrap()
        };
        let head = limited(0);
        assert!(head.journal_snapshot.is_empty());
        assert_eq!(head.journal_entries(), &[]);
        assert_eq!(head.journal_entry_count(), 4097);
        assert_eq!(head.skipped_journal_entries(), 1);
        assert!(head.has_unparsed_journal_tail());

        let one = limited(1);
        assert_eq!(&*one.journal_snapshot, b"invalid root 2");
        assert_eq!(one.head_journal_entry(), head.head_journal_entry());
        let full = Repository::open(&store.path).unwrap();
        std::fs::write(&path, format!("ignored\r{original}\r\n")).unwrap();
        assert!(!limited(0).has_unparsed_journal_tail());
        assert_eq!(
            one.iter_journal_entries().next().unwrap().revision_text,
            "invalid"
        );
        assert_eq!(full.head_journal_entry(), head.head_journal_entry());
        assert!(full.journal_entries.get().is_none());
        assert_eq!(&full.journal_entries()[..1], one.journal_entries());
        assert_eq!(full.journal_entries().len(), 4097);
        assert!(full.has_unparsed_journal_tail());
    }

    #[test]
    fn an_entry_limit_does_not_hide_excessive_short_lines_before_a_good_head() {
        let store = TempDir::new("limited-budget");
        WritableRepository::open(&store.path)
            .unwrap()
            .close()
            .unwrap();
        let path = store.path.join("journal.log");
        let mut bytes = b" \n".repeat(crate::journal::MAX_SHORT_JOURNAL_LINES + 1);
        bytes.extend(std::fs::read(&path).unwrap());
        std::fs::write(&path, bytes).unwrap();
        let error = Repository::open_regular_with_journal_limit(
            &store.path,
            1,
            &mut crate::progress::DiscardedProgress,
        )
        .unwrap_err();
        assert!(error.to_string().contains("lines shorter than 39 bytes"));
    }

    #[test]
    fn open_regular_refuses_symlinked_archive_and_journal_without_following() {
        let store = TempDir::new("open-regular-symlinks");
        let outside = TempDir::new("open-regular-outside");
        std::fs::create_dir_all(&outside.path).expect("create outside dir");
        {
            let writer = WritableRepository::open(&store.path).expect("bootstrap");
            writer.close().expect("close");
        }

        // Replace journal.log with a symlink to an external copy of journal.log.
        let external_journal = outside.path.join("journal.log");
        std::fs::copy(store.path.join("journal.log"), &external_journal).expect("copy journal");
        std::fs::remove_file(store.path.join("journal.log")).expect("remove journal");
        std::os::unix::fs::symlink(&external_journal, store.path.join("journal.log"))
            .expect("symlink journal");

        assert!(
            Repository::open_regular(&store.path).is_err(),
            "open_regular must refuse symlinked journal.log"
        );

        // Restore regular journal.log and replace data00000a.tar with a symlink
        // to an external copy of data00000a.tar.
        std::fs::remove_file(store.path.join("journal.log")).expect("remove journal symlink");
        std::fs::copy(&external_journal, store.path.join("journal.log")).expect("restore journal");

        let external_tar = outside.path.join("data00000a.tar");
        std::fs::copy(store.path.join("data00000a.tar"), &external_tar).expect("copy tar");
        std::fs::remove_file(store.path.join("data00000a.tar")).expect("remove tar");
        std::os::unix::fs::symlink(&external_tar, store.path.join("data00000a.tar"))
            .expect("symlink tar");

        assert!(
            Repository::open_regular(&store.path).is_err(),
            "open_regular must refuse symlinked .tar archive"
        );
    }
}
