//! `document(doc)`: every stored field of one document, read by random
//! access (QI §5.13 gap 7) in the format the segment's codec selects
//! (`lucene-4-7-codec.md` §3.4):
//!
//! * `oakCodec` — `Lucene40StoredFieldsReader` (§5): `.fdx` is a `Long`
//!   per document, the record's offset in `.fdt`;
//! * `Lucene46` and `compressingCodec` — `CompressingStoredFieldsReader`:
//!   `CompressingStoredFieldsIndexReader` decodes `.fdx`'s blocks of chunk
//!   document bases and start pointers (each a block value plus an average
//!   times the chunk's place plus a zig-zag delta, packed), the document's
//!   chunk is found by binary search and read whole, and its record cut
//!   out.
//!
//! Records are decoded by `segment_reader`'s record readers and chunks by
//! `term_lookup::compressed`'s, so each format has one decoder. Every
//! pointer is checked against `.fdt`'s length and every count against
//! `maxDoc` or the file before it drives a read or an allocation.

use std::cell::RefCell;
use std::io::{Read, Seek};

use super::field_infos::FieldInfos;
use super::{SegmentFiles, from_lucene, from_record};
use crate::index::lucene::codec_header::{header_length, read_codec_header};
use crate::index::lucene::read::Reader;
use crate::index::lucene::search::api::SearchError;
use crate::index::lucene::segment_reader::{
    ByteInput, StoredDocument, packed_length, read_compressed_record, read_lucene40_record, unpack,
    zig_zag_decode,
};
use crate::index::lucene::segments::SegmentEntry;
use crate::index::lucene::term_lookup::compressed::{
    ReadChunk, StoredChunks, read_chunk, read_data_header,
};

/// `Lucene40StoredFieldsWriter.CODEC_NAME_IDX`.
const LUCENE40_INDEX: &str = "Lucene40StoredFieldsIndex";
/// `Lucene40StoredFieldsWriter.CODEC_NAME_DAT`.
const LUCENE40_DATA: &str = "Lucene40StoredFieldsData";

/// `PackedInts.VERSION_START` and `VERSION_BYTE_ALIGNED`, the versions
/// `PackedInts.checkVersion` accepts in 4.7.2.
const PACKED_VERSION_START: i32 = 0;
const PACKED_VERSION_BYTE_ALIGNED: i32 = 1;

/// The stored-fields format of a codec `segments_N` names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StoredFormat {
    /// `Lucene40StoredFieldsFormat`.
    Lucene40,
    /// A `CompressingStoredFieldsFormat`.
    Compressing(StoredChunks),
}

impl StoredFormat {
    /// The codecs of `oak-lucene`'s registration that can have written a
    /// segment holding documents (`lucene-4-7-codec.md` §3.4); `Lucene40`
    /// to `Lucene45` can only read, and any other name fails
    /// `Codec.forName`.
    fn of_codec(codec_name: &str) -> Option<Self> {
        match codec_name {
            "oakCodec" => Some(Self::Lucene40),
            _ => StoredChunks::of_codec(codec_name).map(Self::Compressing),
        }
    }
}

/// One segment's stored-fields reader.
pub(crate) struct StoredFieldsReader {
    format: Format,
    max_doc: i32,
}

enum Format {
    Lucene40 {
        /// `.fdx`'s header length: document `n`'s pointer is at
        /// `index_start + 8n`.
        index_start: u64,
        /// `.fdt`'s header length, the lowest valid record offset.
        data_start: u64,
    },
    Compressing {
        chunks: StoredChunks,
        version: i32,
        chunk_size: usize,
        /// Per chunk, its first document and its start in `.fdt`, in
        /// `.fdx` order.
        index: Vec<(i32, i64)>,
        /// The last chunk read, by start pointer.
        cached: RefCell<Option<(u64, ReadChunk)>>,
    },
}

