//! `IndexWriter.maybeMerge` after a flush, and each merge the policy
//! picks, as `ConcurrentMergeScheduler(1, 1)` runs them before `close`
//! commits: one after another, in the order the policy listed them.
//!
//! Each merge takes the next segment name (`changed()`), writes the merged
//! segment from the live documents of its segments in the merge's order,
//! decides compound or not by the policy's `useCompoundFile`, and replaces
//! its segments where the first of them stood (`commitMerge`, one more
//! `changed()`). A merge finishing while the writer closes picks no
//! further merge.
//!
//! The merges a near-real-time reader starts (`getReader`'s `maybeMerge`,
//! before `close`) run while the writer is open: each one finishing asks
//! the policy again (`updatePendingMerges(MERGE_FINISHED)`, the queued
//! merges' segments merging) and queues what it finds. Oak's thread stays
//! in `ConcurrentMergeScheduler.merge` (`maxMergeCount` 1) until the merge
//! thread takes the last queued merge, so everything before that merge's
//! `_mergeInit` is fixed; that last merge alone races the writer's
//! `close` ([`NearRealTime`]).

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
}

/// What `_mergeInit`'s delete pass did to one merge.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct InitOutcome {
    /// The version's increments: one for new deletes, one for dropping
    /// the segments they emptied.
    pub(crate) increments: i64,
    /// Whether some buffered delete reached the merge's segments.
    pub(crate) any_new: bool,
    /// Whether it emptied (and dropped) one of them.
    pub(crate) emptied: bool,
}

/// `_mergeInit`'s delete pass, when the session's deletes were not applied
/// before the merges were chosen: given the segments and the merge's
/// names, it applies the buffered deletes to those segments and drops the
/// ones left empty (from both).
pub(crate) type MergeInit<'a> =
    dyn FnMut(&mut Vec<LiveSegment>, &mut Vec<String>) -> Result<InitOutcome> + 'a;

/// The writer's `close` reaching `applyAllDeletesAndUpdates` before the
/// last merge's `_mergeInit`: given the segments and that merge's names,
/// the segments with the buffered deletes applied to all the others (and
/// those it empties dropped), or `None` when no delete reaches them.
pub(crate) type CloseFirst<'a> =
    dyn FnMut(&[LiveSegment], &[String]) -> Result<Option<Vec<LiveSegment>>> + 'a;

