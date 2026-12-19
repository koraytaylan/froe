//! The ordered mutation sequence of an import.
//!
//! The same shape plan 0007's apply has, and for the same reasons:
//!
//! 1. **Index records appended** into fresh archives at a number above every
//!    physical name — additive, so nothing existing is touched.
//! 2. **The definition rewritten** through task 0706's `DefinitionEdits`, so
//!    one identity discipline governs every property and child it does not
//!    name.
//! 3. **Every imported file read back** through `OakDirectory` from the open
//!    session and compared byte for byte, before anything is published.
//!    That is the one semantic claim an import can make about content it did
//!    not compute, and it is made where failing it costs nothing.
//! 4. **One `compare_and_set_head`, one `flush`.**
//! 5. **A fresh reopen**, verifying the head and each new subtree.
//!
//! The session is closed on every path. Plan 0007 learned that the hard way:
//! a returned error that left the archive without its trailers made the next
//! `froe compact` refuse the whole store as damaged.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::index::IndexDefinition;
use crate::progress::{ProgressObserver, Step, WorkUnit, count, observe};
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::DataStore;
use crate::writer::index::definition_update::{
    DefinitionEdits, INDEX_VERSION_PROPERTY, ReindexCount, STORED_DEFINITION_CHILD,
    clone_updated_definition_state, disabler_verdict, fresh_index_format_version,
    rewrite_definition,
};
use crate::writer::index::lucene_data_store::{ImportedDirectory, import_upload_order, track};
use crate::writer::index::lucene_directory::{DirectoryListing, OakDirectoryWriter};
use crate::writer::index::lucene_import::plan::PlannedImport;
use crate::writer::index::lucene_import::prepared::PreparedLuceneImport;
use crate::writer::record_writer::{
    PropertyToWrite, PropertyValuesToWrite, RecordWriter, SegmentSink,
};
use crate::writer::store_writer::{WritableRepository, verify_publication};

/// The step opened while index files are copied in.
const COPY_STEP: &str = "copying index files";

/// The step opened while they are read back.
const VERIFY_STEP: &str = "verifying the imported index";

/// Fired while the largest file of a definition is being streamed in: the
/// copy has appended records and the store's head still resolves the old
/// `:data`.
///
/// Only a test build names it: the reader that fires it is the only caller,
/// and that reader wraps a file only under `cfg(test)`.
#[cfg(test)]
const MID_FILE_COPY: &str = "lucene-import.mid-file-copy";

/// Fired after every file is written, read back and the spine rewritten,
/// and before the head moves: the store is unchanged plus unreferenced
/// archives.
const BEFORE_HEAD_PUBLISH: &str = "lucene-import.before-head-publish";

/// Fired between `compare_and_set_head`, which changes nothing on disk, and
/// `flush`, which seals, fsyncs and appends the journal line. The on-disk
/// prefix here is the same one [`BEFORE_HEAD_PUBLISH`] observes.
const AFTER_HEAD_PUBLISH_BEFORE_FLUSH: &str = "lucene-import.after-head-publish-before-flush";

/// Fired after the store is final and before it is read back: a failure
/// here is reported, never repaired.
const BEFORE_APPLIED_VERIFICATION: &str = "lucene-import.before-applied-verification";

/// One durability boundary of the mutation table, for the fault probes.
#[cfg(test)]
fn probe(cutpoint: &str) -> Result<()> {
    crate::writer::fault_injection::fail_if_armed(cutpoint)?;
    crate::writer::fault_injection::crash_if_armed(cutpoint);
    Ok(())
}

/// Outside a test build there are no cutpoints and this compiles to nothing.
#[cfg(not(test))]
#[inline]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the sibling this stands in for can fail, and the caller is the same either way"
)]
fn probe(cutpoint: &str) -> Result<()> {
    let _ = cutpoint;
    Ok(())
}