impl StoredFieldsReader {
    /// Opens the segment's stored fields: both headers, and for a
    /// compressing format the whole chunk index.
    ///
    /// # Errors
    ///
    /// A codec that cannot have written the segment, a missing or
    /// malformed `.fdx` or `.fdt`, or an index whose document count is not
    /// the segment's.
    pub(crate) fn open(
        files: &SegmentFiles<'_>,
        entry: &SegmentEntry,
    ) -> Result<Self, SearchError> {
        let max_doc = entry.info.document_count;
        let format = StoredFormat::of_codec(&entry.codec_name).ok_or_else(|| {
            SearchError::Corrupt(format!(
                "segment {} names codec {}, which cannot have written a segment holding \
                 documents",
                entry.name, entry.codec_name
            ))
        })?;
        let format = match format {
            StoredFormat::Lucene40 => open_lucene40(files, &entry.name, max_doc)?,
            StoredFormat::Compressing(chunks) => open_compressing(files, chunks, max_doc)?,
        };
        Ok(Self { format, max_doc })
    }

    /// Every stored field of `doc` (`0 <= doc < maxDoc`), in stored order.
    ///
    /// # Errors
    ///
    /// A malformed `.fdx` or `.fdt`, or a record naming a field `.fnm`
    /// does not have.
    pub(crate) fn document(
        &self,
        files: &SegmentFiles<'_>,
        field_infos: &FieldInfos,
        doc: i32,
    ) -> Result<StoredDocument, SearchError> {
        let document = match &self.format {
            Format::Lucene40 {
                index_start,
                data_start,
            } => self.lucene40_document(files, *index_start, *data_start, doc)?,
            Format::Compressing {
                chunks,
                version,
                chunk_size,
                index,
                cached,
            } => {
                let at = index.partition_point(|(base, _)| *base <= doc);
                let start = at
                    .checked_sub(1)
                    .and_then(|at| u64::try_from(index[at].1).ok())
                    .ok_or_else(|| corrupt(format!("no chunk of .fdx holds document {doc}")))?;
                let mut cached = cached.borrow_mut();
                if cached.as_ref().is_none_or(|(at, _)| *at != start) {
                    let mut data = files.required(".fdt")?;
                    if start > data.length() {
                        return Err(corrupt(format!(
                            "a chunk start {start} past {} bytes of .fdt",
                            data.length()
                        )));
                    }
                    data.seek(start).map_err(from_lucene)?;
                    let chunk = read_chunk(*chunks, &mut data, *version, *chunk_size)
                        .map_err(from_lucene)?;
                    *cached = Some((start, chunk));
                }
                let (_, chunk) = cached.as_ref().expect("the chunk was just read");
                self.compressed_document(chunk, doc)?
            }
        };
        // `fieldInfos.fieldInfo(fieldNumber)` is `null` for a number the
        // segment does not have, which the visitor then dereferences.
        if let Some((number, _)) = document
            .fields
            .iter()
            .find(|(number, _)| field_infos.by_number(*number).is_none())
        {
            return Err(corrupt(format!(
                "document {doc} stores field number {number}, which .fnm does not have"
            )));
        }
        Ok(document)
    }

    /// `Lucene40StoredFieldsReader.visitDocument`: the pointer, then the
    /// record up to the next document's pointer (or the file's end).
    fn lucene40_document(
        &self,
        files: &SegmentFiles<'_>,
        index_start: u64,
        data_start: u64,
        doc: i32,
    ) -> Result<StoredDocument, SearchError> {
        let mut index = files.required(".fdx")?;
        let mut data = files.required(".fdt")?;
        let at = index_start + 8 * u64::from(doc.unsigned_abs());
        index.seek(at).map_err(from_lucene)?;
        let pointer = index.read_long().map_err(from_lucene)?;
        let end = if doc + 1 < self.max_doc {
            index.read_long().map_err(from_lucene)?
        } else {
            i64::try_from(data.length()).unwrap_or(i64::MAX)
        };
        let (Ok(pointer), Ok(end)) = (u64::try_from(pointer), u64::try_from(end)) else {
            return Err(corrupt(format!(
                "a negative .fdx pointer for document {doc}"
            )));
        };
        if pointer < data_start || end < pointer || end > data.length() {
            return Err(corrupt(format!(
                "document {doc}'s record {pointer}..{end} is outside {} bytes of .fdt",
                data.length()
            )));
        }
        data.seek(pointer).map_err(from_lucene)?;
        let length = usize::try_from(end - pointer).unwrap_or(usize::MAX);
        let record = data.read_exact(length).map_err(from_lucene)?;
        let name = data.file_name().to_owned();
        let mut input = ByteInput::new(&name, &record);
        read_lucene40_record(&mut input).map_err(|error| from_record(&error))
    }

