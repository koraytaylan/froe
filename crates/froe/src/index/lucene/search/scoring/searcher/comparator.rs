//! The sort fields Oak's `getSort` builds and the comparators
//! `TopFieldCollector` orders them with (QI §5.7.2, §5.7.3), ported from
//! `search/{SortField,FieldComparator,FieldCacheImpl}.java` of `oak-lucene`
//! 1.90.0's vendored Lucene.
//!
//! Oak sorts only by `STRING`, `LONG` and `DOUBLE` fields and never sets a
//! `missingValue`, so:
//!
//! * `STRING` is `TermOrdValComparator(missingLast = false)` over
//!   `FieldCache.getTermsIndex`: a document without a value is `null`,
//!   which sorts before every value; values compare as unsigned bytes;
//! * `LONG` is `LongComparator` over `FieldCache.getLongs`: a document
//!   without a value reads `0`;
//! * `DOUBLE` is `DoubleComparator` over `FieldCache.getDoubles`, the
//!   numeric doc value's raw bits read as a double (a missing one `+0.0`),
//!   compared with `Double.compare`.
//!
//! Lucene compares a document with a queue slot through ordinals when both
//! come from one leaf and through the values otherwise; either way the sign
//! is the values' order, which is all any caller reads, so this port
//! compares the values.

use std::cmp::Ordering;

use crate::index::lucene::codec::field_infos::DocValuesType;
use crate::index::lucene::search::api::{LeafReaderView, NumericValues, SearchError, SortedValues};

/// `SortField.Type`, the three Oak's `toLuceneSortType` produces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SortType {
    /// `STRING`: `TermOrdValComparator`.
    String,
    /// `LONG`: `LongComparator`.
    Long,
    /// `DOUBLE`: `DoubleComparator`.
    Double,
}

/// `new SortField(field, type, reverse)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SortField {
    /// The field, `:dv` + the property name for Oak.
    pub(crate) field: String,
    /// The comparator.
    pub(crate) sort_type: SortType,
    /// `reverse`: descending.
    pub(crate) reverse: bool,
}

/// One value of a `FieldDoc.fields` entry: what `FieldComparator.value`
/// answers.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SortValue {
    /// A `BytesRef`, or `null` for a document without a value.
    String(Option<Vec<u8>>),
    /// A `Long`.
    Long(i64),
    /// A `Double`.
    Double(f64),
}

/// `compareValues` with `missingSortCmp = -1`, or `Long`/`Double.compare`:
/// how `first` orders against `second`, ascending.
///
/// Values of two different kinds never meet: one sort field yields one
/// kind; they order as equal.
pub(crate) fn compare_values(first: &SortValue, second: &SortValue) -> Ordering {
    match (first, second) {
        (SortValue::String(first), SortValue::String(second)) => match (first, second) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Less,
            (Some(_), None) => Ordering::Greater,
            (Some(first), Some(second)) => first.cmp(second),
        },
        (SortValue::Long(first), SortValue::Long(second)) => first.cmp(second),
        (SortValue::Double(first), SortValue::Double(second)) => {
            java_double_compare(*first, *second)
        }
        _ => Ordering::Equal,
    }
}

/// `Double.compare`: `-0.0 < 0.0`, every NaN equal to every other and
/// greater than `+Infinity`.
pub(crate) fn java_double_compare(first: f64, second: f64) -> Ordering {
    if first < second {
        return Ordering::Less;
    }
    if first > second {
        return Ordering::Greater;
    }
    // `doubleToLongBits`, which collapses every NaN to one.
    let bits = |value: f64| {
        if value.is_nan() {
            0x7ff8_0000_0000_0000_i64
        } else {
            value.to_bits() as i64
        }
    };
    bits(first).cmp(&bits(second))
}

/// A sort field's values in one leaf: the comparator after
/// `setNextReader`.
pub(crate) struct LeafComparator<'a> {
    source: Source<'a>,
}

