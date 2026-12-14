//! `CompressingStoredFieldsReader`, for the two configurations of
//! `CompressingStoredFieldsFormat` Oak's codecs write: `Lucene46Codec`'s
//! `Lucene41StoredFieldsFormat` (LZ4 chunks of 16 KiB) — Lucene's default,
//! and so what Oak writes for a definition that is not fulltext-enabled —
//! and `compressingCodec`'s `("Lucene41", HIGH_COMPRESSION, 1024)`, whose
//! chunks are each a `VInt` length and a zlib stream.
//!
//! This module decodes `.fdt`: its header and one chunk at a time. A chunk's
//! compressed length is not recorded, only what it decompresses to, so
//! decompressing is how the next chunk is found by a walk ([`read_all_chunks`],
//! the merge's); the search reader (`search::reader::segment::stored_fields`)
//! locates a document's chunk through `.fdx` instead and reads that one.

use std::io::{Read, Seek};

use crate::index::lucene::codec_header::read_codec_header;
use crate::index::lucene::read::{LuceneReadError, LuceneResult, Reader};
use crate::zlib::{InflateOutcome, Wrapper, inflate};

/// `CompressingStoredFieldsWriter.MAX_DOCUMENTS_PER_CHUNK`.
const MAX_DOCUMENTS_PER_CHUNK: u64 = 128;

/// The stored-fields configuration of a segment's codec.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StoredChunks {
    /// `Lucene41StoredFieldsFormat`: `FAST`, LZ4.
    Lz4,
    /// `compressingCodec`'s: `HIGH_COMPRESSION`, Deflate.
    Deflate,
}

impl StoredChunks {
    /// The compressed stored fields of the codec `segments_N` names.
    pub(crate) fn of_codec(codec_name: &str) -> Option<Self> {
        match codec_name {
            "Lucene46" => Some(Self::Lz4),
            "compressingCodec" => Some(Self::Deflate),
            _ => None,
        }
    }

    /// `formatName + CODEC_SFX_DAT`.
    pub(crate) const fn data_codec_name(self) -> &'static str {
        match self {
            Self::Lz4 => "Lucene41StoredFieldsData",
            Self::Deflate => "Lucene41Data",
        }
    }

    /// `formatName + CODEC_SFX_IDX`.
    pub(crate) const fn index_codec_name(self) -> &'static str {
        match self {
            Self::Lz4 => "Lucene41StoredFieldsIndex",
            Self::Deflate => "Lucene41Index",
        }
    }

    /// The most one compressed byte can decompress to: LZ4's 255-fold, or
    /// Deflate's 1032-fold.
    const fn expansion_bound(self) -> u64 {
        match self {
            Self::Lz4 => 255,
            Self::Deflate => 1032,
        }
    }

    /// `decompress`, reading exactly what one `compress` call wrote and
    /// producing `length` bytes.
    fn decompress<Source: Read + Seek>(
        self,
        data: &mut Reader<Source>,
        length: usize,
    ) -> LuceneResult<Vec<u8>> {
        match self {
            Self::Lz4 => lz4_decompress(data, length),
            Self::Deflate => deflate_decompress(data, length),
        }
    }
}

/// The text of stored field `number` for each of `documents` (ascending)
/// that holds one, from a `.fdt` positioned at its start, walking the
/// chunks in order: the chunk walk the search reader's random access
/// (`search::reader::segment::stored_fields`) is checked against.
#[cfg(test)]
pub(super) fn stored_texts<Source: Read + Seek>(
    chunks: StoredChunks,
    data: &mut Reader<Source>,
    documents: &[i32],
    number: i32,
) -> LuceneResult<std::collections::BTreeMap<i32, String>> {
    use crate::index::lucene::writer::StoredValue;
    let (version, chunk_size) = read_data_header(chunks, data)?;
    let mut found = std::collections::BTreeMap::new();
    while data.remaining()? > 0 {
        let chunk = read_chunk(chunks, data, version, chunk_size)?;
        let mut offset = 0usize;
        for (at, (count, length)) in chunk.field_counts.iter().zip(&chunk.lengths).enumerate() {
            let document = chunk
                .base
                .saturating_add(i32::try_from(at).unwrap_or(i32::MAX));
            let length = *length as usize;
            let record = chunk.bytes.get(offset..offset + length).unwrap_or_default();
            offset += length;
            if !documents.contains(&document) {
                continue;
            }
            let stored = crate::index::lucene::segment_reader::read_compressed_record(
                record,
                *count as usize,
            )
            .map_err(|error| malformed(data, &error.to_string()))?;
            let text = stored
                .fields
                .into_iter()
                .find_map(|(field, value)| match value {
                    StoredValue::Text(text) if field == number => Some(text),
                    _ => None,
                });
            if let Some(text) = text {
                found.insert(document, text);
            }
        }
    }
    Ok(found)
}

