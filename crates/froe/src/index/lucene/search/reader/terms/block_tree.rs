//! `BlockTreeTermsReader` without its `.tip` index: the `.tim` headers and
//! field directory (`lucene-4-7-codec.md` §7.1, §7.4), blocks decoded with
//! their term metadata (§7.9, §6.4), and [`BlockTreeTermsEnum`] — ordered
//! `next`, `seekCeil` and `seekExact` across floor blocks and sub-blocks.
//!
//! A block's entries are terms and sub-blocks, in unsigned byte order of
//! their bytes; a sub-block holds every term starting with its bytes. The
//! enum keeps a stack of decoded blocks from the root to the current term,
//! with the current term's bytes in one buffer whose first bytes are each
//! frame's prefix, as `SegmentTermsEnum` keeps its frames. A seek starts
//! at the root, which the enum decodes once: an entry below the target is
//! passed, a sub-block whose bytes start the target is entered, and the
//! first term or sub-block above it is where the ceiling lies.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::rc::Rc;

use super::postings::{BlockFormats, SegmentPostings};
use super::{BLOCK_SIZE, FieldStatistics, TermShape};
use crate::index::lucene::codec::postings::IndexOptions;
use crate::index::lucene::codec_header::read_codec_header;
use crate::index::lucene::search::api::{
    Postings, PostingsFlags, SearchError, SeekStatus, TermsEnum,
};
use crate::index::lucene::search::reader::segment::field_infos::{
    has_offsets, has_payloads, has_positions, index_options,
};
use crate::index::lucene::search::reader::segment::{
    FileReader, SegmentReader, from_lucene, from_record,
};
use crate::index::lucene::segment_reader::{ByteInput, ReadFieldInfo};
use crate::index::lucene::writer::MAXIMUM_TERM_LENGTH;

/// `BlockTreeTermsWriter.TERMS_CODEC_NAME` and its only 4.7 version,
/// `TERMS_VERSION_META_ARRAY` (§7).
const TERMS_CODEC: &str = "BLOCK_TREE_TERMS_DICT";
const TERMS_VERSION: i32 = 2;
/// `Lucene41PostingsWriter`'s codec names and `VERSION_META_ARRAY`, the
/// version Lucene 4.7 writes and the one whose metadata layout (§6.4) this
/// reads (§6).
const POSTINGS_TERMS_CODEC: &str = "Lucene41PostingsWriterTerms";
const DOC_CODEC: &str = "Lucene41PostingsWriterDoc";
const POS_CODEC: &str = "Lucene41PostingsWriterPos";
const PAY_CODEC: &str = "Lucene41PostingsWriterPay";
const POSTINGS_VERSION: i32 = 1;
/// `BlockTreeTermsWriter.OUTPUT_FLAGS_NUM_BITS`: the root code's low bits
/// are flags above the block's file pointer.
const OUTPUT_FLAGS_NUM_BITS: u32 = 2;

fn corrupt(details: String) -> SearchError {
    SearchError::Corrupt(details)
}

/// The `.tim` and postings files of one postings format in a segment,
/// with the `ForUtil` table from `.doc`: what `Lucene41PostingsReader`'s
/// constructor opens and checks.
#[derive(Debug)]
pub(crate) struct PostingsFiles {
    /// The segment-stripped `.tim` name.
    pub(crate) terms: String,
    /// The `.doc` name.
    pub(crate) documents: String,
    /// The `.pos` name, when a field of the segment has positions.
    pub(crate) positions: Option<String>,
    /// The `.pay` name, when a field has payloads or offsets.
    pub(crate) payloads: Option<String>,
    /// `ForUtil`'s format per bit width.
    pub(crate) formats: BlockFormats,
}

