//! `IndexWriter.maybeMerge` after a flush, and each merge the policy
//! picks, as `ConcurrentMergeScheduler(1, 1)` runs them: one after
//! another, in the order the policy listed them.
//!
//! Each merge takes the next segment name (`changed()`), writes the merged
//! segment from the live documents of its segments in the merge's order,
//! decides compound or not by the policy's `useCompoundFile`, and replaces
//! its segments where the first of them stood (`commitMerge`, one more
//! `changed()`). A merge finishing while the writer closes picks no
//! further merge.
//!
//! # The merge thread's schedule
//!
//! Oak's writers use a `ConcurrentMergeScheduler` (Sling's copy-on-write
//! `IndexCopier` makes the directory local), whose one merge thread runs
//! beside Oak's own. Where a merge starts before `close` — one a
//! near-real-time reader's `maybeMerge` finds, or one the policy finds
//! after a flush the RAM buffer forced mid-session — what the writer
//! commits can depend on which thread gets ahead: the deletes `_mergeInit`
//! applies, the segment names, the `segments_N` version, the compound
//! decision, and whether a merge's completion finds another
//! (`updatePendingMerges(MERGE_FINISHED)`, skipped once `close` set
//! `closing`). froe writes one interleaving every such writer can run:
//! **the merge thread runs ahead** — each merge it is handed, and every
//! merge its completion finds, runs to its commit before Oak's thread
//! takes its next step ([`MergeThread`]). It is the schedule Lucene's
//! `SerialMergeScheduler` fixes, and the pinned image writes exactly its
//! bytes under `ConcurrentMergeScheduler(1, 1)` when Oak's thread waits
//! for the merge thread after each `merge` call
//! (`tests/fixtures/lucene-incremental/ram/ahead`, where the plain
//! scheduler wrote another outcome; `race/EXPECTED.txt`'s `delay=0` runs;
//! the suggester probes' `sugout`, written through `SerialMergeScheduler`).

use std::collections::{BTreeMap, VecDeque};
use std::io::Read;
use std::path::Path;

use super::merge_policy::{PolicySegment, find_merges, use_compound_file};
use super::{LiveSegment, ScratchDirectory, WriterSettings, lucene_diagnostics, segment_name};
use crate::error::{Error, Result};
use crate::external_sort::{RunLocation, SortBudget};
use crate::index::lucene::codec::live_documents::write_live_documents;
use crate::index::lucene::codec::postings::IndexOptions;
use crate::index::lucene::codec::segment_info::{
    SegmentDirectory, SegmentOptions, SegmentOutputs, assemble_segment_with,
};
use crate::index::lucene::segment_reader::{DecodedDocValues, IndexFiles, SegmentFiles};
use crate::index::lucene::segments::{SegmentEntry, SegmentInfo};
use crate::index::lucene::writer::{
    DocValue, FlushedSegment, GlobalFieldNumbers, LuceneIndexWriter, MergedFieldInfo, MergedPosting,
};

/// What a merge reads and writes through.
pub(crate) struct MergeContext<'a> {
    pub(crate) files: &'a dyn IndexFiles,
    pub(crate) scratch: &'a Path,
    pub(crate) directory: &'a mut ScratchDirectory,
    pub(crate) runs: &'a RunLocation,
    pub(crate) budget: &'a SortBudget,
    pub(crate) settings: &'a WriterSettings,
    pub(crate) global: &'a mut GlobalFieldNumbers,
    pub(crate) counter: &'a mut i32,
    /// The clock readings the session took so far.
    pub(crate) readings: &'a mut Vec<usize>,
    /// How many deletes the session buffered so far: a segment merged now
    /// has seen them all, and only later ones reach it.
    pub(crate) deletes_buffered: usize,
}

