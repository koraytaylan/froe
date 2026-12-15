//! The block-tree terms dictionary walked whole, and `Lucene41` postings
//! decoded term by term (`lucene-4-7-codec.md` §6, §7).
//!
//! The walk needs no `.tip`: a field's root block is in its directory
//! entry, a sub-block's first floor block is its parent entry's pointer,
//! and a floor block's followers are written right after it, which is how
//! `SegmentTermsEnum.loadNextFloorBlock` finds them too.

use std::collections::HashSet;

use super::bytes::ByteInput;
use super::{ReadFieldInfo, SegmentFiles};
use crate::error::Result;
use crate::index::lucene::codec::for_util::{BLOCK_SIZE, ForUtilFormats};
use crate::index::lucene::codec::postings::IndexOptions;

/// Hard ceiling on postings or positions decoded in memory for a single term,
/// preventing 2-byte width-0 `ForUtil` blocks from amplifying a small
/// `.doc`/`.pos` payload into gigabytes.
const MAX_TERM_POSTINGS: i32 = 1 << 23;
const MAX_TOTAL_TERM_FREQUENCY: i64 = 1 << 23;

/// One occurrence of a term in a document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedPosition {
    /// The position.
    pub position: i32,
    /// The start offset, `-1` without offsets.
    pub start_offset: i32,
    /// The end offset, `-1` without offsets.
    pub end_offset: i32,
    /// The payload, when the field stores them and this one is not empty.
    pub payload: Option<Vec<u8>>,
}

/// One document's postings for one term.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedPosting {
    /// The document.
    pub document: i32,
    /// Its term frequency, `1` without frequencies.
    pub frequency: i32,
    /// Its positions, empty without them.
    pub positions: Vec<DecodedPosition>,
}

/// One term and every posting of it, deleted documents included.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedTerm {
    /// The term's bytes.
    pub term: Vec<u8>,
    /// Its postings, in document order.
    pub postings: Vec<DecodedPosting>,
}

/// What one term's dictionary entry says of its postings.
struct TermEntry {
    term: Vec<u8>,
    document_frequency: i32,
    total_term_frequency: i64,
    document_start: u64,
    position_start: u64,
    payload_start: u64,
    singleton: Option<i32>,
}

/// One field's directory entry.
struct FieldEntry {
    number: i32,
    root: u64,
    long_count: usize,
}

/// The shape a field's metadata and postings take.
#[derive(Clone, Copy)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "the field's flags, as Lucene41PostingsReader reads them"
)]
struct Shape {
    frequencies: bool,
    positions: bool,
    offsets: bool,
    payloads: bool,
    long_count: usize,
}

impl SegmentFiles {
    /// Every term of field `field` with its postings, in term order; empty
    /// for a field the segment indexed no term of.
    ///
    /// # Errors
    ///
    /// A malformed dictionary or postings file.
    pub fn terms(&self, fields: &[ReadFieldInfo], field: &str) -> Result<Vec<DecodedTerm>> {
        let Some(info) = fields.iter().find(|info| info.info.name == field) else {
            return Ok(Vec::new());
        };
        if !info.info.indexed {
            return Ok(Vec::new());
        }
        let entries = self.term_entries(fields, info)?;
        if entries.is_empty() {
            return Ok(Vec::new());
        }
        if self.document_count < 0 || self.document_count > super::MAX_DOCUMENT_COUNT {
            return Err(crate::error::Error::InvalidFormat {
                details: format!(
                    "segment {} has out-of-range document count {}",
                    self.name, self.document_count
                ),
            });
        }
        let shape = shape_of(info, 0);
        let documents = self.required("doc")?;
        let formats = read_formats(documents.0, documents.1)?;
        let mut document_input = ByteInput::new(documents.0, documents.1);
        let positions = self.file("pos");
        let payloads = self.file("pay");
        let mut position_input = positions.map(|(name, bytes)| ByteInput::new(name, bytes));
        let mut payload_input = payloads.map(|(name, bytes)| ByteInput::new(name, bytes));
        let mut terms = Vec::with_capacity(entries.len());
        for entry in entries {
            let postings = read_postings(
                &entry,
                shape,
                &formats,
                self.document_count,
                &mut document_input,
                position_input.as_mut(),
                payload_input.as_mut(),
            )?;
            terms.push(DecodedTerm {
                term: entry.term,
                postings,
            });
        }
        Ok(terms)
    }

