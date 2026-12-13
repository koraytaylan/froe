//! Inversion, spilling, and the flush that writes the segment.
//!
//! `docs/analysis/lucene-4-7-codec.md` for the formats;
//! `index/DocInverterPerField.java` for the arithmetic that turns a
//! document's fields into positions, offsets and a norm.
//!
//! # One budget
//!
//! Postings, doc values and norms all spill through
//! [`SortedRuns`](crate::external_sort::SortedRuns) against **one shared
//! [`SortBudget`]**. The field set appears as documents arrive, so no
//! static split between them exists; a single total is the only division
//! that cannot be wrong.
//!
//! # One merge at a time, per format
//!
//! The postings merge is drained first — `.doc`, `.pos`, `.pay` and then
//! `.tim`/`.tip`, field by field — then the doc-value merge, then the
//! norms merge. The doc-value and norms consumers each own a single file
//! pair for the whole segment, so they cannot be interleaved with
//! anything, and the open-file bound is the sort's fan-in plus one for the
//! spill inputs plus the files of the one format being written.

use std::collections::BTreeMap;
use std::fs::File;
use std::path::PathBuf;

use crate::error::{Error, Result};
use crate::external_sort::{RunLocation, SortBudget, SortedRuns, SpillRecord};
use crate::index::lucene::codec::doc_values::NumericRecord;
use crate::index::lucene::codec::field_infos::DocValuesType;
use crate::index::lucene::codec::norms::NormRecord;
use crate::index::lucene::codec::postings::IndexOptions;
use crate::index::lucene::codec::segment_info::SegmentDirectory;
use crate::index::lucene::writer::codec::{AnyStoredFieldsWriter, SegmentCodec};
use crate::index::lucene::writer::global_fields::GlobalFieldNumbers;
use crate::index::lucene::writer::{DocValue, Field};

/// How the writer's refusal of a doc-value type change begins.
const DOC_VALUES_TYPE_CHANGE: &str = "doc-value type change: the field";

/// Whether an error is a field whose doc-value type a later document
/// changes — Lucene's own `FieldInfos.FieldNumbers.addOrGet` throws
/// `IllegalArgumentException("cannot change DocValues type from … to … for
/// field …")` there, a non-aborting exception that leaves the document
/// behind as a deleted one, which [`LuceneIndexWriter::add_document`]
/// writes.
pub(super) fn is_doc_values_type_change(error: &Error) -> bool {
    matches!(
        error,
        Error::InvalidFormat { details }
            if details.starts_with(DOC_VALUES_TYPE_CHANGE)
    )
}

/// The analyzer's default position-increment gap between two values of one
/// field: **zero**, so the next value continues where the last left off.
pub(super) const POSITION_INCREMENT_GAP: i32 = 0;

/// The analyzer's default offset gap: **one**.
pub(super) const OFFSET_GAP: i32 = 1;

/// `String.compareTo`, which `DocFieldProcessor.fieldsComp` sorts a
/// document's fields by before inverting them: UTF-16 code units.
pub(super) fn java_string_order(left: &str, right: &str) -> std::cmp::Ordering {
    left.encode_utf16().cmp(right.encode_utf16())
}

/// A field name's sort key for [`PostingRecord`]: its UTF-16 code units,
/// big-endian, whose byte order is [`java_string_order`].
pub(super) fn field_order_key(name: &str) -> Vec<u8> {
    name.encode_utf16().flat_map(u16::to_be_bytes).collect()
}

/// The segment every index froe writes holds.
const SEGMENT: &str = "_0";

/// How many of the segment's own files are open at once while one format
/// is written: the stored-fields pair while documents arrive, and at most
/// five for the postings — `.doc`, `.pos`, `.pay`, `.tim` and `.tip`.
pub(crate) const MAXIMUM_SEGMENT_FILES_OPEN: usize = 5;

