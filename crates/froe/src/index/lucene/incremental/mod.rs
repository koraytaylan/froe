//! One `IndexWriter` session over an existing Lucene index, as Oak's
//! `DefaultIndexWriter` runs it inside a commit
//! (`docs/analysis/write-index-lifecycle.md` §6.6.1): opened
//! `CREATE_OR_APPEND`, fed `updateDocument` and `deleteDocuments` calls in
//! the editor's order, closed.
//!
//! What Lucene 4.7's `IndexWriter` does with that, reproduced:
//!
//! * **Open.** The last commit is read; `IndexFileDeleter` deletes every
//!   index file no commit it keeps references (`KeepOnlyLastCommit`); the
//!   index-wide field numbering is seeded from every segment's `.fnm`.
//! * **Buffer.** The first document allocates the next segment name
//!   (`_` + the counter in base 36). `updateDocument(term, doc)` deletes by
//!   `:path` and adds; `deleteDocuments` buffers a term and a
//!   `PrefixQuery`. A delete reaches the older segments whole, and the new
//!   segment's documents numbered before it. A document a doc-value type
//!   change stops is numbered and dropped, and its update's delete is
//!   never buffered.
//! * **Flush.** The new segment is written compound (`.cfs`, `.cfe`,
//!   `.si`), its flush-time deletions in `_<n>_1.del` — at `close`, and
//!   before it each time the writer's RAM fills the 16 MiB buffer
//!   (`ram_flush`), after which the next document starts the next segment
//!   and a delete reaches every document of the earlier ones. A flush
//!   the two JVM reference sizes place on different calls is refused
//!   (`R-lucene-ram-flush`). After a flush before `close` the policy may
//!   find a merge, which the merge thread runs ahead of Oak's (`merge`'s
//!   "merge thread's schedule"): its `_mergeInit` applies the buffered
//!   deletes to its segments and prunes the delete packets every segment
//!   has seen, and later deletes reach the merged segment whole.
//! * **Apply deletes.** `BufferedUpdatesStream` resolves the buffered
//!   deletes against every older segment's live documents; a segment left
//!   with none is dropped.
//! * **Merge** (`merge`): when a segment was flushed, the merge policy
//!   picks merges, which `SegmentMerger` writes as new segments.
//! * **Commit.** Each segment with new deletions writes its next `.del`
//!   generation; `segments_<N+1>` and `segments.gen` follow, and every file
//!   the new commit does not reference is deleted. A session that changed
//!   nothing commits nothing.
//!
//! The version `segments_N` records counts `SegmentInfos.changed()` calls:
//! one for a created index, one per segment name, one per published
//! segment, one when buffered deletes deleted something, one when a
//! segment was dropped, and the merges' own (see `merge`).

mod commit;
mod merge;
mod merge_policy;
#[cfg(test)]
mod packed_tests;
mod ram_flush;
#[cfg(test)]
mod ram_tests;
mod session;
pub mod suggester;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Cursor;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::index::lucene::codec::live_documents::write_live_documents;
use crate::index::lucene::codec::segment_info::SegmentDirectory;
use crate::index::lucene::read::Reader;
use crate::index::lucene::segment_reader::{DecodedPosting, IndexFiles, SegmentFiles};
use crate::index::lucene::segments::{
    CommitFile, SegmentEntry, generation_from_commit_file_name, read_commit_file,
};
use crate::index::lucene::writer::{Document, SegmentCodec};
use crate::java_hash::JavaHashMap;

pub use commit::{CommitEntry, commit_file_name, deletions_file_name, radix_36, segment_name};
pub use merge_policy::MergePolicyChoice;
pub use session::{SessionFeed, SessionPlaces, run_session};

/// `FieldNames.PATH`.
const PATH_FIELD: &str = ":path";

