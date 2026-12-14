//! `Lucene42` norms and `Lucene45` doc values read back
//! (`lucene-4-7-codec.md` §8), as one value per document.

use std::collections::BTreeMap;

use super::SegmentFiles;
use super::bytes::{ByteInput, packed_length, unpack, zig_zag_decode};
use crate::error::{Error, Result};
use crate::index::lucene::search::api::{NumericValues, SearchError};
use crate::index::lucene::search::reader::doc_values::NormsReader;

/// One field's doc values, one entry per document of the segment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodedDocValues {
    /// A number per document, `None` where the document has none.
    Numeric(Vec<Option<i64>>),
    /// A byte string per document, `None` where the document has none.
    Sorted(Vec<Option<Vec<u8>>>),
    /// The set of byte strings each document carries.
    SortedSet(Vec<Vec<Vec<u8>>>),
}

const NUMERIC: u8 = 0;
const BINARY: u8 = 1;
const SORTED: u8 = 2;
const SORTED_SET: u8 = 3;

const DELTA_COMPRESSED: i32 = 0;
const GCD_COMPRESSED: i32 = 1;
const TABLE_COMPRESSED: i32 = 2;

const BINARY_FIXED_UNCOMPRESSED: i32 = 0;
const BINARY_VARIABLE_UNCOMPRESSED: i32 = 1;
const BINARY_PREFIX_COMPRESSED: i32 = 2;

const SORTED_SET_WITH_ADDRESSES: i32 = 0;
const SORTED_SET_SINGLE_VALUED_SORTED: i32 = 1;

const MAX_BLOCK_SIZE: usize = 1 << 20;
const MAX_DICTIONARY_BYTES: usize = 128 << 20;

/// A numeric entry of `.dvm`.
struct NumericEntry {
    format: i32,
    missing_offset: i64,
    packed_version: i32,
    offset: usize,
    count: usize,
    block_size: usize,
    minimum: i64,
    divisor: i64,
    table: Vec<i64>,
}

/// A binary entry of `.dvm`.
struct BinaryEntry {
    format: i32,
    missing_offset: i64,
    minimum_length: i32,
    maximum_length: i32,
    count: usize,
    offset: usize,
    address_interval: usize,
    addresses_offset: usize,
    block_size: usize,
}

impl SegmentFiles {
    /// Every field's norm byte per document, by field number.
    ///
    /// Decoded by the search reader's `Lucene42` norms producer, which
    /// reads every format the norms consumer writes — `UNCOMPRESSED`, and
    /// the `TABLE_COMPRESSED`, `DELTA_COMPRESSED` and `GCD_COMPRESSED` a
    /// Lucene-written index may hold, each with its packed-integer version
    /// from `.nvm` (§8.2).
    ///
    /// # Errors
    ///
    /// A malformed `.nvm` or `.nvd`.
    pub fn norms(&self) -> Result<BTreeMap<i32, Vec<u8>>> {
        let mut norms = BTreeMap::new();
        let (Some(meta), Some(data)) = (self.file("nvm"), self.file("nvd")) else {
            return Ok(norms);
        };
        let failure = |error: SearchError| Error::InvalidFormat {
            details: error.to_string(),
        };
        let reader = NormsReader::read(
            meta.0,
            meta.1,
            data.0.to_owned(),
            data.1.to_vec(),
            self.document_count,
        )
        .map_err(failure)?;
        for number in reader.field_numbers() {
            let values = reader.field_norms(number).map_err(failure)?;
            let bytes = (0..self.document_count)
                .map(|document| values.get(document).map(|value| value as u8))
                .collect::<std::result::Result<Vec<u8>, SearchError>>()
                .map_err(failure)?;
            norms.insert(number, bytes);
        }
        Ok(norms)
    }

