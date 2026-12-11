//! A reusable Lucene 4.7.2 segment reader for search: the segment's files,
//! its parsed `.fnm` with the norms and doc-values bits, live documents,
//! `maxDoc`, every stored field of a document (Lucene40 and compressing
//! formats, binary values), and the composite over `segments_N` order with
//! each leaf's `docBase`.
//!
//! QI §5.1 and QI §5.13 gaps 1, 7 and 8 specify it; the formats are
//! `docs/analysis/lucene-4-7-codec.md`'s. The parsers underneath are the
//! ones froe already reads segments with — `segments.rs` for the commit and
//! `.si`, `compound.rs` for `.cfe`, `segment_reader` for `.fnm`, `.del` and
//! stored records, `term_lookup::compressed` for compressed chunks — so a
//! format has one reader. What this module adds is the shape a search
//! needs: files opened once and read by random access through
//! [`SegmentFiles`], one [`SegmentReader`] per `SegmentCommitInfo`
//! (Lucene's `SegmentReader`), and [`CompositeSegments`], the
//! `StandardDirectoryReader` over the latest commit with its leaves in
//! `segments_N` order and each leaf's `docBase` the running sum of the
//! earlier leaves' `maxDoc` (`BaseCompositeReader`, QI §5.1).
//!
//! Every size and count a file supplies is checked against the file before
//! it drives an allocation; corrupt input is a [`SearchError`], never a
//! panic.

#![allow(
    dead_code,
    reason = "the segment reader of plan 0013; the terms (1340), doc-values (1341) and leaf-view \
              (1342) tasks are its remaining callers"
)]

pub(crate) mod field_infos;
pub(crate) mod live_documents;
pub(crate) mod stored_fields;

use std::io::{Cursor, Read, Seek, SeekFrom};

use crate::index::IndexError;
use crate::index::lucene::codec::field_infos::FieldInfo;
use crate::index::lucene::compound::{CompoundTableOfContents, read_table_of_contents};
use crate::index::lucene::directory::{OakDirectory, OakIndexFile};
use crate::index::lucene::read::{LuceneReadError, Reader};
use crate::index::lucene::search::api::SearchError;
use crate::index::lucene::segment_reader::StoredDocument;
use crate::index::lucene::segments::{
    CommitFile, SEGMENTS_GEN_FILE_NAME, SegmentEntry, commit_generation,
    generation_from_commit_file_name, is_commit_file_name, read_commit_file, read_segments_gen,
};

use field_infos::FieldInfos;
use live_documents::LiveDocuments;
use stored_fields::StoredFieldsReader;

/// A source a [`Reader`] can stand on.
pub(crate) trait ReadSeek: Read + Seek {}
impl<Source: Read + Seek> ReadSeek for Source {}

/// A bounded reader over one file of a segment.
pub(crate) type FileReader<'file> = Reader<Box<dyn ReadSeek + 'file>>;

/// One file of a Lucene directory, opened: Lucene's `IndexInput` factory.
pub(crate) trait IndexFile {
    /// `IndexInput.length()`.
    fn length(&self) -> u64;
    /// A fresh reader at offset 0.
    fn reader(&self) -> Box<dyn ReadSeek + '_>;
}

impl IndexFile for OakIndexFile<'_> {
    fn length(&self) -> u64 {
        OakIndexFile::length(self)
    }

    fn reader(&self) -> Box<dyn ReadSeek + '_> {
        Box::new(OakIndexFile::reader(self))
    }
}

/// Where a commit's files are read from: Lucene's `Directory`.
pub(crate) trait SearchDirectory {
    /// `listAll()`.
    fn file_names(&self) -> Vec<String>;

    /// `openInput(name)`.
    ///
    /// # Errors
    ///
    /// A file that is absent or cannot be opened. A store failure or
    /// refusal is carried as [`SearchError::Io`] around the original error,
    /// which [`index_error`] recovers.
    fn open_file(&self, name: &str) -> Result<Box<dyn IndexFile + '_>, SearchError>;
}

impl SearchDirectory for OakDirectory<'_> {
    fn file_names(&self) -> Vec<String> {
        OakDirectory::file_names(self).to_vec()
    }

    fn open_file(&self, name: &str) -> Result<Box<dyn IndexFile + '_>, SearchError> {
        match self.file(name) {
            Ok(file) => Ok(Box::new(file)),
            Err(error) => Err(SearchError::Io(std::io::Error::other(error))),
        }
    }
}

