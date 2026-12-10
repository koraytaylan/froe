//! The flush: draining the spilled runs into the segment's files.
//!
//! Split from `inverted.rs` because the two halves are of a size, not
//! because they are two ideas: inversion fills the runs, this empties
//! them.
//!
//! **One merge at a time, per format.** The postings merge is drained
//! first — `.doc`, `.pos`, `.pay` and then `.tim`/`.tip`, field by field —
//! then the doc-value merge, then the norms merge, because the doc-value
//! and norms consumers each own one file pair for the whole segment and
//! cannot be interleaved with anything.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;

use crate::error::{Error, Result};
use crate::external_sort::{SortedPasses, SortedRuns};
use crate::index::lucene::codec::doc_values::{
    DictionaryStream, DocValuesConsumer, MISSING_ORD, OrdinalRecord, SetOrdinalRecord,
};
use crate::index::lucene::codec::field_infos::{DocValuesType, FieldInfo as CodecFieldInfo};
use crate::index::lucene::codec::live_documents::{live_documents_file_name, write_live_documents};
use crate::index::lucene::codec::norms::NormsConsumer;
use crate::index::lucene::codec::postings::{PostingsWriter, SegmentShape};
use crate::index::lucene::codec::segment_info::{
    CommittedSegment, SegmentDirectory, SegmentOptions, SegmentOutputs, assemble_segment_with,
    write_commit_files,
};
use crate::index::lucene::codec::terms::{
    FieldStatistics, TermStatistics, TermsFieldInfo, TermsWriter,
};
use crate::index::lucene::writer::WrittenIndex;
use crate::index::lucene::writer::codec::ReadOnlyFailure;
use crate::index::lucene::writer::inverted::{
    LuceneIndexWriter, MAXIMUM_SEGMENT_FILES_OPEN, ValueRecord,
};

/// One file of the segment, waiting to go into the compound file.
struct Pending {
    name: String,
    path: PathBuf,
}

/// The distinct values of a `SORTED` or `SORTED_SET` field, derived from
/// its `(value, document)` run as it is walked.
///
/// This is why the dictionary is a stream: nothing is held, and the field
/// costs the two run sets its ordinals need and no third.
struct DictionaryFromValues<'source> {
    source: &'source mut SortedPasses<ValueRecord>,
}

impl DictionaryStream for DictionaryFromValues<'_> {
    fn walk(&mut self, visit: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
        let mut last: Option<Vec<u8>> = None;
        for record in self.source.pass()? {
            let record = record?;
            let Some(value) = record.value else {
                // A document that does not carry the field. Only a
                // `SORTED` field emits these, and they are not values.
                continue;
            };
            if last.as_deref() != Some(value.as_slice()) {
                visit(&value)?;
                last = Some(value);
            }
        }
        Ok(())
    }
}

impl<Directory: SegmentDirectory> LuceneIndexWriter<Directory> {
    /// Merges every run, writes the segment, commits over it, and hands
    /// back the directory it wrote into.
    pub fn finish(self) -> Result<(Directory, WrittenIndex)> {
        if self.document_count == 0 {
            let mut directory = self.directory;
            // Closing an index writer forces a commit, and one that
            // received no document flushes no segment.
            write_commit_files(&mut directory, &[])?;
            let written = WrittenIndex {
                files: vec!["segments.gen".to_owned(), "segments_1".to_owned()],
                document_count: 0,
                deleted_count: 0,
                statistics: self.statistics,
            };
            return Ok((directory, written));
        }
        let codec_name = self.codec.name().to_owned();
        let segment = self.segment.clone();
        let (mut directory, flushed) = self.finish_segment(&SegmentOptions::froe())?;
        let deleted_count = write_deletions(&mut directory, &segment, &flushed)?;
        write_commit_files(
            &mut directory,
            &[CommittedSegment {
                name: segment.clone(),
                codec_name,
                deletion_count: deleted_count,
            }],
        )?;
        let mut files = flushed.files.clone();
        files.push("segments.gen".to_owned());
        files.push("segments_1".to_owned());
        if deleted_count > 0 {
            files.push(live_documents_file_name(&segment));
        }
        files.sort();
        let written = WrittenIndex {
            files,
            document_count: flushed.document_count,
            deleted_count,
            statistics: flushed.statistics,
        };
        Ok((directory, written))
    }

