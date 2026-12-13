//! Norms and doc values for search: `Lucene42NormsProducer` with its four
//! encodings and `byte315ToFloat`, and `Lucene45DocValuesProducer`'s
//! `NUMERIC`, `BINARY`, `SORTED` and `SORTED_SET` values under the `_Lucene45_0`
//! suffix.
//!
//! Task 1341 (`read-norms-and-doc-values`) of plan 0013 fills it, to QI
//! §5.13 gaps 5 and 6; the formats are `docs/analysis/lucene-4-7-codec.md`
//! §2 and §8. `norms` is the `Lucene42` producer, `numeric` the packed
//! readers and numeric entries, `sorted` the binary dictionary and the two
//! sorted types; this module is the `Lucene45` producer's metadata
//! (`readFields`) and the per-segment dispatch Lucene's `SegmentReader`
//! does.
//!
//! # Which files
//!
//! `oakCodec` and `compressingCodec` name `Lucene45DocValuesFormat`
//! directly, so their files are the segment's `.dvm`/`.dvd`. `Lucene46`
//! goes through `PerFieldDocValuesFormat`: each field records its format
//! and suffix as `.fnm` attributes, and its files are
//! `_<format>_<suffix>.dvm`/`.dvd` — `_Lucene45_0` for every field Lucene46
//! writes. A field with a doc-values type and no format attribute has no
//! producer and reads as Lucene's `null`.
//!
//! # What a field answers
//!
//! As `SegmentReader.getDVField`: a field the segment lacks, one without
//! doc values, or one whose doc values are of **another type** reads
//! `None` — the `IllegalStateException("Type mismatch …")` of QI §5.7.3 is
//! `FieldCacheImpl`'s, raised by its caller from
//! [`DocValuesReader::doc_values_type`].
//!
//! Every file is read whole when the segment's producer opens, as
//! Lucene's constructor reads `.dvm` and opens `.dvd`; values are then
//! decoded where they are asked for. `byte315ToFloat` and
//! `decodeNormValue` are `search::scoring::similarity`'s, landed with the
//! similarity's vectors, and re-exported here.

pub(crate) mod norms;
pub(crate) mod numeric;
pub(crate) mod sorted;

#[cfg(test)]
mod tests;

use std::collections::HashMap;

use crate::index::lucene::codec::field_infos::DocValuesType;
use crate::index::lucene::search::api::{
    BinaryValues, NumericValues, SearchError, SortedSetValues, SortedValues,
};
use crate::index::lucene::search::reader::segment::field_infos::{FieldInfos, doc_values_type};
use crate::index::lucene::search::reader::segment::{SegmentReader, from_record};
use crate::index::lucene::segment_reader::{ByteInput, ReadFieldInfo};

#[cfg(test)]
pub(crate) use crate::index::lucene::search::scoring::similarity::{
    byte_315_to_float, decode_norm_value,
};
pub(crate) use norms::NormsReader;
#[cfg(test)]
pub(crate) use numeric::DocsWithField;
pub(crate) use numeric::Numeric;
pub(crate) use sorted::{BinaryDocValues, SortedDocValues, SortedSetDocValues};

#[cfg(test)]
use numeric::missing_bits;
use numeric::{Bytes, NumericEntry, numeric_values, read_numeric_entry};
use sorted::{Binary, BinaryEntry, read_binary_entry};

/// `Lucene45DocValuesFormat.DATA_CODEC`.
const DATA_CODEC: &str = "Lucene45DocValuesData";
/// `Lucene45DocValuesFormat.META_CODEC`.
const META_CODEC: &str = "Lucene45ValuesMetadata";
/// `VERSION_START`: sorted sets carry no format `VInt`.
const VERSION_START: i32 = 0;
/// `VERSION_SORTED_SET_SINGLE_VALUE_OPTIMIZED`, the current one.
const VERSION_CURRENT: i32 = 1;

/// `Lucene45DocValuesFormat.NUMERIC`.
const NUMERIC: u8 = 0;
/// `BINARY`.
const BINARY: u8 = 1;
/// `SORTED`.
const SORTED: u8 = 2;
/// `SORTED_SET`.
const SORTED_SET: u8 = 3;