/// `_mergeInit`'s delete pass: given the segments and the merge's names,
/// it applies the buffered deletes to those segments, drops the ones left
/// empty (from both) and prunes the delete packets every segment has
/// seen, returning the version's increments — one for new deletes, one
/// for dropping the segments they emptied.
pub(crate) type MergeInit<'a> =
    dyn FnMut(&dyn IndexFiles, &mut Vec<LiveSegment>, &mut Vec<String>) -> Result<i64> + 'a;

/// The merge thread running ahead of Oak's (the module's "merge thread's
/// schedule"): every merge `_mergeInit`s, applying the buffered deletes
/// to its own segments, and every merge's completion asks the policy
/// again, the merge thread running what it finds.
pub(crate) struct MergeThread<'a, 'b> {
    pub(crate) init: &'b mut MergeInit<'a>,
    /// Whether the writer pools its readers (a near-real-time reader was
    /// opened): pending deletions then wait for the commit.
    pub(crate) pooled: bool,
}

/// The index's files, with what this session wrote over them.
pub(crate) struct SessionFiles<'a> {
    pub(crate) files: &'a dyn IndexFiles,
    pub(crate) written: &'a BTreeMap<String, std::path::PathBuf>,
}

impl IndexFiles for SessionFiles<'_> {
    fn read_file(&self, name: &str) -> Result<Vec<u8>> {
        match self.written.get(name) {
            Some(path) => Ok(std::fs::read(path)?),
            None => self.files.read_file(name),
        }
    }
}

/// The policy's view of `segment`, its pending deletions file counted as
/// written — `ReaderPool.release` writes it as soon as the deletes apply —
/// unless the writer pools its readers (`unwritten`, once a near-real-time
/// reader was opened), where the deletions wait for the commit and
/// `sizeInBytes()` still counts the last deletions file.
fn policy_segment(segment: &LiveSegment, unwritten: bool) -> Result<PolicySegment> {
    let mut size: u64 = segment
        .file_lengths
        .iter()
        .filter(|(name, _)| !has_extension(name, "del"))
        .map(|(_, length)| *length)
        .sum();
    let deleted = segment.deleted_count();
    if segment.pending && !unwritten {
        let live: Vec<i32> = deleted_documents(segment);
        let bytes = write_live_documents(Vec::new(), segment.document_count, &live)?;
        size += bytes.len() as u64;
    } else if let Some(name) = segment.deletions_file() {
        size += segment.file_lengths.get(&name).copied().unwrap_or(0);
    }
    Ok(PolicySegment {
        name: segment.name.clone(),
        size_in_bytes: i64::try_from(size).unwrap_or(i64::MAX),
        document_count: segment.document_count,
        deleted_count: deleted,
        merging: false,
    })
}

/// The policy's view of `segments`, those `merging` names marked.
fn policy_view(
    segments: &[LiveSegment],
    unwritten: bool,
    merging: &[&String],
) -> Result<Vec<PolicySegment>> {
    segments
        .iter()
        .map(|segment| {
            let mut view = policy_segment(segment, unwritten)?;
            view.merging = merging.contains(&&segment.name);
            Ok(view)
        })
        .collect()
}

