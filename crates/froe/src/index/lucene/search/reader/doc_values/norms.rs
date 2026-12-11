//! Norms read back: `Lucene42NormsFormat.normsProducer`, which is
//! `codecs/lucene42/Lucene42DocValuesProducer.java` over `.nvm`/`.nvd`
//! with the `Lucene41NormsMetadata`/`Lucene41NormsData` headers
//! (`docs/analysis/lucene-4-7-codec.md` §8.2).
//!
//! **Lucene42's numeric codes are not Lucene45's**: `TABLE_COMPRESSED` is 1
//! and `GCD_COMPRESSED` 3 here (`codec::norms` writes them), the block size
//! and the packed-integer layout of a table come from `.nvd`, and the
//! packed-integer version from `.nvm` — after the format byte, and only
//! when the format is not `UNCOMPRESSED`. `UNCOMPRESSED` is one **signed**
//! byte per document, which is what every norm Oak writes takes.
//!
//! The decoded value goes to `DefaultSimilarity.decodeNormValue`, which is
//! `search::scoring::similarity::decode_norm_value` (`byte315ToFloat` of
//! its low byte, QI §5.5.1), re-exported by this module's parent.

use std::collections::HashMap;

use super::numeric::{BlockPacked, Bytes, LongValues, Numeric, Ordinals, Packed, SingleBlock};
use crate::index::lucene::search::api::{NumericValues, SearchError};
use crate::index::lucene::search::reader::segment::field_infos::{FieldInfos, has_norms};
use crate::index::lucene::search::reader::segment::{SegmentReader, from_lucene, from_record};
use crate::index::lucene::segment_reader::ByteInput;

/// `Lucene42NormsFormat.DATA_CODEC` — 41, not 42.
const DATA_CODEC: &str = "Lucene41NormsData";
/// `Lucene42NormsFormat.METADATA_CODEC`.
const METADATA_CODEC: &str = "Lucene41NormsMetadata";
/// `Lucene42DocValuesProducer.VERSION_START`.
const VERSION_START: i32 = 0;
/// `VERSION_CURRENT` (`VERSION_GCD_COMPRESSION`).
const VERSION_CURRENT: i32 = 1;

/// `Lucene42DocValuesProducer.NUMBER`.
const NUMBER: u8 = 0;
/// `Lucene42DocValuesProducer.BYTES`, which norms never write.
const BYTES: u8 = 1;
/// `Lucene42DocValuesProducer.FST`, which norms never write.
const FST: u8 = 2;

/// `DELTA_COMPRESSED`.
const DELTA_COMPRESSED: u8 = 0;
/// `TABLE_COMPRESSED` — **1** here.
const TABLE_COMPRESSED: u8 = 1;
/// `UNCOMPRESSED`.
const UNCOMPRESSED: u8 = 2;
/// `GCD_COMPRESSED` — **3** here.
const GCD_COMPRESSED: u8 = 3;

/// `PackedInts.Format.PACKED.getId()`.
const FORMAT_PACKED: i32 = 0;
/// `PackedInts.Format.PACKED_SINGLE_BLOCK.getId()`.
const FORMAT_PACKED_SINGLE_BLOCK: i32 = 1;

/// A `NUMBER` entry of `.nvm`.
#[derive(Clone, Copy, Debug)]
struct NormsEntry {
    offset: i64,
    format: u8,
    packed_version: i32,
}

/// One segment's norms producer: `.nvm` parsed, `.nvd` held.
pub(crate) struct NormsReader {
    data_name: String,
    data: Vec<u8>,
    max_doc: i32,
    entries: HashMap<i32, NormsEntry>,
}