impl PostingsFiles {
    /// Opens the files whose stripped names are `stem` and an extension:
    /// `.doc` always, `.pos` when any field of the segment has positions
    /// (`FieldInfos.hasProx`), `.pay` when any has payloads or offsets,
    /// each header at Lucene 4.7's version.
    ///
    /// # Errors
    ///
    /// A missing file, or a header or table Lucene's reader refuses.
    pub(crate) fn open(segment: &SegmentReader<'_>, stem: &str) -> Result<Self, SearchError> {
        let files = segment.files();
        let open = |name: &str| {
            files
                .open_named(name)
                .ok_or_else(|| corrupt(format!("segment {} has no {name}", segment.name())))
        };
        let documents = format!("{stem}.doc");
        let mut reader = open(&documents)?;
        read_codec_header(&mut reader, DOC_CODEC, POSTINGS_VERSION, POSTINGS_VERSION)
            .map_err(from_lucene)?;
        let formats = BlockFormats::read(&mut reader)?;
        let infos = segment.field_infos();
        let positions = if infos.iter().any(has_positions) {
            let name = format!("{stem}.pos");
            let mut reader = open(&name)?;
            read_codec_header(&mut reader, POS_CODEC, POSTINGS_VERSION, POSTINGS_VERSION)
                .map_err(from_lucene)?;
            Some(name)
        } else {
            None
        };
        let payloads = if infos
            .iter()
            .any(|field| has_payloads(field) || has_offsets(field))
        {
            let name = format!("{stem}.pay");
            let mut reader = open(&name)?;
            read_codec_header(&mut reader, PAY_CODEC, POSTINGS_VERSION, POSTINGS_VERSION)
                .map_err(from_lucene)?;
            Some(name)
        } else {
            None
        };
        Ok(Self {
            terms: format!("{stem}.tim"),
            documents,
            positions,
            payloads,
            formats,
        })
    }

    /// A reader over the file `name` of `segment`.
    pub(crate) fn open_file<'a>(
        segment: &'a SegmentReader<'a>,
        name: &str,
    ) -> Result<FileReader<'a>, SearchError> {
        segment
            .files()
            .open_named(name)
            .ok_or_else(|| corrupt(format!("segment {} has no {name}", segment.name())))
    }
}

/// One field's entry in a `.tim` directory.
#[derive(Debug)]
pub(crate) struct FieldEntry {
    /// The field's number.
    pub(crate) number: i32,
    /// The file pointer of its root block.
    pub(crate) root: u64,
    /// Its metadata shape.
    pub(crate) shape: TermShape,
    /// Its statistics.
    pub(crate) statistics: FieldStatistics,
    /// Which [`PostingsFiles`] of the segment hold it.
    pub(crate) files: usize,
}

/// The headers and field directory of `files.terms`, as
/// `BlockTreeTermsReader`'s constructor reads and checks them.
///
/// # Errors
///
/// A malformed file, an unknown field, or statistics Lucene refuses.
pub(crate) fn read_directory(
    segment: &SegmentReader<'_>,
    files: &PostingsFiles,
    files_index: usize,
) -> Result<Vec<FieldEntry>, SearchError> {
    let mut reader = segment
        .files()
        .open_named(&files.terms)
        .ok_or_else(|| corrupt(format!("segment {} has no {}", segment.name(), files.terms)))?;
    read_codec_header(&mut reader, TERMS_CODEC, TERMS_VERSION, TERMS_VERSION)
        .map_err(from_lucene)?;
    read_codec_header(
        &mut reader,
        POSTINGS_TERMS_CODEC,
        POSTINGS_VERSION,
        POSTINGS_VERSION,
    )
    .map_err(from_lucene)?;
    let block_size = reader.read_variable_int().map_err(from_lucene)?;
    if usize::try_from(block_size).ok() != Some(BLOCK_SIZE) {
        return Err(corrupt(format!(
            "index-time BLOCK_SIZE ({block_size}) != read-time BLOCK_SIZE ({BLOCK_SIZE})"
        )));
    }
    let header_end = reader.position().map_err(from_lucene)?;
    let length = reader.length();
    let trailer = length
        .checked_sub(8)
        .filter(|trailer| *trailer >= header_end)
        .ok_or_else(|| corrupt(format!("{} has no directory trailer", files.terms)))?;
    reader.seek(trailer).map_err(from_lucene)?;
    let directory = reader.read_long().map_err(from_lucene)?;
    let directory = u64::try_from(directory)
        .ok()
        .filter(|start| (header_end..=trailer).contains(start))
        .ok_or_else(|| corrupt(format!("{} directory at {directory}", files.terms)))?;
    reader.seek(directory).map_err(from_lucene)?;
    let bytes = reader
        .read_exact(usize::try_from(trailer - directory).unwrap_or(usize::MAX))
        .map_err(from_lucene)?;
    let mut input = ByteInput::new(&files.terms, &bytes);
    let count = input.vint().map_err(|error| from_record(&error))?;
    let count =
        usize::try_from(count).map_err(|_| corrupt(format!("invalid numFields: {count}")))?;
    let mut entries = Vec::with_capacity(count.min(bytes.len()));
    for _ in 0..count {
        entries.push(read_field_entry(
            &mut input,
            segment,
            files,
            files_index,
            length,
        )?);
    }
    Ok(entries)
}