    /// Merges every run and writes the segment's own files — compound or
    /// loose, with the descriptor `options` describe — and no commit: what
    /// `DocumentsWriterPerThread.flush` and `sealFlushedSegment` leave
    /// behind for the `IndexWriter` that publishes the segment. The
    /// documents dropped on the way are returned, not written.
    ///
    /// # Errors
    ///
    /// A segment with no document, a read-only codec, or a failed write.
    pub fn finish_segment(
        mut self,
        options: &SegmentOptions,
    ) -> Result<(Directory, FlushedSegment)> {
        if self.document_count == 0 {
            return Err(Error::InvalidFormat {
                details: "a segment with no document is never flushed".to_owned(),
            });
        }
        // A read-only codec's flush throws once a document reached it.
        self.codec.fail_if(ReadOnlyFailure::AtFlush)?;
        let document_count = self.document_count;
        // A field has norms when some document inverted it: one met only
        // in a dropped document has none, which is what Lucene's
        // `NormsConsumer.flush` leaves it with.
        let with_norms: Vec<bool> = self
            .fields
            .iter()
            .map(|field| field.norms.is_some())
            .collect();
        let mut pending: Vec<Pending> = Vec::new();
        self.finish_stored_fields(&mut pending)?;
        let with_postings = self.write_postings(&mut pending)?;
        self.write_doc_values(&mut pending)?;
        self.write_norms(&mut pending)?;

        let mut field_infos: Vec<CodecFieldInfo> = self
            .fields
            .iter()
            .zip(&with_norms)
            .enumerate()
            .map(|(index, (field, with_norms))| CodecFieldInfo {
                name: field.name.clone(),
                number: field.number,
                indexed: field.indexed,
                options: field.options,
                // A non-indexed field's flag is **false**, whatever the
                // caller asked for. `FieldInfo`'s constructor branches on
                // `indexed` and forces `storeTermVector`, `storePayloads`
                // and `omitNorms` to false on the other side — verified in
                // the pinned image, `javap -c org.apache.lucene.index.FieldInfo`,
                // where the not-indexed branch is three `iconst_0`
                // `putfield` pairs. `Lucene46FieldInfosWriter` then reads
                // the field back, so Oak writes no `OMIT_NORMS` bit for a
                // stored-only or doc-values-only field and neither does
                // froe. A reader normalizes it away again, so what this
                // buys is byte identity rather than behaviour.
                omits_norms: field.indexed && field.omit_norms,
                store_payloads: field.indexed && field.store_payloads,
                doc_values: field.doc_values,
                norms: (field.indexed && !field.omit_norms && *with_norms)
                    .then_some(DocValuesType::Numeric),
                doc_values_generation: -1,
                attributes: self
                    .codec
                    .attributes(field.doc_values.is_some(), with_postings.contains(&index)),
            })
            .collect();
        // `FieldInfos` iterates by number, which an index-wide numbering
        // need not make arrival order.
        field_infos.sort_by_key(|field| field.number);

        let mut sources: Vec<(String, Box<dyn Read>)> = Vec::new();
        for file in &pending {
            let mut source = File::open(&file.path)?;
            source.seek(SeekFrom::Start(0))?;
            sources.push((file.name.clone(), Box::new(source)));
        }
        let descriptor = assemble_segment_with(
            &mut self.directory,
            &self.segment,
            &field_infos,
            SegmentOutputs {
                document_count,
                files: sources,
            },
            options,
        )?;

        for path in &self.temporaries {
            let _ = std::fs::remove_file(path);
        }
        let flushed = FlushedSegment {
            name: self.segment.clone(),
            codec_name: self.codec.name().to_owned(),
            document_count,
            deleted: std::mem::take(&mut self.deleted),
            files: descriptor.files,
            field_infos,
            statistics: self.statistics,
        };
        Ok((self.directory, flushed))
    }