impl NormsReader {
    /// `SegmentCoreReaders`' norms producer: opened only when a field of
    /// the segment has norms (`FieldInfos.hasNorms`), otherwise `None`.
    /// Every codec froe reads (`oakCodec`, `Lucene46`, `compressingCodec`)
    /// takes `Lucene42NormsFormat`, unsuffixed.
    ///
    /// # Errors
    ///
    /// A missing or malformed `.nvm` or `.nvd`.
    pub(crate) fn open(leaf: &SegmentReader<'_>) -> Result<Option<Self>, SearchError> {
        if !leaf.field_infos().iter().any(has_norms) {
            return Ok(None);
        }
        let (meta_name, meta) = read_file(leaf, ".nvm")?;
        let (data_name, data) = read_file(leaf, ".nvd")?;
        Self::read(&meta_name, &meta, data_name, data, leaf.max_doc()).map(Some)
    }

    /// The producer over `.nvm` bytes `meta` and `.nvd` bytes `data`, for
    /// a segment of `max_doc` documents.
    ///
    /// # Errors
    ///
    /// A bad header, a version mismatch, or an entry of unknown type or
    /// format.
    pub(crate) fn read(
        meta_name: &str,
        meta: &[u8],
        data_name: String,
        data: Vec<u8>,
        max_doc: i32,
    ) -> Result<Self, SearchError> {
        let read = |error: crate::Error| from_record(&error);
        let mut input = ByteInput::new(meta_name, meta);
        let version = input
            .header(METADATA_CODEC, VERSION_START, VERSION_CURRENT)
            .map_err(read)?;
        let mut entries = HashMap::new();
        loop {
            let number = input.vint().map_err(read)?;
            if number == -1 {
                break;
            }
            match input.byte().map_err(read)? {
                NUMBER => {
                    let offset = input.long().map_err(read)?;
                    let format = input.byte().map_err(read)?;
                    if format > GCD_COMPRESSED {
                        return Err(read(input.malformed(format!("Unknown format: {format}"))));
                    }
                    let packed_version = if format == UNCOMPRESSED {
                        0
                    } else {
                        input.vint().map_err(read)?
                    };
                    entries.insert(
                        number,
                        NormsEntry {
                            offset,
                            format,
                            packed_version,
                        },
                    );
                }
                // Parsed as the producer parses them and never asked for:
                // no norms field is BYTES or FST.
                BYTES => {
                    let _offset = input.long().map_err(read)?;
                    let _bytes = input.long().map_err(read)?;
                    let minimum = input.vint().map_err(read)?;
                    let maximum = input.vint().map_err(read)?;
                    if minimum != maximum {
                        let _packed_version = input.vint().map_err(read)?;
                        let _block_size = input.vint().map_err(read)?;
                    }
                }
                FST => {
                    let _offset = input.long().map_err(read)?;
                    let _ordinals = input.vlong().map_err(read)?;
                }
                other => {
                    return Err(read(
                        input.malformed(format!("invalid entry type: {other}")),
                    ));
                }
            }
        }
        let mut header = ByteInput::new(&data_name, &data);
        let data_version = header
            .header(DATA_CODEC, VERSION_START, VERSION_CURRENT)
            .map_err(read)?;
        if data_version != version {
            return Err(SearchError::Corrupt(format!(
                "{data_name}: Format versions mismatch ({version} and {data_version})"
            )));
        }
        Ok(Self {
            data_name,
            data,
            max_doc,
            entries,
        })
    }

