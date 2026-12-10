//! One `IndexWriter` session, phase by phase: open, buffer, flush, apply
//! the deletes, merge, commit.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::merge::{self, MergeContext, deleted_documents};
use super::ram_flush::{FlushControl, Pressure, QueuedDelete};
use super::{
    BufferedDelete, CommitEntry, Deletes, Generation, LiveSegment, ScratchDirectory,
    SessionOutcome, Tag, WriterCall, WriterSettings, apply_to_existing, apply_to_new, commit,
    commit_file_name, deletions_file_name, latest_commit, lucene_diagnostics, open_segment,
    segment_name, write_deletions_file,
};
use crate::error::{Error, Result};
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
    /// The paths of the per-thread writer's documents.
    paths: Vec<String>,
    /// The segments this session flushed, in order.
    flushed: Vec<Generation>,
    /// The RAM the flush control weighs.
    control: FlushControl,
}

/// The rule a RAM-buffer decision that depends on the consumer JVM's
/// object reference size refuses by.
pub(crate) const RAM_FLUSH_RULE: &str = "R-lucene-ram-flush";

/// The rule a merge started before `close` refuses by.
pub(crate) const MERGE_SCHEDULING_RULE: &str = "R-merge-scheduling";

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
    let mut feed = SessionFeed::open(places, settings)?;
    for request in calls {
        feed.call(request)?;
    }
    feed.close()
}

/// A writer session fed one call at a time, as a walk that makes its
/// documents as it goes (a reindex) feeds Oak's writer.
pub struct SessionFeed<'a> {
    session: Session<'a>,
    writer: Option<LuceneIndexWriter<ScratchDirectory>>,
    calls: usize,
}

impl<'a> SessionFeed<'a> {
    /// `new IndexWriter(directory, config)` over the index `places` hold.
    ///
    /// # Errors
    ///
    /// A malformed index or a failed read.
    pub fn open(places: SessionPlaces<'a>, settings: &'a WriterSettings) -> Result<Self> {
        Ok(Self {
            session: Session::open(places, settings)?,
            writer: None,
            calls: 0,
        })
    }

    /// One call on the writer, and the flushes, applies and merges it
    /// triggers.
    ///
    /// # Errors
    ///
    /// A failed write, Oak's own failure while a document is inverted, or
    /// a refusal (`R-lucene-ram-flush`, `R-merge-scheduling`).
    pub fn call(&mut self, request: &WriterCall) -> Result<()> {
        self.calls += 1;
        self.session.call(&mut self.writer, request, self.calls)
    }

    /// `close`: the full flush, the deletes, the merges and the commit.
    ///
    /// # Errors
    ///
    /// As [`SessionFeed::call`].
    pub fn close(self) -> Result<SessionOutcome> {
        self.session.close(self.writer)
    }
}

