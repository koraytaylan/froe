//! Reading a [`PropertyValue`] as another type, and Oak's
//! `ValueConverter.convert` (QL §11.2).
//!
//! Oak reads a value as a type through `PropertyState.getValue(Type)`,
//! whose conversions are `oak-store-spi` `plugins/value/Conversions`: one
//! `Converter` per source value, string-based by default
//! (`Long.parseLong`, `Double.parseDouble`, `new BigDecimal`,
//! `ISO8601.parse`, `Boolean.parseBoolean` of `toString()`), overridden by
//! the LONG, DOUBLE, DECIMAL, BOOLEAN, BINARY and DATE converters
//! (Apache Jackrabbit Oak 1.90.0, read at the tag). Two families of
//! property states read differently, and a value records neither, so the
//! caller says which one it holds ([`Origin`]):
//!
//! * **in memory** (`SinglePropertyState`, `MultiPropertyState`,
//!   `EmptyPropertyState`): literals, bind values, the values a
//!   conversion returns and the `*` aggregate of QL §11.4. A DATE read of
//!   another type is `ISO8601.format(toCalendar())`; a single-value read
//!   of an array throws `IllegalStateException("Type must be an array
//!   type")`.
//! * **in the segment store** (`oak-segment-tar` `SegmentPropertyState`):
//!   a row's properties. A DATE read of a non-binary value returns the
//!   stored text unconverted; a single-value read of an array throws an
//!   `IllegalStateException` with a **null** message (`Validate.checkState`
//!   without one; the image shows `\N`, task 1318 `property_conversions`).
//!
//! The image's JDK texts (QL §16, task 1318): `For input string: "x"` for
//! `Long.parseLong`/`Double.parseDouble`, the `BigDecimal` texts of
//! `crate::java_number`, and for an unparsable stored DATE read as a
//! number the helpful `NullPointerException` of [`DATE_NULL_CALENDAR`]. A
//! DOUBLE `NaN` reads as LONG 0 and a DECIMAL `12.7` as 12 (Java's
//! narrowing casts and `longValue()`).

use std::fmt;

use super::{
    BinaryReference, JavaBigDecimal, JavaText, PropertyType, PropertyValue, Value, decimal,
};
use crate::content::value::BinaryValue;
use crate::java::{format_iso8601, parse_with_offset};
use crate::java_charset::Charset;
use crate::java_number::{NumberFormatError, double_to_string, parse_double_utf16, parse_long};
use crate::query::QueryError;

/// `java.lang.IllegalArgumentException`.
pub(crate) const ILLEGAL_ARGUMENT: &str = "java.lang.IllegalArgumentException";
/// `java.lang.NumberFormatException`, an `IllegalArgumentException`.
pub(crate) const NUMBER_FORMAT: &str = NumberFormatError::CLASS_NAME;
/// `java.lang.IllegalStateException`.
pub(crate) const ILLEGAL_STATE: &str = "java.lang.IllegalStateException";
/// `java.lang.NullPointerException`.
pub(crate) const NULL_POINTER: &str = "java.lang.NullPointerException";
/// `java.lang.IndexOutOfBoundsException`.
pub(crate) const INDEX_OUT_OF_BOUNDS: &str = "java.lang.IndexOutOfBoundsException";

/// The helpful `NullPointerException` message of reading an unparsable
/// DATE as LONG, DOUBLE or DECIMAL: the DATE converter (`Conversions$5`)
/// dereferences the `null` that `ISO8601.parse` returned (image, task
/// 1318 `property_conversions`).
pub(crate) const DATE_NULL_CALENDAR: &str = "Cannot invoke \"java.util.Calendar.getTimeInMillis()\" \
     because the return value of \"org.apache.jackrabbit.oak.plugins.value.Conversions$5.toCalendar()\" is null";

/// The message of the in-memory states' single-value read of an array.
const NOT_AN_ARRAY_TYPE: &str = "Type must be an array type";

/// A Java exception a value operation throws: its class and
/// `getMessage()`, `None` where Java's message is `null`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JavaException {
    /// The fully qualified class name.
    pub(crate) java_class: &'static str,
    /// `getMessage()`; `None` for `null`.
    pub(crate) message: Option<JavaText>,
}

/// Why a value operation failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ValueError {
    /// The exception Oak throws.
    Java(JavaException),
    /// Reading a stored binary failed ([`BinaryContent`]); passed through.
    Read(QueryError),
}