    /// Closes `.fdt` and `.fdx`, which streamed out as documents arrived.
    fn finish_stored_fields(&mut self, pending: &mut Vec<Pending>) -> Result<()> {
        let writer = self.stored.take().ok_or_else(|| Error::InvalidFormat {
            details: "a segment with documents has stored-fields files open".to_owned(),
        })?;
        let count = u64::try_from(self.document_count).unwrap_or(0);
        writer.finish(count)?;
        self.take_temporary("fdt", pending);
        self.take_temporary("fdx", pending);
        Ok(())
    }

    /// Moves one written temporary onto the pending list under its segment
    /// name, which for postings and doc values is the codec's.
    fn take_temporary(&self, extension: &str, pending: &mut Vec<Pending>) {
        let name = match extension {
            "doc" | "pos" | "pay" | "tim" | "tip" => {
                self.codec.postings_file(&self.segment, extension)
            }
            "dvd" | "dvm" => self.codec.doc_values_file(&self.segment, extension),
            _ => format!("{}.{extension}", self.segment),
        };
        let suffix = format!(".{extension}");
        if let Some(path) = self
            .temporaries
            .iter()
            .find(|path| path.to_string_lossy().ends_with(&suffix))
        {
            pending.push(Pending {
                name,
                path: path.clone(),
            });
        }
    }
}

impl<Directory: SegmentDirectory> LuceneIndexWriter<Directory> {
    /// Drains the postings run into `.doc`, `.pos`, `.pay`, `.tim` and
    /// `.tip`, field by field in field-**name** order, as
    /// `FreqProxTermsWriter.flush` and `SegmentMerger.mergeTerms` (through
    /// `MultiFields`' name-ordered iterator) both write them.
    ///
    /// The runs are sorted by field number; when the numbers are not in
    /// name order — a field the global numbering met late, or a merge of
    /// segments numbered apart — the postings are sorted again by name
    /// first ([`Self::postings_by_name`]). The reader cannot see the
    /// order, but the files' bytes can.
    ///
    /// Returns the indexes of the fields it wrote terms for, which
    /// `PerFieldPostingsFormat` gives its attributes.
    fn write_postings(&mut self, pending: &mut Vec<Pending>) -> Result<BTreeSet<usize>> {
        let shape = SegmentShape {
            document_count: self.document_count,
            any_field_has_positions: self
                .fields
                .iter()
                .any(|field| field.indexed && field.options.has_positions()),
            any_field_has_offsets: self
                .fields
                .iter()
                .any(|field| field.indexed && field.options.has_offsets()),
            any_field_has_payloads: self.fields.iter().any(|field| {
                field.indexed && field.store_payloads && field.options.has_positions()
            }),
        };
        let document = self.temporary("doc")?;
        let position = shape
            .any_field_has_positions
            .then(|| self.temporary("pos"))
            .transpose()?;
        let payload = (shape.any_field_has_offsets || shape.any_field_has_payloads)
            .then(|| self.temporary("pay"))
            .transpose()?;
        // `.doc`, `.tim`, `.tip` and at most `.pos` and `.pay`: the widest
        // the segment's own files ever open, which is the constant the
        // accounting adds to the sort's fan-in.
        let opened = 3 + usize::from(position.is_some()) + usize::from(payload.is_some());
        debug_assert!(opened <= MAXIMUM_SEGMENT_FILES_OPEN);
        let mut postings = PostingsWriter::new(shape, document, position, payload)?;
        let terms_file = self.temporary("tim")?;
        let index_file = self.temporary("tip")?;
        let mut terms = TermsWriter::new(terms_file, index_file)?;

        let drained = SortedRuns::new(self.field_runs(-1, "drained"), self.budget.clone());
        let runs = std::mem::replace(&mut self.postings, drained);
        let passes = runs.into_sorted_passes()?;
        let (mut passes, number_of_rank) = self.postings_by_name(passes)?;

        let mut open_field: Option<usize> = None;
        let mut written = BTreeSet::new();
        let mut open_term: Option<Vec<u8>> = None;
        let mut sums = (0i64, 0i64);
        for record in passes.pass()? {
            let mut record = record?;
            if let Some(numbers) = &number_of_rank {
                record.field = usize::try_from(record.field)
                    .ok()
                    .and_then(|rank| numbers.get(rank).copied())
                    .unwrap_or(record.field);
            }
            let index = self.field_index(record.field)?;
            if open_field != Some(index) {
                if let Some(previous) = open_field {
                    Self::close_term(&mut postings, &mut terms, &mut open_term)?;
                    self.close_field(&mut terms, previous, sums)?;
                }
                sums = (0, 0);
                written.insert(index);
                let field = &self.fields[index];
                terms.start_field(
                    TermsFieldInfo {
                        number: field.number,
                        options: field.options,
                        has_payloads: field.store_payloads,
                    },
                    &mut postings,
                )?;
                open_field = Some(index);
            }
            if open_term.as_deref() != Some(record.term.as_slice()) {
                Self::close_term(&mut postings, &mut terms, &mut open_term)?;
                postings.start_term();
                open_term = Some(record.term.clone());
            }
            postings.start_document(record.document, record.frequency)?;
            // A field whose options were downgraded after the positions
            // were buffered writes none of them, which is what Lucene's own
            // flush does: it reads the field's options at flush time and
            // leaves what it buffered unwritten.
            if self.fields[index].options.has_positions() {
                // A payload buffered for a field whose info does not store
                // them is read back and dropped, as `Lucene41PostingsWriter`
                // drops it under `fieldHasPayloads` false.
                for position in &record.positions {
                    postings.add_position_with_payload(
                        position.position,
                        position.payload.as_deref(),
                        position.start_offset,
                        position.end_offset,
                    )?;
                }
            }
            postings.finish_document();
            sums.0 += i64::from(record.frequency);
            sums.1 += 1;
        }
        if let Some(previous) = open_field {
            Self::close_term(&mut postings, &mut terms, &mut open_term)?;
            self.close_field(&mut terms, previous, sums)?;
        }

        terms.finish()?;
        postings.finish();
        for extension in ["doc", "pos", "pay", "tim", "tip"] {
            self.take_temporary(extension, pending);
        }
        Ok(written)
    }