/// What one definition's import produced.
#[derive(Clone, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub struct ImportedIndex {
    /// The definition's path.
    pub path: String,
    /// Each file written, with its byte count.
    pub files: Vec<(String, u64)>,
    /// The fresh `uid` written to `:status`.
    pub unique_identifier: String,
    /// The `reindexCount` stored.
    pub reindex_count: u64,
    /// The hidden children dropped, as Oak's own definition updater drops
    /// them when it installs the file's node wholesale.
    pub dropped_hidden_children: Vec<String>,
    /// Mappings the import skipped, with the reason.
    pub skipped_mappings: Vec<(String, String)>,
}

/// What an import did.
#[derive(Clone, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub struct LuceneImportOutcome {
    /// One entry per definition, in plan order.
    pub indexes: Vec<ImportedIndex>,
    /// The checkpoint the state rule matched against.
    pub checkpoint: String,
    /// The head before the run.
    pub head_before: RecordIdentifier,
    /// The head after.
    pub head_after: RecordIdentifier,
}

impl LuceneImportOutcome {
    /// Whether the run moved the head.
    #[must_use]
    pub fn moved_the_head(&self) -> bool {
        self.head_before != self.head_after
    }

    /// Every file written, across every definition.
    #[must_use]
    pub fn file_count(&self) -> usize {
        self.indexes.iter().map(|index| index.files.len()).sum()
    }
}

/// Applies a prepared import.
pub(crate) fn apply_prepared(
    prepared: &PreparedLuceneImport,
    observer: &mut dyn ProgressObserver,
) -> Result<LuceneImportOutcome> {
    if prepared.plan.is_empty() {
        let repository = crate::store::Repository::open_regular_head(&prepared.directory)?;
        let head = repository.head_record_identifier();
        return Ok(LuceneImportOutcome {
            indexes: Vec::new(),
            checkpoint: prepared.plan.checkpoint.clone(),
            head_before: head,
            head_after: head,
        });
    }
    prepared.recheck_before_mutation()?;
    WritableRepository::upgrade_manifest_atomically_if_version_one(&prepared.directory)?;
    let data_store = prepared.data_store.as_ref().map(DataStore::writing);
    // The files read back, before publication and after, are in it.
    let _scope =
        crate::index::lucene::documents::custom_analyzers::with_data_store(data_store.as_ref());

    let store = WritableRepository::open_prepared(
        &prepared.directory,
        prepared.repository_lock.clone(),
        prepared.certified_archive_number,
    )?;
    let head_before = store.head();

    let written = write_every_index(&store, prepared, data_store.as_ref(), observer);

    // On the way out of a failure, put the session's head back where it was
    // found, then close: closing seals the archive, and a run that failed
    // after `compare_and_set_head` must not publish itself by closing.
    if written.is_err() {
        let current = store.head();
        if current != head_before {
            store.compare_and_set_head(current, head_before);
        }
    }
    let closed = store.close();
    let written = written?;
    verify_publication(closed, head_before, written.head_after, || {
        probe(BEFORE_APPLIED_VERIFICATION)?;
        verify_after_reopen(&prepared.directory, written.head_after, &written.records)
    })?;

    Ok(LuceneImportOutcome {
        indexes: written.indexes,
        checkpoint: prepared.plan.checkpoint.clone(),
        head_before,
        head_after: written.head_after,
    })
}

/// What the mutating half produced.
struct WrittenImport {
    indexes: Vec<ImportedIndex>,
    /// Each definition's rewritten record, by its path.
    records: BTreeMap<String, RecordIdentifier>,
    head_after: RecordIdentifier,
}

