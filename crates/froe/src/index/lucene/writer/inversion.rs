//! One document through Lucene 4.7.2's `DocFieldProcessor.processDocument`
//! and `DocInverterPerField.processFields`.
//!
//! The walk is in two passes, as Lucene's is. The first goes over the
//! fields in document order: field numbers are assigned, options
//! reconciled and doc values taken (`TwoStoredFieldsConsumers.addField`).
//! The second inverts the field groups **sorted by name**
//! (`fieldsComp`, `String.compareTo`), each value's tokens checked as
//! `DocInverterPerField` checks them.
//!
//! An exception in the second pass — an `IllegalArgumentException` of
//! those checks, or what a token stream throws — stops the document where
//! it is. `DocumentsWriterPerThread.updateDocument` then marks the
//! document's number deleted and rethrows, so the segment keeps a deleted
//! document holding exactly what was reached: the postings of every token
//! inverted before the exception (the failing field's included), the norms
//! of the fields finished before it (`NormsConsumerPerField.finish`), the
//! doc values of every field, and an empty stored-fields record, since
//! `StoredFieldsProcessor` writes a document's buffered fields only from
//! `finishDocument`. All of it was checked against the segments Oak
//! 1.90.0's `IndexWriter` writes (`lucene_writer_gap_tests.rs`).

use std::collections::BTreeMap;

use crate::error::{Error, Result};
use crate::index::lucene::codec::field_infos::DocValuesType;
use crate::index::lucene::codec::norms::norm_byte;
use crate::index::lucene::codec::postings::IndexOptions;
use crate::index::lucene::codec::segment_info::SegmentDirectory;
use crate::index::lucene::writer::codec::ReadOnlyFailure;
use crate::index::lucene::writer::inverted::{
    LuceneIndexWriter, OFFSET_GAP, POSITION_INCREMENT_GAP, PostingPosition, PostingRecord,
    document_doc_value, field_order_key, is_doc_values_type_change, java_string_order,
};
use crate::index::lucene::writer::{
    DocValue, Document, Field, Inversion, InversionFailure, MAXIMUM_TERM_LENGTH, borrow_stored,
};

/// `FieldInfo.DocValuesType`'s name, as Lucene's message prints it.
const fn doc_values_type_name(kind: DocValuesType) -> &'static str {
    match kind {
        DocValuesType::Numeric => "NUMERIC",
        DocValuesType::Binary => "BINARY",
        DocValuesType::Sorted => "SORTED",
        DocValuesType::SortedSet => "SORTED_SET",
    }
}

/// What one field group's inversion came to: its norm, or the exception
/// that stopped the document inside it.
type GroupOutcome = std::result::Result<Option<u8>, InversionFailure>;