    /// The postings in field-name order: `passes` as they are when the
    /// field numbers already follow the names, otherwise sorted again with
    /// each record's field replaced by its name's rank, and the numbers by
    /// rank to map them back.
    fn postings_by_name(
        &mut self,
        mut passes: SortedPasses<super::inverted::PostingRecord>,
    ) -> Result<(
        SortedPasses<super::inverted::PostingRecord>,
        Option<Vec<i32>>,
    )> {
        let mut by_name: Vec<(String, i32)> = self
            .fields
            .iter()
            .map(|field| (field.name.clone(), field.number))
            .collect();
        by_name.sort_by(|left, right| super::inverted::java_string_order(&left.0, &right.0));
        let numbers: Vec<i32> = by_name.iter().map(|(_, number)| *number).collect();
        if numbers.windows(2).all(|pair| pair[0] < pair[1]) {
            return Ok((passes, None));
        }
        let rank_of: BTreeMap<i32, i32> = numbers
            .iter()
            .enumerate()
            .map(|(rank, number)| (*number, i32::try_from(rank).unwrap_or(i32::MAX)))
            .collect();
        let mut ranked = SortedRuns::new(self.field_runs(-2, "by-name"), self.budget.clone());
        for record in passes.pass()? {
            let mut record = record?;
            record.field = rank_of.get(&record.field).copied().unwrap_or(record.field);
            ranked.push(record)?;
        }
        Ok((ranked.into_sorted_passes()?, Some(numbers)))
    }

    fn field_index(&self, number: i32) -> Result<usize> {
        self.fields
            .iter()
            .position(|field| field.number == number)
            .ok_or_else(|| Error::InvalidFormat {
                details: format!("a posting names the field {number}, which the segment has not"),
            })
    }

    /// Ends the open term, if any, and hands its metadata to the terms
    /// dictionary.
    fn close_term(
        postings: &mut PostingsWriter<File>,
        terms: &mut TermsWriter<File>,
        open: &mut Option<Vec<u8>>,
    ) -> Result<()> {
        let Some(term) = open.take() else {
            return Ok(());
        };
        let metadata = postings.finish_term()?;
        terms.add_term(
            &term,
            TermStatistics {
                document_frequency: metadata.document_frequency,
                total_term_frequency: metadata.total_term_frequency,
            },
            metadata,
        )
    }