    /// Every doc-values field, by field number.
    ///
    /// # Errors
    ///
    /// A malformed `.dvm` or `.dvd`.
    pub fn doc_values(&self) -> Result<BTreeMap<i32, DecodedDocValues>> {
        let mut values = BTreeMap::new();
        let (Some(meta), Some(data)) = (self.file("dvm"), self.file("dvd")) else {
            return Ok(values);
        };
        let mut metadata = ByteInput::new(meta.0, meta.1);
        metadata.header("Lucene45ValuesMetadata", 0, 1)?;
        let mut input = ByteInput::new(data.0, data.1);
        input.header("Lucene45DocValuesData", 0, 1)?;
        let documents = usize::try_from(self.document_count).unwrap_or(0);
        loop {
            let number = metadata.vint()?;
            if number == -1 {
                break;
            }
            let kind = metadata.byte()?;
            let decoded = match kind {
                NUMERIC => {
                    let entry = read_numeric_entry(&mut metadata)?;
                    if entry.count > documents {
                        return Err(
                            metadata.malformed("numeric entry count exceeds document count")
                        );
                    }
                    DecodedDocValues::Numeric(numeric_values(&mut input, &entry)?)
                }
                SORTED => {
                    let dictionary = read_dictionary(&mut metadata, &mut input, number, documents)?;
                    let ordinals = read_ordinals(&mut metadata, &mut input, number, documents)?;
                    DecodedDocValues::Sorted(
                        ordinals
                            .into_iter()
                            .map(|ordinal| {
                                usize::try_from(ordinal)
                                    .ok()
                                    .and_then(|at| dictionary.get(at).cloned())
                            })
                            .collect(),
                    )
                }
                SORTED_SET => read_sorted_set(&mut metadata, &mut input, number, documents)?,
                BINARY => {
                    return Err(metadata
                        .malformed("a BINARY doc-values field, which no Oak document carries"));
                }
                other => return Err(metadata.malformed(format!("doc-values type {other}"))),
            };
            values.insert(number, decoded);
        }
        Ok(values)
    }
}

/// One `SORTED_SET` field's doc values.
fn read_sorted_set(
    metadata: &mut ByteInput<'_>,
    input: &mut ByteInput<'_>,
    number: i32,
    documents: usize,
) -> Result<DecodedDocValues> {
    let layout = metadata.vint()?;
    if layout == SORTED_SET_SINGLE_VALUED_SORTED {
        let dictionary = read_dictionary(metadata, input, number, documents)?;
        let ordinals = read_ordinals(metadata, input, number, documents)?;
        return Ok(DecodedDocValues::SortedSet(
            ordinals
                .into_iter()
                .map(|ordinal| {
                    usize::try_from(ordinal)
                        .ok()
                        .and_then(|at| dictionary.get(at).cloned())
                        .into_iter()
                        .collect()
                })
                .collect(),
        ));
    }
    if layout != SORTED_SET_WITH_ADDRESSES {
        return Err(metadata.malformed(format!("sorted-set layout {layout}")));
    }
    let dictionary = read_dictionary(metadata, input, number, documents)?;
    let ordinals = read_ordinals(
        metadata,
        input,
        number,
        documents.saturating_mul(dictionary.len().max(1)),
    )?;
    expect_entry(metadata, number, NUMERIC)?;
    let entry = read_numeric_entry(metadata)?;
    input.seek(entry.offset)?;
    let addresses = monotonic(input, documents, entry.block_size)?;
    let mut sets = Vec::with_capacity(documents.min(1 << 20));
    let mut start = 0usize;
    for end in addresses {
        let end = usize::try_from(end).unwrap_or(0);
        let set = ordinals
            .get(start..end)
            .ok_or_else(|| input.malformed("a sorted-set address past its ordinals"))?
            .iter()
            .filter_map(|ordinal| {
                usize::try_from(*ordinal)
                    .ok()
                    .and_then(|at| dictionary.get(at).cloned())
            })
            .collect();
        sets.push(set);
        start = end;
    }
    Ok(DecodedDocValues::SortedSet(sets))
}

/// The next entry must be `number`'s of type `kind`.
fn expect_entry(metadata: &mut ByteInput<'_>, number: i32, kind: u8) -> Result<()> {
    let found = metadata.vint()?;
    let found_kind = metadata.byte()?;
    if found != number || found_kind != kind {
        return Err(metadata.malformed(format!(
            "entry {found}/{found_kind} where {number}/{kind} was expected"
        )));
    }
    Ok(())
}