/// A directory held in memory, by file name.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct MemoryDirectory {
    /// The files.
    pub(crate) files: std::collections::BTreeMap<String, Vec<u8>>,
}

#[cfg(test)]
impl SearchDirectory for MemoryDirectory {
    fn file_names(&self) -> Vec<String> {
        self.files.keys().cloned().collect()
    }

    fn open_file(&self, name: &str) -> Result<Box<dyn IndexFile + '_>, SearchError> {
        match self.files.get(name) {
            Some(bytes) => Ok(Box::new(MemoryFile(bytes.as_slice()))),
            None => Err(SearchError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("no file {name}"),
            ))),
        }
    }
}

/// A file of a [`MemoryDirectory`].
#[cfg(test)]
struct MemoryFile<'bytes>(&'bytes [u8]);

#[cfg(test)]
impl IndexFile for MemoryFile<'_> {
    fn length(&self) -> u64 {
        self.0.len() as u64
    }

    fn reader(&self) -> Box<dyn ReadSeek + '_> {
        Box::new(Cursor::new(self.0))
    }
}

/// The [`IndexError`] a [`SearchDirectory`] failed with — a store failure
/// or an `R-query-external-blob` refusal — when `error` carries one.
pub(crate) fn index_error(error: &SearchError) -> Option<&IndexError> {
    match error {
        SearchError::Io(io) => io.get_ref()?.downcast_ref::<IndexError>(),
        _ => None,
    }
}

/// A read failure of the primitive readers, as a search error: a source
/// failure is I/O, everything else is a corrupt file.
pub(crate) fn from_lucene(error: LuceneReadError) -> SearchError {
    match error {
        LuceneReadError::Source { .. } => SearchError::Io(std::io::Error::other(error)),
        other => SearchError::Corrupt(other.to_string()),
    }
}

/// A failure of `segment_reader`'s parsers, which is always a malformed
/// file.
pub(crate) fn from_record(error: &crate::Error) -> SearchError {
    SearchError::Corrupt(error.to_string())
}

/// A window over a compound file's entry.
struct Window<Source> {
    source: Source,
    start: u64,
    length: u64,
    position: u64,
}

impl<Source: Read + Seek> Read for Window<Source> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let remaining = self.length.saturating_sub(self.position);
        let wanted = buffer
            .len()
            .min(usize::try_from(remaining).unwrap_or(usize::MAX));
        if wanted == 0 {
            return Ok(0);
        }
        self.source
            .seek(SeekFrom::Start(self.start + self.position))?;
        let read = self.source.read(&mut buffer[..wanted])?;
        self.position += read as u64;
        Ok(read)
    }
}

impl<Source: Read + Seek> Seek for Window<Source> {
    fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
        let target = match position {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::End(offset) => self.length.checked_add_signed(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
        };
        match target {
            Some(target) if target <= self.length => {
                self.position = target;
                Ok(target)
            }
            _ => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "seeking outside a compound file entry",
            )),
        }
    }
}