/// One chunk of a compressed `.fdt`, read whole.
pub(crate) struct ReadChunk {
    /// The first document it holds.
    pub(crate) base: i32,
    /// Each document's stored-field count.
    pub(crate) field_counts: Vec<u32>,
    /// Each document's record length.
    pub(crate) lengths: Vec<u32>,
    /// The documents' records, decompressed and concatenated.
    pub(crate) bytes: Vec<u8>,
    /// Where the chunk's compressed bytes start in `.fdt`, after its header.
    pub(crate) compressed_start: u64,
    /// Where they end.
    pub(crate) compressed_end: u64,
}

/// Every chunk of a compressed `.fdt` positioned at its start, with the
/// file's chunk size.
pub(crate) fn read_all_chunks<Source: Read + Seek>(
    chunks: StoredChunks,
    data: &mut Reader<Source>,
) -> LuceneResult<(usize, Vec<ReadChunk>)> {
    let (version, chunk_size) = read_data_header(chunks, data)?;
    let mut read = Vec::new();
    while data.remaining()? > 0 {
        read.push(read_chunk(chunks, data, version, chunk_size)?);
    }
    Ok((chunk_size, read))
}

/// `.fdt`'s header at the start of `data`: the codec header, then — from
/// `VERSION_BIG_CHUNKS` (1) on — the chunk size, then the packed-ints
/// version. Answers the format version and the chunk size (`0` before
/// version 1, which never slices).
pub(crate) fn read_data_header<Source: Read + Seek>(
    chunks: StoredChunks,
    data: &mut Reader<Source>,
) -> LuceneResult<(i32, usize)> {
    let header = read_codec_header(data, chunks.data_codec_name(), 0, 1)?;
    let chunk_size = if header.version >= 1 {
        usize::try_from(data.read_variable_int()?).unwrap_or(0)
    } else {
        0
    };
    let _packed_version = data.read_variable_int()?;
    Ok((header.version, chunk_size))
}

/// The chunk `data` is positioned at, read and decompressed whole: its
/// first document and count, the `saveInts` field counts and lengths, then
/// the compressed bytes — in `chunk_size` slices when `version >= 1` and
/// the chunk is at least twice that (`CompressingStoredFieldsReader`).
pub(crate) fn read_chunk<Source: Read + Seek>(
    chunks: StoredChunks,
    data: &mut Reader<Source>,
    version: i32,
    chunk_size: usize,
) -> LuceneResult<ReadChunk> {
    let base = data.read_variable_int()?;
    let count = usize::try_from(data.read_variable_int()?).unwrap_or(0);
    // A chunk of documents that store nothing can be a handful of bytes
    // (two all-equal `saveInts` and an empty piece), so the count is bounded
    // by the bytes left or by the writer's `MAX_DOCUMENTS_PER_CHUNK`,
    // whichever is larger: at the end of a file the first alone would
    // refuse Lucene's own last chunk.
    let bound = data.remaining()?.max(MAX_DOCUMENTS_PER_CHUNK);
    if base < 0 || count == 0 || u64::try_from(count).unwrap_or(u64::MAX) > bound {
        return Err(malformed(
            data,
            "a chunk of no or implausibly many documents",
        ));
    }
    let field_counts = read_ints(data, count)?;
    let lengths = read_ints(data, count)?;
    let total: u64 = lengths.iter().map(|length| u64::from(*length)).sum();
    // Neither compressor expands past its bound; anything more is not this
    // format.
    if total > data.remaining()?.saturating_mul(chunks.expansion_bound()) {
        return Err(malformed(data, "a chunk longer than its file can hold"));
    }
    let total = usize::try_from(total).unwrap_or(usize::MAX);
    let compressed_start = data.position()?;
    let bytes = if version >= 1 && chunk_size > 0 && total >= 2 * chunk_size {
        let mut bytes = Vec::with_capacity(total.min(1 << 20));
        while bytes.len() < total {
            let slice = chunk_size.min(total - bytes.len());
            bytes.extend(chunks.decompress(data, slice)?);
        }
        bytes
    } else {
        chunks.decompress(data, total)?
    };
    let compressed_end = data.position()?;
    Ok(ReadChunk {
        base,
        field_counts,
        lengths,
        bytes,
        compressed_start,
        compressed_end,
    })
}