/// `SORTED_SET_WITH_ADDRESSES`.
const SORTED_SET_WITH_ADDRESSES: i32 = 0;
/// `SORTED_SET_SINGLE_VALUED_SORTED`.
const SORTED_SET_SINGLE_VALUED_SORTED: i32 = 1;

/// `PerFieldDocValuesFormat.PER_FIELD_FORMAT_KEY`.
const PER_FIELD_FORMAT: &str = "PerFieldDocValuesFormat.format";
/// `PerFieldDocValuesFormat.PER_FIELD_SUFFIX_KEY`.
const PER_FIELD_SUFFIX: &str = "PerFieldDocValuesFormat.suffix";
/// The one doc-values format the codecs froe reads write.
const LUCENE45: &str = "Lucene45";

/// One `Lucene45DocValuesProducer`: `.dvm` parsed into its entries, `.dvd`
/// held.
pub(crate) struct Lucene45Producer {
    data_name: String,
    data: Vec<u8>,
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "read by #[cfg(test)] docs_with_field")
    )]
    max_doc: i32,
    numerics: HashMap<i32, NumericEntry>,
    binaries: HashMap<i32, BinaryEntry>,
    ords: HashMap<i32, NumericEntry>,
    ord_indexes: HashMap<i32, NumericEntry>,
    sorted_sets: HashMap<i32, i32>,
}

/// The next entry must be `number`'s, of type `kind` (`readSortedField`'s
/// checks).
fn expect_entry(meta: &mut ByteInput<'_>, number: i32, kind: u8) -> Result<(), SearchError> {
    let read = |error: crate::Error| from_record(&error);
    let found = meta.vint().map_err(read)?;
    let found_kind = meta.byte().map_err(read)?;
    if found != number || found_kind != kind {
        return Err(read(meta.malformed(format!(
            "entry for field {number} is corrupt: {found}/{found_kind} where {number}/{kind} \
             was expected"
        ))));
    }
    Ok(())
}