    /// `CompressingStoredFieldsReader.visitDocument` over the chunk read:
    /// its header checked against `doc` and `maxDoc`, then the document's
    /// record.
    fn compressed_document(
        &self,
        chunk: &ReadChunk,
        doc: i32,
    ) -> Result<StoredDocument, SearchError> {
        let documents = i32::try_from(chunk.lengths.len()).unwrap_or(i32::MAX);
        let end = chunk.base.checked_add(documents);
        if chunk.base > doc || end.is_none_or(|end| end <= doc || end > self.max_doc) {
            return Err(corrupt(format!(
                "Corrupted: docID={doc}, docBase={}, chunkDocs={documents}, numDocs={}",
                chunk.base, self.max_doc
            )));
        }
        let at = usize::try_from(doc - chunk.base).unwrap_or(usize::MAX);
        let offset: usize = chunk.lengths[..at]
            .iter()
            .map(|length| *length as usize)
            .sum();
        let length = chunk.lengths[at] as usize;
        let record = chunk
            .bytes
            .get(offset..offset.saturating_add(length))
            .ok_or_else(|| corrupt(format!("document {doc}'s record past its chunk")))?;
        read_compressed_record(record, chunk.field_counts[at] as usize)
            .map_err(|error| from_record(&error))
    }
}

fn corrupt(details: String) -> SearchError {
    SearchError::Corrupt(details)
}

/// `Lucene40StoredFieldsReader`'s constructor: both headers, and `.fdx`
/// holding exactly a pointer per document ("doc counts differ").
fn open_lucene40(
    files: &SegmentFiles<'_>,
    segment: &str,
    max_doc: i32,
) -> Result<Format, SearchError> {
    let mut index = files.required(".fdx")?;
    let mut data = files.required(".fdt")?;
    read_codec_header(&mut index, LUCENE40_INDEX, 0, 0).map_err(from_lucene)?;
    read_codec_header(&mut data, LUCENE40_DATA, 0, 0).map_err(from_lucene)?;
    let index_start = header_length(LUCENE40_INDEX) as u64;
    let data_start = header_length(LUCENE40_DATA) as u64;
    let size = index.length().saturating_sub(index_start) >> 3;
    if size != u64::try_from(max_doc).unwrap_or(u64::MAX) {
        return Err(corrupt(format!(
            "doc counts differ for segment {segment}: fieldsReader shows {size} but segmentInfo \
             shows {max_doc}"
        )));
    }
    Ok(Format::Lucene40 {
        index_start,
        data_start,
    })
}

/// `CompressingStoredFieldsReader`'s constructor: the index header, the
/// data header of the same version, and the chunk index.
fn open_compressing(
    files: &SegmentFiles<'_>,
    chunks: StoredChunks,
    max_doc: i32,
) -> Result<Format, SearchError> {
    let mut fdx = files.required(".fdx")?;
    let fdx_header =
        read_codec_header(&mut fdx, chunks.index_codec_name(), 0, 1).map_err(from_lucene)?;
    let mut data = files.required(".fdt")?;
    let (version, chunk_size) = read_data_header(chunks, &mut data).map_err(from_lucene)?;
    if version != fdx_header.version {
        return Err(corrupt(format!(
            "Version mismatch between stored fields index and data: {} != {version}",
            fdx_header.version
        )));
    }
    let index = read_chunk_index(&mut fdx, data.length(), max_doc)?;
    Ok(Format::Compressing {
        chunks,
        version,
        chunk_size,
        index,
        cached: RefCell::new(None),
    })
}