    /// Ends the open field with the three statistics its directory entry
    /// carries.
    fn close_field(
        &self,
        terms: &mut TermsWriter<File>,
        index: usize,
        sums: (i64, i64),
    ) -> Result<()> {
        let field = &self.fields[index];
        terms.finish_field(FieldStatistics {
            sum_total_term_frequency: if field.options.has_frequencies() {
                sums.0
            } else {
                -1
            },
            sum_document_frequency: sums.1,
            // The one value no accumulation over terms can produce: the
            // cardinality of the documents the field appeared in, counted
            // as they arrived.
            document_count: field.visited_documents,
        })
    }
}

impl<Directory: SegmentDirectory> LuceneIndexWriter<Directory> {
    /// Drains every doc-value field into `.dvd` and `.dvm`, in field-number
    /// order, or writes neither file when the segment has none.
    /// A `BINARY` field's value of each document, `None` where it has none.
    fn binary_values(&mut self, index: usize) -> Result<Vec<Option<Vec<u8>>>> {
        let mut by_document: Vec<Option<Vec<u8>>> =
            vec![None; usize::try_from(self.document_count).unwrap_or(0)];
        if let Some(runs) = self.fields[index].values.take() {
            let mut passes = runs.into_sorted_passes()?;
            for record in passes.pass()? {
                let record = record?;
                if let Some(slot) = usize::try_from(record.document)
                    .ok()
                    .and_then(|at| by_document.get_mut(at))
                {
                    *slot = record.value;
                }
            }
        }
        Ok(by_document)
    }

    fn write_doc_values(&mut self, pending: &mut Vec<Pending>) -> Result<()> {
        if self.fields.iter().all(|field| field.doc_values.is_none()) {
            return Ok(());
        }
        let data = self.temporary("dvd")?;
        let metadata = self.temporary("dvm")?;
        let mut consumer = DocValuesConsumer::new(data, metadata, i64::from(self.document_count))?;

        for index in self.indexes_by_number() {
            let Some(kind) = self.fields[index].doc_values else {
                continue;
            };
            let number = self.fields[index].number;
            match kind {
                DocValuesType::Numeric => {
                    let Some(runs) = self.fields[index].numeric.take() else {
                        continue;
                    };
                    let mut passes = runs.into_sorted_passes()?;
                    consumer.add_numeric(number, &mut passes)?;
                }
                DocValuesType::Sorted => {
                    let Some(runs) = self.fields[index].values.take() else {
                        continue;
                    };
                    let mut passes = runs.into_sorted_passes()?;
                    let location = self.field_runs(number, "ordinals");
                    let mut ordinals = SortedRuns::new(location, self.budget.clone());
                    let mut ordinal = -1i64;
                    let mut last: Option<Vec<u8>> = None;
                    for record in passes.pass()? {
                        let record = record?;
                        match record.value {
                            None => ordinals.push(OrdinalRecord {
                                document: record.document,
                                ordinal: MISSING_ORD,
                            })?,
                            Some(value) => {
                                if last.as_deref() != Some(value.as_slice()) {
                                    ordinal += 1;
                                    last = Some(value);
                                }
                                ordinals.push(OrdinalRecord {
                                    document: record.document,
                                    ordinal,
                                })?;
                            }
                        }
                    }
                    let mut ordinal_passes = ordinals.into_sorted_passes()?;
                    let mut dictionary = DictionaryFromValues {
                        source: &mut passes,
                    };
                    consumer.add_sorted(number, &mut dictionary, &mut ordinal_passes)?;
                }
                DocValuesType::SortedSet => {
                    let Some(runs) = self.fields[index].values.take() else {
                        continue;
                    };
                    let mut passes = runs.into_sorted_passes()?;
                    let location = self.field_runs(number, "ordinals");
                    let mut ordinals = SortedRuns::new(location, self.budget.clone());
                    let mut ordinal = -1i64;
                    let mut last: Option<Vec<u8>> = None;
                    for record in passes.pass()? {
                        let record = record?;
                        let Some(value) = record.value else {
                            continue;
                        };
                        if last.as_deref() != Some(value.as_slice()) {
                            ordinal += 1;
                            last = Some(value);
                        }
                        ordinals.push(SetOrdinalRecord {
                            document: record.document,
                            ordinal,
                        })?;
                    }
                    let mut ordinal_passes = ordinals.into_sorted_passes()?;
                    let mut dictionary = DictionaryFromValues {
                        source: &mut passes,
                    };
                    consumer.add_sorted_set(number, &mut dictionary, &mut ordinal_passes)?;
                }
                DocValuesType::Binary => {
                    let by_document = self.binary_values(index)?;
                    consumer.add_binary(number, &by_document)?;
                }
            }
        }

        consumer.finish()?;
        self.take_temporary("dvd", pending);
        self.take_temporary("dvm", pending);
        Ok(())
    }