    /// The names of the fields `.tim` holds terms for.
    ///
    /// # Errors
    ///
    /// A malformed dictionary.
    pub fn fields_with_terms(&self, fields: &[ReadFieldInfo]) -> Result<Vec<String>> {
        let Some((name, bytes)) = self.file("tim") else {
            return Ok(Vec::new());
        };
        let directory = read_directory(name, bytes, fields)?;
        Ok(directory
            .iter()
            .filter_map(|entry| {
                fields
                    .iter()
                    .find(|info| info.info.number == entry.number)
                    .map(|info| info.info.name.clone())
            })
            .collect())
    }

    /// The dictionary entries of one field, in term order.
    fn term_entries(
        &self,
        fields: &[ReadFieldInfo],
        info: &ReadFieldInfo,
    ) -> Result<Vec<TermEntry>> {
        let Some((name, bytes)) = self.file("tim") else {
            return Ok(Vec::new());
        };
        let directory = read_directory(name, bytes, fields)?;
        let Some(entry) = directory
            .iter()
            .find(|entry| entry.number == info.info.number)
        else {
            return Ok(Vec::new());
        };
        let shape = shape_of(info, entry.long_count);
        let mut input = ByteInput::new(name, bytes);
        let mut terms = Vec::new();
        let mut visited_blocks = HashSet::new();
        walk_block(
            &mut input,
            entry.root,
            &[],
            shape,
            &mut terms,
            0,
            &mut visited_blocks,
        )?;
        Ok(terms)
    }
}

fn shape_of(info: &ReadFieldInfo, long_count: usize) -> Shape {
    let options = info.info.options;
    Shape {
        frequencies: options != IndexOptions::Documents,
        positions: options.has_positions(),
        offsets: options.has_offsets(),
        payloads: info.payloads,
        long_count,
    }
}

/// `.tim`'s headers and its field directory.
fn read_directory(name: &str, bytes: &[u8], fields: &[ReadFieldInfo]) -> Result<Vec<FieldEntry>> {
    let mut input = ByteInput::new(name, bytes);
    input.header("BLOCK_TREE_TERMS_DICT", 2, 2)?;
    input.header("Lucene41PostingsWriterTerms", 0, 1)?;
    let _block_size = input.vint()?;
    let length = input.length();
    input.seek(length.saturating_sub(8))?;
    let directory =
        usize::try_from(input.long()?).map_err(|_| input.malformed("a negative directory"))?;
    input.seek(directory)?;
    let count = input.length_vint()?;
    let mut entries = Vec::with_capacity(count.min(4096));
    for _ in 0..count {
        let number = input.vint()?;
        let _term_count = input.vlong()?;
        let root_length = input.length_vint()?;
        let root_code = input.take(root_length)?;
        let info = fields
            .iter()
            .find(|info| info.info.number == number)
            .ok_or_else(|| {
                input.malformed(format!("the dictionary lists unknown field {number}"))
            })?;
        if info.info.options != IndexOptions::Documents {
            input.vlong()?;
        }
        input.vlong()?;
        input.vint()?;
        let long_count = input.length_vint()?;
        let root = ByteInput::new(name, root_code).vlong()?;
        entries.push(FieldEntry {
            number,
            root: (root as u64) >> 2,
            long_count,
        });
    }
    Ok(entries)
}