enum Source<'a> {
    /// `SortedDocValues`, or `SortedDocValues.EMPTY` when `None`.
    Sorted(Option<Box<dyn SortedValues + 'a>>),
    /// `NumericDocValues` read as longs, or `Longs.EMPTY` when `None`.
    Long(Option<Box<dyn NumericValues + 'a>>),
    /// `NumericDocValues` read as doubles, or `Doubles.EMPTY` when `None`.
    Double(Option<Box<dyn NumericValues + 'a>>),
}

impl<'a> LeafComparator<'a> {
    /// `comparator.setNextReader(context)`: `FieldCache.DEFAULT`'s
    /// `getTermsIndex`, `getLongs` or `getDoubles` for the leaf
    /// (QI §5.7.3).
    ///
    /// # Errors
    ///
    /// [`SearchError::TypeMismatch`] with Lucene's message when the leaf has
    /// doc values of another type for the field; a field indexed without
    /// doc values, which `FieldCache` would un-invert and Oak never writes
    /// for a `:dv` field, is refused as corrupt.
    pub(crate) fn new(leaf: &'a dyn LeafReaderView, sort: &SortField) -> Result<Self, SearchError> {
        let field = sort.field.as_str();
        let source = match sort.sort_type {
            SortType::String => Source::Sorted(leaf.sorted_doc_values(field)?),
            SortType::Long => Source::Long(leaf.numeric_doc_values(field)?),
            SortType::Double => Source::Double(leaf.numeric_doc_values(field)?),
        };
        let found = match &source {
            Source::Sorted(values) => values.is_some(),
            Source::Long(values) | Source::Double(values) => values.is_some(),
        };
        if !found {
            absent_doc_values(leaf, field)?;
        }
        Ok(Self { source })
    }

    /// The segment-local `doc`'s value: what `copy(slot, doc)` stores.
    ///
    /// # Errors
    ///
    /// A doc-values read failure.
    pub(crate) fn value(&self, doc: i32) -> Result<SortValue, SearchError> {
        Ok(match &self.source {
            Source::Sorted(None) => SortValue::String(None),
            Source::Sorted(Some(values)) => {
                let ord = values.ord(doc)?;
                if ord == -1 {
                    SortValue::String(None)
                } else {
                    SortValue::String(Some(values.lookup_ord(ord)?))
                }
            }
            Source::Long(values) => SortValue::Long(match values {
                Some(values) => values.get(doc)?,
                None => 0,
            }),
            Source::Double(values) => SortValue::Double(match values {
                Some(values) => f64::from_bits(values.get(doc)? as u64),
                None => 0.0,
            }),
        })
    }
}

/// `FieldCacheImpl`'s answer when the leaf has no doc values of the kind
/// asked for: `EMPTY` for a field the leaf lacks or does not index, the
/// type mismatch for one with doc values of another kind.
fn absent_doc_values(leaf: &dyn LeafReaderView, field: &str) -> Result<(), SearchError> {
    let Some(info) = leaf.field(field) else {
        return Ok(());
    };
    if let Some(kind) = info.doc_values {
        return Err(SearchError::TypeMismatch(format!(
            "Type mismatch: {field} was indexed as {}",
            doc_values_type_name(kind)
        )));
    }
    if !info.indexed {
        return Ok(());
    }
    Err(SearchError::Corrupt(format!(
        "sorting by {field}, indexed without doc values: FieldCache un-inversion, which no Oak sort field needs"
    )))
}

/// `FieldInfo.DocValuesType.toString()`: the enum constant's name.
fn doc_values_type_name(kind: DocValuesType) -> &'static str {
    match kind {
        DocValuesType::Numeric => "NUMERIC",
        DocValuesType::Binary => "BINARY",
        DocValuesType::Sorted => "SORTED",
        DocValuesType::SortedSet => "SORTED_SET",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doubles_compare_as_java_does() {
        assert_eq!(java_double_compare(-0.0, 0.0), Ordering::Less);
        assert_eq!(
            java_double_compare(f64::NAN, f64::INFINITY),
            Ordering::Greater
        );
        assert_eq!(java_double_compare(-f64::NAN, f64::NAN), Ordering::Equal);
        assert_eq!(java_double_compare(1.5, 1.5), Ordering::Equal);
        assert_eq!(java_double_compare(-1.5, 1.5), Ordering::Less);
    }

    #[test]
    fn a_missing_string_sorts_first() {
        let missing = SortValue::String(None);
        let empty = SortValue::String(Some(Vec::new()));
        let high = SortValue::String(Some(vec![0xc3]));
        let low = SortValue::String(Some(vec![0x7a]));
        assert_eq!(compare_values(&missing, &empty), Ordering::Less);
        assert_eq!(compare_values(&empty, &missing), Ordering::Greater);
        assert_eq!(compare_values(&missing, &missing), Ordering::Equal);
        assert_eq!(compare_values(&low, &high), Ordering::Less);
    }
}
