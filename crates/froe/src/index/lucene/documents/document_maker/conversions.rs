//! `PropertyState.getValue(type, i)` over one stored value, as the
//! segment store answers it, for the document maker's branches that read a
//! value as a type other than its own: the ordered doc value under a
//! declared `type`, a function's arguments and a dynamic boost's tag.
//!
//! `oak-segment-tar` 1.90.0 `SegmentPropertyState.getValue`: a binary is
//! read as a string record (an inline one is its bytes as UTF-8, an
//! external one's blob identifier throws `IllegalStateException`); the
//! string types are the stored text; every other type goes through
//! `Conversions.convert(text, ownType)` — `Long.parseLong`, the `(long)`
//! cast of a `DOUBLE`, `BigDecimal.longValue` of a `DECIMAL`,
//! `ISO8601.parse(…).getTimeInMillis()` of a `DATE` (a `null` parse is a
//! `NullPointerException`), `Double.parseDouble`, and
//! `Boolean.parseBoolean` of the converter's `toString()`.

use crate::content::BinaryValue;
use crate::content::PropertyValue;
use crate::content::provider::SegmentProvider;
use crate::index::IndexResult;

/// What a conversion threw, in the two kinds its callers tell apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Thrown {
    /// `NumberFormatException`.
    NumberFormat,
    /// Anything else: the `IllegalStateException` of an external binary
    /// read as a string, the `NullPointerException` of a date
    /// `ISO8601.parse` refuses.
    Other,
}

/// `getValue(Type.STRING, i)`. The outer result is a store read that
/// failed; the inner one what Java threw.
pub(super) fn text(
    provider: &dyn SegmentProvider,
    value: &PropertyValue,
) -> IndexResult<Result<String, Thrown>> {
    match value {
        PropertyValue::Binary(BinaryValue::Inline {
            record_identifier, ..
        }) => Ok(Ok(String::from_utf8_lossy(
            &crate::content::value::read_binary_content(provider, *record_identifier)?,
        )
        .into_owned())),
        PropertyValue::Binary(BinaryValue::External { .. }) => Ok(Err(Thrown::Other)),
        other => Ok(Ok(other.as_text().unwrap_or_default())),
    }
}

/// `getValue(Type.LONG, i)`.
pub(super) fn long(
    provider: &dyn SegmentProvider,
    value: &PropertyValue,
) -> IndexResult<Result<i64, Thrown>> {
    Ok(match value {
        PropertyValue::Long(number) => Ok(*number),
        #[expect(
            clippy::cast_possible_truncation,
            reason = "Java's (long) cast of a double saturates exactly as `as` does"
        )]
        PropertyValue::Double(number) => Ok(*number as i64),
        PropertyValue::Decimal(text) => {
            crate::java::big_decimal_long_value(text).ok_or(Thrown::NumberFormat)
        }
        PropertyValue::Date(text) => {
            crate::java::parse_epoch_milliseconds(text).ok_or(Thrown::Other)
        }
        other => match text(provider, other)? {
            Ok(text) => parse_long(&text),
            Err(thrown) => Err(thrown),
        },
    })
}

/// `getValue(Type.DOUBLE, i)`.
pub(super) fn double(
    provider: &dyn SegmentProvider,
    value: &PropertyValue,
) -> IndexResult<Result<f64, Thrown>> {
    Ok(match value {
        PropertyValue::Double(number) => Ok(*number),
        #[expect(
            clippy::cast_precision_loss,
            reason = "Java's widening of a long to double rounds the same way"
        )]
        PropertyValue::Long(number) => Ok(*number as f64),
        #[expect(
            clippy::cast_precision_loss,
            reason = "Java's widening of a long to double rounds the same way"
        )]
        PropertyValue::Date(text) => crate::java::parse_epoch_milliseconds(text)
            .map(|milliseconds| milliseconds as f64)
            .ok_or(Thrown::Other),
        // `BigDecimal.doubleValue`, which is the correctly rounded double
        // of the decimal, as `Double.parseDouble` of its text is.
        other => match text(provider, other)? {
            Ok(text) => crate::java::parse_java_double(&text).ok_or(Thrown::NumberFormat),
            Err(thrown) => Err(thrown),
        },
    })
}

/// `getValue(Type.BOOLEAN, i)`: `Boolean.parseBoolean` of the converter's
/// text, which only a stored `true` — or a text equal to it ignoring case
/// — passes.
pub(super) fn boolean(
    provider: &dyn SegmentProvider,
    value: &PropertyValue,
) -> IndexResult<Result<bool, Thrown>> {
    Ok(match value {
        PropertyValue::Boolean(flag) => Ok(*flag),
        other => text(provider, other)?.map(|text| text.eq_ignore_ascii_case("true")),
    })
}

/// `Long.parseLong`.
fn parse_long(text: &str) -> Result<i64, Thrown> {
    crate::java::parse_java_signed_decimal(text, i128::from(i64::MIN), i128::from(i64::MAX))
        .and_then(|number| i64::try_from(number).ok())
        .ok_or(Thrown::NumberFormat)
}

/// [`text`] where nothing catches what Java throws: the
/// `IllegalStateException` of an external binary read as a string fails
/// the commit.
pub(super) fn text_or_failure(
    provider: &dyn SegmentProvider,
    (path, property_name): (&str, &str),
    value: &PropertyValue,
) -> IndexResult<String> {
    text(provider, value)?.map_err(|_| crate::index::IndexError::DocumentFailed {
        path: path.to_owned(),
        exception: "IllegalStateException".to_owned(),
        details: format!(
            "Attempting to read binary property '{property_name}' as STRING. This can fail if \
             the binary is stored externally."
        ),
    })
}