/// One block and its floor followers, depth first: a sub-block's terms
/// come where its entry stands.
fn walk_block(
    input: &mut ByteInput<'_>,
    block: u64,
    prefix: &[u8],
    shape: Shape,
    terms: &mut Vec<TermEntry>,
    depth: usize,
    visited_blocks: &mut HashSet<usize>,
) -> Result<()> {
    if depth > 1024 {
        return Err(input.malformed("the dictionary's blocks do not end"));
    }
    let mut at = usize::try_from(block).map_err(|_| input.malformed("a block past the file"))?;
    loop {
        if !visited_blocks.insert(at) {
            return Err(input.malformed("a block is visited more than once"));
        }
        input.seek(at)?;
        let code = input.vint()?;
        let entry_count = usize::try_from(code >> 1).unwrap_or(0);
        let last_in_floor = code & 1 == 1;
        let suffix_code = input.vint()?;
        let is_leaf = suffix_code & 1 == 1;
        let suffixes = input
            .take(usize::try_from(suffix_code >> 1).unwrap_or(0))?
            .to_vec();
        let statistics_length = input.length_vint()?;
        let statistics = input.take(statistics_length)?.to_vec();
        let metadata_length = input.length_vint()?;
        let metadata = input.take(metadata_length)?.to_vec();
        let block_end = input.position();
        let mut suffix_input = ByteInput::new("suffixes", &suffixes);
        let mut statistics_input = ByteInput::new("statistics", &statistics);
        let mut metadata_input = ByteInput::new("metadata", &metadata);
        let mut previous = TermState::default();
        let mut absolute = true;
        for _ in 0..entry_count {
            let code = suffix_input.vint()?;
            let (length, sub_block) = if is_leaf {
                (usize::try_from(code).unwrap_or(0), false)
            } else {
                (usize::try_from(code >> 1).unwrap_or(0), code & 1 == 1)
            };
            let suffix = suffix_input.take(length)?;
            let mut term = prefix.to_vec();
            term.extend_from_slice(suffix);
            if sub_block {
                let delta = u64::try_from(suffix_input.vlong()?)
                    .ok()
                    .filter(|&delta| delta > 0)
                    .ok_or_else(|| input.malformed("a non-positive sub-block delta"))?;
                let child = (at as u64)
                    .checked_sub(delta)
                    .ok_or_else(|| input.malformed("a sub-block before the file"))?;
                walk_block(input, child, &term, shape, terms, depth + 1, visited_blocks)?;
            } else {
                let state = decode_term(
                    &mut statistics_input,
                    &mut metadata_input,
                    shape,
                    &previous,
                    absolute,
                )?;
                absolute = false;
                terms.push(TermEntry {
                    term,
                    document_frequency: state.document_frequency,
                    total_term_frequency: state.total_term_frequency,
                    document_start: state.document_start,
                    position_start: state.position_start,
                    payload_start: state.payload_start,
                    singleton: state.singleton,
                });
                previous = state;
            }
        }
        if last_in_floor {
            return Ok(());
        }
        at = block_end;
    }
}

#[derive(Default, Clone)]
struct TermState {
    document_frequency: i32,
    total_term_frequency: i64,
    document_start: u64,
    position_start: u64,
    payload_start: u64,
    singleton: Option<i32>,
}

/// `Lucene41PostingsReader.decodeTerm` over the block's statistics and
/// metadata.
fn decode_term(
    statistics: &mut ByteInput<'_>,
    metadata: &mut ByteInput<'_>,
    shape: Shape,
    previous: &TermState,
    absolute: bool,
) -> Result<TermState> {
    let document_frequency = statistics.vint()?;
    let total_term_frequency = if shape.frequencies {
        statistics
            .vlong()?
            .checked_add(i64::from(document_frequency))
            .ok_or_else(|| statistics.malformed("total term frequency overflow"))?
    } else {
        -1
    };
    let mut longs = [0i64; 3];
    for slot in longs.iter_mut().take(shape.long_count) {
        *slot = metadata.vlong()?;
    }
    let base = if absolute {
        TermState::default()
    } else {
        previous.clone()
    };
    let document_start = base.document_start.wrapping_add(longs[0] as u64);
    let mut position_start = base.position_start;
    let mut payload_start = base.payload_start;
    if shape.positions {
        position_start = position_start.wrapping_add(longs[1] as u64);
        if shape.payloads || shape.offsets {
            payload_start = payload_start.wrapping_add(longs[2] as u64);
        }
    }
    let singleton = if document_frequency == 1 {
        Some(metadata.vint()?)
    } else {
        None
    };
    if shape.positions && total_term_frequency > BLOCK_SIZE as i64 {
        metadata.vlong()?;
    }
    if document_frequency > BLOCK_SIZE as i32 {
        metadata.vlong()?;
    }
    Ok(TermState {
        document_frequency,
        total_term_frequency,
        document_start,
        position_start,
        payload_start,
        singleton,
    })
}

