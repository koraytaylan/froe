//! `BINARY`, `SORTED` and `SORTED_SET` doc values by random access
//! (`codecs/lucene45/Lucene45DocValuesProducer.java` `readBinaryEntry`,
//! `getBinary` with its fixed, variable and prefix-compressed readers,
//! `getSorted`, `getSortedSet`; `index/SingletonSortedSetDocValues.java`;
//! `index/SortedDocValues.java` `lookupTerm`), to
//! `docs/analysis/lucene-4-7-codec.md` §8.1.2–§8.1.3.
//!
//! A `SORTED` field's dictionary is a binary entry and its ordinals a
//! block-packed stream read **whatever format the entry declares**, as
//! `getSorted` reads them; a sorted set's flat ordinals go through
//! `getNumeric` and its per-document index is a monotonic stream, the
//! declared `DELTA_COMPRESSED` of that entry inert.

use super::numeric::{BlockPacked, Bytes, LongValues, Monotonic, NumericEntry};
use crate::index::lucene::search::api::{
    BinaryValues, NO_MORE_ORDS, SearchError, SortedSetValues, SortedValues,
};
use crate::index::lucene::search::reader::segment::from_record;
use crate::index::lucene::segment_reader::ByteInput;

/// Maximum ordinals accepted for `SORTED_SET_WITH_ADDRESSES` (matching
/// `MAX_PACKED_VALUES`).
const MAX_SORTED_SET_ORDINALS: i64 = 16 << 20;

/// `Lucene45DocValuesConsumer.BINARY_FIXED_UNCOMPRESSED`.
const BINARY_FIXED_UNCOMPRESSED: i32 = 0;
/// `BINARY_VARIABLE_UNCOMPRESSED`.
const BINARY_VARIABLE_UNCOMPRESSED: i32 = 1;
/// `BINARY_PREFIX_COMPRESSED`.
const BINARY_PREFIX_COMPRESSED: i32 = 2;

/// A binary entry of `.dvm` (`readBinaryEntry`).
#[derive(Clone, Debug)]
pub(super) struct BinaryEntry {
    format: i32,
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "read by #[cfg(test)] docs_with_field")
    )]
    pub(super) missing_offset: i64,
    maximum_length: i32,
    pub(super) count: i64,
    offset: i64,
    address_interval: i32,
    addresses_offset: i64,
    packed_version: i32,
    block_size: i32,
}

/// `readBinaryEntry`.
pub(super) fn read_binary_entry(meta: &mut ByteInput<'_>) -> Result<BinaryEntry, SearchError> {
    let read = |error: crate::Error| from_record(&error);
    let format = meta.vint().map_err(read)?;
    let missing_offset = meta.long().map_err(read)?;
    let _minimum_length = meta.vint().map_err(read)?;
    let maximum_length = meta.vint().map_err(read)?;
    let count = meta.vlong().map_err(read)?;
    let offset = meta.long().map_err(read)?;
    let mut entry = BinaryEntry {
        format,
        missing_offset,
        maximum_length,
        count,
        offset,
        address_interval: 0,
        addresses_offset: 0,
        packed_version: 0,
        block_size: 0,
    };
    match format {
        BINARY_FIXED_UNCOMPRESSED => {}
        BINARY_PREFIX_COMPRESSED => {
            entry.address_interval = meta.vint().map_err(read)?;
            entry.addresses_offset = meta.long().map_err(read)?;
            entry.packed_version = meta.vint().map_err(read)?;
            entry.block_size = meta.vint().map_err(read)?;
        }
        BINARY_VARIABLE_UNCOMPRESSED => {
            entry.addresses_offset = meta.long().map_err(read)?;
            entry.packed_version = meta.vint().map_err(read)?;
            entry.block_size = meta.vint().map_err(read)?;
        }
        other => return Err(read(meta.malformed(format!("binary format {other}")))),
    }
    Ok(entry)
}

/// A binary stream: a `BINARY` field, or a sorted field's dictionary.
#[derive(Clone, Debug)]
pub(crate) enum Binary {
    /// `getFixedBinary`: value `id` at `offset + id * maxLength`.
    Fixed { offset: i64, length: i32 },
    /// `getVariableBinary`: values between cumulative end addresses.
    Variable { offset: i64, addresses: Monotonic },
    /// `getCompressedBinary`: prefix-coded terms, every `interval`-th
    /// absolute and addressed.
    Compressed {
        offset: i64,
        interval: i64,
        count: i64,
        maximum_length: i32,
        addresses: Monotonic,
    },
}

