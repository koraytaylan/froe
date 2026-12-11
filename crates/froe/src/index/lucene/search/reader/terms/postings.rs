//! `Lucene41PostingsReader`'s enums for one term (`lucene-4-7-codec.md`
//! §6): documents and frequencies from `.doc`, positions from `.pos`,
//! offsets (and payload lengths, which are skipped) from `.pay` or the
//! `.pos` tail, decoded a block of 128 at a time.
//!
//! [`SegmentPostings`] steps over the segment's deleted documents, as
//! Lucene's enums do with the leaf's live docs as `acceptDocs`, and keeps
//! the positions of every document it steps over pending, as
//! `EverythingEnum.posPendingCount` does, so a document's positions are
//! found however many were skipped before it. `advance` steps document by
//! document instead of reading the skip list (§6.6), which reaches the
//! same document.

use super::block_tree::{PostingsFiles, TermState};
use super::{BLOCK_SIZE, TermShape};
use crate::index::lucene::search::api::{
    DocIdSetIterator, NO_MORE_DOCS, Postings, PostingsFlags, SearchError,
};
use crate::index::lucene::search::reader::segment::{FileReader, SegmentReader, from_lucene};

fn corrupt(details: String) -> SearchError {
    SearchError::Corrupt(details)
}

/// `PackedInts.Format.PACKED.getId()`.
const FORMAT_PACKED: i32 = 0;
/// `PackedInts.Format.PACKED_SINGLE_BLOCK.getId()`.
const FORMAT_PACKED_SINGLE_BLOCK: i32 = 1;
/// `PackedInts.VERSION_START` and `VERSION_CURRENT` (`VERSION_BYTE_ALIGNED`),
/// the versions `PackedInts.checkVersion` accepts. Both give the same byte
/// count for a block of 128 values.
const PACKED_VERSIONS: std::ops::RangeInclusive<i32> = 0..=1;
/// `ForUtil.ALL_VALUES_EQUAL`.
const ALL_VALUES_EQUAL: u8 = 0;

/// How one bit width's blocks are packed.
#[derive(Clone, Copy, Debug)]
enum BlockFormat {
    /// `PACKED` at this many bits: values most significant bit first.
    Packed(u32),
    /// `PACKED_SINGLE_BLOCK` at this many bits: whole big-endian longs of
    /// `64 / bits` values, the first in the low bits.
    SingleBlock(u32),
}

/// `ForUtil`'s table (§6.1): per bit width 1 to 32, the format and the
/// bits each value takes.
#[derive(Clone, Debug)]
pub(crate) struct BlockFormats {
    formats: [BlockFormat; 33],
}

/// `Packed64SingleBlock.isSupported`.
const fn single_block_supported(bits: u32) -> bool {
    matches!(bits, 1..=10 | 12 | 16 | 21 | 32)
}

impl BlockFormats {
    /// `new ForUtil(DataInput)`: the packed-integer version, then one
    /// `VInt` per width, `format << 5 | (bits - 1)`.
    ///
    /// # Errors
    ///
    /// A version or format `PackedInts` does not know.
    pub(crate) fn read(reader: &mut FileReader<'_>) -> Result<Self, SearchError> {
        let version = reader.read_variable_int().map_err(from_lucene)?;
        if !PACKED_VERSIONS.contains(&version) {
            return Err(corrupt(format!(
                "{}: PackedInts version {version}",
                reader.file_name()
            )));
        }
        let mut formats = [BlockFormat::Packed(0); 33];
        for slot in formats.iter_mut().skip(1) {
            let code = reader.read_variable_int().map_err(from_lucene)?;
            let bits = (code & 31) as u32 + 1;
            *slot = match code as u32 >> 5 {
                id if id == FORMAT_PACKED as u32 => BlockFormat::Packed(bits),
                id if id == FORMAT_PACKED_SINGLE_BLOCK as u32 && single_block_supported(bits) => {
                    BlockFormat::SingleBlock(bits)
                }
                _ => {
                    return Err(corrupt(format!(
                        "{}: a ForUtil format code {code}",
                        reader.file_name()
                    )));
                }
            };
        }
        Ok(Self { formats })
    }