/// One call Oak's `DefaultIndexWriter` makes on Lucene's writer.
#[derive(Clone, Debug)]
pub enum WriterCall {
    /// `updateDocument(newPathTerm(path), document)`.
    Update {
        /// The document's `:path`.
        path: String,
        /// The document.
        document: Document,
    },
    /// `addDocument(document)`: a reindex's writer (`DefaultIndexWriter`
    /// with `reindex` set) adds every document without a delete term.
    Add {
        /// The document's `:path`.
        path: String,
        /// The document.
        document: Document,
    },
    /// `deleteDocuments(newPathTerm(path))` alone: the path-only document
    /// of a definition with a property regex.
    DeleteTerm {
        /// The path.
        path: String,
    },
    /// `deleteDocuments(newPathTerm(path))` and
    /// `deleteDocuments(new PrefixQuery(newPathTerm(path + "/")))`.
    DeleteSubtree {
        /// The removed node's path.
        path: String,
    },
}

/// How the session's writer is configured.
#[derive(Clone, Debug)]
pub struct WriterSettings {
    /// The definition's codec.
    pub codec: SegmentCodec,
    /// The definition's merge policy.
    pub merge_policy: MergePolicyChoice,
    /// `System.currentTimeMillis()` as each descriptor's `timestamp`
    /// diagnostic records it: the flush's, then each merge's in turn; the
    /// last reading repeats.
    pub timestamps: Vec<i64>,
    /// Whether `updateSuggester` opens a near-real-time reader before the
    /// writer closes: the new segment is flushed and the merges chosen
    /// before the session's deletes are applied, and the reader's
    /// `:suggest` terms are kept ([`SessionOutcome::suggest_terms`]).
    pub near_real_time: bool,
}

impl WriterSettings {
    /// The clock's `at`-th reading.
    pub(crate) fn timestamp(&self, at: usize) -> i64 {
        self.timestamps
            .get(at)
            .or_else(|| self.timestamps.last())
            .copied()
            .unwrap_or(0)
    }
}

/// What a session did to the directory.
#[derive(Clone, Debug, Default)]
pub struct SessionOutcome {
    /// Files written, by name, each at its path in the scratch directory.
    pub written: BTreeMap<String, PathBuf>,
    /// Files deleted from the directory.
    pub removed: BTreeSet<String>,
    /// The names of `written` in the order Lucene closed them.
    pub close_order: Vec<String>,
    /// Whether a new commit point was written.
    pub committed: bool,
    /// The commit's generation afterwards.
    pub generation: i64,
    /// How many `updateDocument` calls threw: Lucene numbered the document
    /// and keeps it deleted, never applying its delete term.
    pub failed_updates: usize,
    /// The near-real-time reader's distinct `:suggest` terms, when the
    /// session opened one and a document of it carries the field.
    pub suggest_terms: Option<Vec<Vec<u8>>>,
    /// Which of [`WriterSettings::timestamps`] the session read, in
    /// order: `0`, `1`, … for each flush and each merge that wrote a
    /// segment, as they came — the clock readings a descriptor records.
    pub readings: Vec<usize>,
    /// The flush control's delete bytes (compressed references) after
    /// each call, as a probe's trace reads `getDeleteBytesUsed`.
    #[cfg(test)]
    pub(crate) delete_bytes: Vec<i64>,
}

impl SessionOutcome {
    /// Whether the directory changed at all.
    #[must_use]
    pub fn changed(&self) -> bool {
        !self.written.is_empty() || !self.removed.is_empty()
    }
}

/// The order files are closed in, across every scratch directory of the
/// process: a later write draws a larger stamp.
static WRITE_SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The next write's stamp.
fn next_stamp() -> u64 {
    WRITE_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// A file directory under the session's scratch space.
pub(crate) struct ScratchDirectory {
    path: PathBuf,
    written: BTreeMap<String, PathBuf>,
    /// When each file of `written` was closed, by stamp.
    stamps: BTreeMap<String, u64>,
}

impl ScratchDirectory {
    fn new(path: &Path) -> Result<Self> {
        std::fs::create_dir_all(path)?;
        Ok(Self {
            path: path.to_path_buf(),
            written: BTreeMap::new(),
            stamps: BTreeMap::new(),
        })
    }

    /// The names of `kept`, in the order their files were closed —
    /// Lucene's order, which Oak's copy-on-write directory uploads them
    /// in.
    fn close_order<'name>(&self, kept: impl Iterator<Item = &'name String>) -> Vec<String> {
        let mut order: Vec<(u64, &String)> = kept
            .map(|name| (self.stamps.get(name).copied().unwrap_or(u64::MAX), name))
            .collect();
        order.sort();
        order.into_iter().map(|(_, name)| name.clone()).collect()
    }
}