impl Binary {
    /// `getBinary(field)` over `entry`.
    pub(super) fn open(data: Bytes<'_>, entry: &BinaryEntry) -> Result<Self, SearchError> {
        match entry.format {
            BINARY_FIXED_UNCOMPRESSED => Ok(Self::Fixed {
                offset: entry.offset,
                length: entry.maximum_length,
            }),
            BINARY_VARIABLE_UNCOMPRESSED => Ok(Self::Variable {
                offset: entry.offset,
                addresses: Monotonic::read(
                    data,
                    entry.addresses_offset,
                    entry.packed_version,
                    entry.block_size,
                    entry.count,
                )?,
            }),
            _ => {
                let interval = i64::from(entry.address_interval);
                if interval <= 0 {
                    return Err(data.corrupt(format!("an address interval of {interval}")));
                }
                // `getIntervalInstance`: one address per interval, rounded
                // up.
                let size = if entry.count % interval == 0 {
                    entry.count / interval
                } else {
                    1 + entry.count / interval
                };
                Ok(Self::Compressed {
                    offset: entry.offset,
                    interval,
                    count: entry.count,
                    maximum_length: entry.maximum_length,
                    addresses: Monotonic::read(
                        data,
                        entry.addresses_offset,
                        entry.packed_version,
                        entry.block_size,
                        size,
                    )?,
                })
            }
        }
    }

    /// Value `id` (`get(long id, BytesRef)`).
    pub(super) fn get(&self, data: Bytes<'_>, id: i64) -> Result<Vec<u8>, SearchError> {
        match self {
            Self::Fixed { offset, length } => {
                let address = id
                    .checked_mul(i64::from(*length))
                    .and_then(|relative| relative.checked_add(*offset))
                    .and_then(|address| u64::try_from(address).ok())
                    .ok_or_else(|| data.corrupt(format!("binary value {id} has no address")))?;
                let length = u64::try_from(*length)
                    .map_err(|_| data.corrupt(format!("a fixed length of {length}")))?;
                Ok(data.slice(address, length)?.to_vec())
            }
            Self::Variable { offset, addresses } => {
                let start = if id == 0 {
                    0
                } else {
                    addresses.get(data, id.wrapping_sub(1))?
                };
                let end = addresses.get(data, id)?;
                let start = offset.wrapping_add(start);
                let end = offset.wrapping_add(end);
                // `(int) (endAddress - startAddress)`.
                let length = end.wrapping_sub(start) as i32;
                let (Ok(start), Ok(length)) = (u64::try_from(start), u64::try_from(length)) else {
                    return Err(
                        data.corrupt(format!("binary value {id} at {start} of length {length}"))
                    );
                };
                Ok(data.slice(start, length)?.to_vec())
            }
            Self::Compressed { count, .. } => {
                if !(0..*count).contains(&id) {
                    return Err(data.corrupt(format!("term {id} of {count} asked for")));
                }
                let mut terms = self.block(data, id)?;
                let mut term = Vec::new();
                for _ in 0..=(id % self.interval()) {
                    term = terms.next_term()?;
                }
                Ok(term)
            }
        }
    }

    /// The address interval of a compressed dictionary.
    const fn interval(&self) -> i64 {
        match self {
            Self::Compressed { interval, .. } => *interval,
            _ => 1,
        }
    }