fn read_numeric_entry(metadata: &mut ByteInput<'_>) -> Result<NumericEntry> {
    let format = metadata.vint()?;
    let missing_offset = metadata.long()?;
    let packed_version = metadata.vint()?;
    let offset = usize::try_from(metadata.long()?).map_err(|_| metadata.malformed("offset"))?;
    let count = usize::try_from(metadata.vlong()?).map_err(|_| metadata.malformed("count"))?;
    let block_size = metadata.length_vint()?;
    let mut entry = NumericEntry {
        format,
        missing_offset,
        packed_version,
        offset,
        count,
        block_size,
        minimum: 0,
        divisor: 1,
        table: Vec::new(),
    };
    match format {
        GCD_COMPRESSED => {
            entry.minimum = metadata.long()?;
            entry.divisor = metadata.long()?;
        }
        TABLE_COMPRESSED => {
            let size = metadata.length_vint()?;
            for _ in 0..size {
                entry.table.push(metadata.long()?);
            }
        }
        DELTA_COMPRESSED => {}
        other => return Err(metadata.malformed(format!("numeric format {other}"))),
    }
    Ok(entry)
}

fn numeric_values(input: &mut ByteInput<'_>, entry: &NumericEntry) -> Result<Vec<Option<i64>>> {
    let _ = entry.packed_version;
    input.seek(entry.offset)?;
    let raw: Vec<i64> = match entry.format {
        TABLE_COMPRESSED => {
            if entry.table.is_empty() {
                if entry.count > 0 {
                    return Err(input.malformed("an empty TABLE_COMPRESSED table"));
                }
                Vec::new()
            } else {
                let bits = crate::index::lucene::codec::packed::bits_required(
                    (entry.table.len() as u64).wrapping_sub(1),
                );
                let length = packed_length(entry.count, bits)
                    .ok_or_else(|| input.malformed("packed length overflow"))?;
                let bytes = input.take(length)?;
                unpack(bytes, entry.count, bits)
                    .into_iter()
                    .map(|ordinal| entry.table.get(ordinal as usize).copied().unwrap_or(0))
                    .collect()
            }
        }
        GCD_COMPRESSED => block_packed(input, entry.count, entry.block_size)?
            .into_iter()
            .map(|value| {
                entry
                    .minimum
                    .wrapping_add(value.wrapping_mul(entry.divisor))
            })
            .collect(),
        _ => block_packed(input, entry.count, entry.block_size)?,
    };
    if entry.missing_offset == -1 {
        return Ok(raw.into_iter().map(Some).collect());
    }
    input.seek(
        usize::try_from(entry.missing_offset).map_err(|_| input.malformed("missing offset"))?,
    )?;
    let bits = input.take(entry.count.div_ceil(8))?;
    Ok(raw
        .into_iter()
        .enumerate()
        .map(|(at, value)| (bits[at / 8] & (1 << (at % 8)) != 0).then_some(value))
        .collect())
}