#[cfg(test)]
thread_local! {
    /// The widths this thread decoded as `PACKED_SINGLE_BLOCK`, so a test
    /// can show its postings reach that format.
    pub(crate) static SINGLE_BLOCK_WIDTHS: std::cell::RefCell<std::collections::BTreeSet<u8>> =
        const { std::cell::RefCell::new(std::collections::BTreeSet::new()) };
}

/// `.doc`'s header and `ForUtil`'s table after it, which says per width
/// whether a block is `PACKED` or `PACKED_SINGLE_BLOCK` — in `.pos` and
/// `.pay` too, as `Lucene41PostingsReader` shares the one `ForUtil`.
fn read_formats(name: &str, bytes: &[u8]) -> Result<ForUtilFormats> {
    let mut input = ByteInput::new(name, bytes);
    input.header("Lucene41PostingsWriterDoc", 0, 1)?;
    let mut table = ByteInput::new(name, bytes);
    table.seek(input.position())?;
    ForUtilFormats::read(|| table.vint(), |details| input.malformed(details))
}

/// `ForUtil.readBlock`, in the format `formats` gives the block's width.
fn read_block(input: &mut ByteInput<'_>, formats: &ForUtilFormats) -> Result<Vec<i64>> {
    let width = input.byte()?;
    let length = formats
        .encoded_length(width)
        .map_err(|details| input.malformed(details))?;
    let mut values = [0i32; BLOCK_SIZE];
    match length {
        None => values.fill(input.vint()?),
        Some(length) => {
            #[cfg(test)]
            if formats.is_single_block(width) {
                SINGLE_BLOCK_WIDTHS.with(|widths| widths.borrow_mut().insert(width));
            }
            formats.decode(width, input.take(length)?, &mut values);
        }
    }
    Ok(values.into_iter().map(i64::from).collect())
}

fn validate_term_bounds(
    entry: &TermEntry,
    shape: Shape,
    document_count: i32,
    documents: &ByteInput<'_>,
) -> Result<usize> {
    let doc_bound = document_count.min(super::MAX_DOCUMENT_COUNT);
    if entry.document_frequency < 1 || entry.document_frequency > doc_bound {
        return Err(documents.malformed(format!(
            "document frequency {} is outside 1..={doc_bound}",
            entry.document_frequency
        )));
    }
    if entry.document_frequency > MAX_TERM_POSTINGS {
        return Err(documents.malformed(format!(
            "document frequency {} exceeds limit of {MAX_TERM_POSTINGS}",
            entry.document_frequency
        )));
    }
    if shape.frequencies
        && (entry.total_term_frequency < i64::from(entry.document_frequency)
            || entry.total_term_frequency > MAX_TOTAL_TERM_FREQUENCY)
    {
        return Err(documents.malformed(format!(
            "total term frequency {} is outside {}..={MAX_TOTAL_TERM_FREQUENCY}",
            entry.total_term_frequency, entry.document_frequency
        )));
    }
    usize::try_from(entry.document_frequency)
        .map_err(|_| documents.malformed("negative document frequency"))
}

