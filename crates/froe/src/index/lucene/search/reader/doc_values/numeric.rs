//! Numeric streams by random access: the packed-integer readers
//! (`util/packed/PackedInts.java`, `BlockPackedReader.java`,
//! `MonotonicBlockPackedReader.java`, `Packed64SingleBlock.java`,
//! `DirectPackedReader.java`), the `Lucene45` numeric entry and its three
//! formats with the missing bitset (`codecs/lucene45/
//! Lucene45DocValuesProducer.java` `readNumericEntry`, `getNumeric`,
//! `getMissingBits`), and the values norms and numeric doc values hand out.
//!
//! The layouts are `docs/analysis/lucene-4-7-codec.md` §2 and §8.1.1. Every
//! offset and count a file supplies is checked against the file before it
//! is used; a value is decoded where it is asked for, never the stream
//! whole.

use crate::index::lucene::search::api::{NumericValues, SearchError};
use crate::index::lucene::search::reader::segment::from_record;
use crate::index::lucene::segment_reader::{ByteInput, zig_zag_decode};

/// `Lucene45DocValuesConsumer.DELTA_COMPRESSED`.
pub(super) const DELTA_COMPRESSED: i32 = 0;
/// `Lucene45DocValuesConsumer.GCD_COMPRESSED` — **1** here, 3 in norms.
pub(super) const GCD_COMPRESSED: i32 = 1;
/// `Lucene45DocValuesConsumer.TABLE_COMPRESSED` — **2** here, 1 in norms.
pub(super) const TABLE_COMPRESSED: i32 = 2;

/// `PackedInts.VERSION_START`: `PACKED` padded to whole longs.
const PACKED_VERSION_START: i32 = 0;
/// `PackedInts.VERSION_CURRENT` (`VERSION_BYTE_ALIGNED`).
const PACKED_VERSION_CURRENT: i32 = 1;

/// `AbstractBlockPackedWriter.MIN_BLOCK_SIZE`.
const MIN_BLOCK_SIZE: i32 = 64;
/// `AbstractBlockPackedWriter.MAX_BLOCK_SIZE`, `1 << (30 - 3)`.
const MAX_BLOCK_SIZE: i32 = 1 << 27;

/// The widths `Packed64SingleBlock.isSupported` accepts.
const SINGLE_BLOCK_WIDTHS: [u32; 14] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 12, 16, 21, 32];

/// One file's bytes, with its name for errors.
#[derive(Clone, Copy)]
pub(crate) struct Bytes<'a> {
    pub(crate) name: &'a str,
    pub(crate) bytes: &'a [u8],
}

impl<'a> Bytes<'a> {
    /// The corrupt-file error at this file.
    pub(super) fn corrupt(self, details: impl std::fmt::Display) -> SearchError {
        SearchError::Corrupt(format!("{}: {details}", self.name))
    }

    /// `length` bytes at `at`, which must lie inside the file.
    pub(super) fn slice(self, at: u64, length: u64) -> Result<&'a [u8], SearchError> {
        let start = usize::try_from(at).ok();
        let end = start.and_then(|start| start.checked_add(usize::try_from(length).ok()?));
        match (start, end) {
            (Some(start), Some(end)) if end <= self.bytes.len() => Ok(&self.bytes[start..end]),
            _ => Err(self.corrupt(format!(
                "{length} bytes at {at}, past the end of {} bytes",
                self.bytes.len()
            ))),
        }
    }

    /// A `DataInput` positioned at `at`.
    pub(super) fn input_at(self, at: i64) -> Result<ByteInput<'a>, SearchError> {
        let mut input = ByteInput::new(self.name, self.bytes);
        let at =
            usize::try_from(at).map_err(|_| self.corrupt(format!("a negative offset {at}")))?;
        input.seek(at).map_err(|error| from_record(&error))?;
        Ok(input)
    }

    /// How many bytes lie at and after `at`.
    fn remaining(self, at: u64) -> u64 {
        (self.bytes.len() as u64).saturating_sub(at)
    }
}