/// The merges a near-real-time reader started, before `close`.
///
/// The merge thread runs the last queued merge while Oak's thread builds
/// the suggester and calls `close`, which sets `closing` and then applies
/// every buffered delete. Which runs first is the JVM's thread
/// scheduling; the bytes differ — and the session records the race — when
///
/// * `_mergeInit` drops a segment the deletes emptied (`close` first
///   leaves it among the merging segments: merged with no live document,
///   `mergeFactor` counting it);
/// * the deletes reach both the merge's segments and the others: two
///   `checkpoint()`s (merge thread first) or one (`close` first) — the
///   `segments_N` version;
/// * the deletes reach the others and `useCompoundFile` decides the
///   merged segment differently with them applied (`close` first, or
///   between `_mergeInit` and `mergeMiddle`) or not;
/// * the policy finds a merge once the last one commits: run when the
///   merge finished before `close` set `closing`, never otherwise.
///
/// Otherwise every interleaving writes what the merge thread first does.
pub(crate) struct NearRealTime<'a, 'b> {
    pub(crate) init: &'b mut MergeInit<'a>,
    pub(crate) close_first: &'b mut CloseFirst<'a>,
    /// The first race found, as the refusal's details.
    pub(crate) race: Option<String>,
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

/// Whether the policy finds a merge over `segments`.
pub(crate) fn any_merge(settings: &WriterSettings, segments: &[LiveSegment]) -> Result<bool> {
    let view = policy_view(segments, false, &[])?;
    Ok(!find_merges(settings.merge_policy, &view)?.is_empty())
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
/// version after them; `near_real_time` when a near-real-time reader
/// chose them with the session's deletes still buffered.
pub(crate) fn maybe_merge(
    context: &mut MergeContext<'_>,
    segments: &mut Vec<LiveSegment>,
    mut version: i64,
    mut near_real_time: Option<&mut NearRealTime<'_, '_>>,
) -> Result<i64> {
    let unwritten = near_real_time.is_some();
    let view = policy_view(segments, unwritten, &[])?;
    let mut queue: VecDeque<Vec<String>> = merges_found(context, segments, &view)?.into();
    // The flushes read the clock first, one reading each.
    let mut reading = context.readings.iter().copied().max().unwrap_or(0);
    while let Some(mut names) = queue.pop_front() {
        // Oak's thread leaves the scheduler once the merge thread takes
        // the last queued merge.
        let last = queue.is_empty();
        let mut alternative = None;
        if let Some(near) = near_real_time.as_deref_mut() {
            let init = (near.init)(segments, &mut names)?;
            version += init.increments;
            if last {
                let rest = (near.close_first)(segments, &names)?;
                let race = if init.emptied {
                    Some(
                        "_mergeInit drops a segment the deletes emptied, which close's \
                         applyAllDeletes, if first, leaves in the merge",
                    )
                } else if init.any_new && rest.is_some() {
                    Some(
                        "the deletes reach both the merge's segments and the others: \
                         _mergeInit and close's applyAllDeletes checkpoint twice, or close \
                         alone once, and segments_N records the version",
                    )
                } else {
                    None
                };
                if let Some(race) = race {
                    near.race.get_or_insert_with(|| race.to_owned());
                }
                if let Some(rest) = rest {
                    alternative = Some(policy_view(&rest, true, &[])?);
                }
            }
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
            let (result, compound_raced) = write_merge(
                context,
                segments,
                (&names, &name),
                (reading, unwritten, alternative.as_deref()),
            )?;
            if compound_raced && let Some(near) = near_real_time.as_deref_mut() {
                near.race.get_or_insert_with(|| {
                    format!(
                        "useCompoundFile decides the merged segment {name} one way with \
                         close's applyAllDeletes done and the other without"
                    )
                });
            }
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
        // closing: the queued merges' segments are merging.
        if let Some(near) = near_real_time.as_deref_mut() {
            let merging: Vec<&String> = queue.iter().flatten().collect();
            let view = policy_view(segments, unwritten, &merging)?;
            let found = merges_found(context, segments, &view)?;
            if last {
                if !found.is_empty() {
                    near.race.get_or_insert_with(|| {
                        "the policy finds another merge once the last one commits: the merge \
                         thread runs it when that merge finished before close set closing, \
                         and never otherwise"
                            .to_owned()
                    });
                }
            } else {
                queue.extend(found);
            }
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
///
/// With `alternative`, the policy's view of the segments the other way
/// the last near-real-time merge can meet them, it also tells whether
/// `useCompoundFile` decides differently over that view.
fn write_merge(
    context: &mut MergeContext<'_>,
    segments: &[LiveSegment],
    (names, name): (&[String], &str),
    (reading, unwritten, alternative): (usize, bool, Option<&[PolicySegment]>),
) -> Result<(LiveSegment, bool)> {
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
        (segments, unwritten, alternative),
        (&merge_scratch, &stamps),
        &flushed,
        diagnostics,
    );
    let _ = std::fs::remove_dir_all(&merge_scratch);
    let (compound, files, raced) = placed?;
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
    };
    Ok((merged, raced))
}

/// `mergeMiddle`'s compound decision over the merged segment's loose
/// files (its descriptor not yet among them), and the files it ends with.
fn place_merged(
    context: &mut MergeContext<'_>,
    (segments, unwritten, alternative): (&[LiveSegment], bool, Option<&[PolicySegment]>),
    (merge_scratch, stamps): (&Path, &BTreeMap<String, u64>),
    flushed: &FlushedSegment,
    diagnostics: Vec<(String, String)>,
) -> Result<(bool, Vec<String>, bool)> {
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
    let raced = alternative.is_some_and(|alternative| {
        use_compound_file(context.settings.merge_policy, alternative, &merged_view) != compound
    });
    if !compound {
        for file in &flushed.files {
            let target = context.scratch.join(file);
            std::fs::rename(merge_scratch.join(file), &target)?;
            context.directory.written.insert(file.clone(), target);
            if let Some(stamp) = stamps.get(file) {
                context.directory.stamps.insert(file.clone(), *stamp);
            }
        }
        return Ok((false, flushed.files.clone(), raced));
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
    Ok((true, descriptor.files, raced))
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
    let start = usize::try_from(chunk.base).unwrap_or(usize::MAX);
    let last_start: u64 = chunk.lengths[..last]
        .iter()
        .map(|length| u64::from(*length))
        .sum();
    let last_end = last_start + u64::from(chunk.lengths[last]);
    let no_deletion = gone
        .get(start..start + documents)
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
) -> BTreeMap<i32, DocValue> {
    let mut found = BTreeMap::new();
    for (number, decoded) in values {
        let value = match decoded {
            DecodedDocValues::Numeric(all) => all[document].map(DocValue::Numeric),
            DecodedDocValues::Sorted(all) => all[document].clone().map(DocValue::Sorted),
            DecodedDocValues::SortedSet(all) => {
                (!all[document].is_empty()).then(|| DocValue::SortedSet(all[document].clone()))
            }
        };
        if let Some(value) = value {
            found.insert(*number, value);
        }
    }
    found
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
        let document_norms: BTreeMap<i32, u8> = norms
            .iter()
            .map(|(field, all)| (*field, all[document]))
            .collect();
        let stored_fields = (document >= copied_until).then(|| stored[document].fields.as_slice());
        writer.add_merged_document(
            stored_fields,
            postings.remove(&number).unwrap_or_default(),
            &document_values(&values, document),
            &document_norms,
        )?;
        live += 1;
    }
    Ok(live)
}