/// The deleted documents of `segment`, ascending.
pub(crate) fn deleted_documents(segment: &LiveSegment) -> Vec<i32> {
    segment
        .deleted
        .as_ref()
        .map(|deleted| {
            deleted
                .iter()
                .enumerate()
                .filter(|(_, gone)| **gone)
                .filter_map(|(at, _)| i32::try_from(at).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// The names of each merge the policy finds over `view`.
fn merges_found(
    context: &MergeContext<'_>,
    segments: &[LiveSegment],
    view: &[PolicySegment],
) -> Result<Vec<Vec<String>>> {
    Ok(find_merges(context.settings.merge_policy, view)?
        .into_iter()
        .map(|merge| {
            merge
                .into_iter()
                .map(|at| segments[at].name.clone())
                .collect()
        })
        .collect())
}

/// Runs the merges the policy finds over `segments`, returning the
/// version after them; `ahead` when they run before `close` (a
/// near-real-time reader's, or after a flush mid-session), the merge
/// thread running ahead of Oak's.
pub(crate) fn maybe_merge(
    context: &mut MergeContext<'_>,
    segments: &mut Vec<LiveSegment>,
    mut version: i64,
    mut ahead: Option<&mut MergeThread<'_, '_>>,
) -> Result<i64> {
    let unwritten = ahead.as_ref().is_some_and(|ahead| ahead.pooled);
    let view = policy_view(segments, unwritten, &[])?;
    let mut queue: VecDeque<Vec<String>> = merges_found(context, segments, &view)?.into();
    // The flushes read the clock first, one reading each.
    let mut reading = context.readings.iter().copied().max().unwrap_or(0);
    while let Some(mut names) = queue.pop_front() {
        if let Some(ahead) = ahead.as_deref_mut() {
            let files = SessionFiles {
                files: context.files,
                written: &context.directory.written,
            };
            version += (ahead.init)(&files, segments, &mut names)?;
        }
        let name = segment_name(*context.counter);
        *context.counter += 1;
        version += 1;
        if names.is_empty() {
            // Every segment of the merge was dropped at `mergeInit`: the
            // merge writes nothing, and `commitMerge` drops it.
            version += 1;
        } else {
            // `mergeMiddle` reads the clock for the merged descriptor.
            reading += 1;
            context.readings.push(reading);
            let mut result = write_merge(context, segments, (&names, &name), (reading, unwritten))?;
            // `commitMergedDeletesAndUpdates`: the lowest buffered-deletes
            // generation of the merged segments.
            result.delete_generation = segments
                .iter()
                .filter(|segment| names.contains(&segment.name))
                .map(|segment| segment.delete_generation)
                .min()
                .unwrap_or(0);
            // `applyMergeChanges`: the merged segment takes the place of
            // the first of its segments in the commit's order.
            let mut placed = Some(result);
            let mut kept: Vec<LiveSegment> = Vec::new();
            for segment in std::mem::take(segments) {
                if names.contains(&segment.name) {
                    if let Some(result) = placed.take() {
                        kept.push(result);
                    }
                } else {
                    kept.push(segment);
                }
            }
            *segments = kept;
            version += 1;
        }
        // `updatePendingMerges(MERGE_FINISHED)`, while the writer is not
        // closing: the queued merges' segments are merging, and the merge
        // thread runs what the policy finds.
        if ahead.is_some() {
            let merging: Vec<&String> = queue.iter().flatten().collect();
            let view = policy_view(segments, unwritten, &merging)?;
            let found = merges_found(context, segments, &view)?;
            queue.extend(found);
        }
    }
    Ok(version)
}

/// `FieldInfo.update`, as `FieldInfos.Builder.add` applies it.
fn merge_field(into: &mut MergedFieldInfo, from: &MergedFieldInfo) {
    if from.indexed && !into.indexed {
        into.indexed = true;
        into.options = from.options;
        into.omit_norms = from.omit_norms;
        into.norms = from.norms;
    } else if from.indexed {
        if into.omit_norms != from.omit_norms {
            into.omit_norms = true;
            into.norms = false;
        }
        into.options = into.options.min(from.options);
    }
    if into.doc_values.is_none() {
        into.doc_values = from.doc_values;
    }
    if from.norms && !into.omit_norms && into.indexed {
        into.norms = true;
    }
    if from.indexed {
        into.payloads |= from.payloads;
    }
    // `FieldInfo.update`: no payloads below positions.
    if into.options < IndexOptions::DocumentsAndFrequenciesAndPositions {
        into.payloads = false;
    }
}

/// One segment a merge reads, with its deleted documents.
type MergeReader = (SegmentFiles, Vec<bool>);

/// A segment's files, as the merge opens them.
pub(crate) fn entry_of(segment: &LiveSegment) -> SegmentEntry {
    segment.entry.clone().unwrap_or_else(|| SegmentEntry {
        name: segment.name.clone(),
        codec_name: segment.codec_name.clone(),
        deletion_generation: -1,
        deletion_count: 0,
        field_infos_generation: -1,
        info: SegmentInfo {
            lucene_version: String::new(),
            document_count: segment.document_count,
            compound: segment.compound,
            diagnostics: Vec::new(),
            files: segment.files.clone(),
        },
    })
}

/// The readers of `names`, each with its deleted documents, and the
/// merged `FieldInfos` (`SegmentMerger.mergeFieldInfos`).
fn open_readers(
    context: &mut MergeContext<'_>,
    segments: &[LiveSegment],
    names: &[String],
) -> Result<(Vec<MergeReader>, Vec<MergedFieldInfo>)> {
    let session = SessionFiles {
        files: context.files,
        written: &context.directory.written,
    };
    let mut readers = Vec::new();
    let mut merged_fields: Vec<MergedFieldInfo> = Vec::new();
    for wanted in names {
        let segment = segments
            .iter()
            .find(|segment| &segment.name == wanted)
            .ok_or_else(|| Error::InvalidFormat {
                details: format!("merge segment {wanted} is gone"),
            })?;
        let reader = SegmentFiles::open(&session, &entry_of(segment))?;
        let gone = match &segment.deleted {
            Some(flags) => flags.clone(),
            None => (0..segment.document_count)
                .map(|document| !reader.is_live(document))
                .collect(),
        };
        let mut infos = reader.field_infos()?;
        infos.sort_by_key(|field| field.info.number);
        for field in &infos {
            let candidate = MergedFieldInfo {
                name: field.info.name.clone(),
                number: field.info.number,
                indexed: field.info.indexed,
                options: field.info.options,
                omit_norms: field.info.omits_norms,
                doc_values: field.info.doc_values,
                norms: field.info.norms.is_some(),
                payloads: field.payloads,
            };
            if let Some(known) = merged_fields
                .iter_mut()
                .find(|known| known.name == candidate.name)
            {
                merge_field(known, &candidate);
            } else {
                let number = context.global.add_or_get(
                    &candidate.name,
                    Some(candidate.number),
                    candidate.doc_values,
                );
                merged_fields.push(MergedFieldInfo {
                    number,
                    ..candidate
                });
            }
        }
        readers.push((reader, gone));
    }
    merged_fields.sort_by_key(|field| field.number);
    Ok((readers, merged_fields))
}

/// Whether `name` has the extension `extension`.
fn has_extension(name: &str, extension: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, found)| found == extension)
}

/// Writes the segment `name` merged from `names`, in that order.
fn write_merge(
    context: &mut MergeContext<'_>,
    segments: &[LiveSegment],
    (names, name): (&[String], &str),
    (reading, unwritten): (usize, bool),
) -> Result<LiveSegment> {
    let (readers, merged_fields) = open_readers(context, segments, names)?;
    let merge_scratch = context.scratch.join(format!("merge{name}"));
    let mut directory = ScratchDirectory::new(&merge_scratch)?;
    let mut writer =
        LuceneIndexWriter::new(&mut directory, context.runs.clone(), context.budget.clone())
            .with_codec(context.settings.codec)
            .into_index(name, context.global.clone());
    writer.declare_merged_fields(&merged_fields)?;
    let mut merged_documents: i32 = 0;
    for (reader, gone) in &readers {
        merged_documents += feed_segment(&mut writer, reader, gone)?;
    }
    if merged_documents == 0 {
        return Err(Error::InvalidFormat {
            details: format!("merge {name} has no live document"),
        });
    }
    let details = vec![
        ("mergeMaxNumSegments".to_owned(), "-1".to_owned()),
        ("mergeFactor".to_owned(), names.len().to_string()),
    ];
    let diagnostics = lucene_diagnostics("merge", context.settings.timestamp(reading), &details);
    let loose = SegmentOptions {
        compound: false,
        diagnostics: diagnostics.clone(),
        java_file_order: true,
    };
    let (_, flushed) = writer.finish_segment(&loose)?;
    let stamps = directory.stamps.clone();
    let placed = place_merged(
        context,
        (segments, unwritten),
        (&merge_scratch, &stamps),
        &flushed,
        diagnostics,
    );
    let _ = std::fs::remove_dir_all(&merge_scratch);
    let (compound, files) = placed?;
    let mut file_lengths = BTreeMap::new();
    for file in &files {
        file_lengths.insert(
            file.clone(),
            std::fs::metadata(context.scratch.join(file))?.len(),
        );
    }
    let merged = LiveSegment {
        name: name.to_owned(),
        codec_name: flushed.codec_name,
        document_count: merged_documents,
        compound,
        files,
        deletion_generation: -1,
        deletion_count: 0,
        deleted: None,
        pending: false,
        entry: None,
        file_lengths,
        field_names: flushed
            .field_infos
            .iter()
            .map(|info| (info.name.clone(), info.number, info.doc_values))
            .collect(),
        deletes_from: context.deletes_buffered,
        delete_generation: 0,
    };
    Ok(merged)
}

/// `mergeMiddle`'s compound decision over the merged segment's loose
/// files (its descriptor not yet among them), and the files it ends with.
fn place_merged(
    context: &mut MergeContext<'_>,
    (segments, unwritten): (&[LiveSegment], bool),
    (merge_scratch, stamps): (&Path, &BTreeMap<String, u64>),
    flushed: &FlushedSegment,
    diagnostics: Vec<(String, String)>,
) -> Result<(bool, Vec<String>)> {
    let name = flushed.name.as_str();
    let mut loose_size: u64 = 0;
    for file in &flushed.files {
        if !has_extension(file, "si") {
            loose_size += std::fs::metadata(merge_scratch.join(file))?.len();
        }
    }
    let views = policy_view(segments, unwritten, &[])?;
    let merged_view = PolicySegment {
        name: name.to_owned(),
        size_in_bytes: i64::try_from(loose_size).unwrap_or(i64::MAX),
        document_count: flushed.document_count,
        deleted_count: 0,
        merging: false,
    };
    let compound = use_compound_file(context.settings.merge_policy, &views, &merged_view);
    if !compound {
        for file in &flushed.files {
            let target = context.scratch.join(file);
            std::fs::rename(merge_scratch.join(file), &target)?;
            context.directory.written.insert(file.clone(), target);
            if let Some(stamp) = stamps.get(file) {
                context.directory.stamps.insert(file.clone(), *stamp);
            }
        }
        return Ok((false, flushed.files.clone()));
    }
    let mut sources: Vec<(String, Box<dyn Read>)> = Vec::new();
    for file in &flushed.files {
        if has_extension(file, "si") || has_extension(file, "fnm") {
            continue;
        }
        sources.push((
            file.clone(),
            Box::new(std::fs::File::open(merge_scratch.join(file))?),
        ));
    }
    let descriptor = assemble_segment_with(
        &mut *context.directory,
        name,
        &flushed.field_infos,
        SegmentOutputs {
            document_count: flushed.document_count,
            files: sources,
        },
        &SegmentOptions {
            compound: true,
            diagnostics,
            java_file_order: true,
        },
    )?;
    Ok((true, descriptor.files))
}

/// One segment's postings of its live documents, document by document.
fn live_postings(
    reader: &SegmentFiles,
    gone: &[bool],
) -> Result<BTreeMap<i32, Vec<MergedPosting>>> {
    let fields = reader.field_infos()?;
    let mut postings: BTreeMap<i32, Vec<MergedPosting>> = BTreeMap::new();
    for field_name in reader.fields_with_terms(&fields)? {
        let Some(number) = fields
            .iter()
            .find(|field| field.info.name == field_name)
            .map(|field| field.info.number)
        else {
            continue;
        };
        for term in reader.terms(&fields, &field_name)? {
            for posting in term.postings {
                let live = usize::try_from(posting.document)
                    .ok()
                    .and_then(|at| gone.get(at))
                    .is_some_and(|gone| !gone);
                if !live {
                    continue;
                }
                postings
                    .entry(posting.document)
                    .or_default()
                    .push(MergedPosting {
                        field: number,
                        term: term.term.clone(),
                        frequency: posting.frequency,
                        positions: posting
                            .positions
                            .iter()
                            .map(|position| {
                                (
                                    position.position,
                                    position.start_offset,
                                    position.end_offset,
                                    position
                                        .payload
                                        .clone()
                                        .filter(|payload| !payload.is_empty()),
                                )
                            })
                            .collect(),
                    });
            }
        }
    }
    Ok(postings)
}

/// `CompressingStoredFieldsWriter.merge`'s bulk copy: a whole chunk, at a
/// chunk boundary, that filled its chunk and holds no deletion. Returns
/// how many documents it copied.
fn copy_chunk_at<Directory: SegmentDirectory>(
    writer: &mut LuceneIndexWriter<Directory>,
    chunk: &crate::index::lucene::segment_reader::StoredChunk,
    chunk_size: usize,
    gone: &[bool],
) -> Result<usize> {
    let documents = chunk.field_counts.len();
    let Some(last) = documents.checked_sub(1) else {
        return Ok(0);
    };
    let Some(&last_length) = chunk.lengths.get(last) else {
        return Ok(0);
    };
    let start = usize::try_from(chunk.base).unwrap_or(usize::MAX);
    let last_start: u64 = chunk.lengths[..last]
        .iter()
        .map(|length| u64::from(*length))
        .sum();
    let last_end = last_start + u64::from(last_length);
    let no_deletion = start
        .checked_add(documents)
        .and_then(|end| gone.get(start..end))
        .is_some_and(|flags| flags.iter().all(|gone| !gone));
    let boundary = writer
        .stored_chunk_state()?
        .is_some_and(|(boundary, _)| boundary);
    let size = chunk_size as u64;
    if boundary && last_start < size && last_end >= size && no_deletion {
        writer.copy_stored_chunk(&chunk.field_counts, &chunk.lengths, &chunk.compressed)?;
        return Ok(documents);
    }
    Ok(0)
}

/// One live document's doc values.
fn document_values(
    values: &BTreeMap<i32, DecodedDocValues>,
    document: usize,
) -> Result<BTreeMap<i32, DocValue>> {
    let mut found = BTreeMap::new();
    for (number, decoded) in values {
        let value = match decoded {
            DecodedDocValues::Numeric(all) => all
                .get(document)
                .ok_or_else(|| Error::InvalidFormat {
                    details: format!(
                        "numeric doc values for field {number} missing document {document}"
                    ),
                })?
                .map(DocValue::Numeric),
            DecodedDocValues::Sorted(all) => all
                .get(document)
                .ok_or_else(|| Error::InvalidFormat {
                    details: format!(
                        "sorted doc values for field {number} missing document {document}"
                    ),
                })?
                .clone()
                .map(DocValue::Sorted),
            DecodedDocValues::SortedSet(all) => {
                let set = all.get(document).ok_or_else(|| Error::InvalidFormat {
                    details: format!(
                        "sorted-set doc values for field {number} missing document {document}"
                    ),
                })?;
                (!set.is_empty()).then(|| DocValue::SortedSet(set.clone()))
            }
        };
        if let Some(value) = value {
            found.insert(*number, value);
        }
    }
    Ok(found)
}

/// Validates that decoded per-document vectors cover every document in `gone`.
fn validate_segment_lengths(
    gone_len: usize,
    values: &BTreeMap<i32, DecodedDocValues>,
    norms: &BTreeMap<i32, Vec<u8>>,
    stored_len: usize,
) -> Result<()> {
    if stored_len < gone_len {
        return Err(Error::InvalidFormat {
            details: format!(
                "stored document count {stored_len} is less than segment document count {gone_len}"
            ),
        });
    }
    for (field, all) in norms {
        if all.len() < gone_len {
            return Err(Error::InvalidFormat {
                details: format!(
                    "norms count {} for field {field} is less than segment document count {gone_len}",
                    all.len()
                ),
            });
        }
    }
    for (field, decoded) in values {
        let len = match decoded {
            DecodedDocValues::Numeric(all) => all.len(),
            DecodedDocValues::Sorted(all) => all.len(),
            DecodedDocValues::SortedSet(all) => all.len(),
        };
        if len < gone_len {
            return Err(Error::InvalidFormat {
                details: format!(
                    "doc-values count {len} for field {field} is less than segment document count {gone_len}"
                ),
            });
        }
    }
    Ok(())
}

/// Feeds one segment's live documents to the merged segment's writer and
/// returns how many there were.
fn feed_segment<Directory: SegmentDirectory>(
    writer: &mut LuceneIndexWriter<Directory>,
    reader: &SegmentFiles,
    gone: &[bool],
) -> Result<i32> {
    let mut postings = live_postings(reader, gone)?;
    let values = reader.doc_values()?;
    let norms = reader.norms()?;
    let stored = reader.stored_documents()?;
    validate_segment_lengths(gone.len(), &values, &norms, stored.len())?;
    let chunks = match writer.stored_chunk_state()? {
        Some(_) => reader.stored_chunks()?,
        None => None,
    };
    let chunk_at: BTreeMap<i32, usize> = chunks
        .as_ref()
        .map(|(_, chunks)| {
            chunks
                .iter()
                .enumerate()
                .map(|(at, chunk)| (chunk.base, at))
                .collect()
        })
        .unwrap_or_default();
    let mut copied_until = 0usize;
    let mut live = 0;
    for (document, is_gone) in gone.iter().enumerate() {
        let number = i32::try_from(document).unwrap_or(i32::MAX);
        if let (Some((chunk_size, chunks)), Some(at)) = (&chunks, chunk_at.get(&number)) {
            let copied = copy_chunk_at(writer, &chunks[*at], *chunk_size, gone)?;
            if copied > 0 {
                copied_until = document + copied;
            }
        }
        if *is_gone {
            continue;
        }
        let mut document_norms = BTreeMap::new();
        for (field, all) in &norms {
            let norm = *all.get(document).ok_or_else(|| Error::InvalidFormat {
                details: format!("norms for field {field} missing document {document}"),
            })?;
            document_norms.insert(*field, norm);
        }
        let stored_fields = if document >= copied_until {
            let doc = stored.get(document).ok_or_else(|| Error::InvalidFormat {
                details: format!("stored documents missing document {document}"),
            })?;
            Some(doc.fields.as_slice())
        } else {
            None
        };
        writer.add_merged_document(
            stored_fields,
            postings.remove(&number).unwrap_or_default(),
            &document_values(&values, document)?,
            &document_norms,
        )?;
        live += 1;
    }
    Ok(live)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{DecodedDocValues, document_values, validate_segment_lengths};
    use crate::error::Error;

    #[test]
    fn document_values_and_validate_reject_mismatched_lengths() {
        let values = BTreeMap::from([(0, DecodedDocValues::Numeric(vec![Some(1)]))]);
        assert!(matches!(
            document_values(&values, 1),
            Err(Error::InvalidFormat { .. })
        ));
        assert!(matches!(
            validate_segment_lengths(2, &values, &BTreeMap::new(), 2),
            Err(Error::InvalidFormat { .. })
        ));
        assert!(matches!(
            validate_segment_lengths(2, &BTreeMap::new(), &BTreeMap::new(), 1),
            Err(Error::InvalidFormat { .. })
        ));
        let short_norms = BTreeMap::from([(0, vec![1u8])]);
        assert!(matches!(
            validate_segment_lengths(2, &BTreeMap::new(), &short_norms, 2),
            Err(Error::InvalidFormat { .. })
        ));
    }
}
