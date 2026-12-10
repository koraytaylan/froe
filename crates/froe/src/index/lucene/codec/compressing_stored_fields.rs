//! `CompressingStoredFieldsFormat`'s writer, in the two configurations Oak's
//! codecs use: `Lucene46Codec`'s `Lucene41StoredFieldsFormat` —
//! `("Lucene41StoredFields", FAST, 1 << 14)` — and Oak's `compressingCodec`
//! — `("Lucene41", HIGH_COMPRESSION, 1024)`.
//!
//! From Lucene 4.7.2's `codecs/compressing` (in `oak-lucene` 1.90.0):
//! documents are buffered into chunks of at least `chunkSize` bytes or 128
//! documents, each chunk written to `.fdt` as its first document number, its
//! document count, the per-document stored-field counts and byte lengths
//! (`saveInts`: one vint, an all-equal zero and the value, or a bit width
//! and packed values), then the buffered bytes compressed — in `chunkSize`
//! slices when the chunk reached twice that. `.fdx` indexes the chunks in
//! blocks of 1024: document bases and start pointers as zig-zag deltas from
//! their averages, packed. The codec names are `formatName` plus `Data` and
//! `Index`, and `.fdt` records the chunk size after its header.
//!
//! `FAST` is Lucene's own `LZ4.compress` (the fast compressor): a hash
//! table of `2^(17 − ceil(log2(bits)))` offsets, keys read **big-endian**,
//! matches at most 64 KiB back, the last five bytes always literals.
//! `HIGH_COMPRESSION` is `DeflateCompressor(9)`, which
//! [`crate::zlib::LuceneHighCompressionCompressor`] reproduces: a `VInt` of
//! the compressed length, then the zlib stream, one compressor for the
//! writer's lifetime.

use std::io::Write;

use crate::error::{Error, Result};
use crate::index::lucene::codec::data_output::CodecOutput;
use crate::index::lucene::codec::packed::{bits_required, write_packed, zig_zag_encode};
use crate::index::lucene::codec::stored_fields::StoredValue;
use crate::zlib::LuceneHighCompressionCompressor;

/// `CompressionMode`: how a chunk's bytes are compressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompressionMode {
    /// `CompressionMode.FAST`: Lucene's `LZ4`.
    Fast,
    /// `CompressionMode.HIGH_COMPRESSION`: `java.util.zip.Deflater` at
    /// level 9, zlib-wrapped.
    HighCompression,
}

/// One `CompressingStoredFieldsFormat(formatName, compressionMode,
/// chunkSize)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompressingFormat {
    /// `formatName`, which the two codec names extend.
    pub format_name: &'static str,
    /// `compressionMode`.
    pub mode: CompressionMode,
    /// `chunkSize`: the buffered bytes that close a chunk.
    pub chunk_size: usize,
}

/// `Lucene41StoredFieldsFormat`, `Lucene46Codec`'s stored fields.
pub const LUCENE41_STORED_FIELDS: CompressingFormat = CompressingFormat {
    format_name: "Lucene41StoredFields",
    mode: CompressionMode::Fast,
    chunk_size: 1 << 14,
};

/// The stored fields of Oak's `CompressingCodec`:
/// `new CompressingStoredFieldsFormat("Lucene41", HIGH_COMPRESSION, 1024)`.
pub const OAK_COMPRESSING_STORED_FIELDS: CompressingFormat = CompressingFormat {
    format_name: "Lucene41",
    mode: CompressionMode::HighCompression,
    chunk_size: 1024,
};

/// `CompressingStoredFieldsWriter.VERSION_BIG_CHUNKS`.
const VERSION_CURRENT: i32 = 1;
/// `PackedInts.VERSION_CURRENT`, which is `VERSION_BYTE_ALIGNED`.
const PACKED_VERSION: i32 = 1;
/// `MAX_DOCUMENTS_PER_CHUNK`.
const MAXIMUM_DOCUMENTS_PER_CHUNK: usize = 128;
/// `CompressingStoredFieldsIndexWriter.BLOCK_SIZE`.
const INDEX_BLOCK_SIZE: usize = 1024;
/// `TYPE_BITS`.
const TYPE_BITS: u32 = 3;