/// `CompressingStoredFieldsIndexReader`'s constructor, flattened: each
/// chunk's absolute first document and start pointer, computed as
/// `getStartPointer` computes them.
fn read_chunk_index<Source: Read + Seek>(
    reader: &mut Reader<Source>,
    fdt_length: u64,
    max_doc: i32,
) -> Result<Vec<(i32, i64)>, SearchError> {
    let packed_version = reader.read_variable_int().map_err(from_lucene)?;
    if !(PACKED_VERSION_START..=PACKED_VERSION_BYTE_ALIGNED).contains(&packed_version) {
        return Err(corrupt(format!("Unsupported version: {packed_version}")));
    }
    // Every chunk holds a document and occupies at least 4 bytes in `.fdt`
    // (`docBase`, `numBufferedDocs`, and two `saveInts` headers).
    let fdt_bound = usize::try_from(fdt_length / 4).unwrap_or(usize::MAX);
    let chunk_bound = usize::try_from(max_doc).unwrap_or(0).min(fdt_bound);
    let mut index = Vec::new();
    loop {
        let chunk_count = reader.read_variable_int().map_err(from_lucene)?;
        if chunk_count == 0 {
            break;
        }
        let chunk_count = usize::try_from(chunk_count)
            .ok()
            .filter(|count| index.len().saturating_add(*count) <= chunk_bound)
            .ok_or_else(|| {
                corrupt(format!(
                    "a .fdx block of {chunk_count} chunks past {max_doc} documents"
                ))
            })?;

        let doc_base = reader.read_variable_int().map_err(from_lucene)?;
        let average_documents = reader.read_variable_int().map_err(from_lucene)?;
        let bits = reader.read_variable_int().map_err(from_lucene)?;
        if !(0..=32).contains(&bits) {
            return Err(corrupt(format!("Corrupted bitsPerDocBase: {bits}")));
        }
        let document_deltas = read_packed(reader, packed_version, chunk_count, bits)?;

        let start_pointer = read_variable_long(reader)?;
        let average_size = read_variable_long(reader)?;
        let bits = reader.read_variable_int().map_err(from_lucene)?;
        if !(0..=64).contains(&bits) {
            return Err(corrupt(format!("Corrupted bitsPerStartPointer: {bits}")));
        }
        let start_deltas = read_packed(reader, packed_version, chunk_count, bits)?;

        for (at, (document_delta, start_delta)) in
            document_deltas.into_iter().zip(start_deltas).enumerate()
        {
            // `relativeDocBase`: `int` arithmetic, the delta narrowed.
            let at_int = i32::try_from(at).unwrap_or(i32::MAX);
            let relative = average_documents
                .wrapping_mul(at_int)
                .wrapping_add(zig_zag_decode(document_delta) as i32);
            // `relativeStartPointer`: `long` arithmetic.
            let at_long = i64::try_from(at).unwrap_or(i64::MAX);
            let start = start_pointer.wrapping_add(
                average_size
                    .wrapping_mul(at_long)
                    .wrapping_add(zig_zag_decode(start_delta)),
            );
            index.push((doc_base.wrapping_add(relative), start));
        }
    }
    Ok(index)
}

/// `PackedInts.getReaderNoHeader(in, PACKED, version, count, bits)`'s
/// values: `ceil(count * bits / 8)` bytes from `VERSION_BYTE_ALIGNED` on,
/// whole longs before it.
fn read_packed<Source: Read + Seek>(
    reader: &mut Reader<Source>,
    packed_version: i32,
    count: usize,
    bits: i32,
) -> Result<Vec<u64>, SearchError> {
    let bits = bits.unsigned_abs();
    let bytes = if packed_version >= PACKED_VERSION_BYTE_ALIGNED {
        packed_length(count, bits).ok_or_else(|| {
            corrupt(format!(
                "{count} packed values of {bits} bits overflow .fdx"
            ))
        })?
    } else {
        count
            .checked_mul(bits as usize)
            .map(|total| total.div_ceil(64))
            .and_then(|longs| longs.checked_mul(8))
            .ok_or_else(|| {
                corrupt(format!(
                    "{count} packed values of {bits} bits overflow .fdx"
                ))
            })?
    };
    let remaining = reader.remaining().map_err(from_lucene)?;
    if bytes as u64 > remaining {
        return Err(corrupt(format!(
            "{count} packed values of {bits} bits past the end of .fdx"
        )));
    }
    let packed = reader.read_exact(bytes).map_err(from_lucene)?;
    Ok(unpack(&packed, count, bits))
}