impl<Directory: SegmentDirectory> LuceneIndexWriter<Directory> {
    /// Adds one document.
    ///
    /// Stored fields go out with the document; everything else is inverted
    /// into the spilling runs. A document Lucene's writer throws on after
    /// numbering it is **kept, deleted** ([`Inversion::Deleted`]): one whose
    /// field gets a second doc-value type (`FieldInfos.FieldNumbers.addOrGet`'s
    /// `IllegalArgumentException`, before anything is inverted), and one
    /// whose inversion throws — `DocInverterPerField`'s checks (a negative
    /// position increment, a first increment of zero, a position overflow,
    /// offsets going backwards or negative on a field indexing them) or
    /// what a field's token stream threw ([`Field::failure`]).
    /// [`LuceneIndexWriter::dropped_documents`] counts them.
    ///
    /// # Errors
    ///
    /// Under `Lucene41`'s read-only codec the first document fails, as
    /// Lucene's own `StoredFieldsProcessor` does when it opens the
    /// stored-fields writer that codec refuses
    /// ([`crate::Error::LuceneCodecCannotWrite`]); and what the spills
    /// raise.
    pub fn add_document(&mut self, document: &Document) -> Result<Inversion> {
        self.codec.fail_if(ReadOnlyFailure::AtFirstDocument)?;
        let this_document = self.document_count;
        // Field numbers are assigned in **document order**, as Lucene's own
        // field infos assign them, and every field of a group reconciles —
        // not only the first, since it is a later value of a name that can
        // omit norms or narrow the options.
        for (at, field) in document.fields.iter().enumerate() {
            if let Err(error) = self.field_state(field) {
                if is_doc_values_type_change(&error) {
                    let failure = self.doc_values_type_change(field);
                    self.drop_document(&document.fields[..at])?;
                    return Ok(Inversion::Deleted(failure));
                }
                return Err(error);
            }
            // `DocFieldProcessor`'s first pass: the field's writers, then
            // its doc value, in document order.
            if let Some(ram) = self.ram.as_mut() {
                ram.field(&field.name, field.indexed.then_some(field.options));
                if let Some(value) = &field.doc_value {
                    ram.doc_value(&field.name, this_document, value);
                }
            }
            // `DocValuesProcessor.addField`, right after `addOrUpdate`: the
            // field's writer enters the map the first time a value comes.
            if field.doc_value.is_some() {
                self.doc_value_writers.insert(field.name.clone());
            }
        }

        let mut groups: BTreeMap<&str, Vec<&Field>> = BTreeMap::new();
        for field in &document.fields {
            groups.entry(&field.name).or_default().push(field);
        }
        let mut order: Vec<&str> = groups.keys().copied().collect();
        order.sort_by(|left, right| java_string_order(left, right));

        let mut values: BTreeMap<usize, DocValue> = BTreeMap::new();
        for name in &order {
            if let Some(value) = document_doc_value(name, &groups[name])? {
                values.insert(self.index_of(name)?, value);
            }
        }
        let mut norms: BTreeMap<usize, u8> = BTreeMap::new();
        let mut failure = None;
        for name in &order {
            let index = self.index_of(name)?;
            match self.invert_group(index, &groups[name], this_document)? {
                Ok(norm) => {
                    if let Some(norm) = norm {
                        norms.insert(index, norm);
                    }
                }
                Err(thrown) => {
                    failure = Some(thrown);
                    break;
                }
            }
        }

        match &failure {
            None => self.write_stored_fields(document)?,
            // The buffered fields are dropped, and the gap becomes the
            // empty record `StoredFieldsProcessor.fill` writes.
            Some(_) => self.write_stored_fields(&Document::new())?,
        }
        // Every field the segment has seen owes this document an entry in
        // its dense streams, whether or not the document carried it.
        self.flush_document_streams(this_document, &norms, &values)?;
        if failure.is_some() {
            self.deleted.push(this_document);
        }
        self.document_count = this_document
            .checked_add(1)
            .ok_or_else(|| Error::InvalidFormat {
                details: "a segment holds fewer documents than an int can count".to_owned(),
            })?;
        Ok(failure.map_or(Inversion::Indexed, Inversion::Deleted))
    }

    /// The `IllegalArgumentException` a doc-value type change throws.
    fn doc_values_type_change(&self, field: &Field) -> InversionFailure {
        let existing = self
            .index_of(&field.name)
            .ok()
            .and_then(|index| self.fields[index].doc_values);
        let incoming = field.doc_value.as_ref().map(DocValue::kind);
        let name = |kind: Option<DocValuesType>| kind.map_or("null", doc_values_type_name);
        InversionFailure::illegal_argument(
            &field.name,
            format!(
                "cannot change DocValues type from {} to {} for field \"{}\"",
                name(existing),
                name(incoming),
                field.name
            ),
        )
    }

    /// Opens `.fdt` and `.fdx` on the first document, so a writer that
    /// receives none leaves no segment file behind, and writes this
    /// document's stored fields.
    pub(super) fn write_stored_fields(&mut self, document: &Document) -> Result<()> {
        if self.stored.is_none() {
            let data = self.temporary("fdt")?;
            let index = self.temporary("fdx")?;
            self.stored = Some(
                crate::index::lucene::writer::codec::AnyStoredFieldsWriter::new(
                    self.codec, data, index,
                )?,
            );
        }
        let stored: Vec<&Field> = document
            .fields
            .iter()
            .filter(|field| field.stored.is_some())
            .collect();
        // The count is written before the fields and cannot be revised, so
        // it is counted first.
        let numbers: Vec<i32> = stored
            .iter()
            .map(|field| self.number_of(&field.name))
            .collect::<Result<_>>()?;
        let writer = self.stored.as_mut().expect("opened above");
        writer.start_document(stored.len())?;
        for (field, number) in stored.iter().zip(numbers) {
            let value = field.stored.as_ref().expect("filtered above");
            writer.write_field(number, borrow_stored(value))?;
        }
        writer.finish_document()
    }