/// `saveInts` read back: one vint, an all-equal `0` and the value, or a
/// bit width and the packed values.
fn read_ints<Source: Read + Seek>(
    data: &mut Reader<Source>,
    count: usize,
) -> LuceneResult<Vec<u32>> {
    if count == 1 {
        return Ok(vec![data.read_variable_int()?.cast_unsigned()]);
    }
    let bits = data.read_variable_int()?;
    if bits == 0 {
        let value = data.read_variable_int()?.cast_unsigned();
        return Ok(vec![value; count]);
    }
    if !(1..=32).contains(&bits) {
        return Err(malformed(data, "a packed width beyond an int"));
    }
    let bits = bits.cast_unsigned() as usize;
    let byte_count = count
        .checked_mul(bits)
        .map(|total_bits| total_bits.div_ceil(8))
        .ok_or_else(|| malformed(data, "packed ints size overflow"))?;
    let remaining = usize::try_from(data.remaining()?).unwrap_or(usize::MAX);
    if byte_count > remaining {
        return Err(malformed(data, "packed ints past the end of the file"));
    }
    let packed = data.read_exact(byte_count)?;
    let mut values = Vec::with_capacity(count.min(1 << 20));
    let mut bit = 0usize;
    for _ in 0..count {
        let mut value = 0u32;
        for _ in 0..bits {
            value = (value << 1) | u32::from((packed[bit / 8] >> (7 - bit % 8)) & 1);
            bit += 1;
        }
        values.push(value);
    }
    Ok(values)
}

/// `LZ4.decompress`, producing exactly `length` bytes.
fn lz4_decompress<Source: Read + Seek>(
    data: &mut Reader<Source>,
    length: usize,
) -> LuceneResult<Vec<u8>> {
    let mut out: Vec<u8> = Vec::with_capacity(length.min(1 << 20));
    while out.len() < length {
        let token = data.read_byte()?;
        let mut literals = usize::from(token >> 4);
        if literals == 0x0f {
            literals += read_length(data)?;
        }
        if literals > length - out.len() {
            return Err(malformed(data, "LZ4 literals past the chunk's length"));
        }
        out.extend(data.read_exact(literals)?);
        if out.len() >= length {
            break;
        }
        let distance = usize::from(data.read_byte()?) | (usize::from(data.read_byte()?) << 8);
        let mut matched = usize::from(token & 0x0f);
        if matched == 0x0f {
            matched += read_length(data)?;
        }
        matched += 4;
        if distance == 0 || distance > out.len() || matched > length - out.len() {
            return Err(malformed(data, "an LZ4 match outside the chunk"));
        }
        let start = out.len() - distance;
        for at in 0..matched {
            out.push(out[start + at]);
        }
    }
    Ok(out)
}

/// `DeflateDecompressor`'s input: the `VInt` length `DeflateCompressor`
/// wrote — `0` for an empty chunk, which the walk must still step over —
/// then that many bytes of zlib stream, inflating to exactly `length`.
fn deflate_decompress<Source: Read + Seek>(
    data: &mut Reader<Source>,
    length: usize,
) -> LuceneResult<Vec<u8>> {
    let compressed_length = usize::try_from(data.read_variable_int()?).unwrap_or(usize::MAX);
    if compressed_length == 0 {
        if length != 0 {
            return Err(malformed(data, "an empty Deflate chunk that holds bytes"));
        }
        return Ok(Vec::new());
    }
    if u64::try_from(compressed_length).unwrap_or(u64::MAX) > data.remaining()? {
        return Err(malformed(data, "a Deflate chunk longer than its file"));
    }
    let compressed = data.read_exact(compressed_length)?;
    match inflate(&compressed, Wrapper::Zlib, length) {
        Ok(InflateOutcome::Finished { output, .. }) if output.len() == length => Ok(output),
        _ => Err(malformed(
            data,
            "a Deflate chunk that does not inflate to its length",
        )),
    }
}

fn read_length<Source: Read + Seek>(data: &mut Reader<Source>) -> LuceneResult<usize> {
    let mut length = 0usize;
    loop {
        let byte = data.read_byte()?;
        length += usize::from(byte);
        if byte != 0xff {
            return Ok(length);
        }
    }
}