/// One field's directory entry, with `BlockTreeTermsReader`'s checks.
fn read_field_entry(
    input: &mut ByteInput<'_>,
    segment: &SegmentReader<'_>,
    files: &PostingsFiles,
    files_index: usize,
    length: u64,
) -> Result<FieldEntry, SearchError> {
    let error = |error: crate::Error| from_record(&error);
    let number = input.vint().map_err(error)?;
    let size = input.vlong().map_err(error)?;
    let root_length = input.length_vint().map_err(error)?;
    let root_code = input.take(root_length).map_err(error)?;
    let info = segment
        .field_infos()
        .by_number(number)
        .ok_or_else(|| corrupt(format!("{} lists unknown field {number}", files.terms)))?;
    let sum_total_term_freq = if index_options(info) == Some(IndexOptions::Documents) {
        -1
    } else {
        input.vlong().map_err(error)?
    };
    let sum_doc_freq = input.vlong().map_err(error)?;
    let doc_count = input.vint().map_err(error)?;
    let long_count = input.length_vint().map_err(error)?;
    let field = &info.info.name;
    if size < 0 {
        return Err(corrupt(format!("invalid numTerms: {size} for {field}")));
    }
    if doc_count < 0 || doc_count > segment.max_doc() {
        return Err(corrupt(format!(
            "invalid docCount: {doc_count} maxDoc: {}",
            segment.max_doc()
        )));
    }
    if sum_doc_freq < i64::from(doc_count) {
        return Err(corrupt(format!(
            "invalid sumDocFreq: {sum_doc_freq} docCount: {doc_count}"
        )));
    }
    if sum_total_term_freq != -1 && sum_total_term_freq < sum_doc_freq {
        return Err(corrupt(format!(
            "invalid sumTotalTermFreq: {sum_total_term_freq} sumDocFreq: {sum_doc_freq}"
        )));
    }
    let shape = TermShape::of(info, long_count);
    if long_count < shape.longs_needed() {
        return Err(corrupt(format!(
            "{field} carries {long_count} metadata longs where its options need {}",
            shape.longs_needed()
        )));
    }
    let code = ByteInput::new(&files.terms, root_code)
        .vlong()
        .map_err(error)?;
    let root = (code as u64) >> OUTPUT_FLAGS_NUM_BITS;
    if root >= length {
        return Err(corrupt(format!(
            "{field}'s root block {root} is past the file"
        )));
    }
    Ok(FieldEntry {
        number,
        root,
        shape,
        statistics: FieldStatistics {
            size,
            sum_total_term_freq,
            sum_doc_freq,
            doc_count,
        },
        files: files_index,
    })
}