/// One document's postings for one term of one field.
///
/// Records sort by the field's **name** first — its UTF-16 code units,
/// big-endian, which order as Java's `String.compareTo` — because
/// `FreqProxTermsWriter.flush` sorts its fields by name before writing
/// them, whatever numbers they were given. A name is known when its record
/// is spilled, and the order between two names never depends on fields met
/// later, so every run and their merge agree on it.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) struct PostingRecord {
    pub(super) field_order: Vec<u8>,
    pub(super) field: i32,
    pub(super) term: Vec<u8>,
    pub(super) document: i32,
    pub(super) frequency: i32,
    pub(super) positions: Vec<PostingPosition>,
}

/// One occurrence.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) struct PostingPosition {
    pub(super) position: i32,
    pub(super) start_offset: i32,
    pub(super) end_offset: i32,
    /// A non-empty payload, which `FreqProxTermsWriterPerField.writeProx`
    /// keeps beside the position.
    pub(super) payload: Option<Vec<u8>>,
}

/// One document's contribution to a `SORTED` or `SORTED_SET` field.
///
/// `None` is a document that does not carry the field, which only a
/// `SORTED` field emits — its ordinal stream is dense and takes
/// [`MISSING_ORD`] there. A sorted set's stream is sparse by design.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) struct ValueRecord {
    pub(super) value: Option<Vec<u8>>,
    pub(super) document: i32,
}

impl SpillRecord for PostingRecord {
    fn encode(&self, buffer: &mut Vec<u8>) {
        buffer.extend_from_slice(&(self.field_order.len() as u32).to_be_bytes());
        buffer.extend_from_slice(&self.field_order);
        buffer.extend_from_slice(&self.field.to_be_bytes());
        buffer.extend_from_slice(&(self.term.len() as u32).to_be_bytes());
        buffer.extend_from_slice(&self.term);
        buffer.extend_from_slice(&self.document.to_be_bytes());
        buffer.extend_from_slice(&self.frequency.to_be_bytes());
        buffer.extend_from_slice(&(self.positions.len() as u32).to_be_bytes());
        for position in &self.positions {
            buffer.extend_from_slice(&position.position.to_be_bytes());
            buffer.extend_from_slice(&position.start_offset.to_be_bytes());
            buffer.extend_from_slice(&position.end_offset.to_be_bytes());
            let payload = position.payload.as_deref().unwrap_or_default();
            buffer.extend_from_slice(&(payload.len() as u32).to_be_bytes());
            buffer.extend_from_slice(payload);
        }
    }

    fn decode(bytes: &[u8]) -> Result<Self> {
        let mut reader = ByteReader::new(bytes);
        let order_length = reader.length()?;
        let field_order = reader.take(order_length)?.to_vec();
        let field = reader.int()?;
        let term_length = reader.length()?;
        let term = reader.take(term_length)?.to_vec();
        let document = reader.int()?;
        let frequency = reader.int()?;
        let count = reader.length()?;
        let mut positions = Vec::with_capacity(count.min(reader.remaining() / 16));
        for _ in 0..count {
            let position = reader.int()?;
            let start_offset = reader.int()?;
            let end_offset = reader.int()?;
            let length = reader.length()?;
            let payload = reader.take(length)?;
            positions.push(PostingPosition {
                position,
                start_offset,
                end_offset,
                payload: (!payload.is_empty()).then(|| payload.to_vec()),
            });
        }
        Ok(Self {
            field_order,
            field,
            term,
            document,
            frequency,
            positions,
        })
    }

    fn resident_size(&self) -> usize {
        // The record's own bytes: the fixed head, the field's sort key, the
        // term, sixteen per position and the payloads.
        20 + self.field_order.len()
            + self.term.len()
            + self
                .positions
                .iter()
                .map(|position| 16 + position.payload.as_ref().map_or(0, Vec::len))
                .sum::<usize>()
    }
}