/// One segment's files, opened once: loose in the directory, or inside its
/// `.cfs` (`CompoundFileDirectory`). Each is addressed by its
/// **segment-stripped** name (`.fnm`, `_Lucene41_0.doc`), as a compound
/// file stores them.
pub(crate) struct SegmentFiles<'directory> {
    segment: String,
    loose: Vec<(String, Box<dyn IndexFile + 'directory>)>,
    compound: Option<(Box<dyn IndexFile + 'directory>, CompoundTableOfContents)>,
}

impl<'directory> SegmentFiles<'directory> {
    /// Opens the files of `segment`: its compound pair when the `.si` says
    /// compound, otherwise every file the `.si` lists.
    ///
    /// # Errors
    ///
    /// A file that is absent or cannot be opened, or a malformed `.cfe`.
    pub(crate) fn open(
        directory: &'directory dyn SearchDirectory,
        segment: &SegmentEntry,
    ) -> Result<Self, SearchError> {
        if segment.info.compound {
            let entries_name = format!("{}.cfe", segment.name);
            let entries = directory.open_file(&entries_name)?;
            let data = directory.open_file(&format!("{}.cfs", segment.name))?;
            let mut reader = Reader::new(entries.reader(), entries_name, entries.length());
            let contents = read_table_of_contents(
                &mut reader,
                i64::try_from(data.length()).unwrap_or(i64::MAX),
            )
            .map_err(from_lucene)?;
            return Ok(Self {
                segment: segment.name.clone(),
                loose: Vec::new(),
                compound: Some((data, contents)),
            });
        }
        let mut loose = Vec::with_capacity(segment.info.files.len());
        for name in &segment.info.files {
            let stripped = crate::index::lucene::compound::strip_segment_name(name).to_owned();
            loose.push((stripped, directory.open_file(name)?));
        }
        Ok(Self {
            segment: segment.name.clone(),
            loose,
            compound: None,
        })
    }

    /// The segment's stripped file names, in `.cfe` or `.si` order.
    pub(crate) fn names(&self) -> Vec<&str> {
        match &self.compound {
            Some((_, contents)) => contents
                .entries
                .iter()
                .map(|entry| entry.name.as_str())
                .collect(),
            None => self.loose.iter().map(|(name, _)| name.as_str()).collect(),
        }
    }

    /// The first stripped name ending with `suffix` (`.fnm`, `.doc`).
    pub(crate) fn find(&self, suffix: &str) -> Option<&str> {
        self.names().into_iter().find(|name| name.ends_with(suffix))
    }

    /// A reader over the file whose stripped name is `name`, or `None`
    /// when the segment has no such file.
    pub(crate) fn open_named(&self, name: &str) -> Option<FileReader<'_>> {
        let display = format!("{}{name}", self.segment);
        if let Some((data, contents)) = &self.compound {
            let entry = contents.entries.iter().find(|entry| entry.name == name)?;
            // `read_table_of_contents` validated both against the `.cfs`.
            let window = Window {
                source: data.reader(),
                start: u64::try_from(entry.offset).unwrap_or(0),
                length: u64::try_from(entry.length).unwrap_or(0),
                position: 0,
            };
            let length = window.length;
            return Some(Reader::new(Box::new(window), display, length));
        }
        self.loose
            .iter()
            .find(|(stripped, _)| stripped == name)
            .map(|(_, file)| Reader::new(file.reader(), display, file.length()))
    }

    /// A reader over the first file whose stripped name ends with
    /// `suffix`, or `None`.
    pub(crate) fn open_suffix(&self, suffix: &str) -> Option<FileReader<'_>> {
        let name = self.find(suffix)?.to_owned();
        self.open_named(&name)
    }

    /// A reader over the first file whose stripped name ends with
    /// `suffix`, which the segment must have.
    ///
    /// # Errors
    ///
    /// A segment without such a file.
    pub(crate) fn required(&self, suffix: &str) -> Result<FileReader<'_>, SearchError> {
        self.open_suffix(suffix).ok_or_else(|| {
            SearchError::Corrupt(format!("segment {} has no {suffix} file", self.segment))
        })
    }

    /// The whole of the required file ending with `suffix`, with its
    /// display name: for the small files (`.fnm`) a parser reads at once.
    ///
    /// # Errors
    ///
    /// As [`Self::required`], or a read failure.
    pub(crate) fn read_whole(&self, suffix: &str) -> Result<(String, Vec<u8>), SearchError> {
        let mut reader = self.required(suffix)?;
        let name = reader.file_name().to_owned();
        let length = usize::try_from(reader.length())
            .map_err(|_| SearchError::Corrupt(format!("{name} is longer than memory")))?;
        let bytes = reader.read_exact(length).map_err(from_lucene)?;
        Ok((name, bytes))
    }
}

/// One segment of a commit, read as Lucene's `SegmentReader` reads it:
/// field infos, live documents and stored fields opened up front, with
/// its place in the composite.
pub(crate) struct SegmentReader<'directory> {
    entry: SegmentEntry,
    files: SegmentFiles<'directory>,
    field_infos: FieldInfos,
    live: LiveDocuments,
    doc_base: i32,
    stored: StoredFieldsReader,
}