/// Validates that `name` is a single normal filename without traversal or separators.
fn validate_scratch_file_name(name: &str) -> Result<()> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']) {
        return Err(Error::InvalidFormat {
            details: format!("invalid scratch file name {name:?}"),
        });
    }
    let mut components = Path::new(name).components();
    match (components.next(), components.next()) {
        (Some(std::path::Component::Normal(_)), None) => Ok(()),
        _ => Err(Error::InvalidFormat {
            details: format!("invalid scratch file name {name:?}"),
        }),
    }
}

impl SegmentDirectory for ScratchDirectory {
    fn write_file(
        &mut self,
        name: &str,
        write: &mut dyn FnMut(&mut dyn std::io::Write) -> Result<()>,
    ) -> Result<()> {
        validate_scratch_file_name(name)?;
        let path = self.path.join(name);
        let mut file = std::io::BufWriter::new(std::fs::File::create(&path)?);
        write(&mut file)?;
        std::io::Write::flush(&mut file)?;
        self.written.insert(name.to_owned(), path);
        self.stamps.insert(name.to_owned(), next_stamp());
        Ok(())
    }
}

impl SegmentDirectory for &mut ScratchDirectory {
    fn write_file(
        &mut self,
        name: &str,
        write: &mut dyn FnMut(&mut dyn std::io::Write) -> Result<()>,
    ) -> Result<()> {
        (**self).write_file(name, write)
    }
}

/// A segment of the index as the session sees it.
#[derive(Clone)]
pub(crate) struct LiveSegment {
    pub(crate) name: String,
    pub(crate) codec_name: String,
    pub(crate) document_count: i32,
    pub(crate) compound: bool,
    /// Its own files, `.si` included, no deletions file.
    pub(crate) files: Vec<String>,
    pub(crate) deletion_generation: i64,
    /// The deletions its last deletions file holds.
    pub(crate) deletion_count: i32,
    /// Deleted documents, once read or changed.
    pub(crate) deleted: Option<Vec<bool>>,
    /// Deletions not yet written.
    pub(crate) pending: bool,
    /// The commit entry it was read from, for an existing segment.
    pub(crate) entry: Option<SegmentEntry>,
    /// The byte length of each of its files, `.del` included.
    pub(crate) file_lengths: BTreeMap<String, u64>,
    /// Its `.fnm`'s fields, for the index-wide numbering.
    pub(crate) field_names: Vec<(
        String,
        i32,
        Option<crate::index::lucene::codec::field_infos::DocValuesType>,
    )>,
    /// For a segment the session merged, the first buffered delete that
    /// reaches it: the earlier ones reached the segments it merged.
    pub(crate) deletes_from: usize,
    /// `SegmentCommitInfo.bufferedDeletesGen`: the delete packets older
    /// than every segment's are pruned.
    pub(crate) delete_generation: i64,
}

impl LiveSegment {
    /// The documents deleted now, pending ones included.
    pub(crate) fn deleted_count(&self) -> i32 {
        match &self.deleted {
            Some(deleted) => {
                i32::try_from(deleted.iter().filter(|gone| **gone).count()).unwrap_or(i32::MAX)
            }
            None => self.deletion_count,
        }
    }

    /// Its deletions file at the current generation.
    pub(crate) fn deletions_file(&self) -> Option<String> {
        (self.deletion_generation > 0)
            .then(|| deletions_file_name(&self.name, self.deletion_generation))
    }
}

/// A buffered delete.
#[derive(Clone, Debug)]
enum BufferedDelete {
    Term(String),
    Prefix(String),
}

/// Where a delete was buffered: the session's flush generation then (how
/// many segments it had flushed) and the documents that generation's
/// per-thread writer held. It reaches every document of an older
/// generation and of the index, and those of its own numbered before it.
#[derive(Clone, Copy, Debug)]
struct Tag {
    generation: usize,
    upto: i32,
}

/// The deletes and where each was buffered.
struct Deletes {
    buffered: Vec<(BufferedDelete, Tag)>,
}