/// The compressing stored-fields writer, driven as
/// [`StoredFieldsWriter`](crate::index::lucene::codec::stored_fields::StoredFieldsWriter)
/// is.
pub struct CompressingStoredFieldsWriter<Sink: Write> {
    chunk_size: usize,
    compressor: ChunkCompressor,
    data: CodecOutput<Sink>,
    index: ChunkIndex<Sink>,
    buffered: CodecOutput<Vec<u8>>,
    field_counts: Vec<u32>,
    end_offsets: Vec<u32>,
    document_base: u32,
}

impl<Sink: Write> CompressingStoredFieldsWriter<Sink> {
    /// Opens both files in `format` and writes their headers.
    pub fn new(format: CompressingFormat, data: Sink, index: Sink) -> Result<Self> {
        let mut data = CodecOutput::new(data);
        let mut index = CodecOutput::new(index);
        let chunk_size = i32::try_from(format.chunk_size).map_err(|_| Error::InvalidFormat {
            details: format!("a chunk size of {} does not fit an int", format.chunk_size),
        })?;
        index.write_header(&format!("{}Index", format.format_name), VERSION_CURRENT)?;
        data.write_header(&format!("{}Data", format.format_name), VERSION_CURRENT)?;
        index.write_vint(PACKED_VERSION)?;
        data.write_vint(chunk_size)?;
        data.write_vint(PACKED_VERSION)?;
        Ok(Self {
            chunk_size: format.chunk_size,
            compressor: ChunkCompressor::new(format.mode),
            data,
            index: ChunkIndex::new(index),
            buffered: CodecOutput::new(Vec::new()),
            field_counts: Vec::new(),
            end_offsets: Vec::new(),
            document_base: 0,
        })
    }

    /// `startDocument`.
    pub fn start_document(&mut self, field_count: usize) -> Result<()> {
        self.field_counts.push(
            u32::try_from(field_count).map_err(|_| Error::InvalidFormat {
                details: format!("{field_count} stored fields does not fit an int"),
            })?,
        );
        Ok(())
    }

    /// `writeField`: `number << 3 | type` as a vlong, then the value.
    pub fn write_field(&mut self, number: i32, value: StoredValue<'_>) -> Result<()> {
        let kind: i64 = match value {
            StoredValue::Text(_) => 0,
            StoredValue::Binary(_) => 1,
            StoredValue::Integer(_) => 2,
            StoredValue::Float(_) => 3,
            StoredValue::Long(_) => 4,
            StoredValue::Double(_) => 5,
        };
        let output = &mut self.buffered;
        output.write_vlong((i64::from(number) << TYPE_BITS) | kind)?;
        match value {
            StoredValue::Text(text) => output.write_string(text)?,
            StoredValue::Binary(bytes) => {
                output.write_vint(i32::try_from(bytes.len()).map_err(|_| {
                    Error::InvalidFormat {
                        details: format!("{} bytes does not fit a vint", bytes.len()),
                    }
                })?)?;
                output.write_bytes(bytes)?;
            }
            StoredValue::Integer(value) => output.write_int(value)?,
            StoredValue::Long(value) => output.write_long(value)?,
            StoredValue::Float(value) => output.write_int(value.to_bits().cast_signed())?,
            StoredValue::Double(value) => output.write_long(value.to_bits().cast_signed())?,
        }
        Ok(())
    }

    /// `finishDocument`: flushes the chunk once it is big enough.
    pub fn finish_document(&mut self) -> Result<()> {
        self.end_offsets
            .push(u32::try_from(self.buffered.position()).unwrap_or(u32::MAX));
        if self.buffered.position() >= self.chunk_size as u64
            || self.field_counts.len() >= MAXIMUM_DOCUMENTS_PER_CHUNK
        {
            self.flush()?;
        }
        Ok(())
    }