impl<'directory> SegmentReader<'directory> {
    /// Opens the segment `entry` names, at `doc_base` in its composite.
    ///
    /// # Errors
    ///
    /// A file that is missing or malformed, or a codec froe cannot read.
    pub(crate) fn open(
        directory: &'directory dyn SearchDirectory,
        entry: &SegmentEntry,
        doc_base: i32,
    ) -> Result<Self, SearchError> {
        if entry.field_infos_generation != -1 {
            // `SegmentReader.readFieldInfos` reads `_N_<gen>.fnm` once
            // doc values were updated in place (`IndexWriter
            // .updateNumericDocValue`); Oak never updates doc values, so a
            // segment carrying a generation is not an Oak segment.
            return Err(SearchError::Corrupt(format!(
                "segment {} carries field-infos generation {}, which only in-place doc-values \
                 updates write and Oak never makes",
                entry.name, entry.field_infos_generation
            )));
        }
        let files = SegmentFiles::open(directory, entry)?;
        let field_infos = FieldInfos::read(&files)?;
        let live = LiveDocuments::read(directory, entry)?;
        let stored = StoredFieldsReader::open(&files, entry)?;
        Ok(Self {
            entry: entry.clone(),
            files,
            field_infos,
            live,
            doc_base,
            stored,
        })
    }

    /// The segment's name, such as `_0`.
    pub(crate) fn name(&self) -> &str {
        &self.entry.name
    }

    /// Its commit entry.
    pub(crate) const fn entry(&self) -> &SegmentEntry {
        &self.entry
    }

    /// Its files.
    pub(crate) const fn files(&self) -> &SegmentFiles<'directory> {
        &self.files
    }

    /// `maxDoc()`: the `.si` document count, deleted documents included.
    pub(crate) const fn max_doc(&self) -> i32 {
        self.entry.info.document_count
    }

    /// `numDocs()`: `maxDoc` less the commit's deletion count
    /// (`SegmentReader` takes it from `SegmentCommitInfo.getDelCount`, not
    /// from the bits).
    pub(crate) const fn num_docs(&self) -> i32 {
        self.entry
            .info
            .document_count
            .saturating_sub(self.entry.deletion_count)
    }

    /// `docBase`: the earlier leaves' `maxDoc` summed.
    pub(crate) const fn doc_base(&self) -> i32 {
        self.doc_base
    }

    /// Whether `doc` is live: `getLiveDocs()` is `null`, or has it set.
    /// A document outside `0..maxDoc` is not.
    pub(crate) fn is_live(&self, doc: i32) -> bool {
        (0..self.max_doc()).contains(&doc) && self.live.is_live(doc)
    }

    /// The live documents, `None` when the segment has no deletions.
    pub(crate) const fn live_documents(&self) -> &LiveDocuments {
        &self.live
    }

    /// The parsed `.fnm`.
    pub(crate) const fn field_infos(&self) -> &FieldInfos {
        &self.field_infos
    }

    /// The field's `.fnm` record, if the segment has the field.
    pub(crate) fn field(&self, name: &str) -> Option<&FieldInfo> {
        self.field_infos.by_name(name).map(|read| &read.info)
    }

    /// `document(doc)`: every stored field of `doc`, in stored order.
    /// Deleted documents are read too, as Lucene's `document` reads them.
    ///
    /// # Errors
    ///
    /// A `doc` outside `0..maxDoc`, or a malformed `.fdx` or `.fdt`.
    pub(crate) fn document(&self, doc: i32) -> Result<StoredDocument, SearchError> {
        if !(0..self.max_doc()).contains(&doc) {
            return Err(SearchError::Corrupt(format!(
                "document {doc} is outside segment {} of {} documents",
                self.entry.name,
                self.max_doc()
            )));
        }
        self.stored.document(&self.files, &self.field_infos, doc)
    }
}

/// The reader Oak's `IndexSearcher` searches when no NRT reader is open:
/// `DirectoryReader.open` over the latest commit, its leaves in
/// `segments_N` order (QI §5.1).
pub(crate) struct CompositeSegments<'directory> {
    commit: CommitFile,
    leaves: Vec<SegmentReader<'directory>>,
    max_doc: i32,
}

