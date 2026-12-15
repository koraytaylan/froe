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
const MAX_DECODED_BYTES: usize = MAX_DICTIONARY_BYTES;
const MAX_PACKED_VALUES: usize = 16 << 20;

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
        let mut decoded_bytes: usize = 0;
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
                    let decoded = ordinals
                        .into_iter()
                        .map(|ordinal| {
                            take_dictionary_value(&input, &dictionary, ordinal, &mut decoded_bytes)
                        })
                        .collect::<Result<Vec<_>>>()?;
                    DecodedDocValues::Sorted(decoded)
                }
                SORTED_SET => read_sorted_set(
                    &mut metadata,
                    &mut input,
                    number,
                    documents,
                    &mut decoded_bytes,
                )?,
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
    decoded_bytes: &mut usize,
) -> Result<DecodedDocValues> {
    let layout = metadata.vint()?;
    if layout == SORTED_SET_SINGLE_VALUED_SORTED {
        let dictionary = read_dictionary(metadata, input, number, documents)?;
        let ordinals = read_ordinals(metadata, input, number, documents)?;
        let sets = ordinals
            .into_iter()
            .map(|ordinal| {
                take_dictionary_value(input, &dictionary, ordinal, decoded_bytes)
                    .map(|value| value.into_iter().collect())
            })
            .collect::<Result<Vec<Vec<Vec<u8>>>>>()?;
        return Ok(DecodedDocValues::SortedSet(sets));
    }
    if layout != SORTED_SET_WITH_ADDRESSES {
        return Err(metadata.malformed(format!("sorted-set layout {layout}")));
    }
    let dictionary = read_dictionary(metadata, input, number, documents)?;
    let ordinals = read_ordinals(
        metadata,
        input,
        number,
        documents
            .saturating_mul(dictionary.len().max(1))
            .min(MAX_PACKED_VALUES),
    )?;
    expect_entry(metadata, number, NUMERIC)?;
    let entry = read_numeric_entry(metadata)?;
    input.seek(entry.offset)?;
    let addresses = monotonic(input, documents, entry.block_size)?;
    let mut sets = Vec::with_capacity(documents.min(1 << 20));
    let mut start = 0usize;
    for end in addresses {
        let end =
            usize::try_from(end).map_err(|_| input.malformed("negative sorted-set address"))?;
        let slice = ordinals
            .get(start..end)
            .ok_or_else(|| input.malformed("a sorted-set address past its ordinals"))?;
        let mut set = Vec::with_capacity(slice.len());
        for &ordinal in slice {
            if let Some(value) =
                take_dictionary_value(input, &dictionary, ordinal, decoded_bytes)?
            {
                set.push(value);
            }
        }
        sets.push(set);
        start = end;
    }
    Ok(DecodedDocValues::SortedSet(sets))
}