/// `BlockTermState` with `Lucene41PostingsReader`'s `IntBlockTermState`:
/// one term's statistics and where its postings start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TermState {
    /// `docFreq`, deleted documents included.
    pub(crate) doc_freq: i32,
    /// `totalTermFreq`, `-1` without frequencies.
    pub(crate) total_term_freq: i64,
    /// `docStartFP` in `.doc`.
    pub(crate) doc_start: u64,
    /// `posStartFP` in `.pos`.
    pub(crate) position_start: u64,
    /// `payStartFP` in `.pay`.
    pub(crate) payload_start: u64,
    /// `singletonDocID`: the pulsed document of a one-document term.
    pub(crate) singleton: Option<i32>,
    /// `lastPosBlockOffset`, `-1` unless `totalTermFreq > 128`.
    pub(crate) last_position_block_offset: i64,
    /// `skipOffset`, `-1` unless `docFreq > 128`.
    pub(crate) skip_offset: i64,
}

/// `Lucene41PostingsReader.decodeTerm` over a block's statistics and
/// metadata (§6.4, §7.9).
fn decode_term(
    statistics: &mut ByteInput<'_>,
    metadata: &mut ByteInput<'_>,
    shape: TermShape,
    previous: &TermState,
    absolute: bool,
) -> crate::error::Result<TermState> {
    let doc_freq = statistics.vint()?;
    if doc_freq < 1 {
        return Err(statistics.malformed(format!("a docFreq of {doc_freq}")));
    }
    let total_term_freq = if shape.frequencies {
        let excess = statistics.vlong()?;
        let total = excess.checked_add(i64::from(doc_freq));
        match total {
            Some(total) if excess >= 0 => total,
            _ => return Err(statistics.malformed(format!("a totalTermFreq excess of {excess}"))),
        }
    } else {
        -1
    };
    let mut longs = [0i64; 3];
    for at in 0..shape.long_count {
        let value = metadata.vlong()?;
        if let Some(slot) = longs.get_mut(at) {
            *slot = value;
        }
    }
    let base = if absolute {
        TermState::default()
    } else {
        *previous
    };
    let doc_start = base.doc_start.wrapping_add(longs[0] as u64);
    let mut position_start = base.position_start;
    let mut payload_start = base.payload_start;
    if shape.positions {
        position_start = position_start.wrapping_add(longs[1] as u64);
        if shape.payloads || shape.offsets {
            payload_start = payload_start.wrapping_add(longs[2] as u64);
        }
    }
    let singleton = if doc_freq == 1 {
        Some(metadata.vint()?)
    } else {
        None
    };
    let block = BLOCK_SIZE as i64;
    let last_position_block_offset = if shape.positions && total_term_freq > block {
        metadata.vlong()?
    } else {
        -1
    };
    let skip_offset = if i64::from(doc_freq) > block {
        metadata.vlong()?
    } else {
        -1
    };
    Ok(TermState {
        doc_freq,
        total_term_freq,
        doc_start,
        position_start,
        payload_start,
        singleton,
        last_position_block_offset,
        skip_offset,
    })
}

/// What an entry of a block is.
#[derive(Clone, Copy, Debug)]
enum EntryKind {
    /// A term, with its decoded metadata.
    Term(TermState),
    /// A sub-block, at this file pointer.
    Block(u64),
}

/// One entry: its bytes past the block's prefix, and what it is.
#[derive(Debug)]
struct Entry {
    suffix: Vec<u8>,
    kind: EntryKind,
}

/// A block and its floor followers, decoded: every entry under one
/// prefix, in order.
#[derive(Debug)]
struct Block {
    entries: Vec<Entry>,
}