impl<'directory> CompositeSegments<'directory> {
    /// Opens the latest commit of `directory`, or `None` when it holds no
    /// commit file (`IndexNotFoundException`).
    ///
    /// The generation is `SegmentInfos.FindSegmentsFile`'s: the larger of
    /// the listing's highest `segments_N` and a coherent `segments.gen`.
    ///
    /// # Errors
    ///
    /// A commit, segment or file that cannot be read, or documents beyond
    /// `Integer.MAX_VALUE` (`BaseCompositeReader`'s "Too many documents").
    pub(crate) fn open(
        directory: &'directory dyn SearchDirectory,
    ) -> Result<Option<Self>, SearchError> {
        let listing = directory.file_names();
        let hint = if listing.iter().any(|name| name == SEGMENTS_GEN_FILE_NAME) {
            let file = directory.open_file(SEGMENTS_GEN_FILE_NAME)?;
            let mut reader = Reader::new(file.reader(), SEGMENTS_GEN_FILE_NAME, file.length());
            read_segments_gen(&mut reader)
        } else {
            None
        };
        let Some(generation) = commit_generation(&listing, hint) else {
            return Ok(None);
        };
        let commit_name = listing
            .iter()
            .filter(|name| is_commit_file_name(name))
            .find(|name| generation_from_commit_file_name(name) == Some(generation))
            .cloned()
            .ok_or_else(|| {
                SearchError::Corrupt(format!(
                    "the commit generation {generation} names a commit file the directory does \
                     not hold"
                ))
            })?;
        let commit = {
            let file = directory.open_file(&commit_name)?;
            let mut reader = Reader::new(file.reader(), commit_name.clone(), file.length());
            read_commit_file(&mut reader, &commit_name, |info_name| {
                let file =
                    directory
                        .open_file(info_name)
                        .map_err(|error| LuceneReadError::Source {
                            file: info_name.to_owned(),
                            details: error.to_string(),
                        })?;
                let length = file.length();
                let mut bytes = Vec::new();
                file.reader()
                    .take(length)
                    .read_to_end(&mut bytes)
                    .map_err(|error| LuceneReadError::Source {
                        file: info_name.to_owned(),
                        details: error.to_string(),
                    })?;
                Ok(Reader::new(Cursor::new(bytes), info_name, length))
            })
            .map_err(from_lucene)?
        };
        Self::over_commit(directory, commit).map(Some)
    }

    /// The composite over `commit`'s segments, in its order.
    ///
    /// # Errors
    ///
    /// As [`Self::open`].
    pub(crate) fn over_commit(
        directory: &'directory dyn SearchDirectory,
        commit: CommitFile,
    ) -> Result<Self, SearchError> {
        let mut leaves = Vec::with_capacity(commit.segments.len());
        let mut doc_base = 0i32;
        for entry in &commit.segments {
            let leaf = SegmentReader::open(directory, entry, doc_base)?;
            doc_base = doc_base.checked_add(leaf.max_doc()).ok_or_else(|| {
                SearchError::Corrupt(format!(
                    "Too many documents, composite IndexReaders cannot exceed {}",
                    i32::MAX
                ))
            })?;
            leaves.push(leaf);
        }
        Ok(Self {
            commit,
            leaves,
            max_doc: doc_base,
        })
    }

    /// The commit read.
    pub(crate) const fn commit(&self) -> &CommitFile {
        &self.commit
    }

    /// The leaves, in `segments_N` order.
    pub(crate) fn leaves(&self) -> &[SegmentReader<'directory>] {
        &self.leaves
    }

    /// `maxDoc()`: every leaf's, deleted documents included.
    pub(crate) const fn max_doc(&self) -> i32 {
        self.max_doc
    }

    /// `numDocs()`: every leaf's.
    pub(crate) fn num_docs(&self) -> i32 {
        self.leaves
            .iter()
            .fold(0i32, |sum, leaf| sum.saturating_add(leaf.num_docs()))
    }