impl SpillRecord for ValueRecord {
    fn encode(&self, buffer: &mut Vec<u8>) {
        buffer.push(u8::from(self.value.is_some()));
        let value = self.value.as_deref().unwrap_or(&[]);
        buffer.extend_from_slice(&(value.len() as u32).to_be_bytes());
        buffer.extend_from_slice(value);
        buffer.extend_from_slice(&self.document.to_be_bytes());
    }

    fn decode(bytes: &[u8]) -> Result<Self> {
        let mut reader = ByteReader::new(bytes);
        let present = reader.take(1)?[0] == 1;
        let length = reader.length()?;
        let value = reader.take(length)?.to_vec();
        Ok(Self {
            value: present.then_some(value),
            document: reader.int()?,
        })
    }

    fn resident_size(&self) -> usize {
        9 + self.value.as_ref().map_or(0, Vec::len)
    }
}

/// A cursor over one record's encoding, which carries no length of its own
/// beyond what the spill format already recorded.
struct ByteReader<'bytes> {
    bytes: &'bytes [u8],
    at: usize,
}

impl<'bytes> ByteReader<'bytes> {
    const fn new(bytes: &'bytes [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    const fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.at)
    }

    fn take(&mut self, count: usize) -> Result<&'bytes [u8]> {
        let end = self
            .at
            .checked_add(count)
            .filter(|&end| end <= self.bytes.len())
            .ok_or_else(|| Error::InvalidFormat {
                details: format!(
                    "a spilled record is {} bytes and {count} more were asked for at {}",
                    self.bytes.len(),
                    self.at
                ),
            })?;
        let taken = &self.bytes[self.at..end];
        self.at = end;
        Ok(taken)
    }

    fn int(&mut self) -> Result<i32> {
        Ok(i32::from_be_bytes(
            self.take(4)?.try_into().expect("four bytes"),
        ))
    }

    fn length(&mut self) -> Result<usize> {
        let raw = self.int()?;
        usize::try_from(raw).map_err(|_| Error::InvalidFormat {
            details: format!("a negative length {raw} in a spilled record"),
        })
    }
}

/// What the writer observed that a caller may want to know.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IndexWriterStatistics {
    /// Terms above [`MAXIMUM_TERM_LENGTH`](super::MAXIMUM_TERM_LENGTH) that were skipped. Their
    /// documents were kept, and the position each occupied still counted
    /// toward its field's norm length — which is what Lucene does.
    pub skipped_over_long_terms: u64,
}

/// One field of the segment, as the documents seen so far describe it.
#[expect(
    clippy::struct_excessive_bools,
    reason = "Lucene's FieldInfo flags and FreqProxTermsWriterPerField's sticky payload flag, one to one"
)]
pub(super) struct FieldState {
    pub(super) name: String,
    pub(super) number: i32,
    pub(super) indexed: bool,
    pub(super) options: IndexOptions,
    pub(super) omit_norms: bool,
    /// `FreqProxTermsWriterPerField.hasPayloads`: a token of some document
    /// was inverted with a non-empty payload. Sticky, and only turned into
    /// [`Self::store_payloads`] when a document finishes the field.
    pub(super) payloads_seen: bool,
    /// `FieldInfo.storePayloads`, which `FreqProxTermsWriterPerField.finish`
    /// sets once a document finishes the field after a payload was seen,
    /// and a downgrade below positions clears.
    pub(super) store_payloads: bool,
    pub(super) doc_values: Option<DocValuesType>,
    /// Documents that contributed at least one term, which is
    /// `FieldStatistics.document_count` and the one value no accumulation
    /// over terms can produce.
    pub(super) visited_documents: i32,
    /// How many documents have been offered a value for the dense
    /// doc-value and norms streams, so a field first seen late can be
    /// back-filled.
    pub(super) emitted_documents: i32,
    pub(super) numeric: Option<SortedRuns<NumericRecord>>,
    pub(super) values: Option<SortedRuns<ValueRecord>>,
    pub(super) norms: Option<SortedRuns<NormRecord>>,
}