    /// `getNormValues(field)`: `None` when the segment lacks the field or
    /// the field has no norms (`fi == null || !fi.hasNorms()`).
    ///
    /// # Errors
    ///
    /// A field with norms that `.nvm` does not list, or a malformed
    /// entry.
    pub(crate) fn norms(
        &self,
        field_infos: &FieldInfos,
        field: &str,
    ) -> Result<Option<Box<dyn NumericValues + '_>>, SearchError> {
        match field_infos.by_name(field) {
            Some(info) if has_norms(info) => {
                Ok(Some(Box::new(self.field_norms(info.info.number)?)))
            }
            _ => Ok(None),
        }
    }

    /// The numbers of the fields `.nvm` lists, ascending.
    pub(crate) fn field_numbers(&self) -> Vec<i32> {
        let mut numbers: Vec<i32> = self.entries.keys().copied().collect();
        numbers.sort_unstable();
        numbers
    }

    /// `loadNumeric` for field `number`.
    ///
    /// # Errors
    ///
    /// A field `.nvm` does not list (Lucene's `NullPointerException`), or
    /// a malformed entry.
    pub(crate) fn field_norms(&self, number: i32) -> Result<Numeric<'_>, SearchError> {
        let data = Bytes {
            name: &self.data_name,
            bytes: &self.data,
        };
        let entry = self
            .entries
            .get(&number)
            .ok_or_else(|| data.corrupt(format!("no norms entry for field {number}")))?;
        let max_doc = u64::try_from(self.max_doc).unwrap_or(0);
        let read = |error: crate::Error| from_record(&error);
        let mut input = data.input_at(entry.offset)?;
        let values = match entry.format {
            UNCOMPRESSED => {
                data.slice(input.position() as u64, max_doc)?;
                LongValues::Bytes {
                    start: input.position() as u64,
                    count: max_doc,
                }
            }
            TABLE_COMPRESSED => {
                let size = input.vint().map_err(read)?;
                if !(0..=256).contains(&size) {
                    return Err(data.corrupt(format!(
                        "TABLE_COMPRESSED cannot have more than 256 distinct values, not {size}"
                    )));
                }
                let mut table = Vec::with_capacity(size as usize);
                for _ in 0..size {
                    table.push(input.long().map_err(read)?);
                }
                let format = input.vint().map_err(read)?;
                let bits = input.vint().map_err(read)?;
                let start = input.position() as u64;
                let ordinals = match format {
                    FORMAT_PACKED => Ordinals::Packed(
                        Packed::new(data, start, entry.packed_version, max_doc, bits)?.0,
                    ),
                    FORMAT_PACKED_SINGLE_BLOCK => Ordinals::SingleBlock(SingleBlock::new(
                        data,
                        start,
                        entry.packed_version,
                        max_doc,
                        bits,
                    )?),
                    other => return Err(data.corrupt(format!("Unknown format id: {other}"))),
                };
                LongValues::Table { table, ordinals }
            }
            DELTA_COMPRESSED => {
                let block_size = input.vint().map_err(read)?;
                LongValues::Delta(
                    BlockPacked::read(
                        data,
                        input.position() as i64,
                        entry.packed_version,
                        block_size,
                        i64::from(self.max_doc),
                    )?
                    .0,
                )
            }
            _ => {
                let minimum = input.long().map_err(read)?;
                let multiplier = input.long().map_err(read)?;
                let block_size = input.vint().map_err(read)?;
                LongValues::Gcd {
                    minimum,
                    multiplier,
                    quotients: BlockPacked::read(
                        data,
                        input.position() as i64,
                        entry.packed_version,
                        block_size,
                        i64::from(self.max_doc),
                    )?
                    .0,
                }
            }
        };
        Ok(Numeric { data, values })
    }
}

/// The whole of the segment file whose stripped name is `name`, with its
/// display name.
pub(super) fn read_file(
    leaf: &SegmentReader<'_>,
    name: &str,
) -> Result<(String, Vec<u8>), SearchError> {
    let mut reader = leaf.files().open_named(name).ok_or_else(|| {
        SearchError::Corrupt(format!("segment {} has no {name} file", leaf.name()))
    })?;
    let display = reader.file_name().to_owned();
    let length = usize::try_from(reader.length())
        .map_err(|_| SearchError::Corrupt(format!("{display} is longer than memory")))?;
    let bytes = reader.read_exact(length).map_err(from_lucene)?;
    Ok((display, bytes))
}