impl<'a> Session<'a> {
    fn close(
        mut self,
        writer: Option<LuceneIndexWriter<ScratchDirectory>>,
    ) -> Result<SessionOutcome> {
        // `close`'s full flush: the per-thread writer still holding
        // documents.
        let flushed = match writer {
            Some(writer) => {
                self.flush(writer)?;
                true
            }
            None => false,
        };
        if self.settings.near_real_time {
            // `DirectoryReader.open(writer, false)`: the flush above, a reader
            // over every segment with a live document, and the merges chosen
            // with the deletes still buffered; each merge applies them to its
            // own segments, and `close` to the rest.
            self.outcome.suggest_terms = self.reader_terms()?;
            if flushed {
                self.merge(true)?;
            }
            self.apply_deletes()?;
        } else {
            self.apply_deletes()?;
            if flushed {
                self.merge(false)?;
            }
        }
        if self.version == self.start_version {
            self.outcome.generation = self.generation;
            return Ok(self.outcome);
        }
        self.commit()
    }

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
            paths: Vec::new(),
            flushed: Vec::new(),
            control: FlushControl::default(),
        })
    }

    /// Where a delete buffered now reaches.
    fn tag(&self, writer: Option<&LuceneIndexWriter<ScratchDirectory>>) -> Tag {
        Tag {
            generation: self.flushed.len(),
            upto: writer.map_or(0, LuceneIndexWriter::numbered_documents),
        }
    }

    /// A new per-thread writer, under the next segment name.
    fn new_writer(&mut self) -> LuceneIndexWriter<ScratchDirectory> {
        let name = segment_name(self.counter);
        self.counter += 1;
        self.version += 1;
        let interim = self.directory.interim();
        let directory = std::mem::replace(&mut self.directory, interim);
        LuceneIndexWriter::new(
            directory,
            self.places.runs.clone(),
            self.places.budget.clone(),
        )
        .with_codec(self.settings.codec)
        .into_index(&name, self.global.clone())
        .with_ram_accounting()
    }

    /// One `deleteDocuments` call, and what the flush control makes of it.
    fn delete(
        &mut self,
        writer: &mut Option<LuceneIndexWriter<ScratchDirectory>>,
        delete: BufferedDelete,
        call: usize,
    ) -> Result<()> {
        let tag = self.tag(writer.as_ref());
        let queued = match &delete {
            BufferedDelete::Term(path) => QueuedDelete::Term(path.as_bytes().to_vec()),
            BufferedDelete::Prefix(prefix) => QueuedDelete::Prefix(prefix.as_bytes().to_vec()),
        };
        self.deletes.buffered.push((delete, tag));
        let pressure = self.control.delete(queued);
        self.relieve(writer, pressure, call)
    }

    /// What `postUpdate` and the events after it do under `pressure`: the
    /// deletes applied at once, the per-thread writer flushed, the merge
    /// that flush may trigger, and the apply-all that the frozen packets
    /// past half the buffer trigger.
    fn relieve(
        &mut self,
        writer: &mut Option<LuceneIndexWriter<ScratchDirectory>>,
        pressure: Pressure,
        call: usize,
    ) -> Result<()> {
        decided(pressure.flush, call, "flush the per-thread writer")?;
        decided(pressure.apply, call, "apply every buffered delete")?;
        let mut flushed = false;
        let mut threshold = false;
        if pressure.flush[0]
            && let Some(done) = writer.take()
        {
            self.flush(done)?;
            let apply = self.control.flushed();
            decided(apply, call, "apply every buffered delete after the flush")?;
            threshold = apply[0];
            flushed = true;
        }
        if pressure.apply[0] {
            self.apply_now()?;
        }
        if flushed && merge::any_merge(self.settings, &self.segments)? {
            return Err(Error::IndexingStopped {
                rule: Some(MERGE_SCHEDULING_RULE),
                exception: None,
                details: format!(
                    "call {call} of the session filled Lucene's 16 MiB RAM buffer, and the \
                     merge policy found a merge after that flush: ConcurrentMergeScheduler \
                     runs it on its own thread while Oak's thread goes on writing, and which \
                     takes the next segment name and the buffered deletes first depends on \
                     the JVM's thread scheduling"
                ),
            });
        }
        if threshold {
            self.apply_now()?;
        }
        Ok(())
    }

    /// `applyAllDeletesAndUpdates` between calls: every buffered delete
    /// applied to every segment flushed so far, each changed segment's
    /// deletions written at once (`ReaderPool.release`), the packets
    /// pruned.
    fn apply_now(&mut self) -> Result<()> {
        self.apply_deletes()?;
        self.write_pending_deletions()?;
        self.control.applied_all();
        Ok(())
    }

    /// One call, into the per-thread writer and the delete queue, the
    /// writer flushed when its RAM fills the buffer.
    fn call(
        &mut self,
        writer: &mut Option<LuceneIndexWriter<ScratchDirectory>>,
        request: &WriterCall,
        call: usize,
    ) -> Result<()> {
        let (path, document, update) = match request {
            WriterCall::Update { path, document } => (path, document, true),
            WriterCall::Add { path, document } => (path, document, false),
            WriterCall::DeleteTerm { path } => {
                return self.delete(writer, BufferedDelete::Term(path.clone()), call);
            }
            WriterCall::DeleteSubtree { path } => {
                self.delete(writer, BufferedDelete::Term(path.clone()), call)?;
                return self.delete(writer, BufferedDelete::Prefix(format!("{path}/")), call);
            }
        };
        if writer.is_none() {
            *writer = Some(self.new_writer());
        }
        let Some(active) = writer.as_mut() else {
            return Ok(());
        };
        let before = active.dropped_documents();
        let number = active.numbered_documents();
        active.add_document(document)?;
        self.paths.push(path.clone());
        // A dropped document never reaches `finishDocument`, so its
        // update's delete is never buffered.
        let kept = active.dropped_documents() == before;
        if !kept {
            self.outcome.failed_updates += 1;
        } else if update {
            let tag = Tag {
                generation: self.flushed.len(),
                upto: number,
            };
            self.deletes
                .buffered
                .push((BufferedDelete::Term(path.clone()), tag));
        }
        let bytes = [
            active.ram_bytes_used(0).unwrap_or(0),
            active.ram_bytes_used(1).unwrap_or(0),
        ];
        let term = update.then_some(path.as_str());
        let pressure = self.control.document(term, kept, bytes);
        self.relieve(writer, pressure, call)
    }

    /// `DocumentsWriterPerThread.flush`, `sealFlushedSegment` and
    /// `publishFlushedSegment`.
    fn flush(&mut self, writer: LuceneIndexWriter<ScratchDirectory>) -> Result<()> {
        let global = writer.global_fields().cloned().unwrap_or_default();
        let generation = self.flushed.len();
        let options = SegmentOptions {
            compound: true,
            diagnostics: lucene_diagnostics("flush", self.settings.timestamp(generation), &[]),
            java_file_order: true,
        };
        self.outcome.readings.push(generation);
        let (directory, flushed) = writer.finish_segment(&options)?;
        // What an apply-all wrote while the writer held the directory.
        let interim = std::mem::replace(&mut self.directory, directory);
        self.directory.written.extend(interim.written);
        self.directory.stamps.extend(interim.stamps);
        self.global = global;
        let mut deleted = vec![false; usize::try_from(flushed.document_count).unwrap_or(0)];
        for document in &flushed.deleted {
            deleted[usize::try_from(*document).unwrap_or(0)] = true;
        }
        // `FreqProxTermsWriter.applyDeletes`: a term delete reaches the
        // documents numbered before it.
        for (delete, tag) in &self.deletes.buffered {
            if let BufferedDelete::Term(path) = delete
                && tag.generation == generation
            {
                for (document, document_path) in self.paths.iter().enumerate() {
                    if i32::try_from(document).is_ok_and(|document| document < tag.upto)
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
        self.flushed.push(Generation {
            name: segment.name.clone(),
            paths: std::mem::take(&mut self.paths),
        });
        self.segments.push(segment);
        // `publishFlushedSegment`'s checkpoint.
        self.version += 1;
        Ok(())
    }

    /// `applyAllDeletesAndUpdates`: the global packets against every older
    /// segment, each flushed segment's private one (its prefix deletes)
    /// against itself; a segment left with no live document is dropped.
    fn apply_deletes(&mut self) -> Result<()> {
        if self.deletes.buffered.is_empty() {
            return Ok(());
        }
        let mut any_new = false;
        let mut all_deleted: Vec<usize> = Vec::new();
        for (at, segment) in self.segments.iter_mut().enumerate() {
            let newly = apply_to_segment(self.places.files, &self.flushed, &self.deletes, segment)?;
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

    /// `maybeMerge` after the flush; with `deferred` deletes (a
    /// near-real-time reader's merges), each merge's `_mergeInit` applies
    /// them to its own segments first, and the last merge's race with
    /// `close` is recorded.
    fn merge(&mut self, deferred: bool) -> Result<()> {
        let files = self.places.files;
        let deletes = &self.deletes;
        let flushed = &self.flushed;
        let mut init = |segments: &mut Vec<LiveSegment>,
                        names: &mut Vec<String>|
         -> Result<merge::InitOutcome> {
            let mut any_new = false;
            let mut emptied: Vec<String> = Vec::new();
            for segment in segments.iter_mut() {
                if !names.contains(&segment.name) {
                    continue;
                }
                any_new |= apply_to_segment(files, flushed, deletes, segment)? > 0;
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
            Ok(merge::InitOutcome {
                increments,
                any_new,
                emptied: !emptied.is_empty(),
            })
        };
        let mut close_first = |segments: &[LiveSegment],
                               names: &[String]|
         -> Result<Option<Vec<LiveSegment>>> {
            let mut rest: Vec<LiveSegment> = segments.to_vec();
            let mut any_new = false;
            for segment in &mut rest {
                if !names.contains(&segment.name) {
                    any_new |= apply_to_segment(files, flushed, deletes, segment)? > 0;
                }
            }
            rest.retain(|segment| {
                names.contains(&segment.name) || segment.deleted_count() < segment.document_count
            });
            Ok(any_new.then_some(rest))
        };
        let mut near = merge::NearRealTime {
            init: &mut init,
            close_first: &mut close_first,
            race: None,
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
        let near_real_time = if deferred { Some(&mut near) } else { None };
        self.version = merge::maybe_merge(
            &mut context,
            &mut self.segments,
            self.version,
            near_real_time,
        )?;
        if let Some(race) = near.race {
            self.outcome.scheduling_race.get_or_insert(race);
        }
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
    /// Each pending deletion at its next generation, as
    /// `ReaderPool.release` or `commitInternal` writes it.
    fn write_pending_deletions(&mut self) -> Result<()> {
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
            let length = std::fs::metadata(self.places.scratch.join(&name))?.len();
            segment.file_lengths.insert(name, length);
            segment.deletion_generation = next;
            segment.deletion_count = i32::try_from(deleted.len()).unwrap_or(i32::MAX);
            segment.pending = false;
        }
        Ok(())
    }

    fn commit(mut self) -> Result<SessionOutcome> {
        self.write_pending_deletions()?;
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
        outcome.transient = compound_parts(&self.directory.written)?;
        for name in self.places.listing {
            if !kept.contains(name) && name != "segments.gen" {
                outcome.removed.insert(name.clone());
            }
        }
        for (name, path) in &self.directory.written {
            if kept.contains(name) {
                outcome.written.insert(name.clone(), path.clone());
            } else {
                let length = std::fs::metadata(path)?.len();
                outcome.transient.push((name.clone(), length));
                let _ = std::fs::remove_file(path);
            }
        }
        outcome.close_order = self.directory.close_order(outcome.written.keys());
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
    /// The same directory, standing in while the writer owns this one:
    /// the deletions an apply-all writes meanwhile go through it.
    fn interim(&self) -> Self {
        Self {
            path: self.path.clone(),
            written: BTreeMap::new(),
            stamps: BTreeMap::new(),
        }
    }
}

/// The per-format files of each compound segment the session wrote, by
/// name, with their lengths, as its `.cfe` lists them: Lucene writes each
/// one and deletes it once `.cfs` holds it.
pub(crate) fn compound_parts(
    written: &BTreeMap<String, std::path::PathBuf>,
) -> Result<Vec<(String, u64)>> {
    let lucene = |error: crate::index::lucene::read::LuceneReadError| Error::InvalidFormat {
        details: error.to_string(),
    };
    let mut parts = Vec::new();
    for (name, path) in written {
        let Some(segment) = name.strip_suffix(".cfe") else {
            continue;
        };
        let Some(data) = written.get(&format!("{segment}.cfs")) else {
            continue;
        };
        let data_length = std::fs::metadata(data)?.len();
        let entries = std::fs::File::open(path)?;
        let length = entries.metadata()?.len();
        let mut reader = crate::index::lucene::read::Reader::new(entries, name.clone(), length);
        let table = crate::index::lucene::compound::read_table_of_contents(
            &mut reader,
            i64::try_from(data_length).unwrap_or(i64::MAX),
        )
        .map_err(lucene)?;
        for entry in table.entries {
            parts.push((
                format!("{segment}{}", entry.name),
                u64::try_from(entry.length).unwrap_or(0),
            ));
        }
    }
    Ok(parts)
}

/// The flush generation of the session's segment `name`.
/// The buffered deletes applied to `segment`, flushed this session or
/// not; the documents they newly delete.
fn apply_to_segment(
    files: &dyn IndexFiles,
    flushed: &[Generation],
    deletes: &Deletes,
    segment: &mut LiveSegment,
) -> Result<usize> {
    Ok(match generation_of(flushed, &segment.name) {
        Some(generation) => apply_to_new(segment, deletes, &flushed[generation].paths, generation),
        None => apply_to_existing(files, segment, deletes)?,
    })
}

fn generation_of(flushed: &[Generation], name: &str) -> Option<usize> {
    flushed
        .iter()
        .position(|generation| generation.name == name)
}

/// The decision both object reference sizes reach, or the refusal when
/// they part: `RamUsageEstimator` sizes Lucene's deletes by the consumer
/// JVM's references, 4 bytes with compressed oops and 8 without (a heap
/// past 32 GiB), which froe cannot see.
fn decided(decision: [bool; 2], call: usize, what: &str) -> Result<()> {
    if decision[0] == decision[1] {
        return Ok(());
    }
    let (with, without) = if decision[0] {
        ("compressed", "8-byte")
    } else {
        ("8-byte", "compressed")
    };
    Err(Error::IndexingStopped {
        rule: Some(RAM_FLUSH_RULE),
        exception: None,
        details: format!(
            "at call {call} of the session Lucene's 16 MiB RAM buffer would {what} on a JVM \
             with {with} object references and not on one with {without}: whether it does \
             depends on the consumer JVM's heap (compressed oops), which froe cannot see"
        ),
    })
}
