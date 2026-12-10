//! One `IndexWriter` session, phase by phase: open, buffer, flush, apply
//! the deletes, merge, commit.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::merge::{self, MergeContext, deleted_documents};
use super::{
    BufferedDelete, CommitEntry, Deletes, LiveSegment, ScratchDirectory, SessionOutcome,
    WriterCall, WriterSettings, apply_to_existing, apply_to_new, commit, commit_file_name,
    deletions_file_name, latest_commit, lucene_diagnostics, open_segment, segment_name,
    write_deletions_file,
};
use crate::error::Result;
use crate::external_sort::{RunLocation, SortBudget};
use crate::index::lucene::codec::segment_info::{SegmentDirectory, SegmentOptions};
use crate::index::lucene::segment_reader::IndexFiles;
use crate::index::lucene::writer::{GlobalFieldNumbers, LuceneIndexWriter};

/// Where a session reads and writes.
pub struct SessionPlaces<'a> {
    /// The index's files.
    pub files: &'a dyn IndexFiles,
    /// The directory's listing.
    pub listing: &'a [String],
    /// Where new files go.
    pub scratch: &'a Path,
    /// Where the writer's sorts spill.
    pub runs: &'a RunLocation,
    /// What they may hold before they spill.
    pub budget: &'a SortBudget,
}

/// The writer's state across the phases.
struct Session<'a> {
    places: SessionPlaces<'a>,
    settings: &'a WriterSettings,
    directory: ScratchDirectory,
    segments: Vec<LiveSegment>,
    global: GlobalFieldNumbers,
    version: i64,
    start_version: i64,
    counter: i32,
    generation: i64,
    user_data: Vec<(String, String)>,
    outcome: SessionOutcome,
    deletes: Deletes,
    new_paths: Vec<String>,
    /// The segment this session flushed.
    new_segment: Option<String>,
}

/// Runs one writer session over the index `places` hold, replaying
/// `calls`.
///
/// # Errors
///
/// A malformed index, a failed write, or Oak's own failure while a
/// document is inverted.
pub fn run_session(
    places: SessionPlaces<'_>,
    calls: &[WriterCall],
    settings: &WriterSettings,
) -> Result<SessionOutcome> {
    let mut session = Session::open(places, settings)?;
    let writer = session.buffer(calls)?;
    let flushed = match writer {
        Some(writer) => {
            session.flush(writer)?;
            true
        }
        None => false,
    };
    if settings.near_real_time {
        // `DirectoryReader.open(writer, false)`: the flush above, a reader
        // over every segment with a live document, and the merges chosen
        // with the deletes still buffered; each merge applies them to its
        // own segments, and `close` to the rest.
        session.outcome.suggest_terms = session.reader_terms()?;
        if flushed {
            session.merge(true)?;
        }
        session.apply_deletes()?;
    } else {
        session.apply_deletes()?;
        if flushed {
            session.merge(false)?;
        }
    }
    if session.version == session.start_version {
        session.outcome.generation = session.generation;
        return Ok(session.outcome);
    }
    session.commit()
}

impl<'a> Session<'a> {
    /// `new IndexWriter(directory, CREATE_OR_APPEND)`: the last commit
    /// read, unreferenced files deleted, the field numbering seeded.
    fn open(places: SessionPlaces<'a>, settings: &'a WriterSettings) -> Result<Self> {
        let files = places.files;
        let existing = latest_commit(files, places.listing)?;
        let mut outcome = SessionOutcome::default();
        let referenced: BTreeSet<String> = existing
            .as_ref()
            .map(|commit| commit.referenced_files().into_iter().collect())
            .unwrap_or_default();
        for name in places.listing {
            if commit::is_index_file(name) && !referenced.contains(name) {
                outcome.removed.insert(name.clone());
            }
        }
        let mut segments = Vec::new();
        let mut global = GlobalFieldNumbers::new();
        if let Some(commit) = &existing {
            for entry in &commit.segments {
                let segment = open_segment(files, entry)?;
                for (name, number, doc_values) in &segment.field_names {
                    global.add_or_get(name, Some(*number), *doc_values);
                }
                segments.push(segment);
            }
        }
        let start_version = existing.as_ref().map_or(0, |commit| commit.version);
        // `create`: `changed()` records the empty index pending.
        let version = if existing.is_none() {
            start_version + 1
        } else {
            start_version
        };
        let directory = ScratchDirectory::new(places.scratch)?;
        Ok(Self {
            places,
            settings,
            directory,
            segments,
            global,
            version,
            start_version,
            counter: existing.as_ref().map_or(0, |commit| commit.counter),
            generation: existing.as_ref().map_or(0, |commit| commit.generation),
            user_data: existing.map(|commit| commit.user_data).unwrap_or_default(),
            outcome,
            deletes: Deletes {
                buffered: Vec::new(),
            },
            new_paths: Vec::new(),
            new_segment: None,
        })
    }