/// A sorted field's dictionary: its `BINARY` entry.
fn read_dictionary(
    metadata: &mut ByteInput<'_>,
    input: &mut ByteInput<'_>,
    number: i32,
    document_count: usize,
) -> Result<Vec<Vec<u8>>> {
    expect_entry(metadata, number, BINARY)?;
    let format = metadata.vint()?;
    let missing_offset = metadata.long()?;
    let minimum_length = metadata.vint()?;
    let maximum_length = metadata.vint()?;
    let count = usize::try_from(metadata.vlong()?).map_err(|_| metadata.malformed("count"))?;
    let offset = usize::try_from(metadata.long()?).map_err(|_| metadata.malformed("offset"))?;
    let mut entry = BinaryEntry {
        format,
        missing_offset,
        minimum_length,
        maximum_length,
        count,
        offset,
        address_interval: 0,
        addresses_offset: 0,
        block_size: 0,
    };
    match format {
        BINARY_FIXED_UNCOMPRESSED => {}
        BINARY_VARIABLE_UNCOMPRESSED => {
            entry.addresses_offset =
                usize::try_from(metadata.long()?).map_err(|_| metadata.malformed("addresses"))?;
            let _packed_version = metadata.vint()?;
            entry.block_size = metadata.length_vint()?;
        }
        BINARY_PREFIX_COMPRESSED => {
            entry.address_interval = metadata.length_vint()?;
            entry.addresses_offset =
                usize::try_from(metadata.long()?).map_err(|_| metadata.malformed("addresses"))?;
            let _packed_version = metadata.vint()?;
            entry.block_size = metadata.length_vint()?;
        }
        other => return Err(metadata.malformed(format!("binary format {other}"))),
    }
    let _ = (entry.missing_offset, entry.address_interval);
    input.seek(entry.offset)?;
    let mut values = Vec::with_capacity(entry.count.min(1 << 20));
    match entry.format {
        BINARY_FIXED_UNCOMPRESSED => {
            if entry.count > 0 {
                let length = usize::try_from(entry.minimum_length)
                    .map_err(|_| metadata.malformed("negative binary minimum length"))?;
                if length == 0 && entry.count > document_count.clamp(1, 1 << 20) {
                    return Err(metadata.malformed("too many empty fixed-length binary entries"));
                }
                for _ in 0..entry.count {
                    values.push(input.take(length)?.to_vec());
                }
            }
        }
        BINARY_VARIABLE_UNCOMPRESSED => {
            if entry.count > input.length().saturating_add(1) {
                return Err(metadata.malformed("binary dictionary count exceeds data length"));
            }
            let start = input.position();
            input.seek(entry.addresses_offset)?;
            let ends = monotonic(input, entry.count, entry.block_size)?;
            let mut previous = 0usize;
            for end in ends {
                let end = usize::try_from(end).unwrap_or(0);
                input.seek(start + previous)?;
                values.push(input.take(end.saturating_sub(previous))?.to_vec());
                previous = end;
            }
        }
        _ => return read_prefix_compressed_dictionary(input, entry.count),
    }
    let _ = entry.maximum_length;
    Ok(values)
}

fn read_prefix_compressed_dictionary(
    input: &mut ByteInput<'_>,
    count: usize,
) -> Result<Vec<Vec<u8>>> {
    if count > input.length() / 2 + 1 {
        return Err(input.malformed("prefix-compressed dictionary count exceeds data length"));
    }
    let mut values = Vec::with_capacity(count.min(1 << 20));
    let mut decoded_bytes: usize = 0;
    let mut last: Vec<u8> = Vec::new();
    for _ in 0..count {
        let shared = input.length_vint()?;
        let length = input.length_vint()?;
        let term_len = shared
            .checked_add(length)
            .ok_or_else(|| input.malformed("prefix-compressed term length overflow"))?;
        decoded_bytes = decoded_bytes
            .checked_add(term_len)
            .ok_or_else(|| input.malformed("prefix-compressed dictionary size overflow"))?;
        if decoded_bytes > MAX_DICTIONARY_BYTES {
            return Err(input.malformed("prefix-compressed dictionary exceeds byte limit"));
        }
        let mut value = last
            .get(..shared)
            .ok_or_else(|| input.malformed("a shared prefix longer than the previous term"))?
            .to_vec();
        value.extend_from_slice(input.take(length)?);
        last.clone_from(&value);
        values.push(value);
    }
    Ok(values)
}

/// A sorted field's ordinals: its `NUMERIC` entry.
fn read_ordinals(
    metadata: &mut ByteInput<'_>,
    input: &mut ByteInput<'_>,
    number: i32,
    max_count: usize,
) -> Result<Vec<i64>> {
    expect_entry(metadata, number, NUMERIC)?;
    let entry = read_numeric_entry(metadata)?;
    if entry.count > max_count {
        return Err(metadata.malformed("ordinal entry count exceeds bound"));
    }
    Ok(numeric_values(input, &entry)?
        .into_iter()
        .map(|value| value.unwrap_or(-1))
        .collect())
}