/// Everything that needs the store open.
fn write_every_index(
    store: &WritableRepository,
    prepared: &PreparedLuceneImport,
    data_store: Option<&DataStore>,
    observer: &mut dyn ProgressObserver,
) -> Result<WrittenImport> {
    let head_before = store.head();
    let total = prepared.plan.file_count();

    let mut rewritten: BTreeMap<String, RecordIdentifier> = BTreeMap::new();
    let mut indexes = Vec::new();
    let mut uploaded = Vec::new();
    {
        let mut writer = store.record_writer(store.writing_generation()?);
        let step = Step::new(COPY_STEP, WorkUnit::Files).with_total(count(total));
        let mut copied = 0usize;
        observe(observer, &step, |observer| {
            for import in &prepared.plan.imports {
                let (record, imported) = import_one(
                    store,
                    &mut writer,
                    import,
                    data_store,
                    &mut uploaded,
                    &mut |written| {
                        observer.step_advanced(count(copied + written));
                    },
                )?;
                copied += imported.files.len();
                rewritten.insert(import.path.clone(), record);
                indexes.push(imported);
            }
            observer.step_advanced(count(copied));
            Ok::<_, Error>(())
        })?;
        // The definition records must be in the store before the spine that
        // references them is written.
        writer.finish()?;
    }
    track_imported(store, prepared, &uploaded)?;

    let mut writer = store.record_writer(store.writing_generation()?);
    let head_after = rewrite_the_spine(store, &mut writer, head_before, &rewritten)?;

    let step = Step::new(VERIFY_STEP, WorkUnit::Files).with_total(count(total));
    observe(observer, &step, |observer| {
        verify_before_publication(store, prepared, &rewritten, observer)
    })?;

    store.check_journal_capacity(head_after)?;
    writer.finish()?;
    probe(BEFORE_HEAD_PUBLISH)?;
    if !store.compare_and_set_head(head_before, head_after) {
        return Err(Error::InvalidFormat {
            details: "the head moved while the import held the lock, which cannot happen \
                      and means the lock did not hold"
                .to_owned(),
        });
    }
    probe(AFTER_HEAD_PUBLISH_BEFORE_FLUSH)?;
    store.flush()?;

    Ok(WrittenImport {
        indexes,
        records: rewritten,
        head_after,
    })
}

/// One definition: its directories written, then its node rewritten.
fn import_one<Sink: SegmentSink>(
    store: &WritableRepository,
    writer: &mut RecordWriter<Sink>,
    import: &PlannedImport,
    data_store: Option<&DataStore>,
    uploaded: &mut Vec<ImportedDirectory>,
    report: &mut dyn FnMut(usize),
) -> Result<(RecordIdentifier, ImportedIndex)> {
    let content_root =
        store
            .head_node()
            .child_node("root")?
            .ok_or_else(|| Error::InvalidFormat {
                details: "the super-root has no \"root\" child node".to_owned(),
            })?;
    let definition_node =
        descend(&content_root, &import.path)?.ok_or_else(|| Error::InvalidFormat {
            details: format!("{} vanished between the plan and the apply", import.path),
        })?;
    let definition = IndexDefinition::read(&definition_node, &import.path).map_err(index_error)?;

    let mut hidden_children = Vec::new();
    let mut files = Vec::new();
    for (jcr_name, source) in &import.mappings {
        let (record, written, uploads) =
            write_directory(writer, &definition, source, data_store, &mut |count| {
                report(files.len() + count);
            })?;
        files.extend(written);
        uploaded.push(ImportedDirectory {
            lane: definition.lane.clone().unwrap_or_default(),
            index_directory: import.directory.clone(),
            source: source.clone(),
            uploads,
        });
        hidden_children.push((jcr_name.clone(), record));
    }

    // The bookkeeping oak-run performs, composed into one rewrite.
    let unique_identifier = epoch_milliseconds().to_string();
    let status = write_status_node(writer, &unique_identifier)?;
    hidden_children.push((":status".to_owned(), status));

    let dropped: Vec<String> = definition_node
        .child_node_entries()?
        .into_iter()
        .map(|(name, _)| name)
        .filter(|name| {
            name.starts_with(':') && !hidden_children.iter().any(|(kept, _)| kept == name)
        })
        .collect();

    // Oak's importer's data step raises the disabler's flag where Oak's own
    // reindex path raises it, so the cycle after an import behaves as it
    // would have. froe never acts on the flag.
    let verdict = disabler_verdict(&content_root, &definition_node)?;
    let mut edits = DefinitionEdits::reindexed(verdict, hidden_children);
    edits.reindex_count = ReindexCount::Set(import.reindex_count);
    // Oak's own cycle clears `corrupt`, and the importer's definition-refresh
    // step removes `indexImportState`.
    edits.property_removals.push("corrupt".to_owned());
    edits.property_removals.push("indexImportState".to_owned());

    // `:version`, written on every path through Oak's `ReindexOperations`
    // — every Lucene reindex and every import.
    let version = fresh_index_format_version(&definition_node)?;
    let version_value = writer.write_string(&version.to_string())?;
    edits.property_replacements.push(PropertyToWrite {
        name: INDEX_VERSION_PROPERTY.to_owned(),
        property_type: crate::PropertyType::Long,
        values: PropertyValuesToWrite::Single(version_value),
    });

    // `:index-definition` is a clone of the **updated** state on an import,
    // where a reindex clones the base state. Oak computes that state before
    // it sets the child, so the clone carries every property edit above and
    // none of the hidden children.
    let stored = clone_updated_definition_state(store, writer, &definition_node, &edits)?;
    edits
        .hidden_children
        .push((STORED_DEFINITION_CHILD.to_owned(), stored));
    let record = rewrite_definition(store, writer, &definition_node, &edits)?;

    Ok((
        record,
        ImportedIndex {
            path: import.path.clone(),
            files,
            unique_identifier,
            reindex_count: import.reindex_count,
            dropped_hidden_children: dropped,
            skipped_mappings: import.skipped_mappings.clone(),
        },
    ))
}