    /// `ForUtil.readBlock`: the all-equal escape, or 128 values packed at
    /// the width the leading byte names.
    fn read_block(
        &self,
        reader: &mut FileReader<'_>,
        values: &mut [i32; BLOCK_SIZE],
    ) -> Result<(), SearchError> {
        let width = reader.read_byte().map_err(from_lucene)?;
        if width == ALL_VALUES_EQUAL {
            let value = reader.read_variable_int().map_err(from_lucene)?;
            values.fill(value);
            return Ok(());
        }
        let Some(format) = self.formats.get(usize::from(width)) else {
            return Err(corrupt(format!(
                "{}: a block of {width} bits per value",
                reader.file_name()
            )));
        };
        match *format {
            BlockFormat::Packed(bits) => {
                let bytes = reader
                    .read_exact((BLOCK_SIZE * bits as usize).div_ceil(8))
                    .map_err(from_lucene)?;
                let mask = (1u64 << bits) - 1;
                let mut held = 0u64;
                let mut held_bits = 0u32;
                let mut source = bytes.iter();
                for value in values.iter_mut() {
                    while held_bits < bits {
                        held = (held << 8) | u64::from(*source.next().unwrap_or(&0));
                        held_bits += 8;
                    }
                    held_bits -= bits;
                    *value = ((held >> held_bits) & mask) as u32 as i32;
                }
            }
            BlockFormat::SingleBlock(bits) => {
                let per_long = (64 / bits) as usize;
                let bytes = reader
                    .read_exact(BLOCK_SIZE.div_ceil(per_long) * 8)
                    .map_err(from_lucene)?;
                let mask = (1u64 << bits) - 1;
                for (at, value) in values.iter_mut().enumerate() {
                    let long = bytes
                        .get((at / per_long) * 8..(at / per_long) * 8 + 8)
                        .and_then(|long| <[u8; 8]>::try_from(long).ok())
                        .map_or(0, u64::from_be_bytes);
                    let shift = (at % per_long) as u32 * bits;
                    *value = ((long >> shift) & mask) as u32 as i32;
                }
            }
        }
        Ok(())
    }
}

/// A `VInt` length, refused when negative or past the file.
fn read_length(reader: &mut FileReader<'_>) -> Result<u64, SearchError> {
    let length = reader.read_variable_int().map_err(from_lucene)?;
    let remaining = reader.remaining().map_err(from_lucene)?;
    u64::try_from(length)
        .ok()
        .filter(|length| *length <= remaining)
        .ok_or_else(|| corrupt(format!("{}: a length of {length}", reader.file_name())))
}

/// Moves `reader` `count` bytes on.
fn skip(reader: &mut FileReader<'_>, count: u64) -> Result<(), SearchError> {
    let at = reader.position().map_err(from_lucene)?;
    reader.seek(at + count).map_err(from_lucene)
}

/// A term's positions as `.pos` and `.pay` hold them: packed blocks of
/// 128 while at least 128 remain, then the `VInt` tail (§6.5).
struct PositionStream<'a> {
    positions: FileReader<'a>,
    /// `.pay`, read only when offsets are wanted.
    payloads: Option<FileReader<'a>>,
    shape: TermShape,
    formats: &'a BlockFormats,
    /// Positions of the term not yet read from the files.
    left: i64,
    deltas: [i32; BLOCK_SIZE],
    starts: [i32; BLOCK_SIZE],
    lengths: [i32; BLOCK_SIZE],
    buffered: usize,
    at: usize,
}

impl PositionStream<'_> {
    /// The next position's delta, offset-start delta and offset length.
    fn next(&mut self) -> Result<(i32, i32, i32), SearchError> {
        if self.at == self.buffered {
            self.refill()?;
        }
        let at = self.at;
        self.at += 1;
        Ok((self.deltas[at], self.starts[at], self.lengths[at]))
    }

    /// `refillPositions`.
    fn refill(&mut self) -> Result<(), SearchError> {
        if self.left <= 0 {
            return Err(corrupt(format!(
                "{}: more positions than the term's totalTermFreq",
                self.positions.file_name()
            )));
        }
        let block = BLOCK_SIZE as i64;
        if self.left >= block {
            self.formats
                .read_block(&mut self.positions, &mut self.deltas)?;
            if let Some(payloads) = self.payloads.as_mut() {
                if self.shape.payloads {
                    // The lengths, then the bytes they measure: neither is
                    // asked of a search.
                    self.formats.read_block(payloads, &mut self.lengths)?;
                    let count = read_length(payloads)?;
                    skip(payloads, count)?;
                }
                if self.shape.offsets {
                    self.formats.read_block(payloads, &mut self.starts)?;
                    self.formats.read_block(payloads, &mut self.lengths)?;
                }
            }
            self.buffered = BLOCK_SIZE;
        } else {
            let count = self.left as usize;
            let mut payload_length = 0u64;
            let mut offset_length = 0i32;
            for at in 0..count {
                let code = self.positions.read_variable_int().map_err(from_lucene)?;
                if self.shape.payloads {
                    self.deltas[at] = (code as u32 >> 1) as i32;
                    if code & 1 == 1 {
                        payload_length = read_length(&mut self.positions)?;
                    }
                    skip(&mut self.positions, payload_length)?;
                } else {
                    self.deltas[at] = code;
                }
                if self.shape.offsets {
                    let code = self.positions.read_variable_int().map_err(from_lucene)?;
                    if code & 1 == 1 {
                        offset_length = self.positions.read_variable_int().map_err(from_lucene)?;
                    }
                    self.starts[at] = (code as u32 >> 1) as i32;
                    self.lengths[at] = offset_length;
                }
            }
            self.buffered = count;
        }
        self.left -= self.buffered as i64;
        self.at = 0;
        Ok(())
    }
}