/// Reads the block at `start` and every floor block after it (§7.2, §7.3,
/// §7.9): each a count with the last-in-floor bit, the suffixes with the
/// leaf bit, the statistics and the metadata, the first term of each
/// carrying absolute pointers.
fn load_block(
    reader: &mut FileReader<'_>,
    start: u64,
    shape: TermShape,
    visited: &mut HashSet<u64>,
) -> Result<Block, SearchError> {
    let name = reader.file_name().to_owned();
    let mut entries = Vec::new();
    let mut at = start;
    loop {
        if !visited.insert(at) {
            return Err(corrupt(format!(
                "{name}: a block at {at} is visited more than once"
            )));
        }
        if at >= reader.length() {
            return Err(corrupt(format!("{name}: a block at {at}, past the file")));
        }
        reader.seek(at).map_err(from_lucene)?;
        let code = reader.read_variable_int().map_err(from_lucene)?;
        let count = (code as u32 >> 1) as usize;
        let last_in_floor = code & 1 == 1;
        let suffix_code = reader.read_variable_int().map_err(from_lucene)?;
        let leaf = suffix_code & 1 == 1;
        let suffix_length = (suffix_code as u32 >> 1) as usize;
        if count > suffix_length {
            return Err(corrupt(format!(
                "{name}: a block at {at} of {count} entries in {suffix_length} suffix bytes"
            )));
        }
        let suffixes = reader.read_exact(suffix_length).map_err(from_lucene)?;
        let statistics_length = read_length(reader)?;
        let statistics = reader.read_exact(statistics_length).map_err(from_lucene)?;
        let metadata_length = read_length(reader)?;
        let metadata = reader.read_exact(metadata_length).map_err(from_lucene)?;
        let block_end = reader.position().map_err(from_lucene)?;
        let error = |error: crate::Error| from_record(&error);
        let mut suffix_input = ByteInput::new(&name, &suffixes);
        let mut statistics_input = ByteInput::new(&name, &statistics);
        let mut metadata_input = ByteInput::new(&name, &metadata);
        let mut previous = TermState::default();
        let mut absolute = true;
        entries.reserve(count);
        for _ in 0..count {
            let (length, sub_block) = if leaf {
                (suffix_input.length_vint().map_err(error)?, false)
            } else {
                let code = suffix_input.vint().map_err(error)?;
                ((code as u32 >> 1) as usize, code & 1 == 1)
            };
            let suffix = suffix_input.take(length).map_err(error)?.to_vec();
            if sub_block {
                let delta = suffix_input.vlong().map_err(error)?;
                // A sub-block is written before its parent, under a longer
                // prefix: both bound the walk.
                let child = u64::try_from(delta)
                    .ok()
                    .filter(|delta| *delta > 0)
                    .and_then(|delta| at.checked_sub(delta));
                let (Some(child), false) = (child, suffix.is_empty()) else {
                    return Err(corrupt(format!(
                        "{name}: a sub-block entry of the block at {at} is not before it"
                    )));
                };
                entries.push(Entry {
                    suffix,
                    kind: EntryKind::Block(child),
                });
            } else {
                let state = decode_term(
                    &mut statistics_input,
                    &mut metadata_input,
                    shape,
                    &previous,
                    absolute,
                )
                .map_err(error)?;
                absolute = false;
                previous = state;
                entries.push(Entry {
                    suffix,
                    kind: EntryKind::Term(state),
                });
            }
        }
        if last_in_floor {
            return Ok(Block { entries });
        }
        at = block_end;
    }
}

/// A `VInt` section length, refused when negative.
fn read_length(reader: &mut FileReader<'_>) -> Result<usize, SearchError> {
    let length = reader.read_variable_int().map_err(from_lucene)?;
    usize::try_from(length).map_err(|_| {
        corrupt(format!(
            "{}: a negative length {length}",
            reader.file_name()
        ))
    })
}

/// One block on the enum's path: the bytes of [`BlockTreeTermsEnum::term`]
/// up to `prefix_length` are its prefix, and `next` is its next entry.
struct Frame {
    block: Rc<Block>,
    prefix_length: usize,
    next: usize,
}