impl ValueError {
    /// `java_class` with `message`.
    pub(crate) fn java(java_class: &'static str, message: impl Into<JavaText>) -> Self {
        Self::Java(JavaException {
            java_class,
            message: Some(message.into()),
        })
    }

    /// `java_class` with a `null` message.
    pub(crate) fn java_without_message(java_class: &'static str) -> Self {
        Self::Java(JavaException {
            java_class,
            message: None,
        })
    }

    /// Whether a `catch (IllegalArgumentException e)` catches it, as
    /// `AstElement.convertValueToType` and `ComparisonImpl.convertToType`
    /// do: the class itself and `NumberFormatException` (the only
    /// subclasses on these paths, QL §1.3).
    pub(crate) fn is_illegal_argument(&self) -> bool {
        matches!(self, Self::Java(exception)
            if exception.java_class == ILLEGAL_ARGUMENT || exception.java_class == NUMBER_FORMAT)
    }

    /// The exception as the query reports it.
    pub(crate) fn into_query_error(self) -> QueryError {
        match self {
            Self::Java(JavaException {
                java_class,
                message,
            }) => QueryError::java(java_class, message),
            Self::Read(error) => error,
        }
    }
}

impl From<NumberFormatError> for ValueError {
    fn from(error: NumberFormatError) -> Self {
        Self::Java(JavaException {
            java_class: NUMBER_FORMAT,
            message: error.message_units().map(JavaText::from_units),
        })
    }
}

impl fmt::Display for ValueError {
    /// `Throwable.toString()`, or the read failure.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Java(JavaException {
                java_class,
                message: Some(message),
            }) => write!(formatter, "{java_class}: {}", message.printed()),
            Self::Java(JavaException { java_class, .. }) => formatter.write_str(java_class),
            Self::Read(error) => write!(formatter, "{error}"),
        }
    }
}

/// Which family of Oak property states a value stands for (module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    /// An in-memory state: a literal, a bind value, a conversion's result,
    /// a `*` aggregate.
    Memory,
    /// A `SegmentPropertyState`: a property read from the store.
    Segment,
}

/// The content of stored binaries ([`BinaryReference::Stored`]), which the
/// value model cannot read by itself.
pub(crate) trait BinaryContent {
    /// The binary's bytes, as its `getNewStream()` reads them.
    fn bytes(&self, binary: &BinaryValue) -> Result<Vec<u8>, QueryError>;

    /// The binary read as a STRING. An in-memory binary decodes its
    /// stream as UTF-8 (`new String(bytes, UTF_8)`, the default); a
    /// segment one is read by `SegmentReader.readString` over its record,
    /// which the implementor reproduces (the same text for an inline
    /// binary; an external one is the implementor's to settle).
    fn text(&self, binary: &BinaryValue) -> Result<String, QueryError> {
        Ok(java_utf8(&self.bytes(binary)?))
    }

    /// The binary's length (`Blob.length()`): an inline binary's recorded
    /// length, else its content's (the default); a segment store's
    /// external binary answers from its blob store
    /// (`DataStoreBlobStore.getBlobLength`), which the implementor
    /// reproduces.
    fn length(&self, binary: &BinaryValue) -> Result<u64, QueryError> {
        match binary {
            BinaryValue::Inline { length, .. } => Ok(*length),
            BinaryValue::External { .. } => Ok(self.bytes(binary)?.len() as u64),
        }
    }
}

/// No store: for values that hold no stored binary (literals, bind
/// values, the parser's casts). Reading a stored binary through it is
/// froe's error, not Oak's.
pub(crate) struct NoStore;

/// [`NoStore`] as the argument the reads take.
pub(crate) const NO_STORE: &dyn BinaryContent = &NoStore;

impl BinaryContent for NoStore {
    fn bytes(&self, _binary: &BinaryValue) -> Result<Vec<u8>, QueryError> {
        Err(QueryError::refused(
            "R-query-store-unreadable",
            "a stored binary was read without its store",
        ))
    }
}

/// `NamePathMapper.getOakPath`: the Oak form of a JCR path or name, `None`
/// where it is not valid (QL §11.1).
pub(crate) trait OakPathMapper {
    /// `getOakPath(jcr_path)`.
    fn oak_path(&self, jcr_path: &str) -> Option<String>;
}

/// `new String(bytes, StandardCharsets.UTF_8)` as the image's JDK decodes
/// it (one U+FFFD per malformed unit, `crate::java_charset`).
pub(crate) fn java_utf8(bytes: &[u8]) -> String {
    match Charset::for_name("UTF-8") {
        Some(utf8) => String::from_utf16_lossy(&utf8.decode_complete(bytes)),
        None => unreachable!("the image's JDK has UTF-8"),
    }
}