    /// The calls, into one `DocumentsWriterPerThread` and the delete
    /// queue.
    fn buffer(
        &mut self,
        calls: &[WriterCall],
    ) -> Result<Option<LuceneIndexWriter<ScratchDirectory>>> {
        let mut writer: Option<LuceneIndexWriter<ScratchDirectory>> = None;
        for call in calls {
            let numbered = writer.as_ref().map(LuceneIndexWriter::numbered_documents);
            match call {
                WriterCall::Update { path, document } => {
                    let active = writer.get_or_insert_with(|| {
                        let name = segment_name(self.counter);
                        self.counter += 1;
                        self.version += 1;
                        let directory =
                            std::mem::replace(&mut self.directory, ScratchDirectory::placeholder());
                        LuceneIndexWriter::new(
                            directory,
                            self.places.runs.clone(),
                            self.places.budget.clone(),
                        )
                        .with_codec(self.settings.codec)
                        .into_index(&name, self.global.clone())
                    });
                    let before = active.dropped_documents();
                    let number = active.numbered_documents();
                    active.add_document(document)?;
                    self.new_paths.push(path.clone());
                    // A dropped document never reaches `finishDocument`,
                    // so its update's delete is never buffered.
                    if active.dropped_documents() == before {
                        self.deletes
                            .buffered
                            .push((BufferedDelete::Term(path.clone()), Some(number)));
                    } else {
                        self.outcome.failed_updates += 1;
                    }
                }
                WriterCall::DeleteTerm { path } => {
                    self.deletes
                        .buffered
                        .push((BufferedDelete::Term(path.clone()), numbered));
                }
                WriterCall::DeleteSubtree { path } => {
                    self.deletes
                        .buffered
                        .push((BufferedDelete::Term(path.clone()), numbered));
                    self.deletes
                        .buffered
                        .push((BufferedDelete::Prefix(format!("{path}/")), numbered));
                }
            }
        }
        Ok(writer)
    }

    /// `DocumentsWriterPerThread.flush`, `sealFlushedSegment` and
    /// `publishFlushedSegment`.
    fn flush(&mut self, writer: LuceneIndexWriter<ScratchDirectory>) -> Result<()> {
        let global = writer.global_fields().cloned().unwrap_or_default();
        let options = SegmentOptions {
            compound: true,
            diagnostics: lucene_diagnostics("flush", self.settings.timestamp(0), &[]),
            java_file_order: true,
        };
        self.outcome.readings.push(0);
        let (directory, flushed) = writer.finish_segment(&options)?;
        self.directory = directory;
        self.global = global;
        let mut deleted = vec![false; usize::try_from(flushed.document_count).unwrap_or(0)];
        for document in &flushed.deleted {
            deleted[usize::try_from(*document).unwrap_or(0)] = true;
        }
        // `FreqProxTermsWriter.applyDeletes`: a term delete reaches the
        // documents numbered before it.
        for (delete, upto) in &self.deletes.buffered {
            if let (BufferedDelete::Term(path), Some(upto)) = (delete, upto) {
                for (document, document_path) in self.new_paths.iter().enumerate() {
                    if i32::try_from(document).is_ok_and(|document| document < *upto)
                        && document_path == path
                    {
                        deleted[document] = true;
                    }
                }
            }
        }
        let mut segment = LiveSegment {
            name: flushed.name.clone(),
            codec_name: flushed.codec_name.clone(),
            document_count: flushed.document_count,
            compound: true,
            files: flushed.files.clone(),
            deletion_generation: -1,
            deletion_count: 0,
            deleted: Some(deleted),
            pending: false,
            entry: None,
            file_lengths: BTreeMap::new(),
            field_names: flushed
                .field_infos
                .iter()
                .map(|info| (info.name.clone(), info.number, info.doc_values))
                .collect(),
        };
        for name in &segment.files {
            let length = std::fs::metadata(self.places.scratch.join(name))?.len();
            segment.file_lengths.insert(name.clone(), length);
        }
        let flush_deleted = deleted_documents(&segment);
        if !flush_deleted.is_empty() {
            // `sealFlushedSegment` writes them at generation 1.
            segment.deletion_generation = 1;
            segment.deletion_count = i32::try_from(flush_deleted.len()).unwrap_or(i32::MAX);
            let name = deletions_file_name(&segment.name, 1);
            write_deletions_file(
                &mut self.directory,
                &name,
                segment.document_count,
                &flush_deleted,
            )?;
            let length = std::fs::metadata(self.places.scratch.join(&name))?.len();
            segment.file_lengths.insert(name, length);
        }
        self.new_segment = Some(segment.name.clone());
        self.segments.push(segment);
        // `publishFlushedSegment`'s checkpoint.
        self.version += 1;
        Ok(())
    }