    /// Drains every field with norms into `.nvd` and `.nvm`, or writes
    /// neither file when no field has them.
    fn write_norms(&mut self, pending: &mut Vec<Pending>) -> Result<()> {
        if self.fields.iter().all(|field| field.norms.is_none()) {
            return Ok(());
        }
        let data = self.temporary("nvd")?;
        let metadata = self.temporary("nvm")?;
        let mut consumer = NormsConsumer::new(data, metadata, i64::from(self.document_count))?;
        for index in self.indexes_by_number() {
            let Some(runs) = self.fields[index].norms.take() else {
                continue;
            };
            let number = self.fields[index].number;
            let mut passes = runs.into_sorted_passes()?;
            consumer.add_field(number, &mut passes)?;
        }
        consumer.finish()?;
        self.take_temporary("nvd", pending);
        self.take_temporary("nvm", pending);
        Ok(())
    }
}

impl<Directory: SegmentDirectory> LuceneIndexWriter<Directory> {
    /// The fields' indexes in field-number order, which `FieldInfos`
    /// iterates and the doc-value and norms consumers follow.
    fn indexes_by_number(&self) -> Vec<usize> {
        let mut indexes: Vec<usize> = (0..self.fields.len()).collect();
        indexes.sort_by_key(|index| self.fields[*index].number);
        indexes
    }

    /// How many documents the segment numbered so far, dropped ones
    /// included.
    #[must_use]
    pub const fn numbered_documents(&self) -> i32 {
        self.document_count
    }
}

/// What [`LuceneIndexWriter::finish_segment`] wrote.
#[derive(Clone, Debug)]
pub struct FlushedSegment {
    /// The segment's name.
    pub name: String,
    /// The codec that wrote it.
    pub codec_name: String,
    /// `maxDoc`.
    pub document_count: i32,
    /// The documents Lucene numbered and dropped, ascending.
    pub deleted: Vec<i32>,
    /// The segment's own files, `.si` included and no deletions file, in
    /// the order the descriptor lists them.
    pub files: Vec<String>,
    /// Its field infos, by number.
    pub field_infos: Vec<CodecFieldInfo>,
    /// What the writer skipped or observed.
    pub statistics: crate::index::lucene::writer::IndexWriterStatistics,
}

/// Writes `<segment>_1.del` when a document was dropped, outside the
/// compound file as Lucene keeps it, and returns how many were.
fn write_deletions(
    directory: &mut impl SegmentDirectory,
    segment: &str,
    flushed: &FlushedSegment,
) -> Result<i32> {
    if flushed.deleted.is_empty() {
        return Ok(0);
    }
    let mut failure = None;
    directory.write_file(&live_documents_file_name(segment), &mut |sink| {
        if let Err(error) = write_live_documents(sink, flushed.document_count, &flushed.deleted) {
            failure = Some(error);
        }
        Ok(())
    })?;
    if let Some(error) = failure {
        return Err(error);
    }
    i32::try_from(flushed.deleted.len()).map_err(|_| Error::InvalidFormat {
        details: "more deleted documents than an int counts".to_owned(),
    })
}