/// `DataInput.readVLong`.
fn read_variable_long<Source: Read + Seek>(
    reader: &mut Reader<Source>,
) -> Result<i64, SearchError> {
    let mut value = 0u64;
    for shift in (0..63).step_by(7) {
        let byte = reader.read_byte().map_err(from_lucene)?;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value as i64);
        }
    }
    Err(corrupt("a VLong longer than nine bytes in .fdx".to_owned()))
}

#[cfg(test)]
pub(super) mod tests {
    use std::collections::BTreeMap;
    use std::io::Write;

    use super::super::{CompositeSegments, MemoryDirectory};
    use crate::external_sort::{RunLocation, SortBudget};
    use crate::index::lucene::codec::postings::IndexOptions;
    use crate::index::lucene::codec::segment_info::SegmentDirectory;
    use crate::index::lucene::search::api::SearchError;
    use crate::index::lucene::writer::{
        Document, Field, LuceneIndexWriter, SegmentCodec, StoredValue, Token,
    };

    /// A directory that keeps what the writer gives it.
    #[derive(Default)]
    struct Collected(BTreeMap<String, Vec<u8>>);

    impl SegmentDirectory for Collected {
        fn write_file(
            &mut self,
            name: &str,
            write: &mut dyn FnMut(&mut dyn Write) -> crate::error::Result<()>,
        ) -> crate::error::Result<()> {
            let mut bytes = Vec::new();
            write(&mut bytes)?;
            self.0.insert(name.to_owned(), bytes);
            Ok(())
        }
    }

    /// The stored fields of document `index`, by name, in the order it
    /// stores them: every value type, a field given twice, binary values
    /// long enough to slice a compressed chunk, and every seventh document
    /// storing only its path.
    fn stored(index: usize) -> Vec<(&'static str, StoredValue)> {
        let path = StoredValue::Text(format!("/content/node-{index}"));
        if index % 7 == 3 {
            return vec![(":path", path)];
        }
        let signed = i32::try_from(index).expect("a small index");
        vec![
            (":path", path),
            (
                "blob",
                StoredValue::Binary(
                    (0..(index * 97) % 1500)
                        .map(|at| u8::try_from((at * 31 + index) % 251).expect("a byte"))
                        .collect(),
                ),
            ),
            ("int", StoredValue::Integer(signed * -7)),
            ("long", StoredValue::Long(i64::from(signed) << 40)),
            (
                "float",
                StoredValue::Float(f32::from_bits(0x3f80_0000 + index as u32)),
            ),
            ("double", StoredValue::Double(f64::from(signed) / 3.0)),
            ("tag", StoredValue::Text("first ü".to_owned())),
            ("tag", StoredValue::Text(format!("second {index}"))),
        ]
    }

    /// The document carrying [`stored`]'s values, its path also indexed.
    fn document(index: usize) -> Document {
        let mut document = Document::new();
        for (name, value) in stored(index) {
            let mut field = if name == ":path" {
                let StoredValue::Text(path) = &value else {
                    unreachable!("the path is text")
                };
                let length = i32::try_from(path.len()).expect("a short path");
                let mut field = Field::indexed(
                    name,
                    IndexOptions::Documents,
                    vec![Token::new(path.as_bytes().to_vec(), 1, 0, length)],
                );
                field.omit_norms = true;
                field
            } else {
                Field::stored(name, value.clone())
            };
            field.stored = Some(value);
            document = document.with(field);
        }
        document
    }