/// `PropertyType.nameFromValue`: the JCR name, `undefined` for
/// `UNDEFINED` (`None`).
#[must_use]
pub(crate) fn type_name(property_type: Option<PropertyType>) -> &'static str {
    property_type.map_or("undefined", PropertyType::jcr_name)
}

/// How a value is read (`getValue(Type)`, `getValue(Type[])` or
/// `getValue(Type, index)`), which decides the in-memory DATE read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Read {
    /// `getValue(Type)` or `getValue(Type[])`.
    Whole,
    /// `getValue(Type, index)`.
    Indexed,
}

impl PropertyValue {
    /// `count()`: the number of values.
    #[must_use]
    pub(crate) fn count(&self) -> usize {
        self.values.len()
    }

    /// `getValue(Type)` for a single-valued `target`: the value converted.
    /// An array throws `IllegalStateException` (module docs).
    pub(crate) fn value_as(
        &self,
        target: PropertyType,
        origin: Origin,
        binaries: &dyn BinaryContent,
    ) -> Result<Value, ValueError> {
        if self.is_array {
            return Err(match origin {
                Origin::Memory => ValueError::java(ILLEGAL_STATE, NOT_AN_ARRAY_TYPE),
                Origin::Segment => ValueError::java_without_message(ILLEGAL_STATE),
            });
        }
        let value = self.values.first().ok_or_else(|| missing_value(0, 0))?;
        self.element_as(value, target, Read::Whole, origin, binaries)
    }

    /// `getValue(Type[])` for the array of `target`: every value
    /// converted (a single value is a one-element list).
    pub(crate) fn values_as(
        &self,
        target: PropertyType,
        origin: Origin,
        binaries: &dyn BinaryContent,
    ) -> Result<Vec<Value>, ValueError> {
        self.values
            .iter()
            .map(|value| self.element_as(value, target, Read::Whole, origin, binaries))
            .collect()
    }

    /// `getValue(Type, index)`: the value at `index`, converted. Oak's
    /// callers iterate below `count()`; an index past it is froe's error.
    pub(crate) fn value_at(
        &self,
        index: usize,
        target: PropertyType,
        origin: Origin,
        binaries: &dyn BinaryContent,
    ) -> Result<Value, ValueError> {
        let value = self
            .values
            .get(index)
            .ok_or_else(|| missing_value(index, self.values.len()))?;
        self.element_as(value, target, Read::Indexed, origin, binaries)
    }

    /// One value read as `target` by the converter of its type.
    fn element_as(
        &self,
        value: &Value,
        target: PropertyType,
        read: Read,
        origin: Origin,
        binaries: &dyn BinaryContent,
    ) -> Result<Value, ValueError> {
        // A stored DECIMAL kept as text is parsed by a DECIMAL read too
        // (`Conversions.convert(text, DECIMAL)`, `new BigDecimal`).
        if target == self.property_type && !matches!(value, Value::StoredDecimal(_)) {
            return Ok(value.clone());
        }
        Ok(match target {
            PropertyType::Date => {
                // `SegmentPropertyState` returns the record's text for a
                // DATE read; `MultiPropertyState.getValue(DATE, i)` returns
                // `toString()`; every other read formats `toCalendar()`.
                // A DATE value holds Rust text: a string with an unpaired
                // surrogate read raw as DATE keeps it as U+FFFD, which no
                // later read can tell apart (a DATE read parses it, and
                // neither parses).
                let raw = origin == Origin::Segment || (read == Read::Indexed && self.is_array);
                Value::Date(if raw {
                    text(value, binaries)?.lossy().to_owned()
                } else {
                    to_date(value, binaries)?
                })
            }
            PropertyType::Binary => Value::Binary(match value {
                Value::Binary(reference) => reference.clone(),
                other => BinaryReference::Bytes(string_bytes(&text(other, binaries)?)),
            }),
            PropertyType::Long => Value::Long(to_long(value, binaries)?),
            PropertyType::Double => Value::Double(to_double(value, binaries)?),
            PropertyType::Decimal => Value::Decimal(to_decimal(value, binaries)?),
            PropertyType::Boolean => Value::Boolean(to_boolean(value, binaries)?),
            PropertyType::String
            | PropertyType::Name
            | PropertyType::Path
            | PropertyType::Reference
            | PropertyType::WeakReference
            | PropertyType::Uri => Value::String(text(value, binaries)?),
        })
    }
}