/// What one directory's copy produced: the `:data`-shaped record, each file
/// with its byte count, and each file with the data-store id it went to.
type WrittenDirectory = (RecordIdentifier, Vec<(String, u64)>, Vec<(String, String)>);

/// One local directory, streamed into a `:data`-shaped subtree.
fn write_directory<Sink: SegmentSink>(
    writer: &mut RecordWriter<Sink>,
    definition: &IndexDefinition,
    source: &Path,
    data_store: Option<&DataStore>,
    report: &mut dyn FnMut(usize),
) -> Result<WrittenDirectory> {
    let mut names: Vec<PathBuf> = std::fs::read_dir(source)?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_file())
        })
        .collect();
    // `LuceneIndexImporter.copyDirectory` copies `FSDirectory.listAll()` —
    // `File.list`, the directory's own order — into a fresh `OakDirectory`,
    // whose concurrent set stores `dirListing` in that history's order.
    let listed: Vec<String> = names
        .iter()
        .filter_map(|path| path.file_name().and_then(|name| name.to_str()))
        .map(str::to_owned)
        .collect();
    names.sort();

    // The definition's own settings, already resolved by the model: the
    // blob size clamped to Oak's minimum, and whether Oak would write a
    // `dirListing` at all. Re-deriving either here would let the writer and
    // the reader disagree about the same definition.
    let blob_size = definition.lucene.blob_size;
    let listing = if definition.lucene.save_directory_listing {
        DirectoryListing::Saved
    } else {
        DirectoryListing::Omitted
    };
    let mut builder = OakDirectoryWriter::new(writer, blob_size, listing)
        .with_data_store(data_store)
        .with_listing_order(
            crate::writer::index::lucene_directory::listing::fresh_order(
                listed.iter().map(String::as_str),
            ),
        );

    // The largest file is where a copy spends its time and where an
    // exhausted filesystem stops it, so that is where the cutpoint sits.
    #[cfg(test)]
    let largest = names
        .iter()
        .max_by_key(|path| std::fs::symlink_metadata(path).map_or(0, |data| data.len()))
        .cloned();

    let mut written = Vec::new();
    for path in names {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| Error::InvalidFormat {
                details: format!("{} has a name that is not UTF-8", path.display()),
            })?
            .to_owned();
        // One file at a time, streamed: the largest file bounds memory, not
        // the index.
        let handle = crate::index::lucene::check::open_regular_file_no_follow(&path)?;
        let length = handle.metadata()?.len();
        #[cfg(test)]
        {
            if Some(&path) == largest.as_ref() {
                builder.add_file(&name, ProbingReader::halfway_through(handle, &name, length))?;
            } else {
                builder.add_file(&name, handle)?;
            }
        }
        #[cfg(not(test))]
        {
            builder.add_file(&name, handle)?;
        }
        written.push((name, length));
        report(written.len());
    }
    let uploads = builder
        .take_blobs()
        .into_iter()
        .map(|blob| (blob.name, blob.identifier))
        .collect();
    Ok((builder.finish()?, written, uploads))
}