/// `PackedInts.checkVersion`.
fn check_version(data: Bytes<'_>, version: i32) -> Result<(), SearchError> {
    if (PACKED_VERSION_START..=PACKED_VERSION_CURRENT).contains(&version) {
        Ok(())
    } else {
        Err(data.corrupt(format!("packed-integer version {version}")))
    }
}

/// A header-less `PACKED` stream: `count` values of `bits` bits, most
/// significant bit first, from `start`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Packed {
    start: u64,
    count: u64,
    bits: u32,
}

impl Packed {
    /// The stream at `start`, which must fit in the file; with the offset
    /// just past it (`Format.PACKED.byteCount`: whole longs before
    /// `VERSION_BYTE_ALIGNED`, whole bytes since).
    pub(super) fn new(
        data: Bytes<'_>,
        start: u64,
        version: i32,
        count: u64,
        bits: i32,
    ) -> Result<(Self, u64), SearchError> {
        check_version(data, version)?;
        let bits = u32::try_from(bits)
            .ok()
            .filter(|bits| (1..=64).contains(bits))
            .ok_or_else(|| data.corrupt(format!("{bits} bits per packed value")))?;
        let total_bits = u128::from(count) * u128::from(bits);
        let length = if version == PACKED_VERSION_START {
            total_bits.div_ceil(64) * 8
        } else {
            total_bits.div_ceil(8)
        };
        let length = u64::try_from(length)
            .ok()
            .filter(|length| *length <= data.remaining(start))
            .ok_or_else(|| {
                data.corrupt(format!(
                    "{count} packed values of {bits} bits at {start}, past the end"
                ))
            })?;
        Ok((Self { start, count, bits }, start + length))
    }

    /// Value `index` (`DirectPackedReader.get`).
    pub(super) fn get(&self, data: Bytes<'_>, index: u64) -> Result<u64, SearchError> {
        if index >= self.count {
            return Err(data.corrupt(format!("packed value {index} of {} asked for", self.count)));
        }
        let bit = u128::from(index) * u128::from(self.bits);
        let first = (bit / 8) as u64;
        let last = ((bit + u128::from(self.bits) - 1) / 8) as u64;
        let bytes = data.slice(self.start + first, last - first + 1)?;
        let mut window = 0u128;
        for byte in bytes {
            window = (window << 8) | u128::from(*byte);
        }
        let shift = bytes.len() as u32 * 8 - (bit % 8) as u32 - self.bits;
        let mask = if self.bits == 64 {
            u128::from(u64::MAX)
        } else {
            (1u128 << self.bits) - 1
        };
        Ok(((window >> shift) & mask) as u64)
    }
}

/// A header-less `PACKED_SINGLE_BLOCK` stream: each big-endian long holds
/// `64 / bits` values from its least significant bits up
/// (`Packed64SingleBlock`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct SingleBlock {
    start: u64,
    count: u64,
    bits: u32,
}

impl SingleBlock {
    /// The stream at `start` (`Packed64SingleBlock.create`, which refuses
    /// the widths it has no class for).
    pub(super) fn new(
        data: Bytes<'_>,
        start: u64,
        version: i32,
        count: u64,
        bits: i32,
    ) -> Result<Self, SearchError> {
        check_version(data, version)?;
        let bits = u32::try_from(bits)
            .ok()
            .filter(|bits| SINGLE_BLOCK_WIDTHS.contains(bits))
            .ok_or_else(|| {
                data.corrupt(format!("{bits} bits per value has no single-block form"))
            })?;
        let longs = count.div_ceil(u64::from(64 / bits));
        if longs
            .checked_mul(8)
            .is_none_or(|length| length > data.remaining(start))
        {
            return Err(data.corrupt(format!(
                "{count} single-block values of {bits} bits at {start}, past the end"
            )));
        }
        Ok(Self { start, count, bits })
    }