impl Lucene45Producer {
    /// The producer over `.dvm` bytes `meta` and `.dvd` bytes `data`, for
    /// a segment of `max_doc` documents: both headers, `readFields`, and
    /// the version check.
    ///
    /// # Errors
    ///
    /// A bad header, a version mismatch, a negative field number, or an
    /// entry of unknown type or format.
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
            .header(META_CODEC, VERSION_START, VERSION_CURRENT)
            .map_err(read)?;
        let mut producer = Self {
            data_name,
            data,
            max_doc,
            numerics: HashMap::new(),
            binaries: HashMap::new(),
            ords: HashMap::new(),
            ord_indexes: HashMap::new(),
            sorted_sets: HashMap::new(),
        };
        producer.read_fields(&mut input, version)?;
        let mut header = ByteInput::new(&producer.data_name, &producer.data);
        let data_version = header
            .header(DATA_CODEC, VERSION_START, VERSION_CURRENT)
            .map_err(read)?;
        if data_version != version {
            return Err(SearchError::Corrupt(format!(
                "{}: Format versions mismatch ({version} and {data_version})",
                producer.data_name
            )));
        }
        Ok(producer)
    }

    /// `readFields`.
    fn read_fields(&mut self, meta: &mut ByteInput<'_>, version: i32) -> Result<(), SearchError> {
        let read = |error: crate::Error| from_record(&error);
        loop {
            let number = meta.vint().map_err(read)?;
            if number == -1 {
                return Ok(());
            }
            if number < 0 {
                return Err(read(
                    meta.malformed(format!("Invalid field number: {number}")),
                ));
            }
            match meta.byte().map_err(read)? {
                NUMERIC => {
                    self.numerics.insert(number, read_numeric_entry(meta)?);
                }
                BINARY => {
                    self.binaries.insert(number, read_binary_entry(meta)?);
                }
                SORTED => self.read_sorted_field(number, meta)?,
                SORTED_SET => {
                    let format = if version >= VERSION_CURRENT {
                        meta.vint().map_err(read)?
                    } else {
                        SORTED_SET_WITH_ADDRESSES
                    };
                    self.sorted_sets.insert(number, format);
                    match format {
                        SORTED_SET_WITH_ADDRESSES => {
                            // Binary, numeric (the flat ordinals) and
                            // numeric (the per-document index).
                            expect_entry(meta, number, BINARY)?;
                            self.binaries.insert(number, read_binary_entry(meta)?);
                            expect_entry(meta, number, NUMERIC)?;
                            self.ords.insert(number, read_numeric_entry(meta)?);
                            expect_entry(meta, number, NUMERIC)?;
                            self.ord_indexes.insert(number, read_numeric_entry(meta)?);
                        }
                        SORTED_SET_SINGLE_VALUED_SORTED => {
                            expect_entry(meta, number, SORTED)?;
                            self.read_sorted_field(number, meta)?;
                        }
                        other => {
                            return Err(read(meta.malformed(format!(
                                "sortedset entry for field {number} has format {other}"
                            ))));
                        }
                    }
                }
                other => return Err(read(meta.malformed(format!("invalid type: {other}")))),
            }
        }
    }

    /// `readSortedField`: a binary dictionary, then the ordinals.
    fn read_sorted_field(
        &mut self,
        number: i32,
        meta: &mut ByteInput<'_>,
    ) -> Result<(), SearchError> {
        expect_entry(meta, number, BINARY)?;
        self.binaries.insert(number, read_binary_entry(meta)?);
        expect_entry(meta, number, NUMERIC)?;
        self.ords.insert(number, read_numeric_entry(meta)?);
        Ok(())
    }

    /// `.dvd`.
    fn data(&self) -> Bytes<'_> {
        Bytes {
            name: &self.data_name,
            bytes: &self.data,
        }
    }

    /// The entry of `number` in `entries`, which the field's type promises
    /// (Lucene's `NullPointerException` where it is absent).
    fn entry<'e, Entry>(
        &self,
        entries: &'e HashMap<i32, Entry>,
        number: i32,
        what: &str,
    ) -> Result<&'e Entry, SearchError> {
        entries.get(&number).ok_or_else(|| {
            self.data()
                .corrupt(format!("no {what} entry for field {number}"))
        })
    }

    /// `getNumeric(field)`.
    ///
    /// # Errors
    ///
    /// No numeric entry for the field, or a malformed one.
    pub(crate) fn numeric(&self, number: i32) -> Result<Numeric<'_>, SearchError> {
        let entry = self.entry(&self.numerics, number, "numeric")?;
        Ok(Numeric {
            data: self.data(),
            values: numeric_values(self.data(), entry)?,
        })
    }

    /// `getBinary(field)`.
    ///
    /// # Errors
    ///
    /// No binary entry for the field, or a malformed one.
    pub(crate) fn binary(&self, number: i32) -> Result<BinaryDocValues<'_>, SearchError> {
        let entry = self.entry(&self.binaries, number, "binary")?;
        Ok(BinaryDocValues {
            data: self.data(),
            binary: Binary::open(self.data(), entry)?,
        })
    }

    /// `getSorted(field)`.
    ///
    /// # Errors
    ///
    /// No dictionary or ordinals for the field, or a malformed one.
    pub(crate) fn sorted(&self, number: i32) -> Result<SortedDocValues<'_>, SearchError> {
        let binary = self.entry(&self.binaries, number, "binary")?;
        let ords = self.entry(&self.ords, number, "ordinals")?;
        SortedDocValues::open(self.data(), binary, ords)
    }

    /// `getSortedSet(field)`.
    ///
    /// # Errors
    ///
    /// No sorted-set entry for the field, or a malformed one.
    pub(crate) fn sorted_set(&self, number: i32) -> Result<SortedSetDocValues<'_>, SearchError> {
        let format = *self.entry(&self.sorted_sets, number, "sorted-set")?;
        if format == SORTED_SET_SINGLE_VALUED_SORTED {
            return Ok(SortedSetDocValues::singleton(self.sorted(number)?));
        }
        let binary = self.entry(&self.binaries, number, "binary")?;
        let ords = self.entry(&self.ords, number, "ordinals")?;
        let index = self.entry(&self.ord_indexes, number, "ordinal-index")?;
        SortedSetDocValues::with_addresses(self.data(), binary, ords, index)
    }

    /// `getDocsWithField(field)` for a field of doc-values type `kind`.
    ///
    /// # Errors
    ///
    /// As the getter of the type.
    #[cfg(test)]
    pub(crate) fn docs_with_field(
        &self,
        number: i32,
        kind: DocValuesType,
    ) -> Result<DocsWithField<'_>, SearchError> {
        match kind {
            DocValuesType::SortedSet => Ok(DocsWithField::SortedSet(
                Box::new(self.sorted_set(number)?),
                self.max_doc,
            )),
            DocValuesType::Sorted => Ok(DocsWithField::Sorted(
                Box::new(self.sorted(number)?),
                self.max_doc,
            )),
            DocValuesType::Binary => {
                let entry = self.entry(&self.binaries, number, "binary")?;
                missing_bits(self.data(), entry.missing_offset, self.max_doc)
            }
            DocValuesType::Numeric => {
                let entry = self.entry(&self.numerics, number, "numeric")?;
                missing_bits(self.data(), entry.missing_offset, self.max_doc)
            }
        }
    }
}