    /// `finish`: the last chunk, the index's last block and its end marker.
    pub fn finish(mut self, document_count: u64) -> Result<(Sink, Sink)> {
        if !self.field_counts.is_empty() {
            self.flush()?;
        }
        if u64::from(self.document_base) != document_count {
            return Err(Error::InvalidFormat {
                details: format!(
                    "{} documents were written and {document_count} were declared",
                    self.document_base
                ),
            });
        }
        let index = self.index.finish()?;
        Ok((self.data.into_inner(), index))
    }

    /// Whether no document is buffered: a merge copies a whole chunk only
    /// at a chunk boundary.
    #[must_use]
    pub fn at_chunk_boundary(&self) -> bool {
        self.field_counts.is_empty()
    }

    /// The chunk size.
    #[must_use]
    pub const fn chunk_size(&self) -> usize {
        self.chunk_size
    }

    /// The bulk copy of `CompressingStoredFieldsWriter.merge`: one chunk's
    /// index entry and header at this writer's document base, and its
    /// compressed bytes verbatim.
    ///
    /// # Errors
    ///
    /// A failed write.
    pub fn copy_chunk(
        &mut self,
        field_counts: &[u32],
        lengths: &[u32],
        compressed: &[u8],
    ) -> Result<()> {
        let documents = field_counts.len();
        self.index
            .write_index(documents as u32, self.data.position())?;
        self.data.write_vint(self.document_base.cast_signed())?;
        self.data.write_vint(documents as i32)?;
        save_ints(field_counts, &mut self.data)?;
        save_ints(lengths, &mut self.data)?;
        self.data.write_bytes(compressed)?;
        self.document_base += documents as u32;
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        let documents = self.field_counts.len();
        self.index
            .write_index(documents as u32, self.data.position())?;
        let mut lengths = self.end_offsets.clone();
        for at in (1..documents).rev() {
            lengths[at] = self.end_offsets[at] - self.end_offsets[at - 1];
        }
        self.data.write_vint(self.document_base.cast_signed())?;
        self.data.write_vint(documents as i32)?;
        save_ints(&self.field_counts, &mut self.data)?;
        save_ints(&lengths, &mut self.data)?;
        let buffered = std::mem::replace(&mut self.buffered, CodecOutput::new(Vec::new()));
        let bytes = buffered.into_inner();
        let mut compressed = Vec::new();
        if bytes.len() >= 2 * self.chunk_size {
            for slice in bytes.chunks(self.chunk_size) {
                self.compressor.compress(slice, &mut compressed);
            }
        } else {
            self.compressor.compress(&bytes, &mut compressed);
        }
        self.data.write_bytes(&compressed)?;
        self.document_base += documents as u32;
        self.field_counts.clear();
        self.end_offsets.clear();
        Ok(())
    }
}

/// `compressionMode.newCompressor()`, which the writer keeps for its
/// lifetime.
enum ChunkCompressor {
    /// `LZ4FastCompressor`, whose hash table is cleared per call.
    Fast,
    /// `DeflateCompressor(9)`.
    HighCompression(Box<LuceneHighCompressionCompressor>),
}

impl ChunkCompressor {
    fn new(mode: CompressionMode) -> Self {
        match mode {
            CompressionMode::Fast => Self::Fast,
            CompressionMode::HighCompression => Self::HighCompression(Box::default()),
        }
    }

    /// `compress(bytes, 0, bytes.length, out)`, appended to `output`.
    fn compress(&mut self, bytes: &[u8], output: &mut Vec<u8>) {
        match self {
            Self::Fast => lz4_compress(bytes, output),
            Self::HighCompression(compressor) => output.extend(compressor.compress(bytes)),
        }
    }
}