    /// `applyAllDeletesAndUpdates`: the global packet against every older
    /// segment, the segment-private one (a prefix delete after the first
    /// document) against the new; a segment left with no live document is
    /// dropped.
    fn apply_deletes(&mut self) -> Result<()> {
        let new_segment = self.new_segment.as_ref().and_then(|name| {
            self.segments
                .iter()
                .position(|segment| &segment.name == name)
        });
        let private_packet = new_segment.is_some()
            && self.deletes.buffered.iter().any(|(delete, upto)| {
                matches!(delete, BufferedDelete::Prefix(_)) && upto.is_some()
            });
        let global_packet = !self.deletes.buffered.is_empty();
        if !global_packet && !private_packet {
            return Ok(());
        }
        let mut any_new = false;
        let mut all_deleted: Vec<usize> = Vec::new();
        for (at, segment) in self.segments.iter_mut().enumerate() {
            let newly = if Some(at) == new_segment {
                if !private_packet {
                    continue;
                }
                apply_to_new(segment, &self.deletes, &self.new_paths)
            } else {
                apply_to_existing(self.places.files, segment, &self.deletes)?
            };
            any_new |= newly > 0;
            if segment.deleted_count() == segment.document_count {
                all_deleted.push(at);
            }
        }
        if any_new {
            self.version += 1;
        }
        if !all_deleted.is_empty() {
            for at in all_deleted.iter().rev() {
                self.segments.remove(*at);
            }
            self.version += 1;
        }
        Ok(())
    }

    /// `maybeMerge` after the flush; with `deferred` deletes, each merge's
    /// `_mergeInit` applies them to its own segments first.
    fn merge(&mut self, deferred: bool) -> Result<()> {
        let files = self.places.files;
        let deletes = &self.deletes;
        let new_paths = &self.new_paths;
        let new_segment = self.new_segment.clone();
        let mut applied = false;
        let mut init = |segments: &mut Vec<LiveSegment>, names: &mut Vec<String>| -> Result<i64> {
            let mut any_new = false;
            let mut emptied: Vec<String> = Vec::new();
            for segment in segments.iter_mut() {
                if !names.contains(&segment.name) {
                    continue;
                }
                let newly = if new_segment.as_ref() == Some(&segment.name) {
                    apply_to_new(segment, deletes, new_paths)
                } else {
                    apply_to_existing(files, segment, deletes)?
                };
                any_new |= newly > 0;
                applied |= newly > 0;
                if segment.deleted_count() == segment.document_count {
                    emptied.push(segment.name.clone());
                }
            }
            let mut increments = i64::from(any_new);
            if !emptied.is_empty() {
                segments.retain(|segment| !emptied.contains(&segment.name));
                names.retain(|name| !emptied.contains(name));
                increments += 1;
            }
            Ok(increments)
        };
        let mut context = MergeContext {
            files: self.places.files,
            scratch: self.places.scratch,
            directory: &mut self.directory,
            runs: self.places.runs,
            budget: self.places.budget,
            settings: self.settings,
            global: &mut self.global,
            counter: &mut self.counter,
            readings: &mut self.outcome.readings,
        };
        let prepare: Option<&mut merge::MergeInit<'_>> =
            if deferred { Some(&mut init) } else { None };
        self.version = merge::maybe_merge(&mut context, &mut self.segments, self.version, prepare)?;
        self.outcome.merge_init_deletes |= applied;
        Ok(())
    }

