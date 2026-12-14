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

use std::borrow::Cow;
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
use crate::index::lucene::segment_reader::{
    DecodedDocValues, IndexFiles, SegmentFiles, StoredDocument,
};
use crate::index::lucene::segments::{SegmentEntry, SegmentInfo};
use crate::index::lucene::writer::{
    DocValue, FlushedSegment, GlobalFieldNumbers, LuceneIndexWriter, MergedFieldInfo,
    MergedPosting, StoredValue,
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

/// One segment a merge reads, with its deleted documents and field-number map.
struct MergeReader {
    reader: SegmentFiles,
    gone: Vec<bool>,
    field_map: BTreeMap<i32, i32>,
    matching_fields: bool,
}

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
        let mut field_map = BTreeMap::new();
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
            let merged_number = if let Some(known) = merged_fields
                .iter_mut()
                .find(|known| known.name == candidate.name)
            {
                merge_field(known, &candidate);
                known.number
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
                number
            };
            field_map.insert(field.info.number, merged_number);
        }
        let matching_fields = field_map.iter().all(|(s, m)| s == m);
        readers.push(MergeReader {
            reader,
            gone,
            field_map,
            matching_fields,
        });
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
    for merge_reader in &readers {
        merged_documents += feed_segment(&mut writer, merge_reader)?;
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

/// Maps one per-segment field number to its merged field number.
fn remap_field(field_map: &BTreeMap<i32, i32>, number: i32) -> Result<i32> {
    field_map
        .get(&number)
        .copied()
        .ok_or_else(|| Error::InvalidFormat {
            details: format!("segment field number {number} missing from field_infos"),
        })
}

/// One segment's postings of its live documents, document by document.
fn live_postings(
    reader: &SegmentFiles,
    gone: &[bool],
    field_map: &BTreeMap<i32, i32>,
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
        let merged_number = remap_field(field_map, number)?;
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
                        field: merged_number,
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
    matching_fields: bool,
) -> Result<usize> {
    if !matching_fields {
        return Ok(0);
    }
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
    field_map: &BTreeMap<i32, i32>,
) -> Result<BTreeMap<i32, DocValue>> {
    let mut found = BTreeMap::new();
    for (number, decoded) in values {
        let merged_number = remap_field(field_map, *number)?;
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
            found.insert(merged_number, value);
        }
    }
    Ok(found)
}

/// One live document's norms, remapped to merged field numbers.
fn document_norms(
    norms: &BTreeMap<i32, Vec<u8>>,
    doc: usize,
    field_map: &BTreeMap<i32, i32>,
) -> Result<BTreeMap<i32, u8>> {
    norms
        .iter()
        .map(|(&f, all)| {
            let n = all.get(doc).copied().ok_or_else(|| Error::InvalidFormat {
                details: format!("norms for field {f} missing document {doc}"),
            })?;
            Ok((remap_field(field_map, f)?, n))
        })
        .collect()
}