/// `saveInts`.
fn save_ints<Sink: Write>(values: &[u32], output: &mut CodecOutput<Sink>) -> Result<()> {
    if let [only] = values {
        return output.write_vint(only.cast_signed());
    }
    if values.iter().all(|value| *value == values[0]) {
        output.write_vint(0)?;
        return output.write_vint(values[0].cast_signed());
    }
    let maximum = values
        .iter()
        .fold(0u64, |all, value| all | u64::from(*value));
    let bits = bits_required(maximum);
    output.write_vint(bits.cast_signed())?;
    let values: Vec<u64> = values.iter().map(|value| u64::from(*value)).collect();
    write_packed(output, &values, bits)
}

/// `CompressingStoredFieldsIndexWriter`.
struct ChunkIndex<Sink: Write> {
    output: CodecOutput<Sink>,
    total_documents: u32,
    block_documents: u32,
    first_start: Option<u64>,
    maximum_start: u64,
    document_deltas: Vec<u32>,
    start_deltas: Vec<u64>,
}

impl<Sink: Write> ChunkIndex<Sink> {
    const fn new(output: CodecOutput<Sink>) -> Self {
        Self {
            output,
            total_documents: 0,
            block_documents: 0,
            first_start: None,
            maximum_start: 0,
            document_deltas: Vec::new(),
            start_deltas: Vec::new(),
        }
    }

    fn write_index(&mut self, documents: u32, start: u64) -> Result<()> {
        if self.document_deltas.len() == INDEX_BLOCK_SIZE {
            self.write_block()?;
        }
        if self.first_start.is_none() {
            self.first_start = Some(start);
            self.maximum_start = start;
        }
        self.document_deltas.push(documents);
        self.start_deltas.push(start - self.maximum_start);
        self.block_documents += documents;
        self.total_documents += documents;
        self.maximum_start = start;
        Ok(())
    }

    fn write_block(&mut self) -> Result<()> {
        let chunks = self.document_deltas.len();
        self.output.write_vint(chunks as i32)?;
        let average_documents: i64 = if chunks == 1 {
            0
        } else {
            // `Math.round((float) (blockDocs - lastDelta) / (chunks - 1))`.
            let last = self.block_documents - self.document_deltas[chunks - 1];
            java_float_quotient_rounded(last, chunks - 1)
        };
        self.output
            .write_vint((self.total_documents - self.block_documents).cast_signed())?;
        self.output.write_vint(average_documents as i32)?;
        let mut base = 0i64;
        let mut deltas = Vec::with_capacity(chunks);
        for (at, delta) in self.document_deltas.iter().enumerate() {
            // `int` arithmetic, widened.
            let value =
                (base as i32).wrapping_sub((average_documents as i32).wrapping_mul(at as i32));
            deltas.push(zig_zag_encode(i64::from(value)).cast_unsigned());
            base += i64::from(*delta);
        }
        self.write_packed_block(&deltas)?;

        let first = self.first_start.unwrap_or(0);
        self.output.write_vlong(first.cast_signed())?;
        let average_size: i64 = if chunks == 1 {
            0
        } else {
            (self.maximum_start - first).cast_signed() / (chunks as i64 - 1)
        };
        self.output.write_vlong(average_size)?;
        let mut start = 0i64;
        let mut deltas = Vec::with_capacity(chunks);
        for (at, delta) in self.start_deltas.iter().enumerate() {
            start += delta.cast_signed();
            deltas.push(zig_zag_encode(start - average_size * at as i64).cast_unsigned());
        }
        self.write_packed_block(&deltas)?;

        self.block_documents = 0;
        self.first_start = None;
        self.document_deltas.clear();
        self.start_deltas.clear();
        Ok(())
    }

    fn write_packed_block(&mut self, values: &[u64]) -> Result<()> {
        let bits = bits_required(values.iter().fold(0, |all, value| all | value));
        self.output.write_vint(bits.cast_signed())?;
        write_packed(&mut self.output, values, bits)
    }

    fn finish(mut self) -> Result<Sink> {
        if !self.document_deltas.is_empty() {
            self.write_block()?;
        }
        self.output.write_vint(0)?;
        Ok(self.output.into_inner())
    }
}

