//! `TypeEditor.checkValueConstraints` (`write-session-semantics.md` §9):
//! the predicate each constraint string compiles to, per required type, and
//! the loop that passes when any constraint accepts any value.
//!
//! Every type is evaluated here. `STRING` and `URI` constraints are Java
//! regular expressions, evaluated by [`crate::regex`] at one point,
//! [`StringPattern`].

use std::cmp::Ordering;

use crate::content::node::{PropertyState, PropertyValues};
use crate::content::property::{PropertyType, PropertyValue, double_to_text};
use crate::content::value::BinaryValue;
use crate::writer::content_edit::model::canonical_decimal;
use crate::writer::content_edit::tree::{DataStore, ExternalBlobProblem, external_length};

/// Why the constraints of a property could not be judged pass or fail.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ConstraintError {
    /// Oak's commit fails on it: an invalid pattern reached by the loop
    /// throws `NullPointerException`.
    Oak(String),
    /// froe cannot evaluate it.
    Unsupported(String),
    /// The length of an external binary is in a blob store froe was not
    /// given (**R-external-blob-store**).
    ExternalBlobStore(String),
}

/// The outcome of checking one property's values.
pub(crate) type ConstraintResult = Result<bool, ConstraintError>;

/// `checkValueConstraints` for a property whose type is the definition's
/// required type: `true` when some constraint (in stored order) accepts
/// some value (in order), `false` for Oak's constraint violation 5. No
/// values, or no constraints, pass.
#[cfg(test)]
pub(crate) fn values_satisfy(property: &PropertyState, constraints: &[String]) -> ConstraintResult {
    values_satisfy_with(property, constraints, None)
}