/// One term's documents, frequencies and positions.
fn read_postings(
    entry: &TermEntry,
    shape: Shape,
    formats: &ForUtilFormats,
    document_count: i32,
    documents: &mut ByteInput<'_>,
    positions: Option<&mut ByteInput<'_>>,
    payloads: Option<&mut ByteInput<'_>>,
) -> Result<Vec<DecodedPosting>> {
    let total = validate_term_bounds(entry, shape, document_count, documents)?;
    let mut postings: Vec<DecodedPosting> = Vec::with_capacity(total.min(1 << 20));
    if let Some(document) = entry.singleton {
        let frequency = if shape.frequencies {
            i32::try_from(entry.total_term_frequency)
                .map_err(|_| documents.malformed("singleton frequency overflow"))?
        } else {
            1
        };
        postings.push(DecodedPosting {
            document,
            frequency,
            positions: Vec::new(),
        });
    } else {
        let start = usize::try_from(entry.document_start)
            .map_err(|_| documents.malformed("document start past the file"))?;
        documents.seek(start)?;
        let min_block_bytes = if shape.frequencies { 4 } else { 2 };
        let min_bytes = (total / BLOCK_SIZE) * min_block_bytes + (total % BLOCK_SIZE);
        if documents.length() - start < min_bytes {
            return Err(documents.malformed("postings past end of .doc"));
        }
        let mut last = 0i64;
        while total - postings.len() >= BLOCK_SIZE {
            let deltas = read_block(documents, formats)?;
            let frequencies = if shape.frequencies {
                read_block(documents, formats)?
            } else {
                vec![1; BLOCK_SIZE]
            };
            for (delta, frequency) in deltas.into_iter().zip(frequencies) {
                last += delta;
                postings.push(DecodedPosting {
                    document: last as i32,
                    frequency: frequency as i32,
                    positions: Vec::new(),
                });
            }
        }
        while postings.len() < total {
            let code = documents.vint()?;
            let (delta, frequency) = if shape.frequencies {
                let frequency = if code & 1 == 1 { 1 } else { documents.vint()? };
                ((code as u32 >> 1) as i32, frequency)
            } else {
                (code, 1)
            };
            last += i64::from(delta);
            postings.push(DecodedPosting {
                document: last as i32,
                frequency,
                positions: Vec::new(),
            });
        }
    }
    if shape.positions {
        let positions = positions.ok_or_else(|| documents.malformed("positions without .pos"))?;
        read_positions(entry, shape, formats, &mut postings, positions, payloads)?;
    }
    Ok(postings)
}

struct PositionSink<'a> {
    postings: &'a mut [DecodedPosting],
    posting_index: usize,
    remaining: i32,
    position: i64,
    start: i64,
    offsets: bool,
}

impl<'a> PositionSink<'a> {
    const fn new(postings: &'a mut [DecodedPosting], offsets: bool) -> Self {
        Self {
            postings,
            posting_index: 0,
            remaining: 0,
            position: 0,
            start: 0,
            offsets,
        }
    }

    fn push(
        &mut self,
        delta: i64,
        payload: Option<Vec<u8>>,
        start_delta: i64,
        length: i64,
        positions: &ByteInput<'_>,
    ) -> Result<()> {
        while self.remaining == 0 {
            let posting = self
                .postings
                .get_mut(self.posting_index)
                .ok_or_else(|| positions.malformed("fewer positions than frequencies"))?;
            self.posting_index += 1;
            self.remaining = posting.frequency;
            self.position = 0;
            self.start = 0;
            let reserve = usize::try_from(posting.frequency).unwrap_or(0).min(1 << 16);
            posting.positions.reserve(reserve);
        }
        self.position += delta;
        let (start_offset, end_offset) = if self.offsets {
            self.start += start_delta;
            (self.start as i32, (self.start + length) as i32)
        } else {
            (-1, -1)
        };
        self.postings[self.posting_index - 1]
            .positions
            .push(DecodedPosition {
                position: self.position as i32,
                start_offset,
                end_offset,
                payload,
            });
        self.remaining -= 1;
        Ok(())
    }
}

struct BlockExtras {
    payloads: Vec<Option<Vec<u8>>>,
    starts: Vec<i64>,
    lengths: Vec<i64>,
}