/// Appends the import's data-store records to the blob-id tracker, in the
/// order `IndexImporter` writes them, before the head moves.
fn track_imported(
    store: &WritableRepository,
    prepared: &PreparedLuceneImport,
    uploaded: &[ImportedDirectory],
) -> Result<()> {
    let records = uploaded
        .iter()
        .flat_map(|directory| &directory.uploads)
        .any(|(_, identifier)| !identifier.starts_with("0x"));
    if !records {
        return Ok(());
    }
    let Some(content_root) = store.head_node().child_node("root")? else {
        return Ok(());
    };
    let order = import_upload_order(&prepared.plan.input, uploaded)?;
    track(&prepared.directory, &content_root, &order);
    Ok(())
}

/// A reader that fires the mid-copy cutpoint partway through one file.
///
/// The cutpoint has to land *inside* a file rather than between two, because
/// what it models is the filesystem filling up: the copy has already
/// appended records for the bytes it read, and the error has to say which
/// file and how far into it the run got. Only test builds wrap a file in
/// one.
#[cfg(test)]
struct ProbingReader<Source> {
    source: Source,
    name: String,
    read: u64,
    fire_at: u64,
    fired: bool,
}

#[cfg(test)]
impl<Source: std::io::Read> ProbingReader<Source> {
    /// Fires once half of `length` bytes have passed.
    fn halfway_through(source: Source, name: &str, length: u64) -> Self {
        Self {
            source,
            name: name.to_owned(),
            read: 0,
            fire_at: length / 2,
            fired: false,
        }
    }
}

#[cfg(test)]
impl<Source: std::io::Read> std::io::Read for ProbingReader<Source> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let count = self.source.read(buffer)?;
        self.read += count as u64;
        if !self.fired && self.read >= self.fire_at {
            self.fired = true;
            probe(MID_FILE_COPY).map_err(|error| {
                std::io::Error::other(format!(
                    "the copy of {} stopped at byte {}: {error}",
                    self.name, self.read
                ))
            })?;
        }
        Ok(count)
    }
}

/// The `:status` node oak-run's importer leaves behind.
///
/// `uid` alone. The other three properties task 0601 records on a `:status`
/// node — `lastUpdated`, `indexedNodes` and `reindexCompletionTimestamp` —
/// are deliberately absent: Oak's importer leaves no post-import state to
/// copy them from. A recorded departure, visible to `froe index list` and to
/// Oak's own printer.
fn write_status_node<Sink: SegmentSink>(
    writer: &mut RecordWriter<Sink>,
    unique_identifier: &str,
) -> Result<RecordIdentifier> {
    let value = writer.write_string(unique_identifier)?;
    writer.write_node(
        None,
        &[],
        &crate::writer::record_writer::ChildNodesToWrite::Zero,
        &[PropertyToWrite {
            name: "uid".to_owned(),
            property_type: crate::PropertyType::String,
            values: PropertyValuesToWrite::Single(value),
        }],
    )
}