    /// A compressed dictionary's terms from the start of `ord`'s block.
    fn block<'a>(&self, data: Bytes<'a>, ord: i64) -> Result<Terms<'a>, SearchError> {
        let Self::Compressed {
            offset,
            interval,
            maximum_length,
            addresses,
            ..
        } = self
        else {
            unreachable!("only a compressed dictionary has blocks");
        };
        let address = offset.wrapping_add(addresses.get(data, ord / interval)?);
        Ok(Terms {
            data,
            input: data.input_at(address)?,
            term: Vec::new(),
            maximum_length: *maximum_length,
        })
    }

    /// `CompressedBinaryDocValues.lookupTerm` (`seekCeil`): a binary
    /// search over the blocks' first terms, then a scan of the block
    /// before the insertion point.
    #[cfg(test)]
    fn lookup_compressed(&self, data: Bytes<'_>, key: &[u8]) -> Result<i64, SearchError> {
        let Self::Compressed {
            interval,
            count,
            addresses,
            ..
        } = self
        else {
            unreachable!("only a compressed dictionary seeks by blocks");
        };
        let index_values = addresses.count() as i64;
        let mut low = 0i64;
        let mut high = index_values - 1;
        while low <= high {
            let mid = ((low + high) as u64 >> 1) as i64;
            let first = self.block(data, mid * interval)?.next_term()?;
            match first.as_slice().cmp(key) {
                std::cmp::Ordering::Less => low = mid + 1,
                std::cmp::Ordering::Greater => high = mid - 1,
                std::cmp::Ordering::Equal => return Ok(mid * interval),
            }
        }
        if index_values == 0 {
            return Ok(-count - 1);
        }
        // `doSeek(block < 0 ? -1 : block * interval)`, then `next()`.
        let block = low - 1;
        let (mut terms, mut ord) = if block < 0 {
            (self.block(data, 0)?, 0)
        } else {
            let mut terms = self.block(data, block * interval)?;
            terms.next_term()?;
            (terms, block * interval + 1)
        };
        while ord < *count {
            let term = terms.next_term()?;
            match term.as_slice().cmp(key) {
                std::cmp::Ordering::Equal => return Ok(ord),
                std::cmp::Ordering::Greater => return Ok(-ord - 1),
                std::cmp::Ordering::Less => ord += 1,
            }
        }
        Ok(-count - 1)
    }
}

/// `CompressedBinaryTermsEnum.next`, from a block's first term.
struct Terms<'a> {
    data: Bytes<'a>,
    input: ByteInput<'a>,
    term: Vec<u8>,
    maximum_length: i32,
}

impl Terms<'_> {
    /// The next term: a shared-prefix length, a suffix length and the
    /// suffix, into a buffer of `maxLength` bytes.
    fn next_term(&mut self) -> Result<Vec<u8>, SearchError> {
        let read = |error: crate::Error| from_record(&error);
        let shared = self.input.vint().map_err(read)?;
        let suffix = self.input.vint().map_err(read)?;
        let shared = usize::try_from(shared)
            .ok()
            .filter(|shared| *shared <= self.term.len())
            .ok_or_else(|| self.data.corrupt(format!("a shared prefix of {shared}")))?;
        let total = usize::try_from(suffix)
            .ok()
            .and_then(|suffix| shared.checked_add(suffix))
            .filter(|total| {
                i64::try_from(*total).is_ok_and(|t| t <= i64::from(self.maximum_length))
            })
            .ok_or_else(|| {
                self.data.corrupt(format!(
                    "a term of {shared} + {suffix} bytes in a dictionary of at most {}",
                    self.maximum_length
                ))
            })?;
        self.term.truncate(shared);
        let suffix = self.input.take(total - shared).map_err(read)?;
        self.term.extend_from_slice(suffix);
        Ok(self.term.clone())
    }
}

/// `BinaryDocValues` of a `BINARY` field.
pub(crate) struct BinaryDocValues<'a> {
    pub(super) data: Bytes<'a>,
    pub(super) binary: Binary,
}

impl BinaryValues for BinaryDocValues<'_> {
    fn get(&self, doc: i32) -> Result<Vec<u8>, SearchError> {
        self.binary.get(self.data, i64::from(doc))
    }
}

/// `getSorted`'s `SortedDocValues`.
pub(crate) struct SortedDocValues<'a> {
    data: Bytes<'a>,
    ordinals: BlockPacked,
    binary: Binary,
    value_count: i32,
}

impl<'a> SortedDocValues<'a> {
    /// `getSorted(field)`: the dictionary `binary` describes, `(int)
    /// count` values, and the ordinals block-packed at `ords`'s offset.
    pub(super) fn open(
        data: Bytes<'a>,
        binary: &BinaryEntry,
        ords: &NumericEntry,
    ) -> Result<Self, SearchError> {
        let value_count = binary.count as i32;
        let dictionary = Binary::open(data, binary)?;
        let (ordinals, _) = BlockPacked::read(
            data,
            ords.offset,
            ords.packed_version,
            ords.block_size,
            ords.count,
        )?;
        Ok(Self {
            data,
            ordinals,
            binary: dictionary,
            value_count,
        })
    }
}