/// A segment this session flushed: its name and its documents' paths.
struct Generation {
    name: String,
    paths: Vec<String>,
}

/// The directory's latest commit, as `SegmentInfos.FindSegmentsFile`
/// finds it from `segments.gen` and the listing, or `None` for an empty
/// directory.
///
/// # Errors
///
/// A commit file that cannot be read.
pub fn latest_commit(files: &dyn IndexFiles, listing: &[String]) -> Result<Option<CommitFile>> {
    let hint = if listing.iter().any(|name| name == "segments.gen") {
        let bytes = files.read_file("segments.gen")?;
        let length = bytes.len() as u64;
        crate::index::lucene::segments::read_segments_gen(
            &mut crate::index::lucene::read::Reader::new(
                std::io::Cursor::new(bytes),
                "segments.gen",
                length,
            ),
        )
    } else {
        None
    };
    match crate::index::lucene::segments::commit_generation(listing, hint) {
        Some(generation) => Ok(Some(read_latest_commit(files, generation)?)),
        None => Ok(None),
    }
}

/// The commit at `generation`.
fn read_latest_commit(files: &dyn IndexFiles, generation: i64) -> Result<CommitFile> {
    let name = commit_file_name(generation);
    let bytes = files.read_file(&name)?;
    let length = bytes.len() as u64;
    let mut reader = Reader::new(Cursor::new(bytes), name.clone(), length);
    read_commit_file(&mut reader, &name, |info_name| {
        let bytes = files.read_file(info_name).map_err(|error| {
            crate::index::lucene::read::LuceneReadError::Malformed {
                file: info_name.to_owned(),
                offset: 0,
                details: error.to_string(),
            }
        })?;
        let length = bytes.len() as u64;
        Ok(Reader::new(Cursor::new(bytes), info_name, length))
    })
    .map_err(|error| Error::InvalidFormat {
        details: error.to_string(),
    })
    .and_then(|commit| {
        if generation_from_commit_file_name(&name) == Some(commit.generation) {
            Ok(commit)
        } else {
            Err(Error::InvalidFormat {
                details: format!("{name} is not generation {generation}"),
            })
        }
    })
}

/// An existing segment, with its field names and file lengths.
fn open_segment(files: &dyn IndexFiles, entry: &SegmentEntry) -> Result<LiveSegment> {
    let mut file_lengths = BTreeMap::new();
    for name in &entry.info.files {
        file_lengths.insert(name.clone(), files.file_length(name)?);
    }
    if let Some(deletions) = entry.deletions_file_name() {
        file_lengths.insert(deletions.clone(), files.file_length(&deletions)?);
    }
    let field_names = field_infos_of(files, entry)?;
    Ok(LiveSegment {
        name: entry.name.clone(),
        codec_name: entry.codec_name.clone(),
        document_count: entry.info.document_count,
        compound: entry.info.compound,
        files: entry.info.files.clone(),
        deletion_generation: entry.deletion_generation,
        deletion_count: entry.deletion_count,
        deleted: None,
        pending: false,
        entry: Some(entry.clone()),
        file_lengths,
        field_names,
        deletes_from: 0,
        delete_generation: 0,
    })
}

/// A segment's `.fnm` fields: name, number, doc-values type.
fn field_infos_of(
    files: &dyn IndexFiles,
    entry: &SegmentEntry,
) -> Result<
    Vec<(
        String,
        i32,
        Option<crate::index::lucene::codec::field_infos::DocValuesType>,
    )>,
> {
    let segment = SegmentFiles::open(files, entry)?;
    Ok(segment
        .field_infos()?
        .into_iter()
        .map(|field| (field.info.name, field.info.number, field.info.doc_values))
        .collect())
}

/// Indexes `paths` by path string to document numbers, in ascending document order.
fn index_paths(paths: &[String]) -> HashMap<&str, Vec<usize>> {
    let mut by_path: HashMap<&str, Vec<usize>> = HashMap::new();
    for (document, path) in paths.iter().enumerate() {
        by_path.entry(path.as_str()).or_default().push(document);
    }
    by_path
}