    /// Value `index`.
    fn get(&self, data: Bytes<'_>, index: u64) -> Result<u64, SearchError> {
        if index >= self.count {
            return Err(data.corrupt(format!("packed value {index} of {} asked for", self.count)));
        }
        let per_long = u64::from(64 / self.bits);
        let bytes = data.slice(self.start + index / per_long * 8, 8)?;
        let long = u64::from_be_bytes(bytes.try_into().expect("eight bytes"));
        let shift = (index % per_long) as u32 * self.bits;
        Ok((long >> shift) & ((1u64 << self.bits) - 1))
    }
}

/// The ordinals of a table: either packed form `PackedInts.Format.byId`
/// names.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Ordinals {
    /// `Format.PACKED` (id 0).
    Packed(Packed),
    /// `Format.PACKED_SINGLE_BLOCK` (id 1).
    SingleBlock(SingleBlock),
}

impl Ordinals {
    fn get(&self, data: Bytes<'_>, index: u64) -> Result<u64, SearchError> {
        match self {
            Self::Packed(packed) => packed.get(data, index),
            Self::SingleBlock(single) => single.get(data, index),
        }
    }
}

/// `AbstractBlockPackedWriter.checkBlockSize` and `numBlocks`, with the
/// block count bounded by what the file can hold at `minimum_bytes` a
/// block.
fn blocks(
    data: Bytes<'_>,
    at: u64,
    block_size: i32,
    count: u64,
    minimum_bytes: u64,
) -> Result<(u32, u64), SearchError> {
    if !(MIN_BLOCK_SIZE..=MAX_BLOCK_SIZE).contains(&block_size) || block_size.count_ones() != 1 {
        return Err(data.corrupt(format!(
            "block size {block_size}, not a power of two in [{MIN_BLOCK_SIZE}, {MAX_BLOCK_SIZE}]"
        )));
    }
    let block_size = block_size as u64;
    let blocks = count.div_ceil(block_size);
    if blocks.saturating_mul(minimum_bytes) > data.remaining(at) {
        return Err(data.corrupt(format!(
            "{count} block-packed values at {at}, more blocks than the file holds"
        )));
    }
    Ok((block_size.trailing_zeros(), blocks))
}