/// `BlockPackedReader` over `count` values.
fn block_packed(input: &mut ByteInput<'_>, count: usize, block_size: usize) -> Result<Vec<i64>> {
    if block_size == 0 || block_size > MAX_BLOCK_SIZE {
        return Err(input.malformed(format!("invalid block size {block_size}")));
    }
    let remaining = input.length().saturating_sub(input.position());
    if count.div_ceil(block_size) > remaining {
        return Err(input.malformed("more block-packed blocks than remaining bytes"));
    }
    let mut values = Vec::with_capacity(count.min(1 << 20));
    while values.len() < count {
        let in_block = block_size.min(count - values.len());
        let token = input.byte()?;
        let bits = u32::from(token >> 1);
        if bits > 64 {
            return Err(input.malformed(format!("block_packed bits {bits} > 64")));
        }
        let minimum = if token & 1 == 0 {
            zig_zag_decode((input.vlong()? as u64).wrapping_add(1))
        } else {
            0
        };
        if bits == 0 {
            values.extend(std::iter::repeat_n(minimum, in_block));
        } else {
            let length = packed_length(in_block, bits)
                .ok_or_else(|| input.malformed("packed length overflow"))?;
            let bytes = input.take(length)?;
            values.extend(
                unpack(bytes, in_block, bits)
                    .into_iter()
                    .map(|value| minimum.wrapping_add(value as i64)),
            );
        }
    }
    Ok(values)
}

