//! The conversion `NodeDelegate.setProperty` applies when the matched
//! definition requires a type (`write-session-semantics.md` §10.1):
//! jcr-commons `ValueHelper.isSupportedConversion` decides whether the
//! conversion exists, `oak-store-spi` `Conversions` what it yields, and a
//! value that does not parse fails the call (`ValueFormatException`).
//!
//! Every conversion the specification states is reproduced. The few it
//! leaves open — `DOUBLE` to `DECIMAL`, a `DECIMAL` whose integral part
//! leaves Java's `long`, a binary whose bytes are not in the batch — are
//! refused rather than guessed (`R-conversion`).

use crate::content::property::{PropertyType, double_to_text};
use crate::writer::content_edit::model::{
    BinarySource, TypedProperty, TypedValue, canonical_decimal,
};

/// Why a conversion failed: Oak's refusal, or froe's for a case the
/// specification leaves open.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ConversionProblem {
    /// Oak throws `ValueFormatException`.
    Oak(String),
    /// froe does not reproduce this conversion.
    Unspecified(String),
}

/// `ValueHelper.isSupportedConversion(from, to)`.
pub(crate) fn is_supported_conversion(from: PropertyType, to: PropertyType) -> bool {
    use PropertyType::{
        Binary, Boolean, Date, Decimal, Double, Long, Name, Path, Reference, String, Uri,
        WeakReference,
    };
    if from == to || matches!(from, String | Binary) || matches!(to, String | Binary) {
        return true;
    }
    match from {
        Date => matches!(to, Double | Decimal | Long),
        Double | Decimal | Long => matches!(to, Double | Decimal | Long | Date),
        Name | Path | Uri => matches!(to, Name | Path | Uri),
        Reference | WeakReference => matches!(to, Reference | WeakReference),
        Boolean | String | Binary => false,
    }
}

/// `PropertyStates.convert(property, target)`: every value converted,
/// arity kept.
pub(crate) fn convert_property(
    property: &TypedProperty,
    target: PropertyType,
) -> Result<TypedProperty, ConversionProblem> {
    let from = property.property_type();
    if from == target {
        return Ok(property.clone());
    }
    if !is_supported_conversion(from, target) {
        return Err(ConversionProblem::Oak(format!(
            "unsupported conversion from {} to {}",
            from.jcr_name(),
            target.jcr_name()
        )));
    }
    let values = property
        .values()
        .iter()
        .map(|value| convert_value(value, target))
        .collect::<Result<Vec<_>, _>>()?;
    if property.is_multiple() {
        TypedProperty::multiple(target, values)
            .map_err(|problem| ConversionProblem::Oak(problem.to_string()))
    } else {
        let value = values
            .into_iter()
            .next()
            .unwrap_or_else(|| unreachable!("a single-valued property has one value"));
        Ok(TypedProperty::single(value))
    }
}

/// The value as `getValue(Type.STRING)` gives it.
fn text_of(value: &TypedValue) -> Result<String, ConversionProblem> {
    Ok(match value {
        TypedValue::String(text)
        | TypedValue::Date(text)
        | TypedValue::Name(text)
        | TypedValue::Path(text)
        | TypedValue::Reference(text)
        | TypedValue::WeakReference(text)
        | TypedValue::Uri(text)
        | TypedValue::Decimal(text) => text.clone(),
        TypedValue::Long(number) => number.to_string(),
        TypedValue::Double(number) => double_to_text(*number),
        TypedValue::Boolean(truth) => truth.to_string(),
        TypedValue::Binary(source) => {
            let bytes = match source {
                BinarySource::Inline(bytes) => bytes.clone(),
                BinarySource::File(path) => std::fs::read(path).map_err(|error| {
                    ConversionProblem::Unspecified(format!("{}: {error}", path.display()))
                })?,
                BinarySource::Preserved { .. } | BinarySource::External { .. } => {
                    return Err(ConversionProblem::Unspecified(
                        "a stored binary's content is not converted".to_owned(),
                    ));
                }
            };
            String::from_utf8_lossy(&bytes).into_owned()
        }
    })
}

fn epoch_milliseconds(value: &TypedValue) -> Result<Option<i64>, ConversionProblem> {
    Ok(match value {
        TypedValue::Date(text) => crate::java::parse_epoch_milliseconds(text),
        TypedValue::Long(number) => Some(*number),
        // `(long) value`: saturating, NaN to zero.
        #[expect(
            clippy::cast_possible_truncation,
            reason = "Java's (long) cast of a double saturates exactly as `as` does"
        )]
        TypedValue::Double(number) => Some(*number as i64),
        TypedValue::Decimal(text) => Some(decimal_long_value(text)?),
        _ => None,
    })
}