/// Rewrites the spine above every imported definition, each installed at
/// its own path — `/oak:index/<name>` or a nested `…/oak:index/<name>`
/// alike, as oak-run's importer writes the definition at its index path.
fn rewrite_the_spine<Sink: SegmentSink>(
    store: &WritableRepository,
    writer: &mut RecordWriter<Sink>,
    head: RecordIdentifier,
    rewritten: &BTreeMap<String, RecordIdentifier>,
) -> Result<RecordIdentifier> {
    let super_root = crate::content::node::NodeState::new(store, head);
    let content_root = super_root
        .child_node("root")?
        .ok_or_else(|| Error::InvalidFormat {
            details: "the super-root has no \"root\" child node".to_owned(),
        })?;
    let new_root = crate::writer::commit::rewrite_descendants(
        store,
        writer,
        content_root.record_identifier(),
        rewritten,
    )?;
    let mut super_edits = crate::writer::commit::ChildEdits::new();
    super_edits.insert("root".to_owned(), Some(new_root));
    crate::writer::commit::rewrite_node_with_child_edits(store, writer, Some(head), &super_edits)
}

const VERIFICATION_CHUNK_BYTES: usize = 64 * 1024;

#[derive(Debug, PartialEq, Eq)]
enum StreamComparison {
    Equal,
    ContentMismatch { offset: u64 },
    LengthMismatch { left_bytes: u64, right_bytes: u64 },
}

fn read_chunk(reader: &mut impl std::io::Read, buffer: &mut [u8]) -> Result<usize> {
    loop {
        match reader.read(buffer) {
            Ok(read) => return Ok(read),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
        }
    }
}

fn drain_remaining_bytes(reader: &mut impl std::io::Read, buffer: &mut [u8]) -> Result<u64> {
    let mut extra = 0u64;
    loop {
        let read = read_chunk(reader, buffer)?;
        if read == 0 {
            return Ok(extra);
        }
        extra += read as u64;
    }
}

fn compare_streams_in_chunks(
    mut left: impl std::io::Read,
    mut right: impl std::io::Read,
) -> Result<StreamComparison> {
    let mut left_buffer = vec![0u8; VERIFICATION_CHUNK_BYTES];
    let mut right_buffer = vec![0u8; VERIFICATION_CHUNK_BYTES];
    let (mut left_pos, mut left_len) = (0usize, 0usize);
    let (mut right_pos, mut right_len) = (0usize, 0usize);
    let mut compared_bytes = 0u64;
    loop {
        if left_pos == left_len {
            left_len = read_chunk(&mut left, &mut left_buffer)?;
            left_pos = 0;
        }
        if right_pos == right_len {
            right_len = read_chunk(&mut right, &mut right_buffer)?;
            right_pos = 0;
        }
        if left_len == 0 && right_len == 0 {
            return Ok(StreamComparison::Equal);
        }
        if left_len == 0 || right_len == 0 {
            let left_tail = if left_len == 0 {
                0
            } else {
                (left_len - left_pos) as u64 + drain_remaining_bytes(&mut left, &mut left_buffer)?
            };
            let right_tail = if right_len == 0 {
                0
            } else {
                (right_len - right_pos) as u64
                    + drain_remaining_bytes(&mut right, &mut right_buffer)?
            };
            return Ok(StreamComparison::LengthMismatch {
                left_bytes: compared_bytes + left_tail,
                right_bytes: compared_bytes + right_tail,
            });
        }
        let step = (left_len - left_pos).min(right_len - right_pos);
        if let Some(rel) = left_buffer[left_pos..left_pos + step]
            .iter()
            .zip(&right_buffer[right_pos..right_pos + step])
            .position(|(left_byte, right_byte)| left_byte != right_byte)
        {
            return Ok(StreamComparison::ContentMismatch {
                offset: compared_bytes + rel as u64,
            });
        }
        left_pos += step;
        right_pos += step;
        compared_bytes += step as u64;
    }
}