fn read_block_payload_and_offsets(
    shape: Shape,
    formats: &ForUtilFormats,
    payloads: Option<&mut ByteInput<'_>>,
) -> Result<BlockExtras> {
    let mut block_payloads = vec![None; BLOCK_SIZE];
    let mut starts = vec![0i64; BLOCK_SIZE];
    let mut lengths = vec![0i64; BLOCK_SIZE];
    if let Some(payloads) = payloads {
        if shape.payloads {
            let payload_lengths = read_block(payloads, formats)?;
            let byte_count = payloads.length_vint()?;
            let bytes = payloads.take(byte_count)?;
            let mut upto = 0usize;
            for (slot, length) in block_payloads.iter_mut().zip(payload_lengths) {
                let length = usize::try_from(length).unwrap_or(0);
                if length > 0 {
                    let end = upto
                        .checked_add(length)
                        .ok_or_else(|| payloads.malformed("a payload past its block"))?;
                    let payload = bytes
                        .get(upto..end)
                        .ok_or_else(|| payloads.malformed("a payload past its block"))?;
                    *slot = Some(payload.to_vec());
                    upto = end;
                }
            }
        }
        if shape.offsets {
            starts = read_block(payloads, formats)?;
            lengths = read_block(payloads, formats)?;
        }
    }
    Ok(BlockExtras {
        payloads: block_payloads,
        starts,
        lengths,
    })
}