/// Marks ascending `docs` strictly before `upto` as deleted in `flags`, returning
/// how many were newly deleted.
fn mark_docs_before(flags: &mut [bool], docs: &[usize], upto: i32) -> usize {
    let limit = usize::try_from(upto).unwrap_or(0);
    let end = docs.partition_point(|&document| document < limit);
    let mut newly = 0usize;
    for &document in &docs[..end] {
        if let Some(gone) = flags.get_mut(document)
            && !*gone
        {
            *gone = true;
            newly += 1;
        }
    }
    newly
}

/// Marks all matching entries in `sorted_paths` strictly before `upto` as deleted.
fn mark_prefix_before(
    flags: &mut [bool],
    sorted_paths: &[(&str, usize)],
    prefix: &str,
    upto: i32,
) -> usize {
    let limit = usize::try_from(upto).unwrap_or(0);
    let start = sorted_paths.partition_point(|&(path, _)| path < prefix);
    let mut newly = 0usize;
    for &(path, document) in &sorted_paths[start..] {
        if !path.starts_with(prefix) {
            break;
        }
        if document < limit
            && let Some(gone) = flags.get_mut(document)
            && !*gone
        {
            *gone = true;
            newly += 1;
        }
    }
    newly
}

/// Marks every posting's document in `flags`, returning how many were newly deleted.
fn mark_postings_deleted(postings: &[DecodedPosting], flags: &mut [bool]) -> usize {
    let mut newly = 0usize;
    for posting in postings {
        let at = usize::try_from(posting.document).unwrap_or(usize::MAX);
        if let Some(gone) = flags.get_mut(at)
            && !*gone
        {
            *gone = true;
            newly += 1;
        }
    }
    newly
}

/// Applies the buffered deletes that reach a segment the session did not
/// flush — every one for a segment of the index, those buffered after its
/// merge for one the session merged (read through `files`, which must see
/// the session's own) — and returns how many documents they newly
/// deleted.
fn apply_to_existing(
    files: &dyn IndexFiles,
    segment: &mut LiveSegment,
    deletes: &Deletes,
) -> Result<usize> {
    let reaching = deletes
        .buffered
        .get(segment.deletes_from..)
        .unwrap_or_default();
    if reaching.is_empty() {
        return Ok(0);
    }
    let entry = merge::entry_of(segment);
    let reader = SegmentFiles::open(files, &entry)?;
    let fields = reader.field_infos()?;
    let terms = reader.terms(&fields, PATH_FIELD)?;
    let flags = segment.deleted.get_or_insert_with(|| {
        (0..reader.document_count)
            .map(|document| !reader.is_live(document))
            .collect()
    });
    let mut newly = 0usize;
    for (delete, _) in reaching {
        match delete {
            BufferedDelete::Term(path) => {
                let target = path.as_bytes();
                if let Ok(index) = terms.binary_search_by(|term| term.term.as_slice().cmp(target)) {
                    newly += mark_postings_deleted(&terms[index].postings, flags);
                }
            }
            BufferedDelete::Prefix(prefix) => {
                let prefix_bytes = prefix.as_bytes();
                let start = terms.partition_point(|term| term.term.as_slice() < prefix_bytes);
                for term in &terms[start..] {
                    if !term.term.starts_with(prefix_bytes) {
                        break;
                    }
                    newly += mark_postings_deleted(&term.postings, flags);
                }
            }
        }
    }
    segment.deletes_from = deletes.buffered.len();
    if newly > 0 {
        segment.pending = true;
    }
    Ok(newly)
}