/// `BlockPackedReaderIterator.readVLong`: a `VLong` whose ninth byte
/// carries all eight bits.
fn block_vlong(input: &mut ByteInput<'_>) -> Result<u64, SearchError> {
    let mut value = 0u64;
    for shift in (0..56).step_by(7) {
        let byte = input.byte().map_err(|error| from_record(&error))?;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    let byte = input.byte().map_err(|error| from_record(&error))?;
    Ok(value | (u64::from(byte) << 56))
}

/// The offset `input` stands at.
fn position(input: &ByteInput<'_>) -> u64 {
    input.position() as u64
}

/// `BlockPackedReader`: blocks of `block_size` values, each a token, an
/// optional zigzag minimum and packed deltas from it.
#[derive(Clone, Debug)]
pub(crate) struct BlockPacked {
    shift: u32,
    count: u64,
    blocks: Vec<(i64, Option<Packed>)>,
}

impl BlockPacked {
    /// The stream at `at`, every block header read; with the offset just
    /// past it.
    pub(super) fn read(
        data: Bytes<'_>,
        at: i64,
        version: i32,
        block_size: i32,
        count: i64,
    ) -> Result<(Self, u64), SearchError> {
        let mut input = data.input_at(at)?;
        let count =
            u64::try_from(count).map_err(|_| data.corrupt(format!("a value count of {count}")))?;
        let (shift, block_count) = blocks(data, position(&input), block_size, count, 1)?;
        let mut blocks = Vec::with_capacity(block_count as usize);
        for block in 0..block_count {
            let token = input.byte().map_err(|error| from_record(&error))?;
            let bits = i32::from(token >> 1);
            if bits > 64 {
                return Err(data.corrupt("a block-packed block wider than 64 bits"));
            }
            let minimum = if token & 1 == 0 {
                zig_zag_decode(block_vlong(&mut input)?.wrapping_add(1))
            } else {
                0
            };
            let packed = if bits == 0 {
                None
            } else {
                let size = (count - (block << shift)).min(1 << shift);
                let (packed, end) = Packed::new(data, position(&input), version, size, bits)?;
                input
                    .seek(end as usize)
                    .map_err(|error| from_record(&error))?;
                Some(packed)
            };
            blocks.push((minimum, packed));
        }
        let end = position(&input);
        Ok((
            Self {
                shift,
                count,
                blocks,
            },
            end,
        ))
    }

    /// Value `index`: the block's minimum plus its packed delta.
    pub(super) fn get(&self, data: Bytes<'_>, index: i64) -> Result<i64, SearchError> {
        let index = u64::try_from(index)
            .ok()
            .filter(|index| *index < self.count)
            .ok_or_else(|| data.corrupt(format!("value {index} of {} asked for", self.count)))?;
        let (minimum, packed) = &self.blocks[(index >> self.shift) as usize];
        let delta = match packed {
            Some(packed) => packed.get(data, index & ((1 << self.shift) - 1))?,
            None => 0,
        };
        Ok(minimum.wrapping_add(delta as i64))
    }
}

/// `MonotonicBlockPackedReader`: per block a minimum, a float slope and
/// packed zigzag deviations from the line.
#[derive(Clone, Debug)]
pub(crate) struct Monotonic {
    shift: u32,
    count: u64,
    blocks: Vec<(i64, f32, Option<Packed>)>,
}

impl Monotonic {
    /// The stream at `at`, every block header read.
    pub(super) fn read(
        data: Bytes<'_>,
        at: i64,
        version: i32,
        block_size: i32,
        count: i64,
    ) -> Result<Self, SearchError> {
        let mut input = data.input_at(at)?;
        let count =
            u64::try_from(count).map_err(|_| data.corrupt(format!("a value count of {count}")))?;
        // A minimum, a four-byte average and a width: six bytes at least.
        let (shift, block_count) = blocks(data, position(&input), block_size, count, 6)?;
        let mut blocks = Vec::with_capacity(block_count as usize);
        for block in 0..block_count {
            let minimum = input.vlong().map_err(|error| from_record(&error))?;
            let average = f32::from_bits(input.int().map_err(|error| from_record(&error))? as u32);
            let bits = input.vint().map_err(|error| from_record(&error))?;
            if !(0..=64).contains(&bits) {
                return Err(data.corrupt(format!("a monotonic block of {bits} bits")));
            }
            let packed = if bits == 0 {
                None
            } else {
                let size = (count - (block << shift)).min(1 << shift);
                let (packed, end) = Packed::new(data, position(&input), version, size, bits)?;
                input
                    .seek(end as usize)
                    .map_err(|error| from_record(&error))?;
                Some(packed)
            };
            blocks.push((minimum, average, packed));
        }
        Ok(Self {
            shift,
            count,
            blocks,
        })
    }

    /// How many values the stream holds.
    #[cfg(test)]
    pub(super) const fn count(&self) -> u64 {
        self.count
    }

    /// Value `index`: `minimum + (long) (idx * average) +
    /// zigZagDecode(delta)`, the product a float one.
    pub(super) fn get(&self, data: Bytes<'_>, index: i64) -> Result<i64, SearchError> {
        let index = u64::try_from(index)
            .ok()
            .filter(|index| *index < self.count)
            .ok_or_else(|| data.corrupt(format!("value {index} of {} asked for", self.count)))?;
        let (minimum, average, packed) = &self.blocks[(index >> self.shift) as usize];
        let in_block = index & ((1 << self.shift) - 1);
        let delta = match packed {
            Some(packed) => packed.get(data, in_block)?,
            None => 0,
        };
        // `idx` is an int below 2^27 widened to float, as Java widens it.
        #[expect(
            clippy::cast_precision_loss,
            reason = "MonotonicBlockPackedReader multiplies the index, widened to float, by a float"
        )]
        let line = (in_block as f32 * average) as i64;
        Ok(minimum
            .wrapping_add(line)
            .wrapping_add(zig_zag_decode(delta)))
    }
}