/// Every imported file read back through the open session and compared.
///
/// The one semantic claim an import can make about content it did not
/// compute, made before publication so that failing it costs nothing.
fn verify_before_publication(
    store: &WritableRepository,
    prepared: &PreparedLuceneImport,
    rewritten: &BTreeMap<String, RecordIdentifier>,
    observer: &mut dyn ProgressObserver,
) -> Result<()> {
    let mut verified = 0usize;
    for import in &prepared.plan.imports {
        let record = rewritten
            .get(&import.path)
            .copied()
            .ok_or_else(|| Error::InvalidFormat {
                details: format!("{} was planned but not written", import.path),
            })?;
        let node = crate::content::node::NodeState::new(store, record);
        let definition = IndexDefinition::read(&node, &import.path).map_err(index_error)?;

        for (jcr_name, source) in &import.mappings {
            let directory =
                crate::index::lucene::OakDirectory::open(store, &node, &definition, jcr_name)
                    .map_err(index_error)?
                    .ok_or_else(|| Error::InvalidFormat {
                        details: format!("{} has no {jcr_name} after the import", import.path),
                    })?;
            for file_name in directory.file_names() {
                let file = directory.file(file_name).map_err(index_error)?;
                let original_file = crate::index::lucene::check::open_regular_file_no_follow(
                    &source.join(file_name),
                )?;
                match compare_streams_in_chunks(file.reader(), original_file)? {
                    StreamComparison::Equal => {}
                    StreamComparison::ContentMismatch { offset } => {
                        return Err(Error::InvalidFormat {
                            details: format!(
                                "{}'s {jcr_name}/{file_name} differs from the file on disk \
                                 at byte offset {offset}; the import is refused before anything \
                                 is published",
                                import.path,
                            ),
                        });
                    }
                    StreamComparison::LengthMismatch {
                        left_bytes,
                        right_bytes,
                    } => {
                        return Err(Error::InvalidFormat {
                            details: format!(
                                "{}'s {jcr_name}/{file_name} reads back as {left_bytes} bytes \
                                 where the file on disk holds {right_bytes}; the import is \
                                 refused before anything is published",
                                import.path,
                            ),
                        });
                    }
                }
                verified += 1;
                observer.step_advanced(count(verified));
            }
        }
    }
    Ok(())
}

/// The head and the subtrees, after a reopen.
///
/// Each definition's path must reach **the record the import wrote**, not
/// merely a readable node: a definition installed anywhere but its own
/// path leaves the original at that path, which reads perfectly well.
fn verify_after_reopen(
    directory: &Path,
    published: RecordIdentifier,
    records: &BTreeMap<String, RecordIdentifier>,
) -> Result<()> {
    let repository = crate::store::Repository::open_regular_head(directory)?;
    if repository.head_record_identifier() != published {
        return Err(Error::InvalidFormat {
            details: format!(
                "the reopened store's head is {} rather than the {published} just published",
                repository.head_record_identifier()
            ),
        });
    }
    for (path, written) in records {
        let node = repository
            .node_at_path(path)?
            .ok_or_else(|| Error::InvalidFormat {
                details: format!("the published head does not reach {path}"),
            })?;
        if node.record_identifier() != *written {
            return Err(Error::InvalidFormat {
                details: format!(
                    "the published head reaches {} at {path}, not the {written} the import \
                     wrote",
                    node.record_identifier()
                ),
            });
        }
        crate::tooling::check::verify_node_tree(&repository, node.record_identifier())?;
    }
    Ok(())
}

/// Resolves an absolute path under `root`.
fn descend<'store>(
    root: &crate::content::node::NodeState<'store>,
    path: &str,
) -> Result<Option<crate::content::node::NodeState<'store>>> {
    let mut node = *root;
    for element in path.split('/').filter(|element| !element.is_empty()) {
        let Some(child) = node.child_node(element)? else {
            return Ok(None);
        };
        node = child;
    }
    Ok(Some(node))
}

/// An index-layer failure, as a store error.
fn index_error(error: crate::index::IndexError) -> Error {
    match error {
        crate::index::IndexError::Record(source) => source,
        other => Error::InvalidFormat {
            details: other.to_string(),
        },
    }
}