/// Applies the deletes to a segment the session flushed as `generation`:
/// a later generation's to every document (the global packets), its own
/// prefix queries to the documents numbered before each (its private
/// packet; its own term deletes applied at the flush).
fn apply_to_new(
    segment: &mut LiveSegment,
    deletes: &Deletes,
    paths: &[String],
    generation: usize,
) -> usize {
    let reaching = deletes
        .buffered
        .get(segment.deletes_from..)
        .unwrap_or_default();
    if reaching.is_empty() {
        return 0;
    }
    let flags = segment
        .deleted
        .get_or_insert_with(|| vec![false; paths.len()]);
    let mut by_path: Option<HashMap<&str, Vec<usize>>> = None;
    let mut sorted_paths: Option<Vec<(&str, usize)>> = None;
    let mut newly = 0usize;
    for (delete, tag) in reaching {
        let upto = if tag.generation > generation {
            i32::MAX
        } else if tag.generation == generation && matches!(delete, BufferedDelete::Prefix(_)) {
            tag.upto
        } else {
            continue;
        };
        match delete {
            BufferedDelete::Term(term) => {
                let map = by_path.get_or_insert_with(|| index_paths(paths));
                if let Some(docs) = map.get(term.as_str()) {
                    newly += mark_docs_before(flags, docs, upto);
                }
            }
            BufferedDelete::Prefix(prefix) => {
                let sorted = sorted_paths.get_or_insert_with(|| {
                    let mut entries: Vec<(&str, usize)> = paths
                        .iter()
                        .enumerate()
                        .map(|(document, path)| (path.as_str(), document))
                        .collect();
                    entries.sort_unstable();
                    entries
                });
                newly += mark_prefix_before(flags, sorted, prefix, upto);
            }
        }
    }
    segment.deletes_from = deletes.buffered.len();
    if newly > 0 {
        segment.pending = true;
    }
    newly
}

/// Writes one deletions file.
fn write_deletions_file(
    directory: &mut ScratchDirectory,
    name: &str,
    document_count: i32,
    deleted: &[i32],
) -> Result<()> {
    let mut failure = None;
    directory.write_file(name, &mut |sink| {
        if let Err(error) = write_live_documents(sink, document_count, deleted) {
            failure = Some(error);
        }
        Ok(())
    })?;
    failure.map_or(Ok(()), Err)
}

/// The image's JVM, as `IndexWriter.setDiagnostics` records it. `os.version`
/// is the kernel the container runs on, which froe cannot know; the value
/// is the one the pinned image reported under the interop host, and only
/// its length can matter (to a merge policy weighing segment sizes).
const JVM_DIAGNOSTICS: [(&str, &str); 6] = [
    ("os", "Linux"),
    ("os.arch", "amd64"),
    ("os.version", "7.1.10-200.fc44.aarch64"),
    ("java.vendor", "Eclipse Adoptium"),
    ("java.version", "21.0.10"),
    ("lucene.version", "1.90.0"),
];

/// `IndexWriter.setDiagnostics(info, source, details)`: a `HashMap`, in
/// its iteration order.
pub(crate) fn lucene_diagnostics(
    source: &str,
    timestamp: i64,
    details: &[(String, String)],
) -> Vec<(String, String)> {
    let mut map: JavaHashMap<String> = JavaHashMap::new();
    for (key, value) in JVM_DIAGNOSTICS {
        map.insert(key.to_owned(), value.to_owned());
    }
    map.insert("source".to_owned(), source.to_owned());
    map.insert("timestamp".to_owned(), timestamp.to_string());
    for (key, value) in details {
        map.insert(key.clone(), value.clone());
    }
    map.iter()
        .map(|(key, value)| (key.to_owned(), value.clone()))
        .collect()
}

#[cfg(test)]
mod apply_tests {
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    use super::tests::Memory;
    use super::*;
    use crate::external_sort::{RunLocation, SortBudget};
    use crate::index::lucene::codec::postings::IndexOptions;
    use crate::index::lucene::segment_reader::SegmentFiles;
    use crate::index::lucene::writer::{Document, Field, SegmentCodec, StoredValue, Token};

    pub(super) fn path_doc(path: &str) -> Document {
        let mut field = Field::indexed(
            ":path",
            IndexOptions::Documents,
            vec![Token::new(
                path.as_bytes().to_vec(),
                1,
                0,
                i32::try_from(path.len()).unwrap_or(i32::MAX),
            )],
        );
        field.omit_norms = true;
        field.stored = Some(StoredValue::Text(path.to_owned()));
        Document::new().with(field)
    }

    pub(super) fn apply_outcome(memory: &mut Memory, outcome: &SessionOutcome) {
        for name in &outcome.removed {
            memory.files.remove(name);
        }
        for (name, path) in &outcome.written {
            memory
                .files
                .insert(name.clone(), std::fs::read(path).expect("written file"));
        }
    }