/// A numeric stream as the producers decode it (`LongValues`).
#[derive(Clone, Debug)]
pub(crate) enum LongValues {
    /// `DELTA_COMPRESSED`: block-packed values.
    Delta(BlockPacked),
    /// `GCD_COMPRESSED`: `minimum + multiplier * quotient`.
    Gcd {
        minimum: i64,
        multiplier: i64,
        quotients: BlockPacked,
    },
    /// `TABLE_COMPRESSED`: `table[(int) ordinal]`.
    Table { table: Vec<i64>, ordinals: Ordinals },
    /// Norms' `UNCOMPRESSED`: one signed byte per document.
    Bytes { start: u64, count: u64 },
}

impl LongValues {
    /// Value `index`.
    pub(super) fn get(&self, data: Bytes<'_>, index: i64) -> Result<i64, SearchError> {
        match self {
            Self::Delta(values) => values.get(data, index),
            Self::Gcd {
                minimum,
                multiplier,
                quotients,
            } => Ok(minimum.wrapping_add(multiplier.wrapping_mul(quotients.get(data, index)?))),
            Self::Table { table, ordinals } => {
                let index = u64::try_from(index)
                    .map_err(|_| data.corrupt(format!("value {index} asked for")))?;
                // `table[(int) ords.get(id)]`.
                let ordinal = ordinals.get(data, index)? as i32;
                usize::try_from(ordinal)
                    .ok()
                    .and_then(|at| table.get(at))
                    .copied()
                    .ok_or_else(|| {
                        data.corrupt(format!(
                            "ordinal {ordinal} past a table of {} values",
                            table.len()
                        ))
                    })
            }
            Self::Bytes { start, count } => {
                // `bytes[docID]`: past the array, the JVM's exception. A
                // sentinel hit's `Integer.MAX_VALUE` reaches it through
                // `explain` on a single-leaf index (task 1349).
                let index = u64::try_from(index)
                    .ok()
                    .filter(|index| index < count)
                    .ok_or_else(|| {
                        SearchError::Corrupt(format!(
                            "searcher misuse: ArrayIndexOutOfBoundsException: \
                             Index {index} out of bounds for length {count}"
                        ))
                    })?;
                Ok(i64::from(data.slice(start + index, 1)?[0] as i8))
            }
        }
    }
}

/// A `Lucene45` numeric entry of `.dvm` (`readNumericEntry`).
#[derive(Clone, Debug)]
pub(super) struct NumericEntry {
    pub(super) format: i32,
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "read by #[cfg(test)] docs_with_field")
    )]
    pub(super) missing_offset: i64,
    pub(super) packed_version: i32,
    pub(super) offset: i64,
    pub(super) count: i64,
    pub(super) block_size: i32,
    minimum: i64,
    divisor: i64,
    table: Vec<i64>,
}

/// `readNumericEntry`.
pub(super) fn read_numeric_entry(meta: &mut ByteInput<'_>) -> Result<NumericEntry, SearchError> {
    let read = |error: crate::Error| from_record(&error);
    let format = meta.vint().map_err(read)?;
    let missing_offset = meta.long().map_err(read)?;
    let packed_version = meta.vint().map_err(read)?;
    let offset = meta.long().map_err(read)?;
    let count = meta.vlong().map_err(read)?;
    let block_size = meta.vint().map_err(read)?;
    let mut entry = NumericEntry {
        format,
        missing_offset,
        packed_version,
        offset,
        count,
        block_size,
        minimum: 0,
        divisor: 0,
        table: Vec::new(),
    };
    match format {
        GCD_COMPRESSED => {
            entry.minimum = meta.long().map_err(read)?;
            entry.divisor = meta.long().map_err(read)?;
        }
        TABLE_COMPRESSED => {
            if count > i64::from(i32::MAX) {
                return Err(read(meta.malformed(
                    "TABLE_COMPRESSED with more than Integer.MAX_VALUE values",
                )));
            }
            let size = meta.vint().map_err(read)?;
            if !(0..=256).contains(&size) {
                return Err(read(meta.malformed(format!(
                    "TABLE_COMPRESSED with {size} distinct values"
                ))));
            }
            for _ in 0..size {
                entry.table.push(meta.long().map_err(read)?);
            }
        }
        DELTA_COMPRESSED => {}
        other => return Err(read(meta.malformed(format!("numeric format {other}")))),
    }
    Ok(entry)
}