impl FieldState {
    /// The first document a dense stream still lacks: past the documents
    /// already offered when the stream exists, and every document when it
    /// starts now — a field can be met before its first norm, in a document
    /// whose inversion threw before finishing it.
    fn backfill_from(&self, stream_exists: bool) -> i32 {
        if stream_exists {
            self.emitted_documents
        } else {
            0
        }
    }
}

/// Writes one Lucene segment and the commit over it.
pub struct LuceneIndexWriter<Directory: SegmentDirectory> {
    pub(super) directory: Directory,
    pub(super) runs: RunLocation,
    pub(super) budget: SortBudget,
    pub(super) document_count: i32,
    pub(super) fields: Vec<FieldState>,
    pub(super) by_name: BTreeMap<String, usize>,
    /// `DocValuesProcessor.writers`, a `HashMap<String, DocValuesWriter>`
    /// a field enters when its first doc value is taken: `flush` writes
    /// the fields in that map's iteration order.
    pub(super) doc_value_writers: crate::java_hash::JavaHashSet,
    pub(super) postings: SortedRuns<PostingRecord>,
    pub(super) stored: Option<AnyStoredFieldsWriter<File>>,
    pub(super) codec: SegmentCodec,
    pub(super) temporaries: Vec<PathBuf>,
    pub(super) statistics: IndexWriterStatistics,
    /// The documents dropped after taking their number, ascending.
    pub(super) deleted: Vec<i32>,
    /// The segment's name: `_0` for a fresh index.
    pub(super) segment: String,
    /// The index-wide numbering of an `IndexWriter` that opened an existing
    /// index; `None` numbers fields from zero in arrival order, as a fresh
    /// index does.
    pub(super) global: Option<GlobalFieldNumbers>,
    /// `DocumentsWriterPerThread.bytesUsed`, once asked for.
    pub(super) ram: Option<super::ram::RamAccounting>,
}

impl<Directory: SegmentDirectory> LuceneIndexWriter<Directory> {
    /// Opens a writer over `directory`, spilling under `runs`.
    #[must_use]
    pub fn new(directory: Directory, runs: RunLocation, budget: SortBudget) -> Self {
        let postings = SortedRuns::new(
            RunLocation::new(runs.directory(), format!("{}-postings", runs.name_prefix())),
            budget.clone(),
        );
        Self {
            directory,
            runs,
            budget,
            document_count: 0,
            fields: Vec::new(),
            by_name: BTreeMap::new(),
            doc_value_writers: crate::java_hash::JavaHashSet::new(),
            postings,
            stored: None,
            codec: SegmentCodec::default(),
            temporaries: Vec::new(),
            statistics: IndexWriterStatistics::default(),
            deleted: Vec::new(),
            segment: SEGMENT.to_owned(),
            global: None,
            ram: None,
        }
    }

    /// The same writer, counting the RAM Lucene's per-thread writer counts
    /// toward its flush ([`Self::ram_bytes_used`]).
    #[must_use]
    pub fn with_ram_accounting(mut self) -> Self {
        self.ram = Some(super::ram::RamAccounting::default());
        self
    }

    /// `DocumentsWriterPerThread.bytesUsed` without its pending deletes,
    /// under the object reference size `super::ram::REFERENCE_SIZES[at]`,
    /// or `None` when the writer does not count.
    #[must_use]
    pub fn ram_bytes_used(&self, at: usize) -> Option<i64> {
        self.ram.as_ref().map(|ram| ram.bytes_used(at))
    }

    /// The same writer, flushing the segment `segment` and numbering its
    /// fields against the index-wide `global` numbering.
    #[must_use]
    pub fn into_index(mut self, segment: &str, global: GlobalFieldNumbers) -> Self {
        segment.clone_into(&mut self.segment);
        self.global = Some(global);
        self
    }

    /// The index-wide numbering, with what this segment added to it.
    #[must_use]
    pub fn global_fields(&self) -> Option<&GlobalFieldNumbers> {
        self.global.as_ref()
    }