fn malformed<Source: Read + Seek>(data: &mut Reader<Source>, details: &str) -> LuceneReadError {
    LuceneReadError::Malformed {
        file: data.file_name().to_owned(),
        offset: data.position().unwrap_or(0),
        details: details.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::{StoredChunks, stored_texts};
    use crate::index::lucene::compound::read_table_of_contents;
    use crate::index::lucene::read::Reader;

    /// Lucene 4.7.2's own `Lucene46` segment of 300 documents: three LZ4
    /// chunks, one sliced past 32 KiB around document 150.
    #[test]
    fn lucene_s_compressed_chunks_read_back() {
        let entries = include_bytes!("../../../../tests/fixtures/lucene-4-7-lucene46-codec/_0.cfe");
        let data = include_bytes!("../../../../tests/fixtures/lucene-4-7-lucene46-codec/_0.cfs");
        let mut table_reader =
            Reader::new(Cursor::new(&entries[..]), "_0.cfe", entries.len() as u64);
        let table = read_table_of_contents(&mut table_reader, data.len() as i64).unwrap();
        let entry = table.entry("_0.fdt").unwrap();
        let start = usize::try_from(entry.offset).unwrap();
        let end = start + usize::try_from(entry.length).unwrap();
        let fdt = &data[start..end];
        let mut reader = Reader::new(Cursor::new(fdt), "_0.fdt", fdt.len() as u64);
        let wanted = [0, 127, 128, 150, 151, 299];
        let texts = stored_texts(StoredChunks::Lz4, &mut reader, &wanted, 0).unwrap();
        let expected: Vec<String> = wanted
            .iter()
            .map(|document| format!("/content/node/{document}"))
            .collect();
        assert_eq!(texts.into_values().collect::<Vec<_>>(), expected);
    }

    /// Lucene 4.7.2's own `compressingCodec` segment of 12000 documents:
    /// Deflate chunks of 1 KiB, one sliced past 2 KiB around document 150,
    /// and chunks of 128 documents storing nothing, whose `VInt` 0 the walk
    /// steps over.
    #[test]
    fn lucene_s_deflate_chunks_read_back() {
        let entries =
            include_bytes!("../../../../tests/fixtures/lucene-4-7-compressing-codec/_0.cfe");
        let data = include_bytes!("../../../../tests/fixtures/lucene-4-7-compressing-codec/_0.cfs");
        let mut table_reader =
            Reader::new(Cursor::new(&entries[..]), "_0.cfe", entries.len() as u64);
        let table = read_table_of_contents(&mut table_reader, data.len() as i64).unwrap();
        let entry = table.entry("_0.fdt").unwrap();
        let start = usize::try_from(entry.offset).unwrap();
        let end = start + usize::try_from(entry.length).unwrap();
        let fdt = &data[start..end];
        let mut reader = Reader::new(Cursor::new(fdt), "_0.fdt", fdt.len() as u64);
        let wanted = [0, 150, 400, 999, 1000, 1299, 1300, 11_999];
        let texts = stored_texts(StoredChunks::Deflate, &mut reader, &wanted, 0).unwrap();
        let expected: Vec<String> = [0, 150, 400, 999, 1300, 11_999]
            .iter()
            .map(|document| format!("/content/node/{document}"))
            .collect();
        assert_eq!(texts.into_values().collect::<Vec<_>>(), expected);
    }

    #[test]
    fn corrupt_large_chunk_length_fails_without_upfront_oom() {
        use crate::index::lucene::codec::data_output::CodecOutput;

        let mut fdt = CodecOutput::new(Vec::new());
        fdt.write_header("Lucene41StoredFieldsData", 1)
            .expect("header");
        fdt.write_vint(1024).expect("chunk size");
        fdt.write_vint(1).expect("packed version");
        // Chunk with base=0, count=1, field_counts=[1], length=100_000_000,
        // and ~400_000 trailing dummy bytes so expansion_bound (255) passes
        // but decompress immediately hits invalid LZ4 data without allocating 100MB.
        fdt.write_vint(0).expect("base");
        fdt.write_vint(1).expect("count");
        fdt.write_vint(1).expect("field_counts");
        fdt.write_vint(100_000_000).expect("length");
        // Token 0x10 -> 1 literal, 0-distance match -> immediate error
        let mut payload = vec![0x10, b'a', 0, 0];
        payload.resize(400_000, 0);
        fdt.write_bytes(&payload).expect("payload");
        let bytes = fdt.into_inner();
        let mut reader = Reader::new(Cursor::new(&bytes), "_0.fdt", bytes.len() as u64);
        assert!(super::read_all_chunks(StoredChunks::Lz4, &mut reader).is_err());
    }

    #[test]
    fn read_ints_rejects_multiplication_overflow_and_oversized_capacity() {
        // bits = 32, count = usize::MAX / 4 -> checked_mul overflows instead of wrapping
        let bytes = [32u8, 0, 0, 0];
        let mut reader = Reader::new(Cursor::new(&bytes), "_0.fdt", bytes.len() as u64);
        assert!(super::read_ints(&mut reader, usize::MAX / 4).is_err());

        // bits = 32, count = 1_000_000, only 4 bytes remain -> rejected before Vec::with_capacity(1_000_000)
        let mut reader = Reader::new(Cursor::new(&bytes), "_0.fdt", bytes.len() as u64);
        assert!(super::read_ints(&mut reader, 1_000_000).is_err());
    }
}