    /// `DocInverterPerField.processFields`, for one field name's values:
    /// the field's norm, or the exception that stopped the document, with
    /// the postings of the tokens inverted before it pushed either way.
    fn invert_group(
        &mut self,
        index: usize,
        group: &[&Field],
        document: i32,
    ) -> Result<GroupOutcome> {
        if !self.fields[index].indexed {
            return Ok(Ok(None));
        }
        let mut inverter = GroupInverter {
            occurrences: self.ram.is_some().then(Vec::new),
            ..GroupInverter::default()
        };
        let options = self.fields[index].options;
        let mut outcome = Ok(());
        for (value_index, field) in group.iter().enumerate() {
            if field.omit_norms && (field.boost - 1.0).abs() > f32::EPSILON {
                return Err(Error::InvalidFormat {
                    details: format!(
                        "the field {} omits norms, so its boost of {} would be discarded \
                         rather than applied; Lucene refuses the document instead",
                        field.name, field.boost
                    ),
                });
            }
            if value_index > 0 {
                inverter.position = inverter.position.wrapping_add(POSITION_INCREMENT_GAP);
            }
            outcome = inverter.invert_value(field, options);
            if outcome.is_err() {
                break;
            }
            inverter.boost *= field.boost;
        }

        if let (Some(ram), Some(occurrences)) = (self.ram.as_mut(), &inverter.occurrences) {
            ram.invert(&self.fields[index].name, document, occurrences);
        }
        let state = &mut self.fields[index];
        self.statistics.skipped_over_long_terms += inverter.skipped;
        if inverter.payloads_seen {
            state.payloads_seen = true;
        }
        if !inverter.terms.is_empty() {
            state.visited_documents += 1;
        }
        let field_number = state.number;
        let field_order = field_order_key(&state.name);
        for (term, (frequency, positions)) in std::mem::take(&mut inverter.terms) {
            self.postings.push(PostingRecord {
                field_order: field_order.clone(),
                field: field_number,
                term,
                document,
                frequency,
                positions,
            })?;
        }
        if let Err(failure) = outcome {
            return Ok(Err(failure));
        }

        // `FreqProxTermsWriterPerField.finish`: a payload seen in any
        // document so far makes the field store them, once a document
        // finishes it.
        let state = &mut self.fields[index];
        if state.payloads_seen && state.options.has_positions() {
            state.store_payloads = true;
        }
        // A document that carries the field takes a norm even when it
        // yielded no token: `1.0 / sqrt(0)` is infinite, which quantizes to
        // `0xff`.
        let length = inverter.length.wrapping_sub(inverter.overlaps) as u32;
        let norm = (!state.omit_norms).then(|| norm_byte(inverter.boost, length));
        if let (Some(ram), Some(norm)) = (self.ram.as_mut(), norm) {
            ram.norm(&self.fields[index].name, document, norm);
        }
        Ok(Ok(norm))
    }
}

/// `FieldInvertState` and the terms one field group buffers.
struct GroupInverter {
    position: i32,
    offset: i32,
    length: i32,
    overlaps: i32,
    boost: f32,
    skipped: u64,
    payloads_seen: bool,
    terms: BTreeMap<Vec<u8>, (i32, Vec<PostingPosition>)>,
    /// Each token `TermsHashPerField.add` takes, in order, when the
    /// writer counts its RAM.
    occurrences: Option<Vec<super::ram::Occurrence>>,
}

impl Default for GroupInverter {
    fn default() -> Self {
        Self {
            position: 0,
            offset: 0,
            length: 0,
            overlaps: 0,
            boost: 1.0,
            skipped: 0,
            payloads_seen: false,
            terms: BTreeMap::new(),
            occurrences: None,
        }
    }
}