    /// The leaf a global document id falls in and its segment-local id
    /// (`ReaderUtil.subIndex`), or `None` outside `0..maxDoc`.
    pub(crate) fn leaf_of(&self, doc: i32) -> Option<(usize, i32)> {
        if !(0..self.max_doc).contains(&doc) {
            return None;
        }
        // The last leaf whose `docBase` is at most `doc`: of leaves sharing
        // a base, the empty ones come first, and `subIndex` steps past
        // them to the last.
        let at = self
            .leaves
            .partition_point(|leaf| leaf.doc_base() <= doc)
            .checked_sub(1)?;
        Some((at, doc - self.leaves[at].doc_base()))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::path::Path;

    use super::*;
    use crate::index::lucene::segment_reader::IndexFiles;
    use crate::index::lucene::segments::SegmentInfo;
    use crate::index::lucene::writer::{SegmentCodec, StoredValue};

    /// A fixture directory under `tests/fixtures`, its notes left out.
    pub(crate) fn fixture(relative: &str) -> MemoryDirectory {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(relative);
        let mut directory = MemoryDirectory::default();
        for entry in std::fs::read_dir(&root).expect("the fixture directory") {
            let entry = entry.expect("a fixture entry");
            let name = entry.file_name().into_string().expect("a UTF-8 name");
            if name == "README.md" || name == "STATE.txt" {
                continue;
            }
            directory
                .files
                .insert(name, std::fs::read(entry.path()).expect("a fixture file"));
        }
        directory
    }

    /// `segment_reader`, which decodes a segment whole, as the oracle the
    /// random-access reads are compared with.
    struct Oracle<'a>(&'a MemoryDirectory);