/// Resolves one ordinal against `dictionary` while bounding cumulative decoded bytes.
fn take_dictionary_value(
    input: &ByteInput<'_>,
    dictionary: &[Vec<u8>],
    ordinal: i64,
    decoded_bytes: &mut usize,
) -> Result<Option<Vec<u8>>> {
    let Some(bytes) = usize::try_from(ordinal)
        .ok()
        .and_then(|at| dictionary.get(at))
    else {
        return Ok(None);
    };
    let updated = decoded_bytes
        .checked_add(bytes.len())
        .filter(|&total| total <= MAX_DECODED_BYTES)
        .ok_or_else(|| input.malformed("decoded doc-values dictionary bytes exceed limit"))?;
    *decoded_bytes = updated;
    Ok(Some(bytes.clone()))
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
    if entry.count > MAX_PACKED_VALUES {
        return Err(input.malformed(format!("numeric entry count {} exceeds limit", entry.count)));
    }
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
                let end = usize::try_from(end)
                    .map_err(|_| input.malformed("negative binary dictionary end"))?;
                if end < previous {
                    return Err(input.malformed("non-monotonic binary dictionary end"));
                }
                if end > MAX_DICTIONARY_BYTES {
                    return Err(input.malformed("binary dictionary exceeds byte limit"));
                }
                if start
                    .checked_add(end)
                    .is_none_or(|absolute_end| absolute_end > input.length())
                {
                    return Err(input.malformed("binary dictionary end past data length"));
                }
                input.seek(start + previous)?;
                values.push(input.take(end - previous)?.to_vec());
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
    if entry.count > max_count || entry.count > MAX_PACKED_VALUES {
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
    if count > MAX_PACKED_VALUES {
        return Err(input.malformed(format!("block_packed count {count} exceeds limit")));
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
    if count > MAX_PACKED_VALUES {
        return Err(input.malformed(format!("monotonic count {count} exceeds limit")));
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
#[path = "values_tests.rs"]
mod tests;

#[cfg(test)]
mod decoded_bytes_tests {
    use std::collections::BTreeMap;

    use super::{
        BINARY, BINARY_FIXED_UNCOMPRESSED, DELTA_COMPRESSED, NUMERIC, SORTED, SORTED_SET,
        SORTED_SET_SINGLE_VALUED_SORTED, SORTED_SET_WITH_ADDRESSES, SegmentFiles,
    };
    use crate::error::Error;
    use crate::index::lucene::codec::data_output::CodecOutput;

    fn build_segment(
        document_count: i32,
        write: impl FnOnce(&mut CodecOutput<Vec<u8>>, &mut CodecOutput<Vec<u8>>),
    ) -> SegmentFiles {
        let mut data = CodecOutput::new(Vec::new());
        data.write_header("Lucene45DocValuesData", 0)
            .expect("header");
        let mut meta = CodecOutput::new(Vec::new());
        meta.write_header("Lucene45ValuesMetadata", 0)
            .expect("header");
        write(&mut meta, &mut data);
        meta.write_vint(-1).expect("end");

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

    fn write_single_term_fixed_dictionary(
        meta: &mut CodecOutput<Vec<u8>>,
        data: &mut CodecOutput<Vec<u8>>,
        field: i32,
        term_len: usize,
    ) {
        let dict_offset = data.position() as i64;
        data.write_bytes(&vec![b'a'; term_len])
            .expect("dictionary bytes");
        meta.write_vint(field).expect("field");
        meta.write_byte(BINARY).expect("binary");
        meta.write_vint(BINARY_FIXED_UNCOMPRESSED).expect("fixed");
        meta.write_long(-1).expect("missing");
        meta.write_vint(term_len as i32).expect("min len");
        meta.write_vint(term_len as i32).expect("max len");
        meta.write_vlong(1).expect("dict count");
        meta.write_long(dict_offset).expect("dict offset");
    }

    fn write_zero_ordinals(
        meta: &mut CodecOutput<Vec<u8>>,
        data: &mut CodecOutput<Vec<u8>>,
        field: i32,
        count: i64,
    ) {
        let ordinals_offset = data.position() as i64;
        data.write_byte(1).expect("bits=0, min=0");
        meta.write_vint(field).expect("field");
        meta.write_byte(NUMERIC).expect("numeric");
        meta.write_vint(DELTA_COMPRESSED).expect("delta");
        meta.write_long(-1).expect("missing");
        meta.write_vint(1).expect("packed version");
        meta.write_long(ordinals_offset).expect("ordinals offset");
        meta.write_vlong(count).expect("ordinals count");
        meta.write_vint(64).expect("block size");
    }

    fn write_monotonic_addresses(
        meta: &mut CodecOutput<Vec<u8>>,
        data: &mut CodecOutput<Vec<u8>>,
        field: i32,
        count: i64,
        minimum: i64,
        average: f32,
    ) {
        let addresses_offset = data.position() as i64;
        data.write_vlong(minimum).expect("min");
        data.write_int(average.to_bits() as i32).expect("avg");
        data.write_vint(0).expect("bits=0");
        meta.write_vint(field).expect("field");
        meta.write_byte(NUMERIC).expect("numeric");
        meta.write_vint(DELTA_COMPRESSED).expect("delta");
        meta.write_long(-1).expect("missing");
        meta.write_vint(1).expect("packed version");
        meta.write_long(addresses_offset).expect("addresses offset");
        meta.write_vlong(count).expect("count");
        meta.write_vint(64).expect("block size");
    }

    #[test]
    fn rejects_sorted_repeated_dictionary_references_past_limit() {
        let documents = 33i32;
        let term_len = 4 << 20;
        let segment = build_segment(documents, |meta, data| {
            meta.write_vint(0).expect("field");
            meta.write_byte(SORTED).expect("kind");
            write_single_term_fixed_dictionary(meta, data, 0, term_len);
            write_zero_ordinals(meta, data, 0, i64::from(documents));
        });
        let err = segment
            .doc_values()
            .expect_err("repeated dictionary references in SORTED must fail");
        assert!(
            matches!(err, Error::InvalidFormat { .. }),
            "unexpected error: {err:?}"
        );
        assert!(
            format!("{err}").contains("decoded doc-values dictionary bytes exceed limit"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn rejects_sorted_set_single_valued_repeated_dictionary_references_past_limit() {
        let documents = 33i32;
        let term_len = 4 << 20;
        let segment = build_segment(documents, |meta, data| {
            meta.write_vint(0).expect("field");
            meta.write_byte(SORTED_SET).expect("kind");
            meta.write_vint(SORTED_SET_SINGLE_VALUED_SORTED)
                .expect("layout");
            write_single_term_fixed_dictionary(meta, data, 0, term_len);
            write_zero_ordinals(meta, data, 0, i64::from(documents));
        });
        let err = segment.doc_values().expect_err(
            "repeated dictionary references in SORTED_SET_SINGLE_VALUED_SORTED must fail",
        );
        assert!(
            matches!(err, Error::InvalidFormat { .. }),
            "unexpected error: {err:?}"
        );
        assert!(
            format!("{err}").contains("decoded doc-values dictionary bytes exceed limit"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn rejects_sorted_set_with_addresses_repeated_dictionary_references_past_limit() {
        let documents = 33i32;
        let term_len = 4 << 20;
        let segment = build_segment(documents, |meta, data| {
            meta.write_vint(0).expect("field");
            meta.write_byte(SORTED_SET).expect("kind");
            meta.write_vint(SORTED_SET_WITH_ADDRESSES).expect("layout");
            write_single_term_fixed_dictionary(meta, data, 0, term_len);
            write_zero_ordinals(meta, data, 0, i64::from(documents));
            write_monotonic_addresses(meta, data, 0, i64::from(documents), 1, 1.0);
        });
        let err = segment
            .doc_values()
            .expect_err("repeated dictionary references in SORTED_SET_WITH_ADDRESSES must fail");
        assert!(
            matches!(err, Error::InvalidFormat { .. }),
            "unexpected error: {err:?}"
        );
        assert!(
            format!("{err}").contains("decoded doc-values dictionary bytes exceed limit"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn rejects_cumulative_decoded_bytes_across_fields() {
        let documents = 17i32;
        let term_len = 4 << 20;
        let segment = build_segment(documents, |meta, data| {
            // Field 0: 17 * 4 MiB = 68 MiB (under 128 MiB limit)
            meta.write_vint(0).expect("field");
            meta.write_byte(SORTED).expect("kind");
            write_single_term_fixed_dictionary(meta, data, 0, term_len);
            write_zero_ordinals(meta, data, 0, i64::from(documents));

            // Field 1: 17 * 4 MiB = 68 MiB -> cumulative 136 MiB > 128 MiB limit
            meta.write_vint(1).expect("field");
            meta.write_byte(SORTED).expect("kind");
            write_single_term_fixed_dictionary(meta, data, 1, term_len);
            write_zero_ordinals(meta, data, 1, i64::from(documents));
        });
        let err = segment
            .doc_values()
            .expect_err("cumulative decoded bytes across fields must fail");
        assert!(
            matches!(err, Error::InvalidFormat { .. }),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn rejects_sorted_set_with_addresses_negative_end() {
        let segment = build_segment(2, |meta, data| {
            meta.write_vint(0).expect("field");
            meta.write_byte(SORTED_SET).expect("kind");
            meta.write_vint(SORTED_SET_WITH_ADDRESSES).expect("layout");
            write_single_term_fixed_dictionary(meta, data, 0, 1);
            write_zero_ordinals(meta, data, 0, 2);
            // Produces addresses [0, -1]: minimum = 0, average = -1.0, bits = 0.
            write_monotonic_addresses(meta, data, 0, 2, 0, -1.0);
        });
        let err = segment
            .doc_values()
            .expect_err("negative sorted-set address must fail");
        assert!(
            matches!(err, Error::InvalidFormat { .. }),
            "unexpected error: {err:?}"
        );
        assert!(
            format!("{err}").contains("negative sorted-set address"),
            "unexpected error: {err}"
        );
    }
}