/// `BlockDocsEnum`, `BlockDocsAndPositionsEnum` and `EverythingEnum` in
/// one: one term's live documents in order, with frequencies, and
/// positions and offsets when asked.
pub(crate) struct SegmentPostings<'a> {
    segment: &'a SegmentReader<'a>,
    shape: TermShape,
    formats: &'a BlockFormats,
    state: TermState,
    /// `.doc` at the term's next block; `None` for a pulsed term.
    documents: Option<FileReader<'a>>,
    deltas: [i32; BLOCK_SIZE],
    frequencies: [i32; BLOCK_SIZE],
    buffered: usize,
    buffer_at: usize,
    /// Documents of the term decoded so far, deleted ones included.
    read: i32,
    accumulated: i32,
    doc: i32,
    freq: i32,
    positions: Option<PositionStream<'a>>,
    want_offsets: bool,
    /// Positions read neither by `next_position` nor skipped yet: those of
    /// the documents stepped over and the current one's remaining.
    pending: i64,
    left_in_document: i32,
    position: i32,
    last_start_offset: i32,
    start_offset: i32,
    end_offset: i32,
}

impl<'a> SegmentPostings<'a> {
    /// The postings of the term `state` describes, positioned before its
    /// first document.
    ///
    /// # Errors
    ///
    /// [`SearchError::NoPositions`] when positions are asked of a field
    /// without them — the `IllegalStateException` `PhraseWeight` throws
    /// where Lucene's `docsAndPositions` answers `null` (QI §5.5.7) — or a
    /// postings file that cannot be opened.
    pub(crate) fn new(
        segment: &'a SegmentReader<'a>,
        files: &'a PostingsFiles,
        shape: TermShape,
        state: TermState,
        flags: PostingsFlags,
        field: &str,
        term: &[u8],
    ) -> Result<Self, SearchError> {
        let wants_positions = flags >= PostingsFlags::Positions;
        if wants_positions && !shape.positions {
            // `PhraseWeight.scorer`'s text, `Term.text()` decoding the
            // bytes; every term a phrase is built of is analyzer output,
            // and so UTF-8.
            return Err(SearchError::NoPositions(format!(
                "field \"{field}\" was indexed without position data; cannot run PhraseQuery \
                 (term={})",
                String::from_utf8_lossy(term)
            )));
        }
        let documents = if state.singleton.is_some() {
            None
        } else {
            let mut reader = PostingsFiles::open_file(segment, &files.documents)?;
            reader.seek(state.doc_start).map_err(from_lucene)?;
            Some(reader)
        };
        let want_offsets = flags == PostingsFlags::Offsets && shape.offsets;
        let positions = if wants_positions {
            let name = files
                .positions
                .as_deref()
                .ok_or_else(|| corrupt("positions without a .pos file".to_owned()))?;
            let mut positions = PostingsFiles::open_file(segment, name)?;
            positions.seek(state.position_start).map_err(from_lucene)?;
            let payloads = if want_offsets {
                let name = files
                    .payloads
                    .as_deref()
                    .ok_or_else(|| corrupt("offsets without a .pay file".to_owned()))?;
                let mut payloads = PostingsFiles::open_file(segment, name)?;
                payloads.seek(state.payload_start).map_err(from_lucene)?;
                Some(payloads)
            } else {
                None
            };
            Some(PositionStream {
                positions,
                payloads,
                shape,
                formats: &files.formats,
                left: state.total_term_freq,
                deltas: [0; BLOCK_SIZE],
                starts: [0; BLOCK_SIZE],
                lengths: [0; BLOCK_SIZE],
                buffered: 0,
                at: 0,
            })
        } else {
            None
        };
        Ok(Self {
            segment,
            shape,
            formats: &files.formats,
            state,
            documents,
            deltas: [0; BLOCK_SIZE],
            frequencies: [1; BLOCK_SIZE],
            buffered: 0,
            buffer_at: 0,
            read: 0,
            accumulated: 0,
            doc: -1,
            freq: 0,
            positions,
            want_offsets,
            pending: 0,
            left_in_document: 0,
            position: 0,
            last_start_offset: 0,
            start_offset: -1,
            end_offset: -1,
        })
    }