/// `getNumeric(NumericEntry)`.
pub(super) fn numeric_values(
    data: Bytes<'_>,
    entry: &NumericEntry,
) -> Result<LongValues, SearchError> {
    match entry.format {
        GCD_COMPRESSED => Ok(LongValues::Gcd {
            minimum: entry.minimum,
            multiplier: entry.divisor,
            quotients: BlockPacked::read(
                data,
                entry.offset,
                entry.packed_version,
                entry.block_size,
                entry.count,
            )?
            .0,
        }),
        TABLE_COMPRESSED => {
            // `PackedInts.bitsRequired(table.length - 1)`, which refuses a
            // negative maximum.
            let maximum = u64::try_from(entry.table.len() as i64 - 1)
                .map_err(|_| data.corrupt("an empty TABLE_COMPRESSED table"))?;
            let bits = crate::index::lucene::codec::packed::bits_required(maximum) as i32;
            let start = u64::try_from(entry.offset)
                .map_err(|_| data.corrupt(format!("a negative offset {}", entry.offset)))?;
            let count = u64::try_from(entry.count)
                .map_err(|_| data.corrupt(format!("a value count of {}", entry.count)))?;
            let (ordinals, _) = Packed::new(data, start, entry.packed_version, count, bits)?;
            Ok(LongValues::Table {
                table: entry.table.clone(),
                ordinals: Ordinals::Packed(ordinals),
            })
        }
        _ => Ok(LongValues::Delta(
            BlockPacked::read(
                data,
                entry.offset,
                entry.packed_version,
                entry.block_size,
                entry.count,
            )?
            .0,
        )),
    }
}

/// `NumericDocValues` over a decoded stream: norms and `NUMERIC` doc
/// values.
pub(crate) struct Numeric<'a> {
    pub(super) data: Bytes<'a>,
    pub(super) values: LongValues,
}

impl NumericValues for Numeric<'_> {
    fn get(&self, doc: i32) -> Result<i64, SearchError> {
        self.values.get(self.data, i64::from(doc))
    }
}

/// `getDocsWithField`: which documents carry a value.
#[cfg(test)]
pub(crate) enum DocsWithField<'a> {
    /// `Bits.MatchAllBits`: no bitset was written.
    All { max_doc: i32 },
    /// `getMissingBits`: one bit per document, least significant first.
    Bits {
        data: Bytes<'a>,
        offset: u64,
        max_doc: i32,
    },
    /// `SortedDocsWithField`: an ordinal other than `-1`.
    Sorted(
        Box<dyn crate::index::lucene::search::api::SortedValues + 'a>,
        i32,
    ),
    /// `SortedSetDocsWithField`: a first ordinal.
    SortedSet(
        Box<dyn crate::index::lucene::search::api::SortedSetValues + 'a>,
        i32,
    ),
}

#[cfg(test)]
impl DocsWithField<'_> {
    /// `length()`: the segment's `maxDoc`.
    pub(crate) const fn len(&self) -> i32 {
        match self {
            Self::All { max_doc }
            | Self::Bits { max_doc, .. }
            | Self::Sorted(_, max_doc)
            | Self::SortedSet(_, max_doc) => *max_doc,
        }
    }

    /// `get(doc)`.
    pub(crate) fn get(&mut self, doc: i32) -> Result<bool, SearchError> {
        match self {
            Self::All { .. } => Ok(true),
            Self::Bits { data, offset, .. } => {
                let doc = u64::try_from(doc)
                    .map_err(|_| data.corrupt(format!("document {doc} asked for")))?;
                let byte = data.slice(*offset + (doc >> 3), 1)?[0];
                Ok(byte & (1 << (doc & 7)) != 0)
            }
            Self::Sorted(values, _) => Ok(values.ord(doc)? >= 0),
            Self::SortedSet(values, _) => {
                values.set_document(doc)?;
                Ok(values.next_ord()? != crate::index::lucene::search::api::NO_MORE_ORDS)
            }
        }
    }
}