/// `BigDecimal.longValue()` of a canonical decimal: the integral part,
/// truncated toward zero, when it fits a `long`.
fn decimal_long_value(text: &str) -> Result<i64, ConversionProblem> {
    let unspecified = || {
        ConversionProblem::Unspecified(format!(
            "the decimal {text} does not fit a long without wrapping"
        ))
    };
    let (mantissa, exponent) = match text.find('E') {
        Some(at) => (
            &text[..at],
            text[at + 1..].parse::<i64>().map_err(|_| unspecified())?,
        ),
        None => (text, 0),
    };
    let negative = mantissa.starts_with('-');
    let mantissa = mantissa.trim_start_matches('-');
    let (integral, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let mut digits: String = integral.to_owned();
    if exponent > 0 {
        let shift = usize::try_from(exponent).map_err(|_| unspecified())?;
        if shift > 40 {
            return Err(unspecified());
        }
        let taken: String = fraction.chars().take(shift).collect();
        digits.push_str(&taken);
        digits.extend(std::iter::repeat_n('0', shift - taken.len()));
    } else if exponent < 0 {
        let shift = usize::try_from(-exponent).map_err(|_| unspecified())?;
        let keep = digits.len().saturating_sub(shift);
        digits.truncate(keep);
    }
    let magnitude: i128 = if digits.is_empty() {
        0
    } else {
        digits.parse().map_err(|_| unspecified())?
    };
    let value = if negative { -magnitude } else { magnitude };
    i64::try_from(value).map_err(|_| unspecified())
}

/// The `long` a `DATE`, `LONG`, `DOUBLE` or `DECIMAL` converts through.
fn numeric(value: &TypedValue, target: PropertyType) -> Result<i64, ConversionProblem> {
    match epoch_milliseconds(value)? {
        Some(milliseconds) => Ok(milliseconds),
        None => Err(failed(&text_of(value)?, target)),
    }
}

/// Java's `(double)` widening of a `long`: round to nearest, as `as` does.
#[expect(
    clippy::cast_precision_loss,
    reason = "Java's widening conversion loses the same precision"
)]
fn long_to_double(value: i64) -> f64 {
    value as f64
}

fn failed(value: &str, target: PropertyType) -> ConversionProblem {
    ConversionProblem::Oak(format!("{value:?} is not a valid {}", target.jcr_name()))
}