/// An index past the values (froe's error; Oak's loops never ask).
fn missing_value(index: usize, length: usize) -> ValueError {
    ValueError::java(
        INDEX_OUT_OF_BOUNDS,
        format!("Index {index} out of bounds for length {length}"),
    )
}

/// `Converter.toString()`: `String.valueOf` of a LONG, `Double.toString`,
/// `BigDecimal.toString`, `Boolean.toString`, a binary's text, the
/// string itself otherwise; a stored DECIMAL's text unparsed
/// (`SegmentPropertyState` returns the record's text to a string read).
pub(crate) fn text(value: &Value, binaries: &dyn BinaryContent) -> Result<JavaText, ValueError> {
    Ok(match value {
        Value::String(text) => text.clone(),
        Value::Date(text) | Value::StoredDecimal(text) => JavaText::from(text),
        Value::Long(number) => number.to_string().into(),
        Value::Double(number) => double_to_string(*number).into(),
        Value::Decimal(number) => number.to_string().into(),
        Value::Boolean(flag) => flag.to_string().into(),
        Value::Binary(BinaryReference::Bytes(bytes) | BinaryReference::Created(bytes)) => {
            java_utf8(bytes).into()
        }
        Value::Binary(
            binary @ (BinaryReference::Stored(_) | BinaryReference::StoredExternal { .. }),
        ) => {
            let stored = binary.stored().expect("a stored binary");
            binaries.text(&stored).map_err(ValueError::Read)?.into()
        }
    })
}

/// `String.getBytes(UTF_8)`: each unpaired surrogate as `?`
/// ([`JavaText::printed`]), as a `StringBasedBlob` streams its string.
pub(crate) fn string_bytes(text: &JavaText) -> Vec<u8> {
    text.printed().into_owned().into_bytes()
}

/// A stored DECIMAL's text read as a number: `Conversions.convert(value,
/// DECIMAL)` parses it with `new BigDecimal` first, so a text that does
/// not parse throws its `NumberFormatException` here, at the read.
pub(crate) fn stored_decimal(text: &str) -> Result<JavaBigDecimal, ValueError> {
    Ok(JavaBigDecimal::parse(text)?)
}

/// The bytes of a value read as BINARY: a binary's content, the UTF-8 of
/// any other value's text (`StringBasedBlob`).
pub(crate) fn bytes(value: &Value, binaries: &dyn BinaryContent) -> Result<Vec<u8>, ValueError> {
    match value {
        Value::Binary(BinaryReference::Bytes(bytes) | BinaryReference::Created(bytes)) => {
            Ok(bytes.clone())
        }
        Value::Binary(
            binary @ (BinaryReference::Stored(_) | BinaryReference::StoredExternal { .. }),
        ) => {
            let stored = binary.stored().expect("a stored binary");
            binaries.bytes(&stored).map_err(ValueError::Read)
        }
        other => Ok(string_bytes(&text(other, binaries)?)),
    }
}

/// `Converter.toLong()`.
fn to_long(value: &Value, binaries: &dyn BinaryContent) -> Result<i64, ValueError> {
    match value {
        Value::Long(number) => Ok(*number),
        // `(long) value`: NaN is 0, the infinities saturate.
        Value::Double(number) => Ok(*number as i64),
        Value::Decimal(number) => Ok(number.long_value()),
        Value::StoredDecimal(text) => Ok(stored_decimal(text)?.long_value()),
        Value::Date(text) => date_millis(text),
        other => Ok(parse_long(&text(other, binaries)?.units(), 10)?),
    }
}

/// `Converter.toDouble()`.
#[expect(
    clippy::cast_precision_loss,
    reason = "Java's `(double) long` rounds to the nearest double, as `as f64` does"
)]
fn to_double(value: &Value, binaries: &dyn BinaryContent) -> Result<f64, ValueError> {
    match value {
        Value::Long(number) => Ok(*number as f64),
        Value::Double(number) => Ok(*number),
        Value::Decimal(number) => Ok(decimal::double_value(number)),
        Value::StoredDecimal(text) => Ok(decimal::double_value(&stored_decimal(text)?)),
        Value::Date(text) => Ok(date_millis(text)? as f64),
        other => Ok(parse_double_utf16(&text(other, binaries)?.units())?),
    }
}