#[cfg(test)]
mod tests {
    use super::NormsReader;
    use crate::SortedPasses;
    use crate::index::lucene::codec::data_output::CodecOutput;
    use crate::index::lucene::codec::norms::{NormRecord, NormsConsumer, norm_byte};
    use crate::index::lucene::codec::packed::{
        bits_required, write_block_packed, write_packed, write_packed_single_block,
    };
    use crate::index::lucene::search::api::{NumericValues, SearchError};
    use crate::index::lucene::search::reader::doc_values::{byte_315_to_float, decode_norm_value};

    /// `decodeNormValue` is `byte315ToFloat` of the low byte, and inverts
    /// `floatToByte315` on every byte but zero, which decodes to `0.0`.
    #[test]
    fn byte_315_decodes_what_the_writer_encodes() {
        assert_eq!(byte_315_to_float(0).to_bits(), 0);
        assert_eq!(byte_315_to_float(124).to_bits(), 1.0f32.to_bits());
        for byte in 1..=255u8 {
            let value = byte_315_to_float(byte);
            assert_eq!(
                crate::index::lucene::codec::norms::float_to_byte_315(value),
                byte
            );
            assert_eq!(
                decode_norm_value(i64::from(byte as i8)).to_bits(),
                value.to_bits()
            );
            assert_eq!(
                decode_norm_value(i64::from(byte) | (7 << 8)).to_bits(),
                value.to_bits()
            );
        }
    }

    // ---------------------------------------------------------------------------
    // Norms.

    /// `.nvm` and `.nvd` as `NormsConsumer` writes them: `UNCOMPRESSED`, one
    /// signed byte per document.
    #[test]
    fn norms_froe_writes_read_back_as_signed_bytes() {
        let documents = 1000i32;
        let fields: [(i32, Vec<u8>); 2] = [
            (
                3,
                (0..documents).map(|doc| (doc * 37 % 256) as u8).collect(),
            ),
            (
                7,
                (0..documents)
                    .map(|doc| norm_byte(1.0, doc as u32 % 40))
                    .collect(),
            ),
        ];
        let mut consumer =
            NormsConsumer::new(Vec::new(), Vec::new(), i64::from(documents)).expect("open");
        for (number, bytes) in &fields {
            let mut records = SortedPasses::from_sorted_records(
                bytes
                    .iter()
                    .enumerate()
                    .map(|(document, norm)| NormRecord {
                        document: document as i32,
                        norm: *norm,
                    })
                    .collect(),
            );
            consumer.add_field(*number, &mut records).expect("a field");
        }
        let files = consumer.finish().expect("finish");
        let reader = NormsReader::read(
            "_0.nvm",
            &files.metadata,
            "_0.nvd".to_owned(),
            files.data,
            documents,
        )
        .expect("the norms read");
        for (number, bytes) in &fields {
            let norms = reader.field_norms(*number).expect("the field's norms");
            for (doc, byte) in bytes.iter().enumerate() {
                let value = norms.get(doc as i32).expect("a norm");
                assert_eq!(
                    value,
                    i64::from(*byte as i8),
                    "field {number} document {doc}"
                );
                assert_eq!(
                    decode_norm_value(value).to_bits(),
                    byte_315_to_float(*byte).to_bits()
                );
            }
            assert!(matches!(norms.get(documents), Err(SearchError::Corrupt(_))));
            assert!(matches!(norms.get(-1), Err(SearchError::Corrupt(_))));
        }
        assert!(matches!(
            reader.field_norms(4),
            Err(SearchError::Corrupt(_))
        ));
    }