/// [`values_satisfy`], reading the length of an external binary without a
/// `#length` id from `data_store` as `DataStoreBlobStore.getBlobLength`
/// does.
pub(crate) fn values_satisfy_with(
    property: &PropertyState,
    constraints: &[String],
    data_store: Option<&DataStore>,
) -> ConstraintResult {
    let values: Vec<&PropertyValue> = match &property.values {
        PropertyValues::Single(value) => vec![value],
        PropertyValues::Multiple(values) => values.iter().collect(),
    };
    if values.is_empty() || constraints.is_empty() {
        return Ok(true);
    }
    for constraint in constraints {
        let predicate = Predicate::compile(property.property_type, constraint);
        for value in &values {
            if predicate.accepts(value, data_store)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// A `STRING` or `URI` constraint: `Pattern.compile(constraint)` with no
/// flags, tested with `matcher(value).matches()` (`spec-java-regex.md`
/// §1). An invalid pattern leaves `StringConstraint.pattern` null, so
/// testing it throws `NullPointerException` and fails the commit — but only
/// when the loop reaches it. A pattern or input past froe's regex bounds,
/// where Java's outcome depends on its stack, is refused.
///
/// This is the one place a constraint meets `java.util.regex`.
enum StringPattern {
    Valid(crate::regex::Pattern),
    Invalid(String),
    TooComplex(String),
}

impl StringPattern {
    fn compile(source: &str) -> Self {
        match crate::regex::Pattern::compile(source) {
            Ok(pattern) => StringPattern::Valid(pattern),
            Err(crate::regex::RegexError::Syntax(error)) => {
                StringPattern::Invalid(format!("{source:?}: {error}"))
            }
            Err(error) => StringPattern::TooComplex(format!("{source:?}: {error}")),
        }
    }

    fn matches(&self, value: &str) -> ConstraintResult {
        match self {
            StringPattern::Valid(pattern) => match pattern.matches(value) {
                Ok(matched) => Ok(matched),
                Err(crate::regex::RegexError::IndexOutOfBounds(_)) => {
                    Err(ConstraintError::Oak(format!(
                        "IndexOutOfBoundsException matching the constraint {:?}",
                        pattern.as_str()
                    )))
                }
                Err(error) => Err(ConstraintError::Unsupported(format!(
                    "the constraint {:?}: {error}",
                    pattern.as_str()
                ))),
            },
            StringPattern::Invalid(details) => Err(ConstraintError::Oak(format!(
                "NullPointerException testing the invalid constraint pattern {details}"
            ))),
            StringPattern::TooComplex(details) => {
                Err(ConstraintError::Unsupported(details.clone()))
            }
        }
    }
}

/// One end of a range: the bound and whether it is inclusive.
type Bound<T> = Option<(T, bool)>;

/// A parsed `NumericConstraint`: `None` for an invalid one, which matches
/// nothing.
struct Range<T> {
    lower: Bound<T>,
    upper: Bound<T>,
}

impl<T> Range<T> {
    /// `NumericConstraint.test`, with `compare` the type's order and
    /// `equal` its `equals`.
    fn contains(
        &self,
        value: &T,
        less: impl Fn(&T, &T) -> bool,
        equal: impl Fn(&T, &T) -> bool,
    ) -> bool {
        if let Some((lower, inclusive)) = &self.lower
            && (less(value, lower) || (!inclusive && equal(value, lower)))
        {
            return false;
        }
        if let Some((upper, inclusive)) = &self.upper
            && (less(upper, value) || (!inclusive && equal(value, upper)))
        {
            return false;
        }
        true
    }
}

/// Splits a range constraint the way
/// `([\(\[])([^,]*),([^\)\]]*)([\)\]])` matches it whole: the lower
/// delimiter, the text before the first comma, the rest (no `)` or `]`),
/// the upper delimiter. No trimming.
fn range_parts(constraint: &str) -> Option<(bool, &str, &str, bool)> {
    let lower_inclusive = match constraint.chars().next()? {
        '[' => true,
        '(' => false,
        _ => return None,
    };
    let upper_inclusive = match constraint.chars().next_back()? {
        ']' => true,
        ')' => false,
        _ => return None,
    };
    if constraint.len() < 3 {
        return None;
    }
    let inner = &constraint[1..constraint.len() - 1];
    let (lower, upper) = inner.split_once(',')?;
    if upper.contains([')', ']']) {
        return None;
    }
    Some((lower_inclusive, lower, upper, upper_inclusive))
}

/// A range whose bounds parse with `parse`; an empty bound is unbounded
/// when `empty_is_unbounded`, and invalid otherwise (`DATE`).
fn parse_range<T>(
    constraint: &str,
    empty_is_unbounded: bool,
    parse: impl Fn(&str) -> Option<T>,
) -> Option<Range<T>> {
    let (lower_inclusive, lower, upper, upper_inclusive) = range_parts(constraint)?;
    let bound = |text: &str, inclusive: bool| -> Option<Bound<T>> {
        if text.is_empty() && empty_is_unbounded {
            return Some(None);
        }
        parse(text).map(|value| Some((value, inclusive)))
    };
    Some(Range {
        lower: bound(lower, lower_inclusive)?,
        upper: bound(upper, upper_inclusive)?,
    })
}

/// A decimal as `BigDecimal.compareTo` sees it: sign, the digits without
/// leading zeros, and the power of ten of the last digit.
#[derive(Clone, Debug)]
pub(crate) struct DecimalValue {
    negative: bool,
    digits: String,
    exponent: i64,
}

impl DecimalValue {
    /// `new BigDecimal(text)`, or `None` where it throws.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let canonical = canonical_decimal(text)?;
        let (mantissa, exponent) = match canonical.find('E') {
            Some(at) => (&canonical[..at], canonical[at + 1..].parse::<i64>().ok()?),
            None => (canonical.as_str(), 0),
        };
        let negative = mantissa.starts_with('-');
        let mantissa = mantissa.trim_start_matches('-');
        let (integral, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let digits: String = integral.chars().chain(fraction.chars()).collect();
        let trimmed = digits.trim_start_matches('0');
        let fraction_length = i64::try_from(fraction.len()).ok()?;
        Some(DecimalValue {
            negative: negative && !trimmed.is_empty(),
            digits: trimmed.to_owned(),
            exponent: exponent - fraction_length,
        })
    }

    fn magnitude_order(&self, other: &Self) -> Ordering {
        match (self.digits.is_empty(), other.digits.is_empty()) {
            (true, true) => return Ordering::Equal,
            (true, false) => return Ordering::Less,
            (false, true) => return Ordering::Greater,
            (false, false) => {}
        }
        let length = |value: &Self| i64::try_from(value.digits.len()).unwrap_or(i64::MAX);
        let adjusted = |value: &Self| length(value) + value.exponent;
        adjusted(self).cmp(&adjusted(other)).then_with(|| {
            let mut left = self.digits.trim_end_matches('0').to_owned();
            let mut right = other.digits.trim_end_matches('0').to_owned();
            let width = left.len().max(right.len());
            left.extend(std::iter::repeat_n('0', width - left.len()));
            right.extend(std::iter::repeat_n('0', width - right.len()));
            left.cmp(&right)
        })
    }

    /// `BigDecimal.compareTo`: numeric, scale ignored.
    pub(crate) fn compare(&self, other: &Self) -> Ordering {
        match (self.negative, other.negative) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (false, false) => self.magnitude_order(other),
            (true, true) => other.magnitude_order(self),
        }
    }
}

/// `Double.equals`: bitwise after collapsing every NaN to one.
fn double_equals(left: f64, right: f64) -> bool {
    left.to_bits() == right.to_bits() || (left.is_nan() && right.is_nan())
}

/// The predicate one constraint string compiles to.
enum Predicate {
    /// Matches every value.
    Always,
    /// Matches no value: an invalid constraint.
    Never,
    /// `NAME`: `constraint.equals(value)`.
    Equals(String),
    /// `PATH`.
    Path(String),
    /// `BOOLEAN`.
    Boolean(bool),
    /// `LONG`, and `BINARY` on the length.
    Long(Range<i64>),
    /// `DOUBLE`.
    Double(Range<f64>),
    /// `DECIMAL`.
    Decimal(Range<DecimalValue>),
    /// `DATE`, on epoch milliseconds.
    Date(Range<i64>),
    /// `STRING` and `URI`.
    Pattern(StringPattern),
}

impl Predicate {
    /// `valueConstraint(requiredType, constraint)`.
    fn compile(property_type: PropertyType, constraint: &str) -> Self {
        let long = |text: &str| {
            crate::java::parse_java_signed_decimal(text, i128::from(i64::MIN), i128::from(i64::MAX))
                .and_then(|value| i64::try_from(value).ok())
        };
        let range_or_never = |range: Option<Predicate>| range.unwrap_or(Predicate::Never);
        match property_type {
            PropertyType::String | PropertyType::Uri => {
                Predicate::Pattern(StringPattern::compile(constraint))
            }
            PropertyType::Long | PropertyType::Binary => {
                range_or_never(parse_range(constraint, true, long).map(Predicate::Long))
            }
            PropertyType::Double => range_or_never(
                parse_range(constraint, true, crate::java::parse_java_double)
                    .map(Predicate::Double),
            ),
            PropertyType::Decimal => range_or_never(
                parse_range(constraint, true, |text| {
                    // `new BigDecimal(text)` takes no whitespace.
                    if text.contains(|character: char| character.is_whitespace()) {
                        None
                    } else {
                        DecimalValue::parse(text)
                    }
                })
                .map(Predicate::Decimal),
            ),
            PropertyType::Date => range_or_never(
                parse_range(constraint, false, crate::java::parse_epoch_milliseconds)
                    .map(Predicate::Date),
            ),
            PropertyType::Boolean => match constraint {
                "true" => Predicate::Boolean(true),
                "false" => Predicate::Boolean(false),
                _ => Predicate::Never,
            },
            PropertyType::Name => Predicate::Equals(constraint.to_owned()),
            PropertyType::Path => Predicate::Path(constraint.to_owned()),
            PropertyType::Reference | PropertyType::WeakReference => Predicate::Always,
        }
    }

    fn accepts(&self, value: &PropertyValue, data_store: Option<&DataStore>) -> ConstraintResult {
        Ok(match (self, value) {
            (Predicate::Always, _) => true,
            (Predicate::Equals(constraint), value) => *constraint == text(value),
            (Predicate::Path(constraint), value) => path_accepts(constraint, &text(value)),
            (Predicate::Boolean(required), PropertyValue::Boolean(value)) => value == required,
            (Predicate::Long(range), PropertyValue::Long(value)) => range.contains(
                value,
                |left, right| left < right,
                |left, right| left == right,
            ),
            (Predicate::Long(range), PropertyValue::Binary(binary)) => {
                let length = binary_length(binary, data_store)?;
                range.contains(
                    &length,
                    |left, right| left < right,
                    |left, right| left == right,
                )
            }
            (Predicate::Double(range), PropertyValue::Double(value)) => range.contains(
                value,
                |left, right| left < right,
                |left, right| double_equals(*left, *right),
            ),
            (Predicate::Decimal(range), PropertyValue::Decimal(text)) => {
                let Some(value) = DecimalValue::parse(text) else {
                    return Ok(false);
                };
                range.contains(
                    &value,
                    |left, right| left.compare(right) == Ordering::Less,
                    |left, right| left.compare(right) == Ordering::Equal,
                )
            }
            (Predicate::Date(range), PropertyValue::Date(text)) => {
                let Some(value) = crate::java::parse_epoch_milliseconds(text) else {
                    return Ok(false);
                };
                range.contains(
                    &value,
                    |left, right| left < right,
                    |left, right| left == right,
                )
            }
            (Predicate::Pattern(pattern), value) => pattern.matches(&text(value))?,
            _ => false,
        })
    }
}

/// `Value.getString()`.
fn text(value: &PropertyValue) -> String {
    match value {
        PropertyValue::String(text)
        | PropertyValue::Date(text)
        | PropertyValue::Name(text)
        | PropertyValue::Path(text)
        | PropertyValue::Reference(text)
        | PropertyValue::WeakReference(text)
        | PropertyValue::Uri(text)
        | PropertyValue::Decimal(text) => text.clone(),
        PropertyValue::Long(number) => number.to_string(),
        PropertyValue::Double(number) => double_to_text(*number),
        PropertyValue::Boolean(truth) => truth.to_string(),
        PropertyValue::Binary(_) => String::new(),
    }
}

/// `getBinary().getSize()`: an inline binary's length; an external one's
/// from `DataStoreBlobStore.getBlobLength` — its `#length`, an in-memory
/// id's byte count, or the record's length in the named data store. A
/// record Oak cannot read fails `BlobStoreBlob.length()` with an
/// `IllegalArgumentException`.
fn binary_length(
    binary: &BinaryValue,
    data_store: Option<&DataStore>,
) -> Result<i64, ConstraintError> {
    let length = match binary {
        BinaryValue::Inline { length, .. } => *length,
        BinaryValue::External { blob_identifier } => {
            external_length(data_store, blob_identifier).map_err(|problem| match problem {
                ExternalBlobProblem::NoDataStore(details) => {
                    ConstraintError::ExternalBlobStore(details)
                }
                ExternalBlobProblem::Unreadable(details)
                | ExternalBlobProblem::NotFound(details) => ConstraintError::Oak(format!(
                    "IllegalArgumentException: Invalid blob id: {details}"
                )),
            })?
        }
    };
    Ok(i64::try_from(length).unwrap_or(i64::MAX))
}

/// `PathConstraint.test`: `*` matches everything; `p/*` matches the
/// descendants of `p` and, falling through, `p` itself (`/*` matches
/// nothing); anything else matches itself.
fn path_accepts(constraint: &str, value: &str) -> bool {
    if constraint == "*" {
        return true;
    }
    if let Some(ancestor) = constraint.strip_suffix("/*") {
        if is_ancestor(ancestor, value) {
            return true;
        }
        return ancestor == value;
    }
    constraint == value
}

/// `PathUtils.isAncestor(ancestor, path)`.
fn is_ancestor(ancestor: &str, path: &str) -> bool {
    if ancestor.is_empty() || path.is_empty() {
        return false;
    }
    if ancestor == "/" {
        return path.starts_with('/') && path != "/";
    }
    path.len() > ancestor.len()
        && path.starts_with(ancestor)
        && path.as_bytes()[ancestor.len()] == b'/'
}

#[cfg(test)]
mod tests;