    /// `documents` of [`document`] written by froe's writer under `codec`,
    /// committed.
    pub(crate) fn written(codec: SegmentCodec, documents: usize) -> MemoryDirectory {
        let runs = std::env::temp_dir().join(format!(
            "froe-segment-reader-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&runs).expect("the run directory");
        let mut writer = LuceneIndexWriter::new(
            Collected::default(),
            RunLocation::new(&runs, "stored"),
            SortBudget::of_bytes(1 << 30),
        )
        .with_codec(codec);
        for index in 0..documents {
            writer.add_document(&document(index)).expect("add");
        }
        let (directory, _) = writer.finish().expect("finish");
        let _ = std::fs::remove_dir_all(&runs);
        MemoryDirectory { files: directory.0 }
    }

    /// Every value froe stores reads back by random access, under each
    /// codec Oak selects: `Lucene40` records, LZ4 chunks and Deflate
    /// chunks, several `.fdx` blocks for the last.
    #[test]
    fn every_stored_value_reads_back_under_each_codec() {
        for (codec, documents) in [
            (SegmentCodec::Oak, 300),
            (SegmentCodec::Lucene46, 700),
            (SegmentCodec::Compressing, 1500),
        ] {
            let directory = written(codec, documents);
            let composite = CompositeSegments::open(&directory)
                .expect("the commit opens")
                .expect("a commit");
            assert_eq!(composite.leaves().len(), 1);
            let leaf = &composite.leaves()[0];
            let count = i32::try_from(documents).expect("a small count");
            assert_eq!((leaf.max_doc(), leaf.num_docs()), (count, count));
            // Backwards, then strided, so the chunk cache is missed as
            // often as it is hit.
            let order = (0..count).rev().chain((0..count).step_by(13));
            for doc in order {
                let read: Vec<(String, StoredValue)> = leaf
                    .document(doc)
                    .expect("a document")
                    .fields
                    .into_iter()
                    .map(|(number, value)| {
                        let name = &leaf
                            .field_infos()
                            .by_number(number)
                            .expect("a field")
                            .info
                            .name;
                        (name.clone(), value)
                    })
                    .collect();
                let expected: Vec<(String, StoredValue)> = stored(doc as usize)
                    .into_iter()
                    .map(|(name, value)| (name.to_owned(), value))
                    .collect();
                assert_eq!(read, expected, "document {doc} under {codec:?}");
            }
            super::super::tests::assert_matches_oracle(&directory, leaf);
        }
    }

    /// A `.fdx` that does not hold a pointer per document is Lucene's
    /// "doc counts differ".
    #[test]
    fn a_lucene40_index_of_another_length_is_refused() {
        let mut directory = written(SegmentCodec::Oak, 3);
        // Claim one more document in `.si`, whose count follows the
        // Lucene version string.
        let si = directory.files.get_mut("_0.si").expect("the descriptor");
        let at = si
            .windows(4)
            .position(|window| window == b"\x034.7")
            .expect("the version string")
            + 4;
        assert_eq!(si[at..at + 4], 3i32.to_be_bytes());
        si[at..at + 4].copy_from_slice(&4i32.to_be_bytes());
        let error = CompositeSegments::open(&directory)
            .err()
            .expect("a refusal");
        assert!(
            matches!(&error, SearchError::Corrupt(message) if message.contains("doc counts differ")),
            "{error}"
        );
    }

    #[test]
    fn rejects_zero_bit_fdx_chunks_exceeding_fdt_bound_and_packed_overflow() {
        use std::io::Cursor;

        use crate::index::lucene::codec::data_output::CodecOutput;
        use crate::index::lucene::read::Reader;

        let mut fdx = CodecOutput::new(Vec::new());
        fdx.write_vint(super::PACKED_VERSION_BYTE_ALIGNED)
            .expect("packed version");
        fdx.write_vint(1_000_000).expect("chunk_count");
        fdx.write_vint(0).expect("doc_base");
        fdx.write_vint(1).expect("average_documents");
        fdx.write_vint(0).expect("bits = 0");
        fdx.write_vlong(0).expect("start_pointer");
        fdx.write_vlong(0).expect("average_size");
        fdx.write_vint(0).expect("bits = 0");
        let fdx_bytes = fdx.into_inner();
        let mut reader = Reader::new(Cursor::new(&fdx_bytes), "_0.fdx", fdx_bytes.len() as u64);
        let error = super::read_chunk_index(&mut reader, 64, i32::MAX)
            .expect_err("should reject chunk_count beyond fdt bound");
        assert!(matches!(error, SearchError::Corrupt(_)), "{error}");

        let mut empty = Reader::new(Cursor::new(&[]), "_0.fdx", 0);
        assert!(matches!(
            super::read_packed(&mut empty, super::PACKED_VERSION_START, usize::MAX, 2),
            Err(SearchError::Corrupt(_))
        ));
        let mut empty = Reader::new(Cursor::new(&[]), "_0.fdx", 0);
        assert!(matches!(
            super::read_packed(
                &mut empty,
                super::PACKED_VERSION_BYTE_ALIGNED,
                usize::MAX,
                2
            ),
            Err(SearchError::Corrupt(_))
        ));
    }
}