/// A segment's doc values: its producers, and which field each serves
/// (`PerFieldDocValuesFormat.FieldsReader`, or the flat format).
#[derive(Default)]
pub(crate) struct DocValuesReader {
    producers: Vec<Lucene45Producer>,
    by_field: HashMap<i32, usize>,
}

impl DocValuesReader {
    /// `SegmentCoreReaders`' doc-values producer: none when no field of the
    /// segment has doc values (`FieldInfos.hasDocValues`); otherwise the
    /// flat files, or one producer per format and suffix the fields name,
    /// opened in field order.
    ///
    /// # Errors
    ///
    /// A missing or malformed file, a format other than `Lucene45`, or a
    /// codec froe does not read.
    pub(crate) fn open(leaf: &SegmentReader<'_>) -> Result<Self, SearchError> {
        let mut reader = Self::default();
        let fields: Vec<&ReadFieldInfo> = leaf
            .field_infos()
            .iter()
            .filter(|field| doc_values_type(field).is_some())
            .collect();
        if fields.is_empty() {
            return Ok(reader);
        }
        match leaf.entry().codec_name.as_str() {
            "oakCodec" | "compressingCodec" => {
                reader.producers.push(open_producer(leaf, "")?);
                for field in fields {
                    reader.by_field.insert(field.info.number, 0);
                }
            }
            "Lucene46" => {
                let mut suffixes: Vec<String> = Vec::new();
                for field in fields {
                    let Some(format) = attribute(field, PER_FIELD_FORMAT) else {
                        continue;
                    };
                    let suffix = attribute(field, PER_FIELD_SUFFIX).ok_or_else(|| {
                        SearchError::Corrupt(format!(
                            "field {} of segment {} names doc-values format {format} and no \
                             suffix",
                            field.info.name,
                            leaf.name()
                        ))
                    })?;
                    if format != LUCENE45 {
                        return Err(SearchError::Corrupt(format!(
                            "field {} of segment {} names doc-values format {format}, which no \
                             codec Oak writes uses",
                            field.info.name,
                            leaf.name()
                        )));
                    }
                    let segment_suffix = format!("_{format}_{suffix}");
                    let at = if let Some(at) = suffixes.iter().position(|s| *s == segment_suffix) {
                        at
                    } else {
                        reader.producers.push(open_producer(leaf, &segment_suffix)?);
                        suffixes.push(segment_suffix);
                        suffixes.len() - 1
                    };
                    reader.by_field.insert(field.info.number, at);
                }
            }
            other => {
                return Err(SearchError::Corrupt(format!(
                    "segment {} names codec {other}, whose doc values froe does not read",
                    leaf.name()
                )));
            }
        }
        Ok(reader)
    }

    /// The producer of field `number`, when it has one.
    fn producer(&self, number: i32) -> Option<&Lucene45Producer> {
        self.by_field.get(&number).map(|at| &self.producers[*at])
    }