    impl IndexFiles for Oracle<'_> {
        fn read_file(&self, name: &str) -> crate::error::Result<Vec<u8>> {
            self.0
                .files
                .get(name)
                .cloned()
                .ok_or_else(|| crate::Error::InvalidFormat {
                    details: format!("no file {name}"),
                })
        }
    }

    /// Every document of `leaf`, read by random access in reverse and then
    /// in order, equals what the whole-segment decode finds, and its live
    /// bits are the oracle's.
    pub(crate) fn assert_matches_oracle(directory: &MemoryDirectory, leaf: &SegmentReader<'_>) {
        let oracle = crate::index::lucene::segment_reader::SegmentFiles::open(
            &Oracle(directory),
            leaf.entry(),
        )
        .expect("the oracle opens the segment");
        let expected = oracle.stored_documents().expect("the oracle's documents");
        assert_eq!(expected.len(), leaf.max_doc() as usize);
        for doc in (0..leaf.max_doc()).rev().chain(0..leaf.max_doc()) {
            assert_eq!(
                leaf.document(doc).expect("a document"),
                expected[doc as usize],
                "document {doc} of {}",
                leaf.name()
            );
            assert_eq!(leaf.is_live(doc), oracle.is_live(doc), "document {doc}");
        }
        assert_eq!(
            leaf.field_infos().len(),
            oracle.field_infos().expect("the oracle's fields").len()
        );
    }

    /// The text of stored field `name` in `doc`.
    pub(crate) fn stored_text(leaf: &SegmentReader<'_>, doc: i32, name: &str) -> Option<String> {
        let number = leaf.field_infos().by_name(name)?.info.number;
        leaf.document(doc)
            .expect("a document")
            .fields
            .into_iter()
            .find_map(|(field, value)| match value {
                StoredValue::Text(text) if field == number => Some(text),
                _ => None,
            })
    }

    /// The live `:path`s of a composite, in global document order.
    fn live_paths(composite: &CompositeSegments<'_>) -> Vec<String> {
        let mut paths = Vec::new();
        for leaf in composite.leaves() {
            for doc in 0..leaf.max_doc() {
                if leaf.is_live(doc) {
                    paths.extend(stored_text(leaf, doc, ":path"));
                }
            }
        }
        paths
    }

    /// A commit entry for a fixture kept without its `.si`.
    fn entry(name: &str, codec: &str, documents: i32) -> SegmentEntry {
        SegmentEntry {
            name: name.to_owned(),
            codec_name: codec.to_owned(),
            deletion_generation: -1,
            deletion_count: 0,
            field_infos_generation: -1,
            info: SegmentInfo {
                lucene_version: "4.7".to_owned(),
                document_count: documents,
                compound: true,
                diagnostics: Vec::new(),
                files: Vec::new(),
            },
        }
    }

    /// Lucene's own `Lucene46` (LZ4) and `compressingCodec` (Deflate, two
    /// `.fdx` blocks, sliced and empty chunks) segments, every document
    /// located through `.fdx`.
    #[test]
    fn lucene_s_compressed_stored_fields_read_by_random_access() {
        for (fixture_name, codec, documents) in [
            ("lucene-4-7-lucene46-codec", "Lucene46", 300),
            ("lucene-4-7-compressing-codec", "compressingCodec", 12_000),
        ] {
            let directory = fixture(fixture_name);
            let entry = entry("_0", codec, documents);
            let leaf = SegmentReader::open(&directory, &entry, 0).expect("the segment opens");
            assert_matches_oracle(&directory, &leaf);
            for doc in [0, 127, 128, 150, 299] {
                assert_eq!(
                    stored_text(&leaf, doc, ":path"),
                    Some(format!("/content/node/{doc}"))
                );
            }
            if documents == 12_000 {
                assert_eq!(stored_text(&leaf, 1000, ":path"), None);
                assert!(
                    leaf.document(1000)
                        .expect("an empty document")
                        .fields
                        .is_empty()
                );
                assert_eq!(
                    stored_text(&leaf, 11_999, ":path").as_deref(),
                    Some("/content/node/11999")
                );
            }
        }
    }

    /// Oak's own `oakCodec` sample: `Lucene40` stored fields, through the
    /// commit, `segments.gen` and `.si`.
    #[test]
    fn oak_s_sample_index_opens_through_its_commit() {
        let directory = fixture("lucene-4-7-sample-index");
        let composite = CompositeSegments::open(&directory)
            .expect("the commit opens")
            .expect("a commit");
        assert_eq!(composite.commit().generation, 1);
        assert_eq!((composite.max_doc(), composite.num_docs()), (5, 5));
        let leaf = &composite.leaves()[0];
        assert_eq!((leaf.name(), leaf.doc_base()), ("_0", 0));
        assert_matches_oracle(&directory, leaf);
        assert_eq!(live_paths(&composite).len(), 5);
    }

    /// Oak's segment whose second document a doc-value type change
    /// dropped: deleted in `_0_1.del`, still readable.
    #[test]
    fn a_dropped_document_is_deleted_and_still_stored() {
        let directory = fixture("lucene-4-7-dropped-document");
        let mut entry = entry("_0", "oakCodec", 3);
        entry.deletion_generation = 1;
        entry.deletion_count = 1;
        let leaf = SegmentReader::open(&directory, &entry, 0).expect("the segment opens");
        assert!(leaf.live_documents().has_deletions());
        assert_eq!(
            (0..3).map(|doc| leaf.is_live(doc)).collect::<Vec<_>>(),
            [true, false, true]
        );
        assert_eq!(leaf.num_docs(), 2);
        assert_matches_oracle(&directory, &leaf);
    }

    /// Lucene's own incremental session: a merged segment with a later
    /// deletion, then eight flushed ones — leaves in `segments_N` order,
    /// `docBase` the running `maxDoc`, deleted documents in the counts but
    /// not live.
    #[test]
    fn a_multi_segment_commit_reads_in_segments_n_order_with_deletions() {
        let directory = fixture("lucene-incremental/merge/20");
        let composite = CompositeSegments::open(&directory)
            .expect("the commit opens")
            .expect("a commit");
        let names: Vec<&str> = composite.leaves().iter().map(SegmentReader::name).collect();
        assert_eq!(
            names,
            ["_c", "_d", "_e", "_f", "_g", "_h", "_i", "_j", "_k"]
        );
        let bases: Vec<i32> = composite
            .leaves()
            .iter()
            .map(SegmentReader::doc_base)
            .collect();
        assert_eq!(bases, [0, 11, 12, 13, 14, 15, 16, 17, 18]);
        assert_eq!((composite.max_doc(), composite.num_docs()), (19, 18));
        // The merge took its segments in the merge policy's order, so `/n0`
        // — deleted after the merge — is the fifth document.
        let merged = &composite.leaves()[0];
        assert!(!merged.is_live(4));
        assert_eq!(stored_text(merged, 4, ":path").as_deref(), Some("/n0"));
        assert_eq!(stored_text(merged, 4, "keep").as_deref(), Some("s0"));
        assert_eq!(stored_text(merged, 5, "keep").as_deref(), Some("s4"));
        let expected: Vec<String> = [
            "/n3", "/n1", "/n10", "/n11", "/n4", "/n5", "/n6", "/n7", "/n8", "/n9",
        ]
        .into_iter()
        .map(str::to_owned)
        .chain((12..20).map(|at| format!("/m{at}")))
        .collect();
        assert_eq!(live_paths(&composite), expected);
        for leaf in composite.leaves() {
            assert_matches_oracle(&directory, leaf);
        }
        assert_eq!(composite.leaf_of(0), Some((0, 0)));
        assert_eq!(composite.leaf_of(10), Some((0, 10)));
        assert_eq!(composite.leaf_of(11), Some((1, 0)));
        assert_eq!(composite.leaf_of(18), Some((8, 0)));
        assert_eq!(composite.leaf_of(19), None);
        assert_eq!(composite.leaf_of(-1), None);
    }

    /// A merged segment left uncompounded: its files are read loose, by
    /// their stripped names.
    #[test]
    fn loose_segment_files_read_as_compound_ones() {
        let directory = fixture("lucene-incremental/merge/24");
        let composite = CompositeSegments::open(&directory)
            .expect("the commit opens")
            .expect("a commit");
        let loose = &composite.leaves()[0];
        assert!(!loose.entry().info.compound);
        assert_eq!((loose.name(), loose.max_doc()), ("_m", 19));
        assert_eq!(loose.files().find(".fdt"), Some(".fdt"));
        assert_eq!(composite.max_doc(), 22);
        for leaf in composite.leaves() {
            assert_matches_oracle(&directory, leaf);
        }
    }

    #[test]
    fn a_directory_without_a_commit_has_no_reader() {
        let directory = MemoryDirectory::default();
        assert!(
            CompositeSegments::open(&directory)
                .expect("nothing to read")
                .is_none()
        );
    }

    /// Reads everything a search reads of `directory`, whatever it
    /// answers.
    fn exercise(directory: &MemoryDirectory) {
        let Ok(Some(composite)) = CompositeSegments::open(directory) else {
            return;
        };
        for leaf in composite.leaves() {
            for doc in 0..leaf.max_doc().min(64) {
                let _ = leaf.is_live(doc);
                let _ = leaf.document(doc);
            }
            let _ = leaf.document(leaf.max_doc());
        }
    }

    /// Bytes of every file of four indexes — the three codecs froe writes
    /// and Lucene's multi-segment commit with deletions — flipped, and
    /// files cut short: each is an answer or an error, never a panic, a
    /// runaway allocation or a loop.
    #[test]
    fn corrupt_input_is_an_error_not_a_panic() {
        let mut directories = vec![fixture("lucene-incremental/merge/20")];
        for codec in [
            SegmentCodec::Oak,
            SegmentCodec::Lucene46,
            SegmentCodec::Compressing,
        ] {
            directories.push(super::stored_fields::tests::written(codec, 40));
        }
        for directory in &directories {
            for (name, bytes) in &directory.files {
                let stride = (bytes.len() / 200).max(1);
                for at in (0..bytes.len()).step_by(stride) {
                    for mutation in [0xffu8, 0x01] {
                        let mut corrupted = MemoryDirectory {
                            files: directory.files.clone(),
                        };
                        corrupted.files.get_mut(name).expect("the file")[at] ^= mutation;
                        exercise(&corrupted);
                    }
                    if at % (stride * 7) == 0 {
                        let mut truncated = MemoryDirectory {
                            files: directory.files.clone(),
                        };
                        truncated
                            .files
                            .get_mut(name)
                            .expect("the file")
                            .truncate(at);
                        exercise(&truncated);
                    }
                }
            }
        }

        // And the specific refusals.
        let directory = super::stored_fields::tests::written(SegmentCodec::Oak, 5);
        let composite = CompositeSegments::open(&directory)
            .expect("the commit opens")
            .expect("a commit");
        let leaf = &composite.leaves()[0];
        assert!(matches!(leaf.document(5), Err(SearchError::Corrupt(_))));
        assert!(matches!(leaf.document(-1), Err(SearchError::Corrupt(_))));
        let mut missing = MemoryDirectory {
            files: directory.files.clone(),
        };
        missing.files.remove("_0.cfs");
        assert!(matches!(
            CompositeSegments::open(&missing),
            Err(SearchError::Io(_))
        ));
    }
}