/// `SortedDocValues.lookupTerm`'s default: a binary search over
/// `lookupOrd`.
#[cfg(test)]
fn lookup_by_ordinals(
    count: i32,
    mut lookup: impl FnMut(i32) -> Result<Vec<u8>, SearchError>,
    key: &[u8],
) -> Result<i32, SearchError> {
    let mut low = 0i32;
    let mut high = count - 1;
    while low <= high {
        let mid = u32::midpoint(low as u32, high as u32) as i32;
        match lookup(mid)?.as_slice().cmp(key) {
            std::cmp::Ordering::Less => low = mid + 1,
            std::cmp::Ordering::Greater => high = mid - 1,
            std::cmp::Ordering::Equal => return Ok(mid),
        }
    }
    Ok(-(low + 1))
}

impl SortedValues for SortedDocValues<'_> {
    fn ord(&self, doc: i32) -> Result<i32, SearchError> {
        // `(int) ordinals.get(docID)`.
        Ok(self.ordinals.get(self.data, i64::from(doc))? as i32)
    }

    fn lookup_ord(&self, ord: i32) -> Result<Vec<u8>, SearchError> {
        self.binary.get(self.data, i64::from(ord))
    }

    #[cfg(test)]
    fn value_count(&self) -> i32 {
        self.value_count
    }

    #[cfg(test)]
    fn lookup_term(&self, key: &[u8]) -> Result<i32, SearchError> {
        if matches!(self.binary, Binary::Compressed { .. }) {
            // `(int) ((CompressedBinaryDocValues) binary).lookupTerm(key)`.
            return Ok(self.binary.lookup_compressed(self.data, key)? as i32);
        }
        lookup_by_ordinals(self.value_count, |ord| self.lookup_ord(ord), key)
    }
}

/// `getSortedSet`'s `SortedSetDocValues`, in either shape.
pub(crate) enum SortedSetDocValues<'a> {
    /// `SingletonSortedSetDocValues` over a `SORTED` field, for
    /// `SORTED_SET_SINGLE_VALUED_SORTED`.
    Singleton {
        sorted: SortedDocValues<'a>,
        ord: i32,
        set: bool,
    },
    /// `SORTED_SET_WITH_ADDRESSES`: the flat ordinals, and per document
    /// the end of its run in them.
    Addresses {
        data: Bytes<'a>,
        binary: Binary,
        value_count: i64,
        ord_count: i64,
        ordinals: LongValues,
        index: Monotonic,
        offset: i64,
        end: i64,
    },
}

impl<'a> SortedSetDocValues<'a> {
    /// The singleton shape over `sorted`.
    pub(super) const fn singleton(sorted: SortedDocValues<'a>) -> Self {
        Self::Singleton {
            sorted,
            ord: 0,
            set: true,
        }
    }

    /// The addresses shape: `binary`'s dictionary, `ords` through
    /// `getNumeric`, and `index` read as a monotonic stream.
    pub(super) fn with_addresses(
        data: Bytes<'a>,
        binary: &BinaryEntry,
        ords: &NumericEntry,
        index: &NumericEntry,
    ) -> Result<Self, SearchError> {
        if binary.count < 0 || ords.count < 0 || index.count < 0 {
            return Err(data.corrupt(format!(
                "negative sorted-set count (binary {}, ordinals {}, index {})",
                binary.count, ords.count, index.count
            )));
        }
        if ords.count > MAX_SORTED_SET_ORDINALS {
            return Err(data.corrupt(format!(
                "sorted-set ordinal count {} exceeds bound {MAX_SORTED_SET_ORDINALS}",
                ords.count
            )));
        }
        if i128::from(ords.count) > i128::from(index.count) * i128::from(binary.count) {
            return Err(data.corrupt(format!(
                "sorted-set ordinal count {} exceeds {} * {}",
                ords.count, index.count, binary.count
            )));
        }
        let value_count = binary.count;
        let ord_count = ords.count;
        let dictionary = Binary::open(data, binary)?;
        let ordinals = super::numeric::numeric_values(data, ords)?;
        let index = Monotonic::read(
            data,
            index.offset,
            index.packed_version,
            index.block_size,
            index.count,
        )?;
        Ok(Self::Addresses {
            data,
            binary: dictionary,
            value_count,
            ord_count,
            ordinals,
            index,
            offset: 0,
            end: 0,
        })
    }
}