    /// `refillDocs`: a packed block of deltas (and of frequencies) while
    /// 128 documents remain, the `VInt` tail after (§6.2).
    fn refill(&mut self, reader_left: i32) -> Result<(), SearchError> {
        let Some(reader) = self.documents.as_mut() else {
            return Err(corrupt("a pulsed term with more documents".to_owned()));
        };
        if reader_left as usize >= BLOCK_SIZE {
            self.formats.read_block(reader, &mut self.deltas)?;
            if self.shape.frequencies {
                self.formats.read_block(reader, &mut self.frequencies)?;
            }
            self.buffered = BLOCK_SIZE;
        } else {
            let count = reader_left as usize;
            for at in 0..count {
                let code = reader.read_variable_int().map_err(from_lucene)?;
                if self.shape.frequencies {
                    self.deltas[at] = (code as u32 >> 1) as i32;
                    self.frequencies[at] = if code & 1 == 1 {
                        1
                    } else {
                        reader.read_variable_int().map_err(from_lucene)?
                    };
                } else {
                    self.deltas[at] = code;
                }
            }
            self.buffered = count;
        }
        self.buffer_at = 0;
        Ok(())
    }

    /// The next document of the term, live or not, with its frequency.
    fn next_any(&mut self) -> Result<Option<(i32, i32)>, SearchError> {
        if self.read >= self.state.doc_freq {
            return Ok(None);
        }
        let (doc, freq) = if let Some(doc) = self.state.singleton {
            let freq = if self.shape.frequencies {
                i32::try_from(self.state.total_term_freq).unwrap_or(0)
            } else {
                1
            };
            (doc, freq)
        } else {
            if self.buffer_at == self.buffered {
                self.refill(self.state.doc_freq - self.read)?;
            }
            let at = self.buffer_at;
            self.buffer_at += 1;
            self.accumulated = self.accumulated.wrapping_add(self.deltas[at]);
            let freq = if self.shape.frequencies {
                self.frequencies[at]
            } else {
                1
            };
            (self.accumulated, freq)
        };
        if freq < 1 {
            return Err(corrupt(format!("a frequency of {freq} for document {doc}")));
        }
        self.read += 1;
        Ok(Some((doc, freq)))
    }
}

impl DocIdSetIterator for SegmentPostings<'_> {
    fn doc_id(&self) -> i32 {
        self.doc
    }

    fn next_doc(&mut self) -> Result<i32, SearchError> {
        while let Some((doc, freq)) = self.next_any()? {
            if self.positions.is_some() {
                self.pending += i64::from(freq);
            }
            if self.segment.is_live(doc) {
                self.doc = doc;
                self.freq = freq;
                self.left_in_document = freq;
                self.position = 0;
                self.last_start_offset = 0;
                self.start_offset = -1;
                self.end_offset = -1;
                return Ok(doc);
            }
        }
        self.doc = NO_MORE_DOCS;
        self.freq = 0;
        self.left_in_document = 0;
        Ok(NO_MORE_DOCS)
    }

    fn advance(&mut self, target: i32) -> Result<i32, SearchError> {
        loop {
            let doc = self.next_doc()?;
            if doc >= target {
                return Ok(doc);
            }
        }
    }

    fn cost(&self) -> i64 {
        i64::from(self.state.doc_freq)
    }
}

impl Postings for SegmentPostings<'_> {
    fn freq(&self) -> i32 {
        self.freq
    }

    fn next_position(&mut self) -> Result<i32, SearchError> {
        let Some(stream) = self.positions.as_mut() else {
            return Err(corrupt(
                "positions asked of postings opened without them".to_owned(),
            ));
        };
        if self.left_in_document <= 0 {
            return Err(corrupt(format!(
                "more than freq() = {} positions asked of document {}",
                self.freq, self.doc
            )));
        }
        while self.pending > i64::from(self.left_in_document) {
            stream.next()?;
            self.pending -= 1;
        }
        let (delta, start, length) = stream.next()?;
        self.pending -= 1;
        self.left_in_document -= 1;
        self.position = self.position.wrapping_add(delta);
        if self.want_offsets {
            self.last_start_offset = self.last_start_offset.wrapping_add(start);
            self.start_offset = self.last_start_offset;
            self.end_offset = self.last_start_offset.wrapping_add(length);
        }
        Ok(self.position)
    }

    fn start_offset(&self) -> i32 {
        if self.want_offsets {
            self.start_offset
        } else {
            -1
        }
    }

    fn end_offset(&self) -> i32 {
        if self.want_offsets {
            self.end_offset
        } else {
            -1
        }
    }
}