/// `Conversions.convert(value).toX()` for one value of a supported
/// conversion.
pub(crate) fn convert_value(
    value: &TypedValue,
    target: PropertyType,
) -> Result<TypedValue, ConversionProblem> {
    if value.property_type() == target {
        return Ok(value.clone());
    }
    let from = value.property_type();
    let textual = matches!(from, PropertyType::String | PropertyType::Binary);
    match target {
        PropertyType::String => Ok(TypedValue::String(text_of(value)?)),
        PropertyType::Binary => Ok(TypedValue::Binary(BinarySource::Inline(
            text_of(value)?.into_bytes(),
        ))),
        PropertyType::Long if textual => {
            let text = text_of(value)?;
            crate::java::parse_java_signed_decimal(
                &text,
                i128::from(i64::MIN),
                i128::from(i64::MAX),
            )
            .and_then(|number| i64::try_from(number).ok())
            .map(TypedValue::Long)
            .ok_or_else(|| failed(&text, target))
        }
        PropertyType::Double if textual => {
            let text = text_of(value)?;
            crate::java::parse_java_double(&text)
                .map(TypedValue::Double)
                .ok_or_else(|| failed(&text, target))
        }
        PropertyType::Boolean => Ok(TypedValue::Boolean(
            text_of(value)?.eq_ignore_ascii_case("true"),
        )),
        PropertyType::Decimal if textual => {
            let text = text_of(value)?;
            canonical_decimal(&text)
                .map(TypedValue::Decimal)
                .ok_or_else(|| failed(&text, target))
        }
        PropertyType::Date if textual => {
            let text = text_of(value)?;
            crate::java::parse_with_offset(&text)
                .and_then(|(milliseconds, offset)| {
                    crate::java::format_iso8601(milliseconds, offset)
                })
                .map(TypedValue::Date)
                .ok_or_else(|| failed(&text, target))
        }
        PropertyType::Name
        | PropertyType::Path
        | PropertyType::Uri
        | PropertyType::Reference
        | PropertyType::WeakReference => {
            let text = text_of(value)?;
            TypedValue::from_text(target, &text)
                .map_err(|problem| ConversionProblem::Oak(problem.to_string()))
        }
        PropertyType::Long => Ok(TypedValue::Long(numeric(value, target)?)),
        PropertyType::Double => match value {
            TypedValue::Decimal(text) => text
                .parse::<f64>()
                .map(TypedValue::Double)
                .map_err(|_| failed(text, target)),
            _ => Ok(TypedValue::Double(long_to_double(numeric(value, target)?))),
        },
        PropertyType::Decimal => match value {
            TypedValue::Double(_) => Err(ConversionProblem::Unspecified(
                "a DOUBLE as DECIMAL".to_owned(),
            )),
            _ => Ok(TypedValue::Decimal(numeric(value, target)?.to_string())),
        },
        PropertyType::Date => {
            let milliseconds = numeric(value, target)?;
            crate::java::format_iso8601(milliseconds, 0)
                .map(TypedValue::Date)
                .ok_or_else(|| failed(&milliseconds.to_string(), target))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ConversionProblem, convert_property, is_supported_conversion};
    use crate::content::property::PropertyType;
    use crate::writer::content_edit::model::{TypedProperty, TypedValue};

    fn single(value: TypedValue) -> TypedProperty {
        TypedProperty::single(value)
    }

    #[test]
    fn the_supported_conversion_table_is_jcr_commons() {
        use PropertyType::{Boolean, Date, Decimal, Long, Name, Path, Reference, Uri};
        assert!(is_supported_conversion(Date, Long));
        assert!(!is_supported_conversion(Date, Boolean));
        assert!(is_supported_conversion(Long, Date));
        assert!(!is_supported_conversion(Boolean, Long));
        assert!(is_supported_conversion(Name, Uri));
        assert!(!is_supported_conversion(Path, Reference));
        assert!(is_supported_conversion(Decimal, Long));
    }

    #[test]
    fn strings_convert_as_oaks_conversions_parse_them() {
        let string = |text: &str| single(TypedValue::String(text.to_owned()));
        assert_eq!(
            convert_property(&string("42"), PropertyType::Long),
            Ok(single(TypedValue::Long(42)))
        );
        assert!(matches!(
            convert_property(&string(" 42"), PropertyType::Long),
            Err(ConversionProblem::Oak(_))
        ));
        assert_eq!(
            convert_property(&string(" 1.5 "), PropertyType::Double),
            Ok(single(TypedValue::Double(1.5)))
        );
        assert_eq!(
            convert_property(&string("TRUE"), PropertyType::Boolean),
            Ok(single(TypedValue::Boolean(true)))
        );
        assert_eq!(
            convert_property(&string("yes"), PropertyType::Boolean),
            Ok(single(TypedValue::Boolean(false)))
        );
        assert_eq!(
            convert_property(&string("1.50"), PropertyType::Decimal),
            Ok(single(TypedValue::Decimal("1.50".to_owned())))
        );
        // The string's own zone is kept, `+00:00` written as `Z`.
        assert_eq!(
            convert_property(&string("2024-01-02T03:04:05.006+00:00"), PropertyType::Date),
            Ok(single(TypedValue::Date(
                "2024-01-02T03:04:05.006Z".to_owned()
            )))
        );
        assert_eq!(
            convert_property(&string("cq:Page"), PropertyType::Name),
            Ok(single(TypedValue::Name("cq:Page".to_owned())))
        );
    }

    #[test]
    fn numbers_and_dates_convert_through_epoch_milliseconds() {
        assert_eq!(
            convert_property(&single(TypedValue::Long(86_400_000)), PropertyType::Date),
            Ok(single(TypedValue::Date(
                "1970-01-02T00:00:00.000Z".to_owned()
            )))
        );
        assert_eq!(
            convert_property(
                &single(TypedValue::Date("1970-01-01T01:00:00.000+01:00".to_owned())),
                PropertyType::Long
            ),
            Ok(single(TypedValue::Long(0)))
        );
        assert_eq!(
            convert_property(&single(TypedValue::Double(-2.9)), PropertyType::Long),
            Ok(single(TypedValue::Long(-2)))
        );
        assert_eq!(
            convert_property(
                &single(TypedValue::Decimal("1.2E+3".to_owned())),
                PropertyType::Long
            ),
            Ok(single(TypedValue::Long(1200)))
        );
        assert_eq!(
            convert_property(&single(TypedValue::Long(7)), PropertyType::Decimal),
            Ok(single(TypedValue::Decimal("7".to_owned())))
        );
        assert!(matches!(
            convert_property(&single(TypedValue::Boolean(true)), PropertyType::Long),
            Err(ConversionProblem::Oak(_))
        ));
        assert!(matches!(
            convert_property(&single(TypedValue::Double(1.5)), PropertyType::Decimal),
            Err(ConversionProblem::Unspecified(_))
        ));
    }
}