impl SortedSetValues for SortedSetDocValues<'_> {
    fn set_document(&mut self, doc: i32) -> Result<(), SearchError> {
        match self {
            Self::Singleton { sorted, ord, set } => {
                *ord = sorted.ord(doc)?;
                *set = false;
            }
            Self::Addresses {
                data,
                index,
                ord_count,
                offset,
                end,
                ..
            } => {
                if doc < 0 {
                    *offset = 0;
                    *end = 0;
                    return Err(data.corrupt(format!("negative document {doc}")));
                }
                let doc_i64 = i64::from(doc);
                // `docID == 0 ? 0 : ordIndex.get(docID-1)`.
                let start = if doc == 0 {
                    0
                } else {
                    match index.get(*data, doc_i64 - 1) {
                        Ok(start) => start,
                        Err(err) => {
                            *offset = 0;
                            *end = 0;
                            return Err(err);
                        }
                    }
                };
                let stop = match index.get(*data, doc_i64) {
                    Ok(stop) => stop,
                    Err(err) => {
                        *offset = 0;
                        *end = 0;
                        return Err(err);
                    }
                };
                if !(0 <= start && start <= stop && stop <= *ord_count) {
                    *offset = 0;
                    *end = 0;
                    return Err(data.corrupt(format!(
                        "sorted-set ordinal range [{start}, {stop}) out of bounds for \
                         {ord_count} ordinals"
                    )));
                }
                *offset = start;
                *end = stop;
            }
        }
        Ok(())
    }

    fn next_ord(&mut self) -> Result<i64, SearchError> {
        match self {
            Self::Singleton { ord, set, .. } => {
                if *set {
                    Ok(NO_MORE_ORDS)
                } else {
                    *set = true;
                    Ok(i64::from(*ord))
                }
            }
            Self::Addresses {
                data,
                ordinals,
                offset,
                end,
                ..
            } => {
                if *offset >= *end {
                    return Ok(NO_MORE_ORDS);
                }
                let ord = ordinals.get(*data, *offset)?;
                *offset += 1;
                Ok(ord)
            }
        }
    }

    fn lookup_ord(&self, ord: i64) -> Result<Vec<u8>, SearchError> {
        match self {
            // `in.lookupOrd((int) ord, result)`.
            Self::Singleton { sorted, .. } => sorted.lookup_ord(ord as i32),
            Self::Addresses { data, binary, .. } => binary.get(*data, ord),
        }
    }

    fn value_count(&self) -> i64 {
        match self {
            Self::Singleton { sorted, .. } => i64::from(sorted.value_count),
            Self::Addresses { value_count, .. } => *value_count,
        }
    }
}