/// `Math.round((float) numerator / denominator)`: the float quotient, then
/// the floor of it plus one half.
#[expect(
    clippy::cast_precision_loss,
    reason = "a block holds at most 1024 chunks of 128 documents: both are exact floats"
)]
fn java_float_quotient_rounded(numerator: u32, denominator: usize) -> i64 {
    let quotient = numerator as f32 / denominator as f32;
    (f64::from(quotient) + 0.5).floor() as i64
}

/// `LZ4.MIN_MATCH`.
const MINIMUM_MATCH: usize = 4;
/// `LZ4.MAX_DISTANCE`.
const MAXIMUM_DISTANCE: usize = 1 << 16;
/// `LZ4.LAST_LITERALS`.
const LAST_LITERALS: usize = 5;
/// `LZ4.MEMORY_USAGE`.
const MEMORY_USAGE: u32 = 14;

/// `LZ4.compress` with a cleared `HashTable`.
pub(crate) fn lz4_compress(bytes: &[u8], output: &mut Vec<u8>) {
    let length = bytes.len();
    let mut anchor = 0usize;
    if length > LAST_LITERALS + MINIMUM_MATCH {
        let limit = length - LAST_LITERALS;
        let match_limit = limit - MINIMUM_MATCH;
        let bits_per_offset = bits_required((length - LAST_LITERALS) as u64);
        let bits_per_offset_log = 32 - (bits_per_offset - 1).leading_zeros();
        let hash_log = MEMORY_USAGE + 3 - bits_per_offset_log;
        let mut table = vec![0usize; 1 << hash_log];
        let mut offset = 1usize;
        'main: while offset <= limit {
            let reference;
            loop {
                if offset >= match_limit {
                    break 'main;
                }
                let value = read_int(bytes, offset);
                let hash = (value.wrapping_mul(-1_640_531_535).cast_unsigned() >> (32 - hash_log))
                    as usize;
                let candidate = table[hash];
                table[hash] = offset;
                if offset - candidate < MAXIMUM_DISTANCE && read_int(bytes, candidate) == value {
                    reference = candidate;
                    break;
                }
                offset += 1;
            }
            let mut common = 0;
            while offset + MINIMUM_MATCH + common < limit
                && bytes[reference + MINIMUM_MATCH + common]
                    == bytes[offset + MINIMUM_MATCH + common]
            {
                common += 1;
            }
            let match_length = MINIMUM_MATCH + common;
            encode_sequence(bytes, anchor, reference, offset, match_length, output);
            offset += match_length;
            anchor = offset;
        }
    }
    let literal_length = length - anchor;
    let token = (literal_length.min(0x0f) << 4) as u8;
    encode_literals(bytes, token, anchor, literal_length, output);
}

/// `LZ4.readInt`: big-endian.
fn read_int(bytes: &[u8], at: usize) -> i32 {
    i32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn encode_length(mut length: usize, output: &mut Vec<u8>) {
    while length >= 0xff {
        output.push(0xff);
        length -= 0xff;
    }
    output.push(length as u8);
}

fn encode_literals(bytes: &[u8], token: u8, anchor: usize, length: usize, output: &mut Vec<u8>) {
    output.push(token);
    if length >= 0x0f {
        encode_length(length - 0x0f, output);
    }
    output.extend_from_slice(&bytes[anchor..anchor + length]);
}

fn encode_sequence(
    bytes: &[u8],
    anchor: usize,
    reference: usize,
    offset: usize,
    match_length: usize,
    output: &mut Vec<u8>,
) {
    let literal_length = offset - anchor;
    let token = ((literal_length.min(0x0f) << 4) | (match_length - 4).min(0x0f)) as u8;
    encode_literals(bytes, token, anchor, literal_length, output);
    let distance = offset - reference;
    output.push(distance as u8);
    output.push((distance >> 8) as u8);
    if match_length >= MINIMUM_MATCH + 0x0f {
        encode_length(match_length - 0x0f - MINIMUM_MATCH, output);
    }
}