    /// The distinct `:suggest` terms of the near-real-time reader: every
    /// segment with a live document after the flush.
    fn reader_terms(&self) -> Result<Option<Vec<Vec<u8>>>> {
        let entries: Vec<_> = self
            .segments
            .iter()
            .filter(|segment| segment.deleted_count() < segment.document_count)
            .map(merge::entry_of)
            .collect();
        let files = merge::SessionFiles {
            files: self.places.files,
            written: &self.directory.written,
        };
        super::suggester::suggest_terms(&files, &entries)
    }

    /// `commitInternal`: each pending deletion at its next generation,
    /// `segments_<N+1>`, `segments.gen`, and every file the new commit no
    /// longer references deleted.
    fn commit(mut self) -> Result<SessionOutcome> {
        for segment in &mut self.segments {
            if !segment.pending {
                continue;
            }
            let deleted = deleted_documents(segment);
            let next = if segment.deletion_generation < 1 {
                1
            } else {
                segment.deletion_generation + 1
            };
            if let Some(old) = segment.deletions_file() {
                segment.file_lengths.remove(&old);
            }
            let name = deletions_file_name(&segment.name, next);
            write_deletions_file(&mut self.directory, &name, segment.document_count, &deleted)?;
            segment.deletion_generation = next;
            segment.deletion_count = i32::try_from(deleted.len()).unwrap_or(i32::MAX);
            segment.pending = false;
        }
        let next_generation = self.generation + 1;
        let entries: Vec<CommitEntry> = self
            .segments
            .iter()
            .map(|segment| CommitEntry {
                name: segment.name.clone(),
                codec_name: segment.codec_name.clone(),
                deletion_generation: segment.deletion_generation,
                deletion_count: segment.deletion_count,
            })
            .collect();
        let commit_name = commit_file_name(next_generation);
        let mut failure = None;
        let (version, counter, user_data) = (self.version, self.counter, &self.user_data);
        self.directory.write_file(&commit_name, &mut |sink| {
            if let Err(error) = commit::write_commit(sink, version, counter, &entries, user_data) {
                failure = Some(error);
            }
            Ok(())
        })?;
        self.directory.write_file("segments.gen", &mut |sink| {
            if let Err(error) = commit::write_generation(sink, next_generation) {
                failure = Some(error);
            }
            Ok(())
        })?;
        if let Some(error) = failure {
            return Err(error);
        }
        let mut kept: BTreeSet<String> = BTreeSet::new();
        kept.insert(commit_name);
        kept.insert("segments.gen".to_owned());
        for segment in &self.segments {
            kept.extend(segment.files.iter().cloned());
            if let Some(deletions) = segment.deletions_file() {
                kept.insert(deletions);
            }
        }
        let mut outcome = self.outcome;
        for name in self.places.listing {
            if !kept.contains(name) && name != "segments.gen" {
                outcome.removed.insert(name.clone());
            }
        }
        for (name, path) in &self.directory.written {
            if kept.contains(name) {
                outcome.written.insert(name.clone(), path.clone());
            } else {
                let _ = std::fs::remove_file(path);
            }
        }
        let written: Vec<String> = outcome.written.keys().cloned().collect();
        for name in written {
            outcome.removed.remove(&name);
        }
        outcome.committed = true;
        outcome.generation = next_generation;
        Ok(outcome)
    }
}

impl ScratchDirectory {
    /// A directory standing in while the writer owns the real one.
    fn placeholder() -> Self {
        Self {
            path: PathBuf::new(),
            written: BTreeMap::new(),
        }
    }
}