    /// The same writer, writing with `codec` — `oakCodec` unless set.
    #[must_use]
    pub const fn with_codec(mut self, codec: SegmentCodec) -> Self {
        self.codec = codec;
        self
    }

    /// A working file under the run location, removed when the segment is
    /// assembled.
    pub(super) fn temporary(&mut self, extension: &str) -> Result<File> {
        let path = self.runs.directory().join(format!(
            "{}-{}.{extension}",
            self.runs.name_prefix(),
            self.segment
        ));
        let file = File::create(&path)?;
        self.temporaries.push(path);
        Ok(file)
    }

    /// A spill location for one field's own runs.
    pub(super) fn field_runs(&self, field: i32, kind: &str) -> RunLocation {
        RunLocation::new(
            self.runs.directory(),
            format!("{}-{kind}-{field}", self.runs.name_prefix()),
        )
    }

    /// The field's index, which the document-order pass already assigned.
    pub(super) fn index_of(&self, name: &str) -> Result<usize> {
        self.by_name
            .get(name)
            .copied()
            .ok_or_else(|| Error::InvalidFormat {
                details: format!("the field {name} has no number yet"),
            })
    }

    /// The field's number.
    pub(super) fn number_of(&self, name: &str) -> Result<i32> {
        self.index_of(name).map(|index| self.fields[index].number)
    }

    /// Finds or creates the field, reconciling it with what earlier
    /// documents said (§4.4).
    pub(super) fn field_state(&mut self, field: &Field) -> Result<usize> {
        if let Some(index) = self.by_name.get(&field.name) {
            let index = *index;
            let state = &mut self.fields[index];
            // Index options downgrade to the lesser, for the whole segment,
            // and a field without positions cannot store payloads.
            state.options = state.options.min(field.options);
            if !state.options.has_positions() {
                state.store_payloads = false;
            }
            state.indexed |= field.indexed;
            // `omitNorms` is sticky once true, and the norms already
            // computed are discarded.
            if field.omit_norms && !state.omit_norms {
                state.omit_norms = true;
                state.norms = None;
            }
            if let Some(value) = field.doc_value.as_ref() {
                let kind = value.kind();
                match state.doc_values {
                    Some(existing) if existing != kind => {
                        return Err(Error::InvalidFormat {
                            details: format!(
                                "{DOC_VALUES_TYPE_CHANGE} {} is already {existing:?} doc values \
                                 and this document makes it {kind:?}; a type change is refused, \
                                 not reconciled",
                                field.name
                            ),
                        });
                    }
                    Some(_) => {}
                    None => {
                        state.doc_values = Some(kind);
                        if let Some(global) = self.global.as_mut() {
                            global.set_doc_values(&field.name, kind);
                        }
                    }
                }
            }
            return Ok(index);
        }
        let kind = field.doc_value.as_ref().map(DocValue::kind);
        let number = if let Some(global) = self.global.as_mut() {
            if let Some(current) = kind.and_then(|kind| global.conflicts(&field.name, kind)) {
                return Err(Error::InvalidFormat {
                    details: format!(
                        "{DOC_VALUES_TYPE_CHANGE} {} is already {current:?} doc values in the \
                         index and this document makes it {kind:?}",
                        field.name
                    ),
                });
            }
            global.add_or_get(&field.name, None, kind)
        } else {
            i32::try_from(self.fields.len()).map_err(|_| Error::InvalidFormat {
                details: "more fields than a field number can hold".to_owned(),
            })?
        };
        self.fields.push(FieldState {
            name: field.name.clone(),
            number,
            indexed: field.indexed,
            options: field.options,
            omit_norms: field.omit_norms,
            payloads_seen: false,
            store_payloads: false,
            doc_values: field.doc_value.as_ref().map(DocValue::kind),
            visited_documents: 0,
            emitted_documents: 0,
            numeric: None,
            values: None,
            norms: None,
        });
        self.by_name
            .insert(field.name.clone(), self.fields.len() - 1);
        Ok(self.fields.len() - 1)
    }
}

