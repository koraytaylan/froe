//! `SegmentPropertyState.getValue` as the query side's index readers call
//! it on a stored property: `getValue(Type.STRING)` and
//! `getValue(Type.STRINGS)` read every value through
//! `SegmentReader.readString`, a `BINARY` value included, and
//! `NodeState.getNames` falls back to them (`PropertyIndexLookup.getNames`).
//!
//! Ported from Oak 1.90.0 `oak-segment-tar` `SegmentPropertyState.java`,
//! `Segment.java` and `data/SegmentData.java` (Apache-2.0, read at the
//! `jackrabbit-oak-1.90.0` tag). `readString` of an inline binary decodes
//! its bytes as UTF-8 with replacement; of an external binary's
//! blob-identifier record, it reads the record's first eight bytes as a
//! long value's length header and throws. Both were observed in the pinned
//! image (`tests/fixtures/query-exact/out/cases.tsv`, the `binary/*` and
//! `counter/content/binary-*` cases).

use crate::content::node::PropertyValues;
use crate::content::property::PropertyValue as StoredValue;
use crate::content::{BinaryValue, NodeState, PropertyState, PropertyType};
use crate::index::lucene::directory::QUERY_EXTERNAL_BLOB_RULE;
use crate::query::QueryError;
use crate::query::model::values::conversion::java_utf8;

use super::{ILLEGAL_STATE_EXCEPTION, unreadable};

/// `SegmentData.MAX_MEDIUM_LENGTH_VALUE`: `(1 << 14) + (1 << 7)`.
const MAX_MEDIUM_LENGTH_VALUE: i64 = (1 << 14) + (1 << 7);

/// `Segment.BLOB_ID_SMALL_LIMIT`: identifiers at least this long are
/// written as the `0xF0` record pointing at a string record.
const BLOB_ID_SMALL_LIMIT: usize = 1 << 12;

/// `SegmentPropertyState.getValue(id, Type.STRING)` of one stored value:
/// the stored string of every type but `BINARY`; an inline binary's bytes
/// decoded as `new String(bytes, UTF_8)` does; and, for an external
/// binary, the `IllegalStateException` of `SegmentData.readString`.
///
/// # Errors
///
/// The exception above, or a record that cannot be read.
pub(crate) fn stored_text(node: &NodeState<'_>, value: &StoredValue) -> Result<String, QueryError> {
    match value {
        StoredValue::Binary(BinaryValue::Inline {
            record_identifier, ..
        }) => crate::content::value::read_binary_content(node.provider(), *record_identifier)
            .map(|bytes| java_utf8(&bytes))
            .map_err(|error| unreadable(&error)),
        StoredValue::Binary(BinaryValue::External { blob_identifier }) => {
            Err(external_blob_as_string(blob_identifier))
        }
        other => Ok(other.as_text().unwrap_or_default()),
    }
}

/// `property.getValue(Type.STRINGS)`: every value through
/// [`stored_text`], read eagerly (`SegmentPropertyState` builds the whole
/// list), so the first failing value throws whatever follows it.
///
/// # Errors
///
/// As [`stored_text`].
pub(crate) fn stored_strings(
    node: &NodeState<'_>,
    property: &PropertyState,
) -> Result<Vec<String>, QueryError> {
    match &property.values {
        PropertyValues::Single(value) => Ok(vec![stored_text(node, value)?]),
        PropertyValues::Multiple(values) => values
            .iter()
            .map(|value| stored_text(node, value))
            .collect(),
    }
}

/// `PropertyIndexLookup.getNames(state, name)`: `state.getNames(name)`
/// (the values of a `NAMES` array) when it has any, else the property's
/// `getValue(Type.STRINGS)`, else nothing.
///
/// # Errors
///
/// As [`stored_text`].
pub(crate) fn lookup_names(node: &NodeState<'_>, name: &str) -> Result<Vec<String>, QueryError> {
    let Some(property) = node.property(name).map_err(|error| unreadable(&error))? else {
        return Ok(Vec::new());
    };
    if property.property_type == PropertyType::Name
        && let PropertyValues::Multiple(values) = &property.values
        && !values.is_empty()
    {
        return Ok(values.iter().filter_map(StoredValue::as_text).collect());
    }
    stored_strings(node, &property)
}

/// `SegmentData.readString` of an external binary's record: the head byte
/// has both top bits set, so the record is read as a long value whose
/// length is `MAX_MEDIUM_LENGTH_VALUE` plus the record's first eight bytes
/// (big-endian) with the top two bits cleared — at least `2^61`, past
/// `Integer.MAX_VALUE`, so it throws.
///
/// Those eight bytes are the record's own: `0xE0 | (n >> 8)`, `n & 0xFF`
/// and the identifier's first six UTF-8 bytes, `n` being the identifier's
/// length. An identifier shorter than six bytes, or one of
/// [`BLOB_ID_SMALL_LIMIT`] bytes or more (the `0xF0` record holding a
/// record identifier), reads bytes froe does not hold here, and is
/// refused.
fn external_blob_as_string(blob_identifier: &str) -> QueryError {
    let identifier = blob_identifier.as_bytes();
    if identifier.len() < 6 || identifier.len() >= BLOB_ID_SMALL_LIMIT {
        return QueryError::refused(
            QUERY_EXTERNAL_BLOB_RULE,
            format!(
                "the external binary {blob_identifier} is read as a string, which Oak's \
                 SegmentReader fails on with a length read from bytes past its identifier"
            ),
        );
    }
    let mut head = [0u8; 8];
    head[0] = 0xE0 | (identifier.len() >> 8) as u8;
    head[1] = (identifier.len() & 0xFF) as u8;
    head[2..].copy_from_slice(&identifier[..6]);
    let length =
        (u64::from_be_bytes(head) & 0x3FFF_FFFF_FFFF_FFFF) as i64 + MAX_MEDIUM_LENGTH_VALUE;
    QueryError::new(
        ILLEGAL_STATE_EXCEPTION,
        format!(
            "String is too long: {length}; possibly trying to read a BLOB using getString; can \
             not convert BLOB to String"
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::external_blob_as_string;

    /// The two external binaries of the image probe, with the lengths
    /// `readString` reported for them.
    #[test]
    fn an_external_binary_read_as_a_string_throws_the_images_text() {
        for (identifier, length) in [
            (
                "0100a09c0120cc17faaad36649c4603dda4d8ff97cb149722af0bcac0746305a2134ad2d0b97",
                "2327288095263728048",
            ),
            (
                "010080fa0120dc6af933f12f5f9068b32e17c6974f8bb4040687f099783531a0c7665aa861ec",
                "2327288095263717552",
            ),
        ] {
            let error = external_blob_as_string(identifier);
            assert_eq!(error.java_class, "java.lang.IllegalStateException");
            assert_eq!(
                error.message,
                format!(
                    "String is too long: {length}; possibly trying to read a BLOB using \
                     getString; can not convert BLOB to String"
                )
            );
        }
        let short = external_blob_as_string("abc");
        assert_eq!(short.refusal, Some("R-query-external-blob"));
    }
}