    pub(super) fn live_paths(memory: &Memory) -> BTreeSet<String> {
        let listing: Vec<String> = memory.files.keys().cloned().collect();
        let Some(commit) = latest_commit(memory, &listing).expect("latest_commit") else {
            return BTreeSet::new();
        };
        let mut paths = BTreeSet::new();
        for entry in &commit.segments {
            let reader = SegmentFiles::open(memory, entry).expect("open segment");
            let stored = reader.stored_documents().expect("stored documents");
            for (doc, entry) in stored.iter().enumerate() {
                let doc_id = i32::try_from(doc).expect("doc id");
                if !reader.is_live(doc_id) {
                    continue;
                }
                for (_, value) in &entry.fields {
                    if let StoredValue::Text(path) = value {
                        paths.insert(path.clone());
                    }
                }
            }
        }
        paths
    }

    pub(super) fn test_settings() -> WriterSettings {
        WriterSettings {
            codec: SegmentCodec::Oak,
            merge_policy: MergePolicyChoice::Tiered,
            timestamps: vec![1_700_000_000_000],
            near_real_time: false,
        }
    }

    pub(super) fn test_scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "froe_session_{tag}_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    pub(super) fn add_call(path: &str) -> WriterCall {
        WriterCall::Add {
            path: path.to_owned(),
            document: path_doc(path),
        }
    }

    pub(super) fn upd_call(path: &str) -> WriterCall {
        WriterCall::Update {
            path: path.to_owned(),
            document: path_doc(path),
        }
    }

    pub(super) fn del_subtree(path: &str) -> WriterCall {
        WriterCall::DeleteSubtree {
            path: path.to_owned(),
        }
    }

    #[test]
    fn large_batch_updates_and_prefix_deletes_produce_exact_live_docs() {
        let scratch = test_scratch("large_batch");
        let mut memory = Memory::default();
        let settings = test_settings();
        let budget = SortBudget::of_bytes(1 << 22);

        // Session 1: 2,500 initial docs plus 500 same-session updates (tests flush Term lookup).
        let mut calls1 = Vec::with_capacity(3000);
        for i in 0..1000 {
            calls1.push(add_call(&format!("/a/{i}")));
            calls1.push(add_call(&format!("/b/sub/{i}")));
        }
        for i in 0..500 {
            calls1.push(add_call(&format!("/c/{i}")));
            calls1.push(upd_call(&format!("/c/{i}")));
        }
        let s1 = scratch.join("s1");
        let runs1 = RunLocation::new(&s1, "runs");
        let outcome1 = run_session(
            SessionPlaces {
                files: &memory,
                listing: &[],
                scratch: &s1,
                runs: &runs1,
                budget: &budget,
            },
            &calls1,
            &settings,
        )
        .expect("session 1");
        apply_outcome(&mut memory, &outcome1);

        // Session 2: thousands of updates & prefix deletes against existing and newly flushed segments.
        let mut calls2 = Vec::with_capacity(3600);
        calls2.push(del_subtree("/a"));
        for i in 0..1000 {
            calls2.push(upd_call(&format!("/b/sub/{i}")));
        }
        for i in (0..500).step_by(2) {
            calls2.push(del_subtree(&format!("/c/{i}")));
        }
        for i in 0..1500 {
            calls2.push(del_subtree(&format!("/missing/{i}")));
        }
        calls2.extend([
            add_call("/b/sub/extra"),
            del_subtree("/b/sub/999"),
            del_subtree("/b"),
            add_call("/b/kept"),
        ]);

        let s2 = scratch.join("s2");
        let runs2 = RunLocation::new(&s2, "runs");
        let listing2: Vec<String> = memory.files.keys().cloned().collect();
        let outcome2 = run_session(
            SessionPlaces {
                files: &memory,
                listing: &listing2,
                scratch: &s2,
                runs: &runs2,
                budget: &budget,
            },
            &calls2,
            &settings,
        )
        .expect("session 2");
        apply_outcome(&mut memory, &outcome2);

        let mut expected: BTreeSet<String> = (0..500)
            .filter(|i| i % 2 != 0)
            .map(|i| format!("/c/{i}"))
            .collect();
        expected.insert("/b/kept".to_owned());

        assert_eq!(live_paths(&memory), expected);
        let _ = std::fs::remove_dir_all(&scratch);
    }
}