/// `MonotonicBlockPackedReader` over `count` values.
fn monotonic(input: &mut ByteInput<'_>, count: usize, block_size: usize) -> Result<Vec<i64>> {
    if block_size == 0 || block_size > MAX_BLOCK_SIZE {
        return Err(input.malformed(format!("invalid block size {block_size}")));
    }
    let remaining = input.length().saturating_sub(input.position());
    if count.div_ceil(block_size).saturating_mul(6) > remaining {
        return Err(input.malformed("more monotonic blocks than remaining bytes"));
    }
    let mut values = Vec::with_capacity(count.min(1 << 20));
    while values.len() < count {
        let in_block = block_size.min(count - values.len());
        let minimum = input.vlong()?;
        let average = f32::from_bits(input.int()? as u32);
        let raw_bits = input.vint()?;
        let bits = u32::try_from(raw_bits)
            .ok()
            .filter(|&bits| bits <= 64)
            .ok_or_else(|| input.malformed(format!("monotonic bits {raw_bits}")))?;
        let deltas = if bits == 0 {
            vec![0u64; in_block]
        } else {
            let length = packed_length(in_block, bits)
                .ok_or_else(|| input.malformed("packed length overflow"))?;
            let bytes = input.take(length)?;
            unpack(bytes, in_block, bits)
        };
        for (index, delta) in deltas.into_iter().enumerate() {
            #[expect(
                clippy::cast_precision_loss,
                clippy::cast_possible_truncation,
                reason = "MonotonicBlockPackedReader replays a float multiply and a truncation"
            )]
            let expected = (average * index as f32) as i64;
            values.push(
                minimum
                    .wrapping_add(expected)
                    .wrapping_add(zig_zag_decode(delta)),
            );
        }
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::super::bytes::{ByteInput, packed_length};
    use super::{
        BINARY, BINARY_FIXED_UNCOMPRESSED, BINARY_PREFIX_COMPRESSED, DELTA_COMPRESSED, NUMERIC,
        NumericEntry, SORTED, SORTED_SET, SORTED_SET_WITH_ADDRESSES, SegmentFiles,
        TABLE_COMPRESSED, numeric_values,
    };
    use crate::index::lucene::codec::data_output::CodecOutput;
    use crate::index::lucene::codec::packed::{
        write_block_packed, write_packed, write_packed_single_block,
    };

    /// `TABLE_COMPRESSED` (with `PACKED` and `PACKED_SINGLE_BLOCK`
    /// ordinals), `DELTA_COMPRESSED` and `GCD_COMPRESSED` norms, which a
    /// Lucene-written index can hold: `Lucene42NormsConsumer` writes each
    /// one's packed-integer version in `.nvm` after the format byte, never
    /// in `.nvd` (§8.2), and a merge reads them back through here.
    #[test]
    fn compressed_norms_take_their_packed_version_from_the_metadata() {
        let documents = 5000usize;
        let table = [-3i64, 5, 100, 7, 120];
        let ordinals: Vec<u64> = (0..documents)
            .map(|doc| (doc * 3 % table.len()) as u64)
            .collect();
        let deltas: Vec<i64> = (0..documents)
            .map(|doc| (doc as i64 * 7 % 221) - 100)
            .collect();
        let quotients: Vec<i64> = (0..documents).map(|doc| (doc % 15) as i64).collect();
        let (minimum, multiplier) = (4i64, 8i64);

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
        let table_head = |data: &mut CodecOutput<Vec<u8>>, format: i32, bits: i32| {
            data.write_vint(table.len() as i32).expect("size");
            for value in table {
                data.write_long(value).expect("a table value");
            }
            data.write_vint(format).expect("format id");
            data.write_vint(bits).expect("bits");
        };
        // Field 0: TABLE_COMPRESSED (1), PACKED ordinals of 3 bits.
        entry(&mut meta, 0, data.position(), 1);
        table_head(&mut data, 0, 3);
        write_packed(&mut data, &ordinals, 3).expect("ordinals");
        // Field 1: TABLE_COMPRESSED, PACKED_SINGLE_BLOCK ordinals of 4 bits.
        entry(&mut meta, 1, data.position(), 1);
        table_head(&mut data, 1, 4);
        write_packed_single_block(&mut data, &ordinals, 4).expect("ordinals");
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

        let segment = SegmentFiles {
            name: "_0".to_owned(),
            codec_name: "Lucene46".to_owned(),
            document_count: documents as i32,
            files: BTreeMap::from([
                ("_0.nvm".to_owned(), meta.into_inner()),
                ("_0.nvd".to_owned(), data.into_inner()),
            ]),
            live: None,
        };
        let norms = segment.norms().expect("the norms read");
        let bytes =
            |values: Vec<i64>| -> Vec<u8> { values.into_iter().map(|value| value as u8).collect() };
        let tabled: Vec<i64> = ordinals.iter().map(|at| table[*at as usize]).collect();
        let gcd: Vec<i64> = quotients
            .iter()
            .map(|quotient| minimum + multiplier * quotient)
            .collect();
        let expected = BTreeMap::from([
            (0, bytes(tabled.clone())),
            (1, bytes(tabled)),
            (2, bytes(deltas)),
            (3, bytes(gcd)),
        ]);
        assert_eq!(norms, expected);
    }

    fn dv_segment(
        document_count: i32,
        write_meta: impl FnOnce(&mut CodecOutput<Vec<u8>>),
        write_data: impl FnOnce(&mut CodecOutput<Vec<u8>>),
    ) -> SegmentFiles {
        let mut meta = CodecOutput::new(Vec::new());
        meta.write_header("Lucene45ValuesMetadata", 0)
            .expect("header");
        write_meta(&mut meta);
        meta.write_vint(-1).expect("end");

        let mut data = CodecOutput::new(Vec::new());
        data.write_header("Lucene45DocValuesData", 0)
            .expect("header");
        write_data(&mut data);

        SegmentFiles {
            name: "_0".to_owned(),
            codec_name: "Lucene46".to_owned(),
            document_count,
            files: BTreeMap::from([
                ("_0.dvm".to_owned(), meta.into_inner()),
                ("_0.dvd".to_owned(), data.into_inner()),
            ]),
            live: None,
        }
    }

    #[test]
    fn packed_length_returns_none_on_overflow() {
        assert_eq!(packed_length(0, 64), Some(0));
        assert_eq!(packed_length(3, 3), Some(2));
        assert_eq!(packed_length(usize::MAX, 2), None);
    }

    #[test]
    fn rejects_empty_table_compressed_when_count_nonzero() {
        let segment = dv_segment(
            1,
            |meta| {
                meta.write_vint(0).expect("field");
                meta.write_byte(NUMERIC).expect("kind");
                meta.write_vint(TABLE_COMPRESSED).expect("format");
                meta.write_long(-1).expect("missing");
                meta.write_vint(1).expect("packed version");
                meta.write_long(0).expect("offset");
                meta.write_vlong(1).expect("count");
                meta.write_vint(16384).expect("block size");
                meta.write_vint(0).expect("empty table");
            },
            |_| {},
        );
        assert!(segment.doc_values().is_err());
    }

    #[test]
    fn rejects_overflowing_table_compressed_count() {
        let entry = NumericEntry {
            format: TABLE_COMPRESSED,
            missing_offset: -1,
            packed_version: 1,
            offset: 0,
            count: i64::MAX as usize,
            block_size: 16384,
            minimum: 0,
            divisor: 1,
            table: vec![1, 2, 3],
        };
        let mut input = ByteInput::new("_0.dvd", &[]);
        assert!(numeric_values(&mut input, &entry).is_err());
    }

    #[test]
    fn rejects_block_packed_and_monotonic_bits_above_64() {
        let block_packed_segment = dv_segment(
            1,
            |meta| {
                meta.write_vint(0).expect("field");
                meta.write_byte(NUMERIC).expect("kind");
                meta.write_vint(DELTA_COMPRESSED).expect("format");
                meta.write_long(-1).expect("missing");
                meta.write_vint(1).expect("packed version");
                let mut header = CodecOutput::new(Vec::new());
                header
                    .write_header("Lucene45DocValuesData", 0)
                    .expect("header");
                meta.write_long(header.position() as i64).expect("offset");
                meta.write_vlong(1).expect("count");
                meta.write_vint(64).expect("block size");
            },
            |data| {
                // token = (65 << 1) | 1 => bits = 65, min = 0
                data.write_byte((65 << 1) | 1).expect("token");
            },
        );
        assert!(block_packed_segment.doc_values().is_err());

        let monotonic_segment = dv_segment(
            1,
            |meta| {
                meta.write_vint(0).expect("field");
                meta.write_byte(SORTED_SET).expect("kind");
                meta.write_vint(SORTED_SET_WITH_ADDRESSES).expect("layout");
                // dictionary: BINARY_FIXED_UNCOMPRESSED with 0 terms
                meta.write_vint(0).expect("field");
                meta.write_byte(BINARY).expect("binary");
                meta.write_vint(BINARY_FIXED_UNCOMPRESSED).expect("fixed");
                meta.write_long(-1).expect("missing");
                meta.write_vint(0).expect("min len");
                meta.write_vint(0).expect("max len");
                meta.write_vlong(0).expect("dict count");
                meta.write_long(0).expect("offset");
                // ordinals: 0 values
                meta.write_vint(0).expect("field");
                meta.write_byte(NUMERIC).expect("numeric");
                meta.write_vint(DELTA_COMPRESSED).expect("delta");
                meta.write_long(-1).expect("missing");
                meta.write_vint(1).expect("packed version");
                meta.write_long(0).expect("offset");
                meta.write_vlong(0).expect("ord count");
                meta.write_vint(64).expect("block size");
                // addresses: monotonic at data header end
                meta.write_vint(0).expect("field");
                meta.write_byte(NUMERIC).expect("numeric");
                meta.write_vint(DELTA_COMPRESSED).expect("delta");
                meta.write_long(-1).expect("missing");
                meta.write_vint(1).expect("packed version");
                let mut header = CodecOutput::new(Vec::new());
                header
                    .write_header("Lucene45DocValuesData", 0)
                    .expect("header");
                meta.write_long(header.position() as i64).expect("offset");
                meta.write_vlong(1).expect("count");
                meta.write_vint(64).expect("block size");
            },
            |data| {
                data.write_vlong(0).expect("min");
                data.write_int(0).expect("avg");
                data.write_vint(65).expect("bits > 64");
            },
        );
        assert!(monotonic_segment.doc_values().is_err());
    }

    #[test]
    fn rejects_zero_length_binary_dictionary_with_huge_count() {
        let segment = dv_segment(
            1,
            |meta| {
                meta.write_vint(0).expect("field");
                meta.write_byte(SORTED).expect("kind");
                meta.write_vint(0).expect("field");
                meta.write_byte(BINARY).expect("binary");
                meta.write_vint(BINARY_FIXED_UNCOMPRESSED).expect("fixed");
                meta.write_long(-1).expect("missing");
                meta.write_vint(0).expect("min len");
                meta.write_vint(0).expect("max len");
                meta.write_vlong(i64::MAX).expect("huge count");
                meta.write_long(0).expect("offset");
            },
            |_| {},
        );
        assert!(segment.doc_values().is_err());
    }

    #[test]
    fn rejects_bits_zero_repetition_exceeding_bounds() {
        let segment = dv_segment(
            1,
            |meta| {
                meta.write_vint(0).expect("field");
                meta.write_byte(NUMERIC).expect("kind");
                meta.write_vint(DELTA_COMPRESSED).expect("format");
                meta.write_long(-1).expect("missing");
                meta.write_vint(1).expect("packed version");
                let mut header = CodecOutput::new(Vec::new());
                header
                    .write_header("Lucene45DocValuesData", 0)
                    .expect("header");
                meta.write_long(header.position() as i64).expect("offset");
                meta.write_vlong(i64::MAX).expect("huge count");
                meta.write_vint(16384).expect("block size");
            },
            |data| {
                // bits = 0, min = 0
                data.write_byte(1).expect("token");
            },
        );
        assert!(segment.doc_values().is_err());
    }

    #[test]
    fn rejects_prefix_compressed_dictionary_count_and_amplification() {
        let header_end = {
            let mut header = CodecOutput::new(Vec::new());
            header
                .write_header("Lucene45DocValuesData", 0)
                .expect("header");
            header.position() as i64
        };

        // 1. Count exceeding input.length() / 2 + 1 from tiny .dvd buffer.
        let count_segment = dv_segment(
            1,
            |meta| {
                meta.write_vint(0).expect("field");
                meta.write_byte(SORTED).expect("kind");
                meta.write_vint(0).expect("field");
                meta.write_byte(BINARY).expect("binary");
                meta.write_vint(BINARY_PREFIX_COMPRESSED).expect("prefix");
                meta.write_long(-1).expect("missing");
                meta.write_vint(0).expect("min len");
                meta.write_vint(10).expect("max len");
                meta.write_vlong(10_000_000).expect("huge count");
                meta.write_long(header_end).expect("offset");
                meta.write_vint(16).expect("address interval");
                meta.write_long(header_end).expect("addresses offset");
                meta.write_vint(1).expect("packed version");
                meta.write_vint(64).expect("block size");
            },
            |_| {},
        );
        assert!(count_segment.doc_values().is_err());

        // 2. Prefix-sharing amplification: one 64 KiB seed + 2,100 zero-suffix
        //    entries sharing the full 64 KiB prefix (~74 KiB .dvd -> > 128 MiB).
        let seed_len = 65_536usize;
        let count = 2_100usize;
        let amplification_segment = dv_segment(
            1,
            |meta| {
                meta.write_vint(0).expect("field");
                meta.write_byte(SORTED).expect("kind");
                meta.write_vint(0).expect("field");
                meta.write_byte(BINARY).expect("binary");
                meta.write_vint(BINARY_PREFIX_COMPRESSED).expect("prefix");
                meta.write_long(-1).expect("missing");
                meta.write_vint(seed_len as i32).expect("min len");
                meta.write_vint(seed_len as i32).expect("max len");
                meta.write_vlong(count as i64).expect("count");
                meta.write_long(header_end).expect("offset");
                meta.write_vint(16).expect("address interval");
                meta.write_long(header_end).expect("addresses offset");
                meta.write_vint(1).expect("packed version");
                meta.write_vint(64).expect("block size");
            },
            |data| {
                data.write_vint(0).expect("shared 0");
                data.write_vint(seed_len as i32).expect("seed length");
                data.write_bytes(&vec![b'a'; seed_len]).expect("seed bytes");
                for _ in 1..count {
                    data.write_vint(seed_len as i32).expect("shared seed");
                    data.write_vint(0).expect("suffix length 0");
                }
            },
        );
        let err = amplification_segment
            .doc_values()
            .expect_err("prefix-sharing amplification past 128 MiB must fail");
        assert!(
            format!("{err}").contains("exceeds byte limit"),
            "unexpected error: {err}"
        );
    }
}