/// `Converter.toDecimal()`.
fn to_decimal(value: &Value, binaries: &dyn BinaryContent) -> Result<JavaBigDecimal, ValueError> {
    match value {
        Value::Long(number) => Ok(decimal::from_long(*number)),
        Value::Double(number) => Ok(JavaBigDecimal::value_of_double(*number)?),
        Value::Decimal(number) => Ok(number.clone()),
        Value::StoredDecimal(text) => stored_decimal(text),
        Value::Date(text) => Ok(decimal::from_long(date_millis(text)?)),
        other => Ok(JavaBigDecimal::parse_utf16(
            &text(other, binaries)?.units(),
        )?),
    }
}

/// `Converter.toBoolean()`: `Boolean.parseBoolean(toString())` unless the
/// value is a BOOLEAN.
fn to_boolean(value: &Value, binaries: &dyn BinaryContent) -> Result<bool, ValueError> {
    match value {
        Value::Boolean(flag) => Ok(*flag),
        // `equalsIgnoreCase("true")`: no non-ASCII character case-maps to
        // one of these four letters.
        other => Ok(text(other, binaries)?
            .as_str()
            .is_some_and(|text| text.eq_ignore_ascii_case("true"))),
    }
}

/// `Converter.toDate()`: `ISO8601.format(toCalendar())`.
fn to_date(value: &Value, binaries: &dyn BinaryContent) -> Result<String, ValueError> {
    let (milliseconds, offset_minutes) = match value {
        Value::Long(number) => (*number, 0),
        Value::Double(number) => (*number as i64, 0),
        Value::Decimal(number) => (number.long_value(), 0),
        Value::StoredDecimal(text) => (stored_decimal(text)?.long_value(), 0),
        // The DATE converter's `toCalendar()` may be `null`; formatting it
        // throws. Unreachable: a DATE read of a DATE is not converted.
        Value::Date(text) => parse_with_offset(text)
            .ok_or_else(|| ValueError::java(ILLEGAL_ARGUMENT, "argument can not be null"))?,
        other => {
            let text = text(other, binaries)?;
            // A string with an unpaired surrogate is never a date.
            text.as_str().and_then(parse_with_offset).ok_or_else(|| {
                ValueError::java(ILLEGAL_ARGUMENT, concat("Not a date string: ", &text, ""))
            })?
        }
    };
    format_iso8601(milliseconds, offset_minutes).ok_or_else(|| {
        let local = milliseconds.saturating_add(i64::from(offset_minutes) * 60_000);
        ValueError::java(
            ILLEGAL_ARGUMENT,
            format!(
                "Calendar has more than four year digits, cannot be formatted as ISO8601: {}",
                calendar_year(local)
            ),
        )
    })
}

/// The DATE converter's `toLong()`: the instant `ISO8601.parse` reads, or
/// the helpful `NullPointerException` when it reads nothing.
fn date_millis(text: &str) -> Result<i64, ValueError> {
    parse_with_offset(text)
        .map(|(milliseconds, _)| milliseconds)
        .ok_or_else(|| ValueError::java(NULL_POINTER, DATE_NULL_CALENDAR))
}