    /// The other three `Lucene42` encodings, which Lucene's norms consumer
    /// never chooses for a norm byte but its producer reads: a table with
    /// `PACKED` and with `PACKED_SINGLE_BLOCK` ordinals (layout and bit width
    /// in `.nvd`), delta and gcd block-packed values over several 4,096-value
    /// blocks — the packed-integer version in `.nvm` after the format byte.
    #[test]
    fn every_lucene42_norms_encoding_reads_back() {
        let documents = 9000usize;
        let table = [5i64, -3, 100, 7, i64::MIN, i64::MAX, 0];
        let table_ords: Vec<u64> = (0..documents)
            .map(|doc| (doc * 5 % table.len()) as u64)
            .collect();
        let deltas: Vec<i64> = (0..documents)
            .map(|doc| {
                if doc % 1000 == 1 {
                    -1 << 40
                } else {
                    doc as i64 * 3 - 500
                }
            })
            .collect();
        let quotients: Vec<i64> = (0..documents).map(|doc| (doc % 17) as i64).collect();
        let (minimum, multiplier) = (-12_345i64, 1_000_003i64);

        let mut data = CodecOutput::new(Vec::new());
        data.write_header("Lucene41NormsData", 1).expect("header");
        let mut meta = CodecOutput::new(Vec::new());
        meta.write_header("Lucene41NormsMetadata", 1)
            .expect("header");
        let entry = |meta: &mut CodecOutput<Vec<u8>>, number: i32, at: u64, format: u8| {
            meta.write_vint(number).expect("number");
            meta.write_byte(0).expect("NUMBER");
            meta.write_long(at as i64).expect("offset");
            meta.write_byte(format).expect("format");
            meta.write_vint(1).expect("packed version");
        };
        // Field 0: TABLE_COMPRESSED (1), PACKED ordinals.
        entry(&mut meta, 0, data.position(), 1);
        data.write_vint(table.len() as i32).expect("size");
        for value in table {
            data.write_long(value).expect("a table value");
        }
        let bits = bits_required(table.len() as u64 - 1);
        data.write_vint(0).expect("PACKED");
        data.write_vint(bits as i32).expect("bits");
        write_packed(&mut data, &table_ords, bits).expect("ordinals");
        // Field 1: TABLE_COMPRESSED, PACKED_SINGLE_BLOCK ordinals of 4 bits.
        entry(&mut meta, 1, data.position(), 1);
        data.write_vint(table.len() as i32).expect("size");
        for value in table {
            data.write_long(value).expect("a table value");
        }
        data.write_vint(1).expect("PACKED_SINGLE_BLOCK");
        data.write_vint(4).expect("bits");
        write_packed_single_block(&mut data, &table_ords, 4).expect("ordinals");
        // Field 2: DELTA_COMPRESSED (0).
        entry(&mut meta, 2, data.position(), 0);
        data.write_vint(4096).expect("block size");
        for block in deltas.chunks(4096) {
            write_block_packed(&mut data, block).expect("a block");
        }
        // Field 3: GCD_COMPRESSED (3).
        entry(&mut meta, 3, data.position(), 3);
        data.write_long(minimum).expect("minimum");
        data.write_long(multiplier).expect("multiplier");
        data.write_vint(4096).expect("block size");
        for block in quotients.chunks(4096) {
            write_block_packed(&mut data, block).expect("a block");
        }
        meta.write_vint(-1).expect("end");

        let reader = NormsReader::read(
            "_0.nvm",
            &meta.into_inner(),
            "_0.nvd".to_owned(),
            data.into_inner(),
            documents as i32,
        )
        .expect("the norms read");
        for number in [0, 1] {
            let norms = reader.field_norms(number).expect("a table");
            for doc in (0..documents).rev() {
                assert_eq!(
                    norms.get(doc as i32).expect("a norm"),
                    table[table_ords[doc] as usize]
                );
            }
        }
        let norms = reader.field_norms(2).expect("deltas");
        for (doc, value) in deltas.iter().enumerate() {
            assert_eq!(
                norms.get(doc as i32).expect("a norm"),
                *value,
                "document {doc}"
            );
        }
        let norms = reader.field_norms(3).expect("quotients");
        for (doc, quotient) in quotients.iter().enumerate() {
            assert_eq!(
                norms.get(doc as i32).expect("a norm"),
                minimum + multiplier * quotient
            );
        }
    }
}