/// `getMissingBits(offset)`.
#[cfg(test)]
pub(super) fn missing_bits(
    data: Bytes<'_>,
    offset: i64,
    max_doc: i32,
) -> Result<DocsWithField<'_>, SearchError> {
    if offset == -1 {
        return Ok(DocsWithField::All { max_doc });
    }
    let offset = u64::try_from(offset)
        .map_err(|_| data.corrupt(format!("a missing-bitset offset of {offset}")))?;
    Ok(DocsWithField::Bits {
        data,
        offset,
        max_doc,
    })
}

#[cfg(test)]
mod tests {
    use super::DocsWithField;
    use crate::index::lucene::codec::field_infos::DocValuesType;
    use crate::index::lucene::search::api::NumericValues;
    use crate::index::lucene::search::reader::doc_values::tests::{numeric_records, produce};

    /// hash-ordered table, an overflowing delta that takes the table — over
    /// several 16,384-value blocks, with the missing bitset.
    #[test]
    fn every_numeric_format_reads_back_with_its_missing_bits() {
        let documents = 40_000i32;
        let fields: Vec<(i32, Vec<Option<i64>>)> = vec![
            // DELTA_COMPRESSED, nothing missing.
            (
                0,
                (0..documents)
                    .map(|doc| Some(i64::from(doc) * 7 - 3))
                    .collect(),
            ),
            // GCD_COMPRESSED past the table limit, some missing (as 0).
            (
                1,
                (0..documents)
                    .map(|doc| (doc % 9 != 4).then_some(i64::from(doc % 3000) * 1000))
                    .collect(),
            ),
            // TABLE_COMPRESSED: few values, a wide delta.
            (
                2,
                (0..documents)
                    .map(|doc| Some([1i64 << 50, -7, 3, 1 << 20][(doc % 4) as usize]))
                    .collect(),
            ),
            // A negative and a positive double's raw bits: the delta
            // overflows, the table takes it.
            (
                3,
                (0..documents)
                    .map(|doc| {
                        (doc % 13 != 0).then(|| {
                            [(-2.5f64).to_bits() as i64, 1.5f64.to_bits() as i64]
                                [(doc % 2) as usize]
                        })
                    })
                    .collect(),
            ),
            // Extremes: the delta overflows with too many values for a table.
            (
                4,
                (0..documents)
                    .map(|doc| {
                        Some(match doc % 3 {
                            0 => i64::MIN + i64::from(doc),
                            1 => i64::MAX - i64::from(doc),
                            _ => i64::from(doc),
                        })
                    })
                    .collect(),
            ),
        ];
        let producer = produce(documents, |consumer| {
            for (number, values) in &fields {
                consumer
                    .add_numeric(*number, &mut numeric_records(values))
                    .expect("a field");
            }
        });
        for (number, values) in &fields {
            let numeric = producer.numeric(*number).expect("the field");
            let mut with = producer
                .docs_with_field(*number, DocValuesType::Numeric)
                .expect("the bits");
            assert_eq!(with.len(), documents);
            for (doc, value) in values.iter().enumerate() {
                let doc = doc as i32;
                assert_eq!(
                    numeric.get(doc).expect("a value"),
                    value.unwrap_or(0),
                    "field {number} document {doc}"
                );
                assert_eq!(
                    with.get(doc).expect("a bit"),
                    value.is_some(),
                    "field {number} document {doc}"
                );
            }
            assert!(numeric.get(documents).is_err());
        }
        assert!(matches!(
            producer.docs_with_field(0, DocValuesType::Numeric),
            Ok(DocsWithField::All { .. })
        ));
        assert!(producer.numeric(9).is_err());
    }
}