    /// `getDVField(field, type)`: the field's number when the segment has
    /// it with doc values of type `kind` and a producer serves it.
    fn field(
        &self,
        field_infos: &FieldInfos,
        field: &str,
        kind: DocValuesType,
    ) -> Option<(i32, &Lucene45Producer)> {
        let info = field_infos.by_name(field)?;
        if doc_values_type(info) != Some(kind) {
            return None;
        }
        let number = info.info.number;
        Some((number, self.producer(number)?))
    }

    /// `FieldInfo.getDocValuesType()` of `field`, `None` when the segment
    /// lacks it or it has no doc values: what `FieldCacheImpl` checks
    /// before raising QI §5.7.3's type mismatch.
    #[cfg(test)]
    pub(crate) fn doc_values_type(field_infos: &FieldInfos, field: &str) -> Option<DocValuesType> {
        field_infos.by_name(field).and_then(doc_values_type)
    }

    /// `getNumericDocValues(field)`.
    ///
    /// # Errors
    ///
    /// A malformed entry.
    pub(crate) fn numeric(
        &self,
        field_infos: &FieldInfos,
        field: &str,
    ) -> Result<Option<Box<dyn NumericValues + '_>>, SearchError> {
        match self.field(field_infos, field, DocValuesType::Numeric) {
            Some((number, producer)) => Ok(Some(Box::new(producer.numeric(number)?))),
            None => Ok(None),
        }
    }

    /// `getBinaryDocValues(field)`.
    ///
    /// # Errors
    ///
    /// A malformed entry.
    pub(crate) fn binary(
        &self,
        field_infos: &FieldInfos,
        field: &str,
    ) -> Result<Option<Box<dyn BinaryValues + '_>>, SearchError> {
        match self.field(field_infos, field, DocValuesType::Binary) {
            Some((number, producer)) => Ok(Some(Box::new(producer.binary(number)?))),
            None => Ok(None),
        }
    }

    /// `getSortedDocValues(field)`.
    ///
    /// # Errors
    ///
    /// A malformed entry.
    pub(crate) fn sorted(
        &self,
        field_infos: &FieldInfos,
        field: &str,
    ) -> Result<Option<Box<dyn SortedValues + '_>>, SearchError> {
        match self.field(field_infos, field, DocValuesType::Sorted) {
            Some((number, producer)) => Ok(Some(Box::new(producer.sorted(number)?))),
            None => Ok(None),
        }
    }

    /// `getSortedSetDocValues(field)`.
    ///
    /// # Errors
    ///
    /// A malformed entry.
    pub(crate) fn sorted_set(
        &self,
        field_infos: &FieldInfos,
        field: &str,
    ) -> Result<Option<Box<dyn SortedSetValues + '_>>, SearchError> {
        match self.field(field_infos, field, DocValuesType::SortedSet) {
            Some((number, producer)) => Ok(Some(Box::new(producer.sorted_set(number)?))),
            None => Ok(None),
        }
    }

    /// `getDocsWithField(field)`: `None` when the segment lacks the field,
    /// it has no doc values, or no producer serves it.
    ///
    /// # Errors
    ///
    /// A malformed entry.
    #[cfg(test)]
    pub(crate) fn docs_with_field(
        &self,
        field_infos: &FieldInfos,
        field: &str,
    ) -> Result<Option<DocsWithField<'_>>, SearchError> {
        let Some(info) = field_infos.by_name(field) else {
            return Ok(None);
        };
        let (Some(kind), Some(producer)) = (doc_values_type(info), self.producer(info.info.number))
        else {
            return Ok(None);
        };
        producer.docs_with_field(info.info.number, kind).map(Some)
    }
}

/// A field's `.fnm` attribute `key`.
fn attribute<'f>(field: &'f ReadFieldInfo, key: &str) -> Option<&'f str> {
    field
        .info
        .attributes
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.as_str())
}

/// The producer over the segment's `<suffix>.dvm` and `<suffix>.dvd`.
fn open_producer(leaf: &SegmentReader<'_>, suffix: &str) -> Result<Lucene45Producer, SearchError> {
    let (meta_name, meta) = norms::read_file(leaf, &format!("{suffix}.dvm"))?;
    let (data_name, data) = norms::read_file(leaf, &format!("{suffix}.dvd"))?;
    Lucene45Producer::read(&meta_name, &meta, data_name, data, leaf.max_doc())
}