impl GroupInverter {
    /// One value's tokens, checked and added as `processFields` does, then
    /// its end state — or the exception that stops the document.
    fn invert_value(
        &mut self,
        field: &Field,
        options: IndexOptions,
    ) -> std::result::Result<(), InversionFailure> {
        let name = &field.name;
        // Offsets are checked only on a value whose own field type indexes
        // them, and `lastStartOffset` is the value's own.
        let check_offsets = field.options.has_offsets();
        let mut last_start_offset = 0i32;
        for token in &field.tokens {
            let increment = token.position_increment;
            if increment < 0 {
                return Err(InversionFailure::illegal_argument(
                    name,
                    format!("position increment must be >=0 (got {increment}) for field '{name}'"),
                ));
            }
            if self.position == 0 && increment == 0 {
                return Err(InversionFailure::illegal_argument(
                    name,
                    format!("first position increment must be > 0 (got 0) for field '{name}'"),
                ));
            }
            let mut position = self.position.wrapping_add(increment);
            if position > 0 {
                // This mirrors the increment below, so the first token of a
                // field lands at position zero.
                position -= 1;
            } else if position < 0 {
                return Err(InversionFailure::illegal_argument(
                    name,
                    format!("position overflow for field '{name}'"),
                ));
            }
            self.position = position;
            if increment == 0 {
                self.overlaps += 1;
            }
            let start = self.offset.wrapping_add(token.start_offset);
            let end = self.offset.wrapping_add(token.end_offset);
            if check_offsets {
                if start < 0 || end < start {
                    return Err(InversionFailure::illegal_argument(
                        name,
                        format!(
                            "startOffset must be non-negative, and endOffset must be >= \
                             startOffset, startOffset={start},endOffset={end} for field '{name}'"
                        ),
                    ));
                }
                if start < last_start_offset {
                    return Err(InversionFailure::illegal_argument(
                        name,
                        format!(
                            "offsets must not go backwards startOffset={start} is < \
                             lastStartOffset={last_start_offset} for field '{name}'"
                        ),
                    ));
                }
                last_start_offset = start;
            }
            // The over-long term is dropped and its document kept, and the
            // position it occupied still counts toward the norm.
            if token.bytes.len() <= MAXIMUM_TERM_LENGTH {
                if let Some(occurrences) = self.occurrences.as_mut() {
                    occurrences.push(super::ram::Occurrence {
                        term: token.bytes.clone(),
                        position,
                        start,
                        end,
                        payload: token.payload.as_ref().map_or(0, Vec::len),
                    });
                }
                let entry = self
                    .terms
                    .entry(token.bytes.clone())
                    .or_insert((0, Vec::new()));
                entry.0 += 1;
                if options.has_positions() {
                    let payload = token.payload.as_ref().filter(|payload| !payload.is_empty());
                    self.payloads_seen |= payload.is_some();
                    entry.1.push(PostingPosition {
                        position,
                        start_offset: start,
                        end_offset: end,
                        payload: payload.cloned(),
                    });
                }
            } else {
                self.skipped += 1;
            }
            self.length = self.length.wrapping_add(1);
            self.position = self.position.wrapping_add(1);
        }
        if let Some(error) = &field.failure {
            return Err(InversionFailure {
                field: name.clone(),
                error: error.clone(),
            });
        }
        self.position = self.position.wrapping_add(field.final_position_increment);
        self.offset = self
            .offset
            .wrapping_add(field.final_offset)
            .wrapping_add(OFFSET_GAP);
        Ok(())
    }
}

/// The exception `DocInverterPerField` would throw inverting `document`, in
/// the order the writer inverts its fields, without a writer: what Oak's
/// `addOrUpdate` meets, so a caller counting the documents it reports can
/// leave out one it catches. A doc-value type change, which depends on the
/// segment's earlier documents, is not judged here.
#[must_use]
pub fn first_inversion_failure(document: &Document) -> Option<InversionFailure> {
    let mut groups: BTreeMap<&str, Vec<&Field>> = BTreeMap::new();
    for field in &document.fields {
        groups.entry(&field.name).or_default().push(field);
    }
    let mut order: Vec<&str> = groups.keys().copied().collect();
    order.sort_by(|left, right| java_string_order(left, right));
    for name in order {
        let group = &groups[name];
        if !group.iter().any(|field| field.indexed) {
            continue;
        }
        let options = group
            .iter()
            .map(|field| field.options)
            .min()
            .unwrap_or(IndexOptions::Documents);
        let mut inverter = GroupInverter::default();
        for (value_index, field) in group.iter().enumerate() {
            if value_index > 0 {
                inverter.position = inverter.position.wrapping_add(POSITION_INCREMENT_GAP);
            }
            if let Err(failure) = inverter.invert_value(field, options) {
                return Some(failure);
            }
        }
    }
    None
}
