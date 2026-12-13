//! Stored fields read back: `Lucene40`'s uncompressed records, or the
//! chunks of `CompressingStoredFieldsFormat` (`Lucene41StoredFields`, and
//! `compressingCodec`'s Deflate variant).

use std::io::Cursor;

use super::SegmentFiles;
use super::bytes::ByteInput;
use crate::error::{Error, Result};
use crate::index::lucene::read::Reader;
use crate::index::lucene::term_lookup::compressed::{StoredChunks, read_all_chunks};
use crate::index::lucene::writer::StoredValue;

/// One document's stored fields, in the order it stored them.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredDocument {
    /// `(field number, value)`.
    pub fields: Vec<(i32, StoredValue)>,
}

/// One chunk of a compressed `.fdt`, as `CompressingStoredFieldsReader`'s
/// chunk iterator sees it — what a merge may copy without decompressing.
#[derive(Clone, Debug)]
pub struct StoredChunk {
    /// The first document it holds.
    pub base: i32,
    /// Each document's stored-field count.
    pub field_counts: Vec<u32>,
    /// Each document's record length.
    pub lengths: Vec<u32>,
    /// The compressed bytes, exactly as the file holds them.
    pub compressed: Vec<u8>,
}

/// `Lucene40StoredFieldsWriter`'s type bits.
const FIELD_IS_BINARY: u8 = 1 << 1;
const NUMERIC_MASK: u8 = 7 << 3;
const NUMERIC_INT: u8 = 1 << 3;
const NUMERIC_LONG: u8 = 2 << 3;
const NUMERIC_FLOAT: u8 = 3 << 3;
const NUMERIC_DOUBLE: u8 = 4 << 3;

impl SegmentFiles {
    /// Every document's stored fields, deleted ones included.
    ///
    /// # Errors
    ///
    /// A malformed `.fdx` or `.fdt`.
    pub fn stored_documents(&self) -> Result<Vec<StoredDocument>> {
        if let Some(chunks) = StoredChunks::of_codec(&self.codec_name) {
            let mut documents = Vec::new();
            for chunk in self.compressed_chunks_decoded(chunks)? {
                let mut offset = 0usize;
                for (count, length) in chunk.field_counts.iter().zip(&chunk.lengths) {
                    let length = *length as usize;
                    let record = chunk
                        .bytes
                        .get(offset..offset + length)
                        .ok_or_else(|| malformed("a stored record past its chunk"))?;
                    offset += length;
                    documents.push(read_compressed_record(record, *count as usize)?);
                }
            }
            return Ok(documents);
        }
        let (index_name, index) = self.required("fdx")?;
        let (data_name, data) = self.required("fdt")?;
        let mut index = ByteInput::new(index_name, index);
        index.header("Lucene40StoredFieldsIndex", 0, 0)?;
        let mut input = ByteInput::new(data_name, data);
        input.header("Lucene40StoredFieldsData", 0, 0)?;
        let count = usize::try_from(self.document_count).unwrap_or(0);
        let mut documents = Vec::with_capacity(count.min(index.length() / 8).min(1 << 20));
        for _ in 0..count {
            let pointer = usize::try_from(index.long()?).map_err(|_| index.malformed("pointer"))?;
            input.seek(pointer)?;
            documents.push(read_lucene40_record(&mut input)?);
        }
        Ok(documents)
    }

    /// The compressed chunks as the file holds them, with the file's chunk
    /// size; `None` for a segment whose codec stores uncompressed.
    ///
    /// # Errors
    ///
    /// A malformed `.fdt`.
    pub fn stored_chunks(&self) -> Result<Option<(usize, Vec<StoredChunk>)>> {
        let Some(chunks) = StoredChunks::of_codec(&self.codec_name) else {
            return Ok(None);
        };
        let (name, data) = self.required("fdt")?;
        let mut reader = Reader::new(Cursor::new(data), name, data.len() as u64);
        let (chunk_size, read) = read_all_chunks(chunks, &mut reader).map_err(lucene)?;
        let mut copied = Vec::with_capacity(read.len());
        for chunk in read {
            let start = usize::try_from(chunk.compressed_start).unwrap_or(usize::MAX);
            let end = usize::try_from(chunk.compressed_end).unwrap_or(usize::MAX);
            copied.push(StoredChunk {
                base: chunk.base,
                field_counts: chunk.field_counts,
                lengths: chunk.lengths,
                compressed: data
                    .get(start..end)
                    .ok_or_else(|| malformed("a chunk past its file"))?
                    .to_vec(),
            });
        }
        Ok(Some((chunk_size, copied)))
    }