/// Where the enum stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    /// Before the first term: `next` starts at the root.
    Unpositioned,
    /// On a term.
    OnTerm,
    /// Past the last term.
    Exhausted,
}

/// `SegmentTermsEnum` over one field: the field's terms in unsigned byte
/// order, from the root block down, without the `.tip` index.
pub(crate) struct BlockTreeTermsEnum<'a> {
    segment: &'a SegmentReader<'a>,
    field: &'a ReadFieldInfo,
    entry: &'a FieldEntry,
    files: &'a PostingsFiles,
    reader: FileReader<'a>,
    root: Option<Rc<Block>>,
    root_offsets: Vec<u64>,
    stack: Vec<Frame>,
    visited_blocks: HashSet<u64>,
    term: Vec<u8>,
    state: TermState,
    status: Status,
}

impl<'a> BlockTreeTermsEnum<'a> {
    /// An enum over `entry`'s field, before its first term.
    ///
    /// # Errors
    ///
    /// The `.tim` cannot be opened.
    pub(crate) fn new(
        segment: &'a SegmentReader<'a>,
        field: &'a ReadFieldInfo,
        entry: &'a FieldEntry,
        files: &'a PostingsFiles,
    ) -> Result<Self, SearchError> {
        Ok(Self {
            segment,
            field,
            entry,
            files,
            reader: PostingsFiles::open_file(segment, &files.terms)?,
            root: None,
            root_offsets: Vec::new(),
            stack: Vec::new(),
            visited_blocks: HashSet::new(),
            term: Vec::new(),
            state: TermState::default(),
            status: Status::Unpositioned,
        })
    }

    /// The current term's decoded metadata.
    pub(crate) const fn term_state(&self) -> Option<TermState> {
        match self.status {
            Status::OnTerm => Some(self.state),
            Status::Unpositioned | Status::Exhausted => None,
        }
    }

    /// The current term's postings, as the concrete type.
    ///
    /// # Errors
    ///
    /// No current term, positions asked of a field without them, or a
    /// postings file that cannot be opened.
    pub(crate) fn segment_postings(
        &self,
        flags: PostingsFlags,
    ) -> Result<SegmentPostings<'a>, SearchError> {
        let state = self.term_state().ok_or_else(|| {
            SearchError::Corrupt("postings asked of a terms enum on no term".to_owned())
        })?;
        SegmentPostings::new(
            self.segment,
            self.files,
            self.entry.shape,
            state,
            flags,
            &self.field.info.name,
            &self.term,
        )
    }

    /// Clears the path and stands on the root block, decoding it the
    /// first time.
    fn reset_to_root(&mut self) -> Result<(), SearchError> {
        self.stack.clear();
        self.term.clear();
        self.visited_blocks.clear();
        let root = if let Some(root) = &self.root {
            for &offset in &self.root_offsets {
                self.visited_blocks.insert(offset);
            }
            Rc::clone(root)
        } else {
            let root = Rc::new(load_block(
                &mut self.reader,
                self.entry.root,
                self.entry.shape,
                &mut self.visited_blocks,
            )?);
            self.root_offsets = self.visited_blocks.iter().copied().collect();
            self.root = Some(Rc::clone(&root));
            root
        };
        self.stack.push(Frame {
            block: root,
            prefix_length: 0,
            next: 0,
        });
        Ok(())
    }

    /// Enters the sub-block at `start`, whose prefix is the whole of
    /// `self.term`.
    fn push(&mut self, start: u64) -> Result<(), SearchError> {
        if self.term.len() > MAXIMUM_TERM_LENGTH {
            return Err(corrupt(format!(
                "{}: a sub-block prefix longer than any term",
                self.files.terms
            )));
        }
        let block = load_block(
            &mut self.reader,
            start,
            self.entry.shape,
            &mut self.visited_blocks,
        )?;
        self.stack.push(Frame {
            block: Rc::new(block),
            prefix_length: self.term.len(),
            next: 0,
        });
        Ok(())
    }

    /// Stands on the next term along the path, or past the last.
    fn advance(&mut self) -> Result<bool, SearchError> {
        loop {
            let Some(frame) = self.stack.last_mut() else {
                self.status = Status::Exhausted;
                self.term.clear();
                return Ok(false);
            };
            let block = Rc::clone(&frame.block);
            let Some(entry) = block.entries.get(frame.next) else {
                self.stack.pop();
                continue;
            };
            frame.next += 1;
            self.term.truncate(frame.prefix_length);
            self.term.extend_from_slice(&entry.suffix);
            match entry.kind {
                EntryKind::Term(state) => {
                    self.state = state;
                    self.status = Status::OnTerm;
                    return Ok(true);
                }
                EntryKind::Block(start) => self.push(start)?,
            }
        }
    }
}