impl SortedSetDocValues<'_> {
    /// `lookupTerm(key)`: the ordinal, or `-(insertion point) - 1`
    /// (`SortedSetDocValues.lookupTerm`; the compressed dictionary's own
    /// seek when it has one).
    #[cfg(test)]
    pub(crate) fn lookup_term(&self, key: &[u8]) -> Result<i64, SearchError> {
        match self {
            Self::Singleton { sorted, .. } => sorted.lookup_term(key).map(i64::from),
            Self::Addresses {
                data,
                binary,
                value_count,
                ..
            } => {
                if matches!(binary, Binary::Compressed { .. }) {
                    return binary.lookup_compressed(*data, key);
                }
                let mut low = 0i64;
                let mut high = value_count - 1;
                while low <= high {
                    let mid = u64::midpoint(low as u64, high as u64) as i64;
                    match binary.get(*data, mid)?.as_slice().cmp(key) {
                        std::cmp::Ordering::Less => low = mid + 1,
                        std::cmp::Ordering::Greater => high = mid - 1,
                        std::cmp::Ordering::Equal => return Ok(mid),
                    }
                }
                Ok(-(low + 1))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::MAX_SORTED_SET_ORDINALS;
    use crate::index::lucene::codec::data_output::CodecOutput;
    use crate::index::lucene::codec::doc_values::MISSING_ORD;
    use crate::index::lucene::codec::field_infos::DocValuesType;
    use crate::index::lucene::search::api::{
        BinaryValues, NO_MORE_ORDS, SearchError, SortedSetValues, SortedValues,
    };
    use crate::index::lucene::search::reader::doc_values::Lucene45Producer;
    use crate::index::lucene::search::reader::doc_values::tests::{
        dictionary, expected_lookup, ordinals, ords_of, probe_keys, produce, set_ordinals,
    };

    /// variable with a monotonic address stream across blocks and a missing
    /// bitset.
    #[test]
    fn binary_fields_read_back_fixed_and_variable() {
        let documents = 20_000i32;
        let fixed: Vec<Option<Vec<u8>>> = (0..documents)
            .map(|doc| Some(doc.to_be_bytes().to_vec()))
            .collect();
        let variable: Vec<Option<Vec<u8>>> = (0..documents)
            .map(|doc| {
                (doc % 6 != 1).then(|| (0..doc % 23).map(|at| (at * 11 + doc) as u8).collect())
            })
            .collect();
        let producer = produce(documents, |consumer| {
            consumer.add_binary(0, &fixed).expect("fixed");
            consumer.add_binary(1, &variable).expect("variable");
        });
        for (number, values) in [(0, &fixed), (1, &variable)] {
            let binary = producer.binary(number).expect("the field");
            let mut with = producer
                .docs_with_field(number, DocValuesType::Binary)
                .expect("the bits");
            for (doc, value) in values.iter().enumerate().rev() {
                let doc = doc as i32;
                assert_eq!(
                    BinaryValues::get(&binary, doc).expect("a value"),
                    value.clone().unwrap_or_default(),
                    "field {number} document {doc}"
                );
                assert_eq!(with.get(doc).expect("a bit"), value.is_some());
            }
        }
    }

    /// A `SORTED` field over a fixed-length dictionary and one over a
    /// prefix-compressed dictionary of hundreds of 16-term blocks, missing
    /// documents at `-1`, every ordinal looked up, and `lookupTerm` both by
    /// the default binary search and by the compressed dictionary's seek.
    #[test]
    fn sorted_fields_read_back_with_both_dictionaries() {
        let documents = 5000i32;
        let fixed: Vec<Vec<u8>> = (0..300u32)
            .map(|at| (at * 3 + 1000).to_be_bytes().to_vec())
            .collect();
        let mut prefixed: Vec<Vec<u8>> = (0..2000u32)
            .map(|at| format!("value/{}/{}", at % 37, at * 7919 % 10_007).into_bytes())
            .collect();
        prefixed.push(Vec::new());
        prefixed.push(vec![0xff, 0xfe]);
        prefixed.sort();
        prefixed.dedup();
        let fixed_ords: Vec<i64> = (0..documents)
            .map(|doc| {
                if doc % 5 == 2 {
                    MISSING_ORD
                } else {
                    i64::from(doc * 7 % 300)
                }
            })
            .collect();
        let prefixed_ords: Vec<i64> = (0..documents)
            .map(|doc| {
                if doc % 11 == 0 {
                    MISSING_ORD
                } else {
                    i64::from(doc) % prefixed.len() as i64
                }
            })
            .collect();
        let producer = produce(documents, |consumer| {
            consumer
                .add_sorted(0, &mut dictionary(&fixed), &mut ordinals(&fixed_ords))
                .expect("fixed");
            consumer
                .add_sorted(1, &mut dictionary(&prefixed), &mut ordinals(&prefixed_ords))
                .expect("prefixed");
        });
        for (number, values, ords) in [(0, &fixed, &fixed_ords), (1, &prefixed, &prefixed_ords)] {
            let sorted = producer.sorted(number).expect("the field");
            assert_eq!(sorted.value_count() as usize, values.len());
            let mut with = producer
                .docs_with_field(number, DocValuesType::Sorted)
                .expect("the bits");
            for (doc, ord) in ords.iter().enumerate() {
                let doc = doc as i32;
                assert_eq!(i64::from(sorted.ord(doc).expect("an ordinal")), *ord);
                assert_eq!(with.get(doc).expect("a bit"), *ord != MISSING_ORD);
            }
            for (ord, value) in values.iter().enumerate().rev() {
                assert_eq!(
                    &sorted.lookup_ord(ord as i32).expect("a value"),
                    value,
                    "ordinal {ord}"
                );
            }
            for key in probe_keys(values) {
                assert_eq!(
                    i64::from(sorted.lookup_term(&key).expect("a lookup")),
                    expected_lookup(values, &key),
                    "field {number} key {key:?}"
                );
            }
        }
    }

    /// Both sorted-set shapes: the single-valued one (an ordinal or none per
    /// document) through `SingletonSortedSetDocValues`, and the addresses one
    /// with the flat ordinals and the monotonic per-document index.
    #[test]
    fn sorted_set_fields_read_back_in_both_shapes() {
        let documents = 3000i32;
        let values: Vec<Vec<u8>> = (0..500u32)
            .map(|at| format!("tag{at:04}").into_bytes())
            .collect();
        let mut variable: Vec<Vec<u8>> = (0..40u32)
            .map(|at| "x".repeat(at as usize + 1).into_bytes())
            .collect();
        variable.sort();
        let single: Vec<Vec<i64>> = (0..documents)
            .map(|doc| {
                if doc % 4 == 0 {
                    vec![]
                } else {
                    vec![i64::from(doc % 500)]
                }
            })
            .collect();
        let multiple: Vec<Vec<i64>> = (0..documents)
            .map(|doc| {
                (0..doc % 4)
                    .map(|k| i64::from((doc + k * 13) % 40))
                    .collect::<std::collections::BTreeSet<_>>()
                    .into_iter()
                    .collect()
            })
            .collect();
        let producer = produce(documents, |consumer| {
            consumer
                .add_sorted_set(0, &mut dictionary(&values), &mut set_ordinals(&single))
                .expect("single");
            consumer
                .add_sorted_set(1, &mut dictionary(&variable), &mut set_ordinals(&multiple))
                .expect("multiple");
        });
        for (number, dictionary, sets) in [(0, &values, &single), (1, &variable, &multiple)] {
            let mut set = producer.sorted_set(number).expect("the field");
            assert_eq!(set.value_count() as usize, dictionary.len());
            for (doc, expected) in sets.iter().enumerate().rev() {
                assert_eq!(
                    &ords_of(&mut set, doc as i32, 100),
                    expected,
                    "field {number} document {doc}"
                );
            }
            for (ord, value) in dictionary.iter().enumerate() {
                assert_eq!(&set.lookup_ord(ord as i64).expect("a value"), value);
            }
            for key in probe_keys(dictionary) {
                assert_eq!(
                    set.lookup_term(&key).expect("a lookup"),
                    expected_lookup(dictionary, &key)
                );
            }
            let mut with = producer
                .docs_with_field(number, DocValuesType::SortedSet)
                .expect("the bits");
            for (doc, expected) in sets.iter().enumerate() {
                assert_eq!(with.get(doc as i32).expect("a bit"), !expected.is_empty());
            }
        }
    }

    fn build_sorted_set_with_addresses(
        binary_count: i64,
        ords_count: i64,
        ords_block_size: i32,
        ords_blocks: &[u8],
        index_count: i64,
        index_values: &[i64],
    ) -> Lucene45Producer {
        let mut data = CodecOutput::new(Vec::new());
        data.write_header("Lucene45DocValuesData", 1)
            .expect("data header");
        let binary_offset = data.position() as i64;
        data.write_bytes(&vec![b'a'; binary_count.max(0) as usize])
            .expect("binary values");
        let ords_offset = data.position() as i64;
        data.write_bytes(ords_blocks).expect("ords blocks");
        let index_offset = data.position() as i64;
        // One monotonic block (block_size = 64): minimum = 0, average = 0.0, bits = 64.
        // Only write a block when index_values is non-empty.
        if !index_values.is_empty() {
            data.write_vlong(0).expect("minimum");
            data.write_int(0).expect("average 0.0");
            data.write_vint(64).expect("bits");
            for &value in index_values {
                let zigzag = ((value << 1) ^ (value >> 63)) as u64;
                data.write_bytes(&zigzag.to_be_bytes())
                    .expect("monotonic value");
            }
        }

        let mut meta = CodecOutput::new(Vec::new());
        meta.write_header("Lucene45ValuesMetadata", 1)
            .expect("meta header");
        meta.write_vint(0).expect("field");
        meta.write_byte(3).expect("SORTED_SET");
        meta.write_vint(0).expect("SORTED_SET_WITH_ADDRESSES");

        // Binary entry (fixed 1-byte entries).
        meta.write_vint(0).expect("field");
        meta.write_byte(1).expect("BINARY");
        meta.write_vint(0).expect("BINARY_FIXED_UNCOMPRESSED");
        meta.write_long(-1).expect("missing");
        meta.write_vint(1).expect("min len");
        meta.write_vint(1).expect("max len");
        meta.write_vlong_signed(binary_count).expect("binary count");
        meta.write_long(binary_offset).expect("binary offset");

        // Flat ordinals entry.
        meta.write_vint(0).expect("field");
        meta.write_byte(0).expect("NUMERIC");
        meta.write_vint(0).expect("DELTA_COMPRESSED");
        meta.write_long(-1).expect("missing");
        meta.write_vint(1).expect("packed version");
        meta.write_long(ords_offset).expect("ords offset");
        meta.write_vlong_signed(ords_count).expect("ords count");
        meta.write_vint(ords_block_size).expect("ords block size");

        // Per-document monotonic address index entry.
        meta.write_vint(0).expect("field");
        meta.write_byte(0).expect("NUMERIC");
        meta.write_vint(0).expect("DELTA_COMPRESSED");
        meta.write_long(-1).expect("missing");
        meta.write_vint(1).expect("packed version");
        meta.write_long(index_offset).expect("index offset");
        meta.write_vlong_signed(index_count).expect("index count");
        meta.write_vint(64).expect("index block size");

        meta.write_vint(-1).expect("end of fields");

        let max_doc = i32::try_from(index_count.max(1)).unwrap_or(1);
        Lucene45Producer::read(
            "_0.dvm",
            &meta.into_inner(),
            "_0.dvd".to_owned(),
            data.into_inner(),
            max_doc,
        )
        .expect("producer opens")
    }

    #[test]
    fn sorted_set_rejects_oversized_ords_count_in_tiny_blocks() {
        // One 1-byte bits=0 block with max block size (1 << 27) claims > MAX_SORTED_SET_ORDINALS
        // ordinals while satisfying ords.count <= index.count * binary.count.
        let oversized = MAX_SORTED_SET_ORDINALS + 1;
        let producer = build_sorted_set_with_addresses(
            1_000,
            oversized,
            1 << 27,
            &[1u8],
            100_000,
            &[],
        );
        let err = producer
            .sorted_set(0)
            .err()
            .expect("oversized ords.count must fail");
        assert!(matches!(err, SearchError::Corrupt(_)), "{err:?}");

        // Also reject ords.count > index.count * binary.count even below MAX_SORTED_SET_ORDINALS.
        let producer = build_sorted_set_with_addresses(2, 5, 64, &[1u8], 2, &[2, 4]);
        let err = producer
            .sorted_set(0)
            .err()
            .expect("ords.count > index.count * binary.count must fail");
        assert!(matches!(err, SearchError::Corrupt(_)), "{err:?}");
    }

    #[test]
    fn sorted_set_rejects_non_monotonic_negative_and_out_of_bounds_addresses() {
        // Non-monotonic addresses: doc 0 -> [0, 3), doc 1 -> [3, 1) (offset > end).
        let producer = build_sorted_set_with_addresses(4, 4, 64, &[1u8], 2, &[3, 1]);
        let mut set = producer.sorted_set(0).expect("opens");
        set.set_document(0).expect("valid doc 0");
        let err = set.set_document(1).expect_err("offset > end must fail");
        assert!(matches!(err, SearchError::Corrupt(_)), "{err:?}");
        assert_eq!(set.next_ord().expect("reset after error"), NO_MORE_ORDS);

        // Negative offset: doc 0 -> [0, -2) fails, and doc 1 -> [-2, 1) has negative start.
        let producer = build_sorted_set_with_addresses(4, 4, 64, &[1u8], 2, &[-2, 1]);
        let mut set = producer.sorted_set(0).expect("opens");
        let err = set.set_document(0).expect_err("negative stop must fail");
        assert!(matches!(err, SearchError::Corrupt(_)), "{err:?}");
        assert_eq!(set.next_ord().expect("reset after error"), NO_MORE_ORDS);
        let err = set.set_document(1).expect_err("negative offset must fail");
        assert!(matches!(err, SearchError::Corrupt(_)), "{err:?}");
        assert_eq!(set.next_ord().expect("reset after error"), NO_MORE_ORDS);

        // end > ord_count: ord_count = 3, doc 0 -> [0, 2) valid, doc 1 -> [2, 5) out of bounds.
        let producer = build_sorted_set_with_addresses(4, 3, 64, &[1u8], 2, &[2, 5]);
        let mut set = producer.sorted_set(0).expect("opens");
        set.set_document(0).expect("valid doc 0");
        let err = set.set_document(1).expect_err("end > ord_count must fail");
        assert!(matches!(err, SearchError::Corrupt(_)), "{err:?}");
        assert_eq!(set.next_ord().expect("reset after error"), NO_MORE_ORDS);

        // Negative doc id must also fail and reset range.
        set.set_document(0).expect("valid doc 0");
        let err = set.set_document(-1).expect_err("negative doc must fail");
        assert!(matches!(err, SearchError::Corrupt(_)), "{err:?}");
        assert_eq!(set.next_ord().expect("reset after error"), NO_MORE_ORDS);
    }
}
