//! A segment's `.fnm` as a search reads it (`Lucene46FieldInfosReader`,
//! `lucene-4-7-codec.md` §4): every field with its index options, norms and
//! doc-values types, looked up by name and by number.
//!
//! The parser is `segment_reader`'s; this adds Lucene's `FieldInfos`
//! constructor checks — a negative number, or a number or name given twice,
//! is an `IllegalArgumentException` there and a corrupt segment here — and
//! the accessors the terms, norms and doc-values readers ask.

use std::collections::HashMap;

use super::{SegmentFiles, from_record};
use crate::index::lucene::codec::field_infos::DocValuesType;
use crate::index::lucene::codec::postings::IndexOptions;
use crate::index::lucene::search::api::SearchError;
use crate::index::lucene::segment_reader::{ReadFieldInfo, read_field_infos};

/// A segment's fields, in `.fnm` order.
#[derive(Clone, Debug)]
pub(crate) struct FieldInfos {
    fields: Vec<ReadFieldInfo>,
    by_name: HashMap<String, usize>,
    by_number: HashMap<i32, usize>,
}

impl FieldInfos {
    /// Reads the segment's `.fnm`.
    ///
    /// # Errors
    ///
    /// A missing or malformed `.fnm`, or one naming a field or number
    /// twice.
    pub(crate) fn read(files: &SegmentFiles<'_>) -> Result<Self, SearchError> {
        let (name, bytes) = files.read_whole(".fnm")?;
        let fields = read_field_infos(&name, &bytes).map_err(|error| from_record(&error))?;
        Self::new(fields)
    }

    /// `new FieldInfos(FieldInfo[])`, with its checks.
    ///
    /// # Errors
    ///
    /// A negative field number, or a number or name given twice.
    pub(crate) fn new(fields: Vec<ReadFieldInfo>) -> Result<Self, SearchError> {
        let mut by_name = HashMap::with_capacity(fields.len());
        let mut by_number = HashMap::with_capacity(fields.len());
        for (at, field) in fields.iter().enumerate() {
            let number = field.info.number;
            if number < 0 {
                return Err(SearchError::Corrupt(format!(
                    "illegal field number: {number} for field {}",
                    field.info.name
                )));
            }
            if by_number.insert(number, at).is_some() {
                return Err(SearchError::Corrupt(format!(
                    "duplicate field numbers: {number} for field {}",
                    field.info.name
                )));
            }
            if by_name.insert(field.info.name.clone(), at).is_some() {
                return Err(SearchError::Corrupt(format!(
                    "duplicate field names: {} for number {number}",
                    field.info.name
                )));
            }
        }
        Ok(Self {
            fields,
            by_name,
            by_number,
        })
    }

    /// Every field, in `.fnm` order (field-number order for a segment
    /// Lucene or froe wrote).
    pub(crate) fn iter(&self) -> impl Iterator<Item = &ReadFieldInfo> {
        self.fields.iter()
    }

    /// How many fields there are.
    pub(crate) fn len(&self) -> usize {
        self.fields.len()
    }

    /// Whether there are none.
    pub(crate) fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }

    /// `fieldInfo(String)`.
    pub(crate) fn by_name(&self, name: &str) -> Option<&ReadFieldInfo> {
        self.by_name.get(name).map(|at| &self.fields[*at])
    }

    /// `fieldInfo(int)`.
    pub(crate) fn by_number(&self, number: i32) -> Option<&ReadFieldInfo> {
        self.by_number.get(&number).map(|at| &self.fields[*at])
    }
}

/// `FieldInfo.getIndexOptions()`: `None` (Lucene's `null`) for a field
/// that is not indexed.
pub(crate) fn index_options(field: &ReadFieldInfo) -> Option<IndexOptions> {
    field.info.indexed.then_some(field.info.options)
}

/// Whether postings carry frequencies (anything but `DOCS_ONLY`).
pub(crate) fn has_frequencies(field: &ReadFieldInfo) -> bool {
    index_options(field).is_some_and(IndexOptions::has_frequencies)
}

/// Whether postings carry positions.
pub(crate) fn has_positions(field: &ReadFieldInfo) -> bool {
    index_options(field).is_some_and(IndexOptions::has_positions)
}

/// Whether postings carry offsets.
pub(crate) fn has_offsets(field: &ReadFieldInfo) -> bool {
    index_options(field) == Some(IndexOptions::DocumentsAndFrequenciesAndPositionsAndOffsets)
}

/// `FieldInfo.hasPayloads()`: `storePayloads`, which the writer sets only
/// on an indexed field with positions.
pub(crate) fn has_payloads(field: &ReadFieldInfo) -> bool {
    field.payloads
}

/// `FieldInfo.hasNorms()`: the `.fnm` records a norms type.
pub(crate) fn has_norms(field: &ReadFieldInfo) -> bool {
    field.info.norms.is_some()
}

/// `FieldInfo.getDocValuesType()`.
pub(crate) fn doc_values_type(field: &ReadFieldInfo) -> Option<DocValuesType> {
    field.info.doc_values
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::lucene::codec::field_infos::FieldInfo;

    fn field(name: &str, number: i32) -> ReadFieldInfo {
        ReadFieldInfo {
            info: FieldInfo {
                name: name.to_owned(),
                number,
                indexed: true,
                options: IndexOptions::Documents,
                omits_norms: true,
                store_payloads: false,
                doc_values: None,
                norms: None,
                doc_values_generation: -1,
                attributes: Vec::new(),
            },
            payloads: false,
            term_vectors: false,
        }
    }

    #[test]
    fn lookups_by_name_and_number() {
        let infos = FieldInfos::new(vec![field(":path", 0), field("title", 3)]).unwrap();
        assert_eq!(infos.len(), 2);
        assert_eq!(infos.by_name("title").unwrap().info.number, 3);
        assert_eq!(infos.by_number(0).unwrap().info.name, ":path");
        assert!(infos.by_name("absent").is_none());
        assert!(infos.by_number(1).is_none());
    }

    #[test]
    fn duplicate_or_negative_numbers_and_names_are_corrupt() {
        for fields in [
            vec![field("a", 0), field("b", 0)],
            vec![field("a", 0), field("a", 1)],
            vec![field("a", -1)],
        ] {
            assert!(matches!(
                FieldInfos::new(fields),
                Err(SearchError::Corrupt(_))
            ));
        }
    }

    #[test]
    fn a_field_that_is_not_indexed_has_no_index_options() {
        let mut stored = field("stored", 0);
        stored.info.indexed = false;
        stored.info.options = IndexOptions::DocumentsAndFrequenciesAndPositions;
        assert_eq!(index_options(&stored), None);
        assert!(!has_frequencies(&stored));
        assert!(!has_positions(&stored));
        let mut text = field("text", 1);
        text.info.options = IndexOptions::DocumentsAndFrequenciesAndPositionsAndOffsets;
        assert!(has_frequencies(&text) && has_positions(&text) && has_offsets(&text));
    }
}