/// Now, in epoch milliseconds.
fn epoch_milliseconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn write_directory_skips_symlinks_and_no_follow_rejects_symlink_reads() {
        use super::write_directory;
        use crate::index::IndexDefinition;
        use crate::index::definitions_json_reader::ParsedNode;
        use crate::writer::index::lucene_import::materialize::materialize;
        use crate::writer::memory_segments::MemorySegments;
        use crate::writer::record_writer::RecordWriter;
        use crate::writer::segment_builder::GarbageCollectionGeneration;
        let root = std::env::temp_dir().join(format!(
            "froe-write-directory-symlink-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let source = root.join("data");
        std::fs::create_dir_all(&source).expect("create source dir");
        let outside = root.join("secret.txt");
        std::fs::write(&outside, b"secret-data").expect("write outside");
        std::fs::write(source.join("regular.txt"), b"ok").expect("write regular");
        std::os::unix::fs::symlink(&outside, source.join("linked.txt")).expect("symlink");

        let parsed = ParsedNode {
            properties: std::collections::BTreeMap::new(),
            children: std::collections::BTreeMap::new(),
        };
        let mat = materialize(&parsed).expect("materialize");
        let definition = IndexDefinition::read(&mat.node(), "/oak:index/lucene").expect("def");
        let mut writer = RecordWriter::new(
            MemorySegments::default(),
            GarbageCollectionGeneration {
                generation: 1,
                full_generation: 1,
                is_compacted: false,
            },
        );

        let (_record, written, _uploads) =
            write_directory(&mut writer, &definition, &source, None, &mut |_| {})
                .expect("write_directory");
        assert_eq!(written, vec![("regular.txt".to_owned(), 2)]);

        crate::index::lucene::check::open_regular_file_no_follow(&source.join("linked.txt"))
            .expect_err("O_NOFOLLOW must reject symlinked file");

        let _ = std::fs::remove_dir_all(&root);
    }

    struct ChunkedReader<'data> {
        bytes: &'data [u8],
        position: usize,
        max_chunk: usize,
    }

    impl std::io::Read for ChunkedReader<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let remaining = self.bytes.len() - self.position;
            let take = remaining.min(buf.len()).min(self.max_chunk);
            buf[..take].copy_from_slice(&self.bytes[self.position..self.position + take]);
            self.position += take;
            Ok(take)
        }
    }

    #[test]
    fn compare_streams_in_chunks_handles_multi_chunk_match_and_mismatches() {
        let payload: Vec<u8> = (0..(150 * 1024 + 37)).map(|i| (i % 251) as u8).collect();
        let left = ChunkedReader {
            bytes: &payload,
            position: 0,
            max_chunk: 17 * 1024 + 3,
        };
        let right = ChunkedReader {
            bytes: &payload,
            position: 0,
            max_chunk: 41 * 1024 + 5,
        };
        assert_eq!(
            super::compare_streams_in_chunks(left, right).expect("multi-chunk match"),
            super::StreamComparison::Equal
        );

        let mut modified = payload.clone();
        let mismatch_offset = 70 * 1024 + 19;
        modified[mismatch_offset] ^= 0xFF;
        let left_mismatch = ChunkedReader {
            bytes: &payload,
            position: 0,
            max_chunk: 64 * 1024,
        };
        let right_mismatch = ChunkedReader {
            bytes: &modified,
            position: 0,
            max_chunk: 19 * 1024,
        };
        assert_eq!(
            super::compare_streams_in_chunks(left_mismatch, right_mismatch)
                .expect("mid-stream mismatch"),
            super::StreamComparison::ContentMismatch {
                offset: mismatch_offset as u64,
            }
        );

        let truncated_len = 64 * 1024 + 1;
        let left_len = ChunkedReader {
            bytes: &payload[..truncated_len],
            position: 0,
            max_chunk: 32 * 1024,
        };
        let right_len = ChunkedReader {
            bytes: &payload,
            position: 0,
            max_chunk: 64 * 1024,
        };
        assert_eq!(
            super::compare_streams_in_chunks(left_len, right_len).expect("length mismatch"),
            super::StreamComparison::LengthMismatch {
                left_bytes: truncated_len as u64,
                right_bytes: payload.len() as u64,
            }
        );
    }
}