    fn compressed_chunks_decoded(
        &self,
        chunks: StoredChunks,
    ) -> Result<Vec<crate::index::lucene::term_lookup::compressed::ReadChunk>> {
        let (name, data) = self.required("fdt")?;
        let mut reader = Reader::new(Cursor::new(data), name, data.len() as u64);
        Ok(read_all_chunks(chunks, &mut reader).map_err(lucene)?.1)
    }
}

/// One `Lucene40StoredFieldsReader.visitDocument` record at the cursor: a
/// `VInt` field count, then per field its number, its bits byte and the
/// value (`lucene-4-7-codec.md` §5.2).
pub(crate) fn read_lucene40_record(input: &mut ByteInput<'_>) -> Result<StoredDocument> {
    let fields = input.length_vint()?;
    // Every field costs at least two bytes, so the reservation is bounded
    // by the record.
    let mut stored = Vec::with_capacity(fields.min(input.length() / 2));
    for _ in 0..fields {
        let number = input.vint()?;
        let bits = input.byte()?;
        let value = match bits & NUMERIC_MASK {
            NUMERIC_INT => StoredValue::Integer(input.int()?),
            NUMERIC_LONG => StoredValue::Long(input.long()?),
            NUMERIC_FLOAT => StoredValue::Float(f32::from_bits(input.int()? as u32)),
            NUMERIC_DOUBLE => StoredValue::Double(f64::from_bits(input.long()? as u64)),
            0 => {
                let length = input.length_vint()?;
                let bytes = input.take(length)?;
                if bits & FIELD_IS_BINARY != 0 {
                    StoredValue::Binary(bytes.to_vec())
                } else {
                    StoredValue::Text(String::from_utf8_lossy(bytes).into_owned())
                }
            }
            other => return Err(input.malformed(format!("stored type bits {other}"))),
        };
        stored.push((number, value));
    }
    Ok(StoredDocument { fields: stored })
}

/// One compressed record: `count` fields, each a `VLong` of the number and
/// the type, then the value.
pub(crate) fn read_compressed_record(record: &[u8], count: usize) -> Result<StoredDocument> {
    let mut input = ByteInput::new("a stored record", record);
    let mut fields = Vec::with_capacity(count.min(record.len()));
    for _ in 0..count {
        let info = input.vlong()?;
        let number = i32::try_from(info >> 3).map_err(|_| input.malformed("field number"))?;
        let value = match info & 7 {
            0 => StoredValue::Text(input.string()?),
            1 => {
                let length = input.length_vint()?;
                StoredValue::Binary(input.take(length)?.to_vec())
            }
            2 => StoredValue::Integer(input.int()?),
            3 => StoredValue::Float(f32::from_bits(input.int()? as u32)),
            4 => StoredValue::Long(input.long()?),
            5 => StoredValue::Double(f64::from_bits(input.long()? as u64)),
            other => return Err(input.malformed(format!("stored type {other}"))),
        };
        fields.push((number, value));
    }
    Ok(StoredDocument { fields })
}

fn malformed(details: &str) -> Error {
    Error::InvalidFormat {
        details: details.to_owned(),
    }
}

#[allow(clippy::needless_pass_by_value, reason = "a map_err adapter")]
fn lucene(error: crate::index::lucene::read::LuceneReadError) -> Error {
    Error::InvalidFormat {
        details: error.to_string(),
    }
}