/// The term's positions across its documents: whole blocks of 128 with
/// their payloads and offsets in `.pay`, then the `VInt` tail in `.pos`.
fn read_positions(
    entry: &TermEntry,
    shape: Shape,
    formats: &ForUtilFormats,
    postings: &mut [DecodedPosting],
    positions: &mut ByteInput<'_>,
    mut payloads: Option<&mut ByteInput<'_>>,
) -> Result<()> {
    if entry.total_term_frequency < i64::from(entry.document_frequency)
        || entry.total_term_frequency > MAX_TOTAL_TERM_FREQUENCY
    {
        return Err(positions.malformed(format!(
            "total term frequency {} is outside {}..={MAX_TOTAL_TERM_FREQUENCY}",
            entry.total_term_frequency, entry.document_frequency
        )));
    }
    let mut frequency_sum = 0i64;
    for posting in postings.iter() {
        if posting.frequency < 1 {
            return Err(positions.malformed("non-positive posting frequency"));
        }
        frequency_sum = frequency_sum
            .checked_add(i64::from(posting.frequency))
            .ok_or_else(|| positions.malformed("posting frequency sum overflow"))?;
    }
    if frequency_sum != entry.total_term_frequency {
        return Err(positions.malformed("fewer positions than frequencies"));
    }
    let total = usize::try_from(entry.total_term_frequency)
        .map_err(|_| positions.malformed("negative total term frequency"))?;
    let start = usize::try_from(entry.position_start)
        .map_err(|_| positions.malformed("position start past the file"))?;
    positions.seek(start)?;
    let min_bytes = (total / BLOCK_SIZE) * 2 + (total % BLOCK_SIZE);
    if positions.length() - start < min_bytes {
        return Err(positions.malformed("positions past end of .pos"));
    }
    if shape.payloads || shape.offsets {
        let payloads = payloads
            .as_deref_mut()
            .ok_or_else(|| positions.malformed("payloads or offsets without .pay"))?;
        payloads.seek(usize::try_from(entry.payload_start).unwrap_or(usize::MAX))?;
    }
    let mut sink = PositionSink::new(postings, shape.offsets);
    let mut decoded = 0usize;
    while total - decoded >= BLOCK_SIZE {
        let deltas = read_block(positions, formats)?;
        let mut extras = read_block_payload_and_offsets(shape, formats, payloads.as_deref_mut())?;
        for (at, &delta) in deltas.iter().enumerate().take(BLOCK_SIZE) {
            sink.push(
                delta,
                extras.payloads[at].take(),
                extras.starts[at],
                extras.lengths[at],
                positions,
            )?;
        }
        decoded += BLOCK_SIZE;
    }
    let mut payload_length = 0usize;
    let mut offset_length = 0i64;
    while decoded < total {
        let code = positions.vint()?;
        let mut payload = None;
        let delta = if shape.payloads {
            if code & 1 == 1 {
                payload_length = positions.length_vint()?;
            }
            if payload_length > 0 {
                payload = Some(positions.take(payload_length)?.to_vec());
            }
            i64::from((code as u32) >> 1)
        } else {
            i64::from(code)
        };
        let (start_delta, length) = if shape.offsets {
            let code = positions.vint()?;
            if code & 1 == 1 {
                offset_length = i64::from(positions.vint()?);
            }
            (i64::from((code as u32) >> 1), offset_length)
        } else {
            (0, 0)
        };
        sink.push(delta, payload, start_delta, length, positions)?;
        decoded += 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashSet};

    use super::{ByteInput, Shape, TermState, decode_term, walk_block};
    use crate::index::lucene::codec::data_output::CodecOutput;
    use crate::index::lucene::codec::field_infos::FieldInfo;
    use crate::index::lucene::codec::postings::IndexOptions;
    use crate::index::lucene::segment_reader::{ReadFieldInfo, SegmentFiles};

    /// Crafts a valid-looking Lucene 4.7 `.tim` file whose block tree is a
    /// depth-64 binary DAG (each internal block has two sub-block entries
    /// pointing to the same child block), which causes `2^64` paths unless
    /// revisited blocks are rejected.
    fn crafted_depth_64_tim_dag() -> Vec<u8> {
        let mut out = CodecOutput::new(Vec::new());
        out.write_header("BLOCK_TREE_TERMS_DICT", 2)
            .expect("tim header");
        out.write_header("Lucene41PostingsWriterTerms", 1)
            .expect("postings header");
        out.write_vint(128).expect("block_size");

        // Leaf block at level 0: 1 term "z", DOCS_ONLY, doc_freq = 1, singleton = 0.
        let mut prev_pos = out.position();
        out.write_vint((1 << 1) | 1).expect("leaf code");
        let mut leaf_suffixes = CodecOutput::new(Vec::new());
        leaf_suffixes.write_vint(1).expect("suffix len");
        leaf_suffixes.write_bytes(b"z").expect("suffix");
        let leaf_suffix_bytes = leaf_suffixes.into_inner();
        out.write_vint(((leaf_suffix_bytes.len() as i32) << 1) | 1)
            .expect("leaf suffix_code");
        out.write_bytes(&leaf_suffix_bytes).expect("leaf suffixes");
        let mut leaf_stats = CodecOutput::new(Vec::new());
        leaf_stats.write_vint(1).expect("doc_freq");
        let leaf_stats_bytes = leaf_stats.into_inner();
        out.write_vint(leaf_stats_bytes.len() as i32)
            .expect("stats len");
        out.write_bytes(&leaf_stats_bytes).expect("stats");
        let mut leaf_meta = CodecOutput::new(Vec::new());
        leaf_meta.write_vlong(0).expect("doc_start");
        leaf_meta.write_vint(0).expect("singleton");
        let leaf_meta_bytes = leaf_meta.into_inner();
        out.write_vint(leaf_meta_bytes.len() as i32)
            .expect("meta len");
        out.write_bytes(&leaf_meta_bytes).expect("meta");

        // 64 internal blocks forming a depth-64 DAG.
        for _ in 0..64 {
            let at = out.position();
            let delta = (at - prev_pos) as i64;
            let mut suffixes = CodecOutput::new(Vec::new());
            for prefix in [b"a", b"b"] {
                suffixes.write_vint((1 << 1) | 1).expect("sub-block entry");
                suffixes.write_bytes(prefix).expect("sub-block suffix");
                suffixes.write_vlong(delta).expect("sub-block delta");
            }
            let suffix_bytes = suffixes.into_inner();
            out.write_vint((2 << 1) | 1).expect("node code");
            out.write_vint((suffix_bytes.len() as i32) << 1)
                .expect("node suffix_code");
            out.write_bytes(&suffix_bytes).expect("node suffixes");
            out.write_vint(0).expect("node stats len");
            out.write_vint(0).expect("node meta len");
            prev_pos = at;
        }

        // Field directory (1 DOCS_ONLY field #0).
        let dir_pos = out.position() as i64;
        out.write_vint(1).expect("num_fields");
        out.write_vint(0).expect("field_number");
        out.write_vlong(1).expect("num_terms");
        let mut root_code = CodecOutput::new(Vec::new());
        root_code
            .write_vlong((prev_pos as i64) << 2)
            .expect("root_code");
        let root_code_bytes = root_code.into_inner();
        out.write_vint(root_code_bytes.len() as i32)
            .expect("root_code_len");
        out.write_bytes(&root_code_bytes).expect("root_code_bytes");
        out.write_vlong(1).expect("sum_doc_freq");
        out.write_vint(1).expect("doc_count");
        out.write_vint(1).expect("long_count");
        out.write_long(dir_pos).expect("trailer");
        out.into_inner()
    }

    #[test]
    fn walk_block_rejects_zero_sub_block_delta_without_stack_overflow() {
        let mut block = CodecOutput::new(Vec::new());
        // code = (1 << 1) | 1 => entry_count = 1, last_in_floor = true
        block.write_vint((1 << 1) | 1).expect("code");
        // suffix_code = (suffix_len << 1) | 0 => is_leaf = false
        let mut suffixes = CodecOutput::new(Vec::new());
        // entry 0: sub_block = true (code = (1 << 1) | 1), suffix = b"a", delta = 0
        suffixes.write_vint((1 << 1) | 1).expect("entry code");
        suffixes.write_bytes(b"a").expect("suffix");
        suffixes.write_vlong(0).expect("delta = 0");
        let suffix_bytes = suffixes.into_inner();
        block
            .write_vint((suffix_bytes.len() as i32) << 1)
            .expect("suffix_code");
        block.write_bytes(&suffix_bytes).expect("suffixes");
        block.write_vint(0).expect("statistics length");
        block.write_vint(0).expect("metadata length");
        let bytes = block.into_inner();

        let mut input = ByteInput::new("_0.tim", &bytes);
        let shape = Shape {
            long_count: 1,
            frequencies: false,
            positions: false,
            offsets: false,
            payloads: false,
        };
        let mut terms = Vec::new();
        let mut visited = HashSet::new();
        assert!(walk_block(&mut input, 0, &[], shape, &mut terms, 0, &mut visited).is_err());
    }

    #[test]
    fn segment_files_terms_rejects_depth_64_tim_dag() {
        let tim_bytes = crafted_depth_64_tim_dag();
        let segment = SegmentFiles {
            name: "_0".to_owned(),
            codec_name: "Lucene46".to_owned(),
            document_count: 1,
            files: BTreeMap::from([("_Lucene41_0.tim".to_owned(), tim_bytes)]),
            live: None,
        };
        let fields = [ReadFieldInfo {
            info: FieldInfo {
                name: "f".to_owned(),
                number: 0,
                indexed: true,
                options: IndexOptions::Documents,
                omits_norms: true,
                store_payloads: false,
                doc_values: None,
                norms: None,
                doc_values_generation: -1,
                attributes: Vec::new(),
            },
            payloads: false,
            term_vectors: false,
        }];
        let err = segment
            .terms(&fields, "f")
            .expect_err("depth-64 .tim DAG must be rejected immediately");
        assert!(
            format!("{err}").contains("visited more than once"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn decode_term_rejects_total_term_frequency_overflow() {
        let mut stats = CodecOutput::new(Vec::new());
        stats.write_vint(1).expect("document_frequency");
        stats
            .write_vlong(i64::MAX)
            .expect("total_term_frequency delta");
        let stats_bytes = stats.into_inner();
        let mut stats_input = ByteInput::new("statistics", &stats_bytes);
        let mut meta_input = ByteInput::new("metadata", &[0, 0]);
        let shape = Shape {
            long_count: 1,
            frequencies: true,
            positions: false,
            offsets: false,
            payloads: false,
        };
        assert!(
            decode_term(
                &mut stats_input,
                &mut meta_input,
                shape,
                &TermState::default(),
                true
            )
            .is_err()
        );
    }
}