impl<Directory: SegmentDirectory> LuceneIndexWriter<Directory> {
    /// Closes one document out of every stream the segment keeps.
    ///
    /// A numeric doc value, a `SORTED` ordinal and a norm are all **dense**
    /// — one entry per document of the segment — so a field first seen at
    /// document *k* is back-filled with *k* absences before its first real
    /// value, and a field this document did not carry takes an absence
    /// here. A sorted set is the exception: its stream is sparse by
    /// design.
    pub(super) fn flush_document_streams(
        &mut self,
        document: i32,
        norms: &BTreeMap<usize, u8>,
        values: &BTreeMap<usize, DocValue>,
    ) -> Result<()> {
        for index in 0..self.fields.len() {
            let number = self.fields[index].number;
            let value = values.get(&index);
            if let Some(DocValue::SortedSet(entries)) = value {
                let location = self.field_runs(number, "values");
                let budget = self.budget.clone();
                let runs = self.fields[index]
                    .values
                    .get_or_insert_with(|| SortedRuns::new(location, budget));
                // A repeated value in one document is one ordinal, as
                // Lucene's own set writer makes it.
                let mut seen: Vec<&Vec<u8>> = Vec::new();
                for bytes in entries {
                    if seen.contains(&bytes) {
                        continue;
                    }
                    seen.push(bytes);
                    runs.push(ValueRecord {
                        value: Some(bytes.clone()),
                        document,
                    })?;
                }
            }

            let numeric = match value {
                Some(DocValue::Numeric(number_value)) => Some(*number_value),
                _ => None,
            };
            if numeric.is_some() || self.fields[index].numeric.is_some() {
                let location = self.field_runs(number, "numeric");
                let budget = self.budget.clone();
                let from = self.fields[index].backfill_from(self.fields[index].numeric.is_some());
                let runs = self.fields[index]
                    .numeric
                    .get_or_insert_with(|| SortedRuns::new(location, budget));
                for absent in from..document {
                    runs.push(NumericRecord {
                        document: absent,
                        value: None,
                    })?;
                }
                runs.push(NumericRecord {
                    document,
                    value: numeric,
                })?;
            }

            let sorted = match value {
                Some(DocValue::Sorted(bytes)) => Some(bytes.clone()),
                _ => None,
            };
            if sorted.is_some() || self.fields[index].doc_values == Some(DocValuesType::Sorted) {
                let location = self.field_runs(number, "values");
                let budget = self.budget.clone();
                let from = self.fields[index].backfill_from(self.fields[index].values.is_some());
                let runs = self.fields[index]
                    .values
                    .get_or_insert_with(|| SortedRuns::new(location, budget));
                for absent in from..document {
                    runs.push(ValueRecord {
                        value: None,
                        document: absent,
                    })?;
                }
                runs.push(ValueRecord {
                    value: sorted,
                    document,
                })?;
            }

            // Sparse: a document without a value is `null` in the
            // consumer's iteration, which the write fills in.
            if let Some(DocValue::Binary(bytes)) = value {
                let location = self.field_runs(number, "values");
                let budget = self.budget.clone();
                let value = Some(bytes.clone());
                self.fields[index]
                    .values
                    .get_or_insert_with(|| SortedRuns::new(location, budget))
                    .push(ValueRecord { value, document })?;
            }

            let norm = norms.get(&index).copied();
            if norm.is_some() || self.fields[index].norms.is_some() {
                let location = self.field_runs(number, "norms");
                let budget = self.budget.clone();
                let from = self.fields[index].backfill_from(self.fields[index].norms.is_some());
                let runs = self.fields[index]
                    .norms
                    .get_or_insert_with(|| SortedRuns::new(location, budget));
                for absent in from..document {
                    runs.push(NormRecord {
                        document: absent,
                        norm: 0,
                    })?;
                }
                runs.push(NormRecord {
                    document,
                    // A document that does not carry the field takes the
                    // byte `0`, which is what Lucene's own accumulation
                    // pads a missing document with.
                    norm: norm.unwrap_or(0),
                })?;
            }

            self.fields[index].emitted_documents = document + 1;
        }
        Ok(())
    }
}