/// `ISO8601.getYear` of a `GregorianCalendar` at `local` milliseconds of
/// its zone: the astronomical year, Julian before 1582-10-15 (probed in
/// the image, task 1319: `Long.MAX_VALUE` is 292278994, `Long.MIN_VALUE`
/// −292269054).
fn calendar_year(local: i64) -> i64 {
    /// Days from the epoch to 1582-10-15, the cutover.
    const CUTOVER_DAYS: i64 = -141_427;
    let days = local.div_euclid(86_400_000);
    if days >= CUTOVER_DAYS {
        // Gregorian: whole 400-year eras from 0000-03-01.
        let shifted = days + 719_468;
        let era = shifted.div_euclid(146_097);
        let day_of_era = shifted.rem_euclid(146_097);
        let year_of_era =
            (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let march_month = (5 * day_of_year + 2) / 153;
        year_of_era + era * 400 + i64::from(march_month >= 10)
    } else {
        // Julian: whole four-year cycles from 0000-03-01 (Julian).
        let shifted = days + 719_470;
        let cycle = shifted.div_euclid(1_461);
        let day_of_cycle = shifted.rem_euclid(1_461);
        let year_of_cycle = (day_of_cycle - day_of_cycle / 1_460) / 365;
        let day_of_year = day_of_cycle - 365 * year_of_cycle;
        let march_month = (5 * day_of_year + 2) / 153;
        year_of_cycle + cycle * 4 + i64::from(march_month >= 10)
    }
}

/// `ValueConverter.canConvert(sourceType, targetType)`, `None` being
/// `UNDEFINED`.
#[must_use]
pub(crate) fn can_convert(source: Option<PropertyType>, target: Option<PropertyType>) -> bool {
    use PropertyType::{
        Binary, Boolean, Date, Decimal, Double, Long, Name, Path, Reference, String, Uri,
        WeakReference,
    };
    let (Some(source), Some(target)) = (source, target) else {
        return true;
    };
    source == target
        || matches!(
            target,
            Binary | Boolean | Date | Double | Long | Decimal | String
        )
        || (matches!(target, Name | Path | Uri) && matches!(source, Name | Path | Uri))
        || (matches!(target, Reference | WeakReference)
            && matches!(source, Reference | WeakReference))
        || matches!(source, String | Binary)
}

/// `ValueConverter.convert(value, targetType, mapper)` (QL §11.2): the
/// value unchanged for its own type; a BINARY, BOOLEAN, DATE, DOUBLE,
/// LONG or DECIMAL read of it; otherwise its STRING read turned into the
/// target, `NAME`s through `mapper` (`None` is Oak's `null` mapper, which
/// the parser's `CAST` passes, QL §4.9). Anything else throws
/// `IllegalArgumentException("Unsupported conversion from property type
/// <source> to property type <target>")`. The result is in memory.
pub(crate) fn convert(
    value: &PropertyValue,
    target: Option<PropertyType>,
    mapper: Option<&dyn OakPathMapper>,
    origin: Origin,
    binaries: &dyn BinaryContent,
) -> Result<PropertyValue, ValueError> {
    use PropertyType::{
        Binary, Boolean, Date, Decimal, Double, Long, Name, Path, Reference, String, Uri,
        WeakReference,
    };
    let source = value.property_type;
    if target == Some(source) {
        return Ok(value.clone());
    }
    if let Some(target @ (Binary | Boolean | Date | Double | Long | Decimal)) = target {
        let converted = value.value_as(target, origin, binaries)?;
        return Ok(PropertyValue::single(target, converted));
    }
    // Every other target reads the STRING first, even an unsupported one.
    let Value::String(text) = value.value_as(String, origin, binaries)? else {
        unreachable!("a STRING read yields a string");
    };
    let single =
        |property_type, text| Ok(PropertyValue::single(property_type, Value::String(text)));
    match (target, source) {
        (Some(String), _) => single(String, text),
        (Some(Path), Binary | String | Name) => single(Path, text),
        (Some(Path), Uri) => {
            relative_uri(&text)?;
            single(Path, text)
        }
        (Some(Name), Binary | String | Path) => single(Name, oak_path(text, mapper)?),
        (Some(Name), Uri) => {
            relative_uri(&text)?;
            single(Name, oak_path(text, mapper)?)
        }
        (Some(Reference), Binary | String | WeakReference) => single(Reference, text),
        (Some(WeakReference), Binary | String | Reference) => single(WeakReference, text),
        (Some(Uri), Binary | String) => single(Uri, text),
        // JCR 2.0 §3.6.4.8–9: a name or path becomes a relative URI.
        (Some(Uri), Name | Path) => single(Uri, concat("./", &text, "")),
        _ => Err(ValueError::java(
            ILLEGAL_ARGUMENT,
            format!(
                "Unsupported conversion from property type {} to property type {}",
                source.jcr_name(),
                type_name(target)
            ),
        )),
    }
}

/// `SQL2Parser.parseCastAs`'s conversion of a literal: [`convert`] with
/// Oak's `null` mapper (QL §4.9 step 5).
pub(crate) fn cast(
    value: &PropertyValue,
    target: Option<PropertyType>,
) -> Result<PropertyValue, ValueError> {
    convert(value, target, None, Origin::Memory, &NoStore)
}

/// `URI.create(v)` must parse (an `IllegalArgumentException` with the
/// `URISyntaxException`'s message otherwise) and must not be absolute
/// (`"Failed to convert URI " + v + " to PATH"`, for NAME targets too).
fn relative_uri(text: &JavaText) -> Result<(), ValueError> {
    use crate::java::net::Uri;
    let uri = Uri::parse(&text.units()).map_err(|error| {
        let at = error
            .index
            .map(|index| format!(" at index {index}"))
            .unwrap_or_default();
        let mut message: Vec<u16> = format!("{}{at}: ", error.reason).encode_utf16().collect();
        message.extend_from_slice(&error.input);
        ValueError::java(ILLEGAL_ARGUMENT, JavaText::from_units(&message))
    })?;
    if uri.is_absolute() {
        return Err(ValueError::java(
            ILLEGAL_ARGUMENT,
            concat("Failed to convert URI ", text, " to PATH"),
        ));
    }
    Ok(())
}

/// `before + text + after`, as Java concatenates strings.
pub(crate) fn concat(before: &str, text: &JavaText, after: &str) -> JavaText {
    if let Some(text) = text.as_str() {
        return JavaText::from(format!("{before}{text}{after}"));
    }
    let mut units: Vec<u16> = before.encode_utf16().collect();
    units.extend_from_slice(&text.units());
    units.extend(after.encode_utf16());
    JavaText::from_units(&units)
}

/// `ValueConverter.getOakPath`: unchanged without a mapper, else the
/// mapped path or `IllegalArgumentException("Not a valid JCR path: " + v)`.
fn oak_path(text: JavaText, mapper: Option<&dyn OakPathMapper>) -> Result<JavaText, ValueError> {
    match mapper {
        None => Ok(text),
        Some(mapper) => text
            .map_opaque(|path| mapper.oak_path(path))
            .ok_or_else(|| {
                ValueError::java(
                    ILLEGAL_ARGUMENT,
                    concat("Not a valid JCR path: ", &text, ""),
                )
            }),
    }
}

// The pair-by-pair conversion tests are in `values.rs`.
#[cfg(test)]
mod tests {
    use super::*;

    fn render(outcome: Result<PropertyValue, ValueError>) -> String {
        match outcome {
            Ok(value) => format!("{:?}", value.values),
            Err(error) => format!("!{error}"),
        }
    }

    fn uri(text: &str) -> PropertyValue {
        PropertyValue::single(PropertyType::Uri, Value::String(text.into()))
    }

    /// A conversion's outcome as the probe records it.
    fn outcome<T>(
        read: Result<T, ValueError>,
        show: impl Fn(T) -> String,
    ) -> crate::clean_room::Outcome {
        use crate::clean_room::{Outcome, escape};
        match read {
            Ok(value) => Outcome::returned(&show(value)),
            Err(ValueError::Java(exception)) => Outcome::Threw {
                class: exception.java_class.to_owned(),
                message: exception.message.map_or_else(
                    || "\\N".to_owned(),
                    |message| escape::escape_utf16(&message.units()),
                ),
            },
            Err(ValueError::Read(error)) => panic!("read: {error}"),
        }
    }

    /// The number reads of a string holding an unpaired surrogate quote it
    /// exactly, as the image's `Double.parseDouble`, `Long.parseLong` and
    /// `new BigDecimal` do (`q13-utf8-lone-surrogates/number-parse.tsv`);
    /// a stored DECIMAL's text is parsed only by a number read.
    #[test]
    fn number_reads_of_lone_surrogate_text_match_the_image() {
        let file = crate::clean_room::load("q13-utf8-lone-surrogates/number-parse.tsv");
        let mut compared = 0;
        file.compare(|case| {
            compared += 1;
            let units = case.input_utf16().expect("input");
            let string = Value::String(JavaText::from_units(&units));
            match case.identifier.split('/').next().unwrap_or_default() {
                "parseDouble" => outcome(to_double(&string, NO_STORE), double_to_string),
                "parseLong" => outcome(to_long(&string, NO_STORE), |number| number.to_string()),
                "bigDecimal" => {
                    let text = String::from_utf16(&units);
                    let direct =
                        outcome(to_decimal(&string, NO_STORE), |number| number.to_string());
                    // The same text stored as a DECIMAL that is not
                    // canonical: read as text, it is the stored text;
                    // read as a number, it is parsed then.
                    if let Ok(text) = text {
                        let stored = Value::StoredDecimal(text.clone());
                        assert_eq!(
                            super::text(&stored, NO_STORE).expect("a string read"),
                            text.as_str()
                        );
                        assert_eq!(
                            outcome(to_decimal(&stored, NO_STORE), |number| number.to_string()),
                            direct,
                            "{}",
                            case.identifier
                        );
                    }
                    direct
                }
                other => panic!("an unknown channel {other}"),
            }
        })
        .assert_conforms();
        assert_eq!(compared, 36);
    }

    /// `ISO8601.format` refuses a year beyond four digits, naming the
    /// calendar's year; the years are the image's (task 1319 probe).
    #[test]
    fn dates_past_four_year_digits_are_refused() {
        for (milliseconds, year) in [
            (i64::MAX, 292_278_994),
            (i64::MIN, -292_269_054),
            (253_402_300_800_000, 10_000),
            (9_007_199_254_740_993, 287_396),
            (-9_007_199_254_740_993, -283_451),
        ] {
            assert_eq!(calendar_year(milliseconds), year, "{milliseconds}");
            let long = PropertyValue::single(PropertyType::Long, Value::Long(milliseconds));
            assert_eq!(
                render(cast(&long, Some(PropertyType::Date))),
                format!(
                    "!java.lang.IllegalArgumentException: Calendar has more than four year \
                     digits, cannot be formatted as ISO8601: {year}"
                )
            );
        }
        for (milliseconds, year) in [
            (253_402_300_799_999, 9_999),
            (-377_705_116_800_000, -9_999),
            (-377_705_116_800_001, -9_999),
            (-62_135_596_800_000, 1),
            (-62_135_596_800_001, 1),
            (-12_219_292_800_000, 1_582),
            (-12_219_292_800_001, 1_582),
            (0, 1_970),
            (-1, 1_969),
            (-315_537_897_600_000, -8_029),
            (-315_569_520_000_001, -8_030),
        ] {
            assert_eq!(calendar_year(milliseconds), year, "{milliseconds}");
        }
        let last = PropertyValue::single(PropertyType::Long, Value::Long(253_402_300_799_999));
        assert_eq!(
            cast(&last, Some(PropertyType::Date)).map(|value| value.values),
            Ok(vec![Value::Date("9999-12-31T23:59:59.999Z".into())])
        );
    }

    struct Mapper;

    impl OakPathMapper for Mapper {
        fn oak_path(&self, jcr_path: &str) -> Option<String> {
            if jcr_path.starts_with('{') {
                Some("mapped:name".to_owned())
            } else {
                (!jcr_path.contains(' ')).then(|| jcr_path.to_owned())
            }
        }
    }

    /// NAME targets go through the mapper; a URI must be relative.
    #[test]
    fn names_are_mapped_and_uris_must_be_relative() {
        let name = |text: &str| {
            let value = PropertyValue::single(PropertyType::String, Value::String(text.into()));
            render(convert(
                &value,
                Some(PropertyType::Name),
                Some(&Mapper),
                Origin::Memory,
                NO_STORE,
            ))
        };
        assert_eq!(name("{urn}name"), r#"[String("mapped:name")]"#);
        assert_eq!(
            name("a b"),
            "!java.lang.IllegalArgumentException: Not a valid JCR path: a b"
        );
        for target in [PropertyType::Name, PropertyType::Path] {
            assert_eq!(
                render(cast(&uri("http://x/y"), Some(target))),
                "!java.lang.IllegalArgumentException: Failed to convert URI http://x/y to PATH"
            );
        }
        let malformed = cast(&uri("a b"), Some(PropertyType::Path)).expect_err("not a URI");
        assert!(malformed.is_illegal_argument());
        assert_eq!(
            malformed.to_string(),
            "java.lang.IllegalArgumentException: Illegal character in path at index 1: a b"
        );
        // The path is the URI's text, `./` included.
        assert_eq!(
            render(cast(&uri("./a"), Some(PropertyType::Path))),
            r#"[String("./a")]"#
        );
    }

    struct Store;

    impl BinaryContent for Store {
        fn bytes(&self, _binary: &BinaryValue) -> Result<Vec<u8>, QueryError> {
            Ok(b"7\xff".to_vec())
        }
    }

    /// Stored binaries are read through the caller's store; the default
    /// text decodes UTF-8 as the JDK does.
    #[test]
    fn stored_binaries_read_through_the_store() {
        let stored = PropertyValue::single(
            PropertyType::Binary,
            Value::Binary(BinaryReference::Stored(BinaryValue::External {
                blob_identifier: "id".into(),
            })),
        );
        assert_eq!(
            stored.value_as(PropertyType::String, Origin::Segment, &Store),
            Ok(Value::String("7\u{fffd}".into()))
        );
        assert!(matches!(
            stored.value_as(PropertyType::String, Origin::Segment, NO_STORE),
            Err(ValueError::Read(_))
        ));
        assert_eq!(
            convert(
                &stored,
                Some(PropertyType::Binary),
                None,
                Origin::Segment,
                NO_STORE
            ),
            Ok(stored.clone())
        );
        assert_eq!(java_utf8(b"\xED\xA0\x80A"), "\u{FFFD}A");
        assert_eq!(
            stored.value_at(3, PropertyType::Long, Origin::Memory, &Store),
            Err(ValueError::java(
                INDEX_OUT_OF_BOUNDS,
                "Index 3 out of bounds for length 1"
            ))
        );
    }
}