/// One live document's stored fields, remapped to merged field numbers.
fn remapped_stored_fields<'a>(
    stored: &'a [StoredDocument],
    document: usize,
    field_map: &BTreeMap<i32, i32>,
    matching_fields: bool,
) -> Result<Cow<'a, [(i32, StoredValue)]>> {
    let doc = stored.get(document).ok_or_else(|| Error::InvalidFormat {
        details: format!("stored documents missing document {document}"),
    })?;
    if matching_fields {
        return Ok(Cow::Borrowed(&doc.fields));
    }
    let remapped = doc
        .fields
        .iter()
        .map(|(field, value)| Ok((remap_field(field_map, *field)?, value.clone())))
        .collect::<Result<_>>()?;
    Ok(Cow::Owned(remapped))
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
    MergeReader {
        reader,
        gone,
        field_map,
        matching_fields,
    }: &MergeReader,
) -> Result<i32> {
    let matching_fields = *matching_fields;
    let mut postings = live_postings(reader, gone, field_map)?;
    let values = reader.doc_values()?;
    let norms = reader.norms()?;
    let stored = reader.stored_documents()?;
    validate_segment_lengths(gone.len(), &values, &norms, stored.len())?;
    let chunks = if matching_fields && writer.stored_chunk_state()?.is_some() {
        reader.stored_chunks()?
    } else {
        None
    };
    let mut chunk_at = BTreeMap::new();
    if let Some((_, list)) = &chunks {
        list.iter().enumerate().for_each(|(at, c)| {
            chunk_at.insert(c.base, at);
        });
    }
    let mut copied_until = 0usize;
    let mut live = 0;
    for (document, is_gone) in gone.iter().enumerate() {
        let number = i32::try_from(document).unwrap_or(i32::MAX);
        if let (Some((chunk_size, chunks)), Some(at)) = (&chunks, chunk_at.get(&number)) {
            let copied = copy_chunk_at(writer, &chunks[*at], *chunk_size, gone, matching_fields)?;
            if copied > 0 {
                copied_until = document + copied;
            }
        }
        if *is_gone {
            continue;
        }
        let stored_fields = (document >= copied_until)
            .then(|| remapped_stored_fields(&stored, document, field_map, matching_fields))
            .transpose()?;
        writer.add_merged_document(
            stored_fields.as_deref(),
            postings.remove(&number).unwrap_or_default(),
            &document_values(&values, document, field_map)?,
            &document_norms(&norms, document, field_map)?,
        )?;
        live += 1;
    }
    Ok(live)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::error::{Error, Result};
    use crate::external_sort::{RunLocation, SortBudget};
    use crate::index::lucene::codec::postings::IndexOptions;
    use crate::index::lucene::codec::segment_info::SegmentOptions;
    use crate::index::lucene::incremental::{MergePolicyChoice, WriterSettings};
    use crate::index::lucene::writer::{
        DocValue, Document, Field, GlobalFieldNumbers, LuceneIndexWriter, SegmentCodec,
        StoredValue, Token,
    };

    struct DirFiles(PathBuf);
    impl IndexFiles for DirFiles {
        fn read_file(&self, name: &str) -> Result<Vec<u8>> {
            Ok(std::fs::read(self.0.join(name))?)
        }
    }

    fn temp_root(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("froe_merge_{}_{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        p
    }

    fn flush_seg(root: &Path, name: &str, docs: &[Document]) -> LiveSegment {
        let mut dir = ScratchDirectory::new(root).unwrap();
        let runs = RunLocation::new(root, format!("r_{name}"));
        let mut w = LuceneIndexWriter::new(&mut dir, runs, SortBudget::of_bytes(1 << 20))
            .with_codec(SegmentCodec::Compressing)
            .into_index(name, GlobalFieldNumbers::new());
        for d in docs {
            w.add_document(d).unwrap();
        }
        let opts = SegmentOptions {
            compound: true,
            diagnostics: vec![],
            java_file_order: true,
        };
        let (_, f) = w.finish_segment(&opts).unwrap();
        LiveSegment {
            name: f.name,
            codec_name: f.codec_name,
            document_count: f.document_count,
            compound: true,
            files: f.files,
            deletion_generation: -1,
            deletion_count: 0,
            deleted: None,
            pending: false,
            entry: None,
            file_lengths: BTreeMap::new(),
            field_names: vec![],
            deletes_from: 0,
            delete_generation: 0,
        }
    }

    fn run_merge(
        root: &Path,
        global: &mut GlobalFieldNumbers,
        segs: &[LiveSegment],
        names: &[&str],
        out: &str,
    ) -> SegmentFiles {
        let files = DirFiles(root.to_path_buf());
        let (mut dir, runs, budget) = (
            ScratchDirectory::new(root).unwrap(),
            RunLocation::new(root, format!("r_{out}")),
            SortBudget::of_bytes(1 << 20),
        );
        let settings = WriterSettings {
            codec: SegmentCodec::Compressing,
            merge_policy: MergePolicyChoice::Tiered,
            timestamps: vec![1],
            near_real_time: false,
        };
        let (mut counter, mut readings) = (10, Vec::new());
        let mut ctx = MergeContext {
            files: &files,
            scratch: root,
            directory: &mut dir,
            runs: &runs,
            budget: &budget,
            settings: &settings,
            global,
            counter: &mut counter,
            readings: &mut readings,
            deletes_buffered: 0,
        };
        let owned: Vec<String> = names.iter().map(|s| (*s).to_owned()).collect();
        let merged = write_merge(&mut ctx, segs, (&owned, out), (0, false)).unwrap();
        SegmentFiles::open(&files, &entry_of(&merged)).unwrap()
    }

    fn mk_field(name: &str, tag: &str, dv: i64, pad: usize) -> Field {
        let count = if name == "b" { 4 } else { 1 };
        let tokens = (0..count)
            .map(|i| Token::new(format!("{tag}_{i}").into_bytes(), 1, 0, 4))
            .collect();
        let mut f = Field::indexed(name, IndexOptions::DocumentsAndFrequencies, tokens);
        f.stored = Some(StoredValue::Text(format!("{tag}_{}", "p".repeat(pad))));
        f.doc_value = Some(DocValue::Numeric(dv));
        f
    }

    #[test]
    fn document_values_and_validate_reject_mismatched_lengths() {
        fn err<T>(r: &Result<T>) {
            assert!(matches!(r, Err(Error::InvalidFormat { .. })));
        }
        let values = BTreeMap::from([(0, DecodedDocValues::Numeric(vec![Some(1)]))]);
        let (empty, short) = (BTreeMap::new(), BTreeMap::from([(0, vec![1u8])]));
        err(&document_values(&values, 1, &BTreeMap::from([(0, 0)])));
        err(&validate_segment_lengths(2, &values, &BTreeMap::new(), 2));
        err(&validate_segment_lengths(2, &empty, &BTreeMap::new(), 1));
        err(&validate_segment_lengths(2, &empty, &short, 2));
    }

    #[test]
    fn merge_remaps_swapped_field_numbers_across_chunk_boundaries() {
        let root = temp_root("swapped");
        let (mut d0, mut d1) = (Vec::new(), Vec::new());
        let fa = |t, d, dv| mk_field("a", &format!("a{t}_{d}"), dv, 220);
        let fb = |t, d, dv| mk_field("b", &format!("b{t}_{d}"), dv, 220);
        let pair = |x, y| Document::new().with(x).with(y);
        for d in 0..6 {
            d0.push(pair(fa(0, d, 100 + d), fb(0, d, 200 + d)));
            d1.push(pair(fb(1, d, 2000 + d), fa(1, d, 1000 + d)));
        }
        let segs = [flush_seg(&root, "_0", &d0), flush_seg(&root, "_1", &d1)];
        let mut global = GlobalFieldNumbers::new();
        let reader = run_merge(&root, &mut global, &segs, &["_0", "_1"], "_2");

        let infos = reader.field_infos().unwrap();
        assert_eq!((&*infos[0].info.name, infos[0].info.number), ("a", 0));
        assert_eq!((&*infos[1].info.name, infos[1].info.number), ("b", 1));
        assert!(reader.stored_chunks().unwrap().unwrap().1.len() >= 2);
        let stored = reader.stored_documents().unwrap();
        assert_eq!(stored.len(), 12);
        for (doc, entry) in stored.iter().enumerate() {
            for (n, val) in &entry.fields {
                let ch = if *n == 0 { 'a' } else { 'b' };
                let p = format!("{ch}{}_{}_", usize::from(doc >= 6), doc % 6);
                assert!(matches!(val, StoredValue::Text(t) if t.starts_with(&p)));
            }
        }
        for (name, p) in [("a", b'a'), ("b", b'b')] {
            let terms = reader.terms(&infos, name).unwrap();
            assert!(terms.iter().all(|t| t.term.first() == Some(&p)));
            assert!(terms.iter().any(|t| t.term.starts_with(&[p, b'0', b'_'])));
            assert!(terms.iter().any(|t| t.term.starts_with(&[p, b'1', b'_'])));
        }
        let dvs = reader.doc_values().unwrap();
        let seq = |x, y| DecodedDocValues::Numeric((x..x + 6).chain(y..y + 6).map(Some).collect());
        assert_eq!((&dvs[&0], &dvs[&1]), (&seq(100, 1000), &seq(200, 2000)));
        let norms = reader.norms().unwrap();
        assert_ne!(norms[&0][0], norms[&1][0]);
        assert!(norms[&0] == [norms[&0][0]; 12] && norms[&1] == [norms[&1][0]; 12]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn merge_succeeds_when_unmerged_segment_holds_field_number_zero() {
        let root = temp_root("field_zero");
        let mk = |name, tag, dv| [Document::new().with(mk_field(name, tag, dv, 0))];
        let segs = [
            flush_seg(&root, "_0", &mk("x", "x0", 1)),
            flush_seg(&root, "_1", &mk("y", "y1", 10)),
            flush_seg(&root, "_2", &mk("y", "y2", 20)),
        ];
        let mut global = GlobalFieldNumbers::new();
        assert_eq!(global.add_or_get("x", Some(0), None), 0);
        let reader = run_merge(&root, &mut global, &segs, &["_1", "_2"], "_3");

        let infos = reader.field_infos().unwrap();
        assert_eq!(infos.len(), 1);
        assert_eq!((&*infos[0].info.name, infos[0].info.number), ("y", 1));
        let stored = reader.stored_documents().unwrap();
        assert_eq!(stored[0].fields, [(1, StoredValue::Text("y1_".into()))]);
        assert_eq!(stored[1].fields, [(1, StoredValue::Text("y2_".into()))]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