impl TermsEnum for BlockTreeTermsEnum<'_> {
    fn seek_exact(&mut self, term: &[u8]) -> Result<bool, SearchError> {
        Ok(self.seek_ceil(term)? == SeekStatus::Found)
    }

    fn seek_ceil(&mut self, target: &[u8]) -> Result<SeekStatus, SearchError> {
        self.reset_to_root()?;
        loop {
            let Some(frame) = self.stack.last_mut() else {
                self.status = Status::Exhausted;
                self.term.clear();
                return Ok(SeekStatus::End);
            };
            let block = Rc::clone(&frame.block);
            let Some(entry) = block.entries.get(frame.next) else {
                // Every term under this prefix is below the target.
                self.stack.pop();
                continue;
            };
            // Each frame on a seek's path has a prefix of the target as its
            // prefix.
            let prefix_length = frame.prefix_length;
            let rest = target.get(prefix_length..).unwrap_or_default();
            let suffix = entry.suffix.as_slice();
            match entry.kind {
                EntryKind::Term(state) => {
                    frame.next += 1;
                    let order = suffix.cmp(rest);
                    if order == Ordering::Less {
                        continue;
                    }
                    self.term.truncate(prefix_length);
                    self.term.extend_from_slice(suffix);
                    self.state = state;
                    self.status = Status::OnTerm;
                    return Ok(if order == Ordering::Equal {
                        SeekStatus::Found
                    } else {
                        SeekStatus::NotFound
                    });
                }
                EntryKind::Block(start) => {
                    if rest.starts_with(suffix) {
                        frame.next += 1;
                        self.term.truncate(prefix_length);
                        self.term.extend_from_slice(suffix);
                        self.push(start)?;
                    } else if suffix < rest {
                        frame.next += 1;
                    } else {
                        // Every term of the sub-block is above the target:
                        // the first of them is the ceiling.
                        return Ok(if self.advance()? {
                            SeekStatus::NotFound
                        } else {
                            SeekStatus::End
                        });
                    }
                }
            }
        }
    }

    fn next(&mut self) -> Result<Option<&[u8]>, SearchError> {
        match self.status {
            Status::Exhausted => return Ok(None),
            Status::Unpositioned => self.reset_to_root()?,
            Status::OnTerm => {}
        }
        Ok(if self.advance()? {
            Some(&self.term)
        } else {
            None
        })
    }

    fn term(&self) -> &[u8] {
        match self.status {
            Status::OnTerm => &self.term,
            Status::Unpositioned | Status::Exhausted => &[],
        }
    }

    fn doc_freq(&self) -> i32 {
        self.term_state().map_or(0, |state| state.doc_freq)
    }

    fn total_term_freq(&self) -> i64 {
        self.term_state().map_or(-1, |state| state.total_term_freq)
    }

    fn postings(&self, flags: PostingsFlags) -> Result<Box<dyn Postings + '_>, SearchError> {
        Ok(Box::new(self.segment_postings(flags)?))
    }
}

#[cfg(test)]
#[path = "block_tree_tests.rs"]
mod tests;