/// The one doc value a document's fields of one name carry between them.
///
/// Lucene's own `DocValuesProcessor.addField` keeps **one** value per
/// document for a numeric, binary or sorted field and refuses a second —
/// `"appears more than once in this document"` — while a
/// `SortedSetDocValuesField` is a *set*, so every field of that name
/// contributes and the union is the document's value. Oak's facet build
/// pass writes one such field per facet value, so taking the first here
/// dropped every value of a multi-valued dimension but one.
pub(super) fn document_doc_value(name: &str, group: &[&Field]) -> Result<Option<DocValue>> {
    let mut carried = group.iter().filter_map(|field| field.doc_value.as_ref());
    let Some(first) = carried.next() else {
        return Ok(None);
    };
    let DocValue::SortedSet(entries) = first else {
        if carried.next().is_some() {
            return Err(Error::InvalidFormat {
                details: format!(
                    "the field {name} carries more than one {:?} doc value in one document,                      and only a sorted set holds more than one",
                    first.kind()
                ),
            });
        }
        return Ok(Some(first.clone()));
    };
    let mut union = entries.clone();
    for value in carried {
        let DocValue::SortedSet(entries) = value else {
            return Err(Error::InvalidFormat {
                details: format!(
                    "the field {name} carries both sorted-set and {:?} doc values in one                      document",
                    value.kind()
                ),
            });
        };
        union.extend(entries.iter().cloned());
    }
    Ok(Some(DocValue::SortedSet(union)))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::Write;

    use super::{LuceneIndexWriter, MAXIMUM_SEGMENT_FILES_OPEN};
    use crate::error::Result;
    use crate::external_sort::{
        MAXIMUM_FAN_IN, RunLocation, SortBudget, merge_passes, peak_open_run_files,
        reset_sort_accounting,
    };
    use crate::index::lucene::codec::postings::IndexOptions;
    use crate::index::lucene::codec::segment_info::SegmentDirectory;
    use crate::index::lucene::writer::{Document, Field, Token};

    /// A directory that keeps what it is given.
    #[derive(Default)]
    struct Collected {
        files: BTreeMap<String, Vec<u8>>,
    }

    impl SegmentDirectory for Collected {
        fn write_file(
            &mut self,
            name: &str,
            write: &mut dyn FnMut(&mut dyn Write) -> Result<()>,
        ) -> Result<()> {
            let mut bytes = Vec::new();
            write(&mut bytes)?;
            self.files.insert(name.to_owned(), bytes);
            Ok(())
        }
    }

    struct TestDirectory {
        path: std::path::PathBuf,
    }

    impl TestDirectory {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "froe-lucene-writer-{name}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create the run directory");
            Self { path }
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    /// One document holding one term of one documents-only field, which
    /// spills as one posting record and nothing else — no positions, no
    /// doc values, no norms — so the budget's arithmetic is the record's.
    fn one_term_document(term: &str) -> Document {
        let mut field = Field::indexed(
            "body",
            IndexOptions::Documents,
            vec![Token {
                bytes: term.as_bytes().to_vec(),
                position_increment: 1,
                start_offset: 0,
                end_offset: term.len() as i32,
                payload: None,
            }],
        );
        field.omit_norms = true;
        Document::new().with(field)
    }

    /// What one such record costs resident: the head, the sort key of
    /// `body` (four UTF-16 units) and a two-byte term.
    const RECORD_BYTES: usize = 20 + 8 + 2;

    #[test]
    fn the_shared_budget_spills_one_record_past_its_limit() {
        let directory = TestDirectory::new("budget");
        let budget = SortBudget::of_bytes(RECORD_BYTES * 4);
        let mut writer = LuceneIndexWriter::new(
            Collected::default(),
            RunLocation::new(&directory.path, "writer"),
            budget.clone(),
        );
        for index in 0..4 {
            writer
                .add_document(&one_term_document(&format!("a{index}")))
                .expect("add");
        }
        assert_eq!(
            budget.charged(),
            RECORD_BYTES * 4,
            "four records exactly meet the limit"
        );
        writer
            .add_document(&one_term_document("a4"))
            .expect("add the fifth");
        assert_eq!(
            budget.charged(),
            0,
            "the fifth passes it and the run spills, releasing what it held"
        );
    }

    #[test]
    fn the_open_run_files_stay_inside_the_sort_s_fan_in() {
        let directory = TestDirectory::new("open-files");
        reset_sort_accounting();
        // A budget of one record spills on every push, so the merge has as
        // many runs as there are documents.
        let budget = SortBudget::of_bytes(1);
        let mut writer = LuceneIndexWriter::new(
            Collected::default(),
            RunLocation::new(&directory.path, "writer"),
            budget,
        );
        let document_count = MAXIMUM_FAN_IN * 2 + 5;
        for index in 0..document_count {
            writer
                .add_document(&one_term_document(&format!("t{index:04}")))
                .expect("add");
        }
        writer.finish().expect("finish");

        assert!(
            peak_open_run_files() <= MAXIMUM_FAN_IN + 1,
            "the merge opens at most the fan-in plus the one it writes, and opened {}",
            peak_open_run_files()
        );
        // The segment's own files are the other half of the bound: at most
        // five at once, which is the postings step.
        assert_eq!(MAXIMUM_SEGMENT_FILES_OPEN, 5);
    }

    #[test]
    fn the_merge_takes_one_pass_for_a_corpus_just_over_the_fan_in() {
        let directory = TestDirectory::new("merge-passes");
        reset_sort_accounting();
        let budget = SortBudget::of_bytes(1);
        let mut writer = LuceneIndexWriter::new(
            Collected::default(),
            RunLocation::new(&directory.path, "writer"),
            budget,
        );
        for index in 0..MAXIMUM_FAN_IN + 5 {
            writer
                .add_document(&one_term_document(&format!("t{index:04}")))
                .expect("add");
        }
        writer.finish().expect("finish");
        assert_eq!(
            merge_passes(),
            1,
            "one pass reduces {} runs to two",
            MAXIMUM_FAN_IN + 5
        );
    }

    #[test]
    fn spill_decoders_reject_negative_lengths_and_overflow_without_panic() {
        use super::{ByteReader, PostingRecord, SpillRecord, ValueRecord};

        let mut reader = ByteReader::new(&[0u8; 4]);
        assert!(reader.take(1).is_ok());
        assert!(reader.take(usize::MAX).is_err());

        let mut negative_posting = Vec::new();
        negative_posting.extend_from_slice(&(-1i32).to_be_bytes());
        assert!(PostingRecord::decode(&negative_posting).is_err());

        let mut huge_positions = Vec::new();
        huge_positions.extend_from_slice(&0i32.to_be_bytes()); // field_order len
        huge_positions.extend_from_slice(&0i32.to_be_bytes()); // field
        huge_positions.extend_from_slice(&0i32.to_be_bytes()); // term len
        huge_positions.extend_from_slice(&0i32.to_be_bytes()); // document
        huge_positions.extend_from_slice(&1i32.to_be_bytes()); // frequency
        huge_positions.extend_from_slice(&i32::MAX.to_be_bytes()); // positions count
        assert!(PostingRecord::decode(&huge_positions).is_err());

        let mut negative_value = vec![1u8];
        negative_value.extend_from_slice(&(-1i32).to_be_bytes());
        assert!(ValueRecord::decode(&negative_value).is_err());
    }
}
