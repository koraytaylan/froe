//! Property values as the query engine handles them: Oak's
//! `PropertyValue` (`oak-store-spi` `plugins/memory/PropertyStateValue.java`
//! over a `PropertyState`) — a JCR type, one or more values and whether the
//! property is an array (QL §11).
//!
//! The types are data, frozen by `define-the-query-model` (task 1306).
//! `convert-and-compare-values` (task 1319) adds the behaviour in the child
//! modules:
//!
//! * `conversion` — reading a value as a type (`PropertyState.getValue`
//!   over `Conversions`) and `ValueConverter.convert`/`canConvert`
//!   (QL §11.2, §4.9), with the image JDK's exception texts (QL §16);
//! * `compare` — `compareTo`, `equals`, `hashCode` and `toString` of
//!   `PropertyStateValue`, `PropertyValues.match`/`notMatch` (QL §11.3,
//!   QE §7.2, §7.4), and `JavaHashed` for values and static operands;
//! * `decimal` — the `BigDecimal` operations beyond `crate::java_number`
//!   (`negate`, `valueOf(long)`, `doubleValue`, QL §4.9).
//!
//! What Oak's `PropertyStateValue` does (Apache Jackrabbit Oak 1.90.0,
//! read at the tag):
//!
//! * `hashCode()` = `getType().tag() ^ getInternalString().hashCode()`,
//!   where `getInternalString()` joins `getValue(Type.STRINGS)` with `,`
//!   (no space) — so an array and its single-valued twin hash alike, and a
//!   BINARY hashes through its STRING conversion;
//! * `equals(o)` = `compareTo(o) == 0`;
//! * `compareTo`: different type tags order by
//!   `Integer.signum(other.tag - this.tag)`; equal tags compare value by
//!   value (a list that runs out first orders **after** the other) as
//!   BOOLEAN, DECIMAL, DOUBLE, LONG, BINARY (byte streams), DATE (QL §11.3)
//!   or, for every other type, `String.compareTo`;
//! * `toString()` = `getInternalString()`.
//!
//! A value does not record whether Oak would hold it in memory or read it
//! from the segment store; the two read some conversions differently, so
//! the conversions take a `conversion::Origin`.

use crate::content::value::BinaryValue;

#[allow(
    dead_code,
    reason = "the value behaviour the engine, filter and AST tasks of plan 0013 call"
)]
pub(crate) mod compare;
#[allow(
    dead_code,
    reason = "the value behaviour the engine, filter and AST tasks of plan 0013 call"
)]
pub(crate) mod conversion;
#[allow(
    dead_code,
    reason = "the value behaviour the parsers of plan 0013 call"
)]
pub(crate) mod decimal;

/// The JCR property types, with their `javax.jcr.PropertyType` tags (1 to
/// 12, `getType().tag()`).
///
/// `PropertyType.UNDEFINED` (0) is not a type a value can have; where Oak
/// carries it — an untyped `PROPERTY(…)` operand, a restriction's
/// `propertyType`, an order entry — the model writes `None`.
pub use crate::content::property::PropertyType;

/// `java.math.BigDecimal`, the DECIMAL value (QL §4.9, §11.2): an unscaled
/// integer and a scale; `==` is Java's `equals` (scale-sensitive) and
/// numeric order is `compare_to`.
pub type JavaBigDecimal = crate::java_number::BigDecimal;

pub use crate::java_text::JavaText;

/// The content of a BINARY value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BinaryReference {
    /// A binary property of the store: inline in a segment or held by an
    /// external blob store under its identifier.
    Stored(BinaryValue),
    /// A binary property of the store held by an external blob store, read
    /// from a node with the value record that names it: Oak's
    /// `SegmentBlob.toString()` is that record's id, as for an inline one
    /// (probed, `tests/fixtures/query-review-1375-3/out/values.tsv`).
    StoredExternal {
        /// The value record holding the blob identifier.
        record_identifier: crate::segment::record::RecordIdentifier,
        /// The identifier under which the blob store knows the binary.
        blob_identifier: String,
    },
    /// A binary made from a string, as its UTF-8 bytes: a string literal
    /// or bind value cast or converted to BINARY, or a BINARY bind value
    /// the JCR caller made with `ValueFactory.createValue(text,
    /// PropertyType.BINARY)` (what `froe query --bind NAME=Binary:TEXT`
    /// binds). Oak holds it as a `StringBasedBlob`, whose `toString()` is
    /// the string itself (probed, `tests/fixtures/query-review-1375/`).
    Bytes(Vec<u8>),
    /// A BINARY bind value the JCR caller wrote to the session's segment
    /// store first (`ValueFactory.createBinary(InputStream)` or
    /// `createValue(InputStream)`), as its bytes: Oak holds it as a
    /// `SegmentBlob`, whose `toString()` is a fresh record id. froe never
    /// makes one itself; only a library caller binding such a value does.
    Created(Vec<u8>),
}

impl BinaryReference {
    /// The stored binary whose content the store reads: [`Self::Stored`]'s
    /// own, or a [`Self::StoredExternal`]'s blob; `None` for an in-memory
    /// binary.
    #[must_use]
    pub(crate) fn stored(&self) -> Option<BinaryValue> {
        match self {
            Self::Stored(stored) => Some(stored.clone()),
            Self::StoredExternal {
                blob_identifier, ..
            } => Some(BinaryValue::External {
                blob_identifier: blob_identifier.clone(),
            }),
            Self::Bytes(_) | Self::Created(_) => None,
        }
    }
}

/// One value of a [`PropertyValue`].
///
/// NAME, PATH, REFERENCE, WEAKREFERENCE and URI values are
/// [`Value::String`]s, read through their [`PropertyValue::property_type`];
/// the other variants match the JCR type of the same name.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// A STRING value, or a NAME, PATH, REFERENCE, WEAKREFERENCE or URI in
    /// its Oak string form: a Java string, which may hold an unpaired
    /// surrogate (an excerpt that splits a pair, an ISO 9075 escape).
    String(JavaText),
    /// A LONG.
    Long(i64),
    /// A DOUBLE.
    Double(f64),
    /// A DECIMAL.
    Decimal(JavaBigDecimal),
    /// A stored DECIMAL whose text is not the `BigDecimal.toString()` of a
    /// decimal (no store Oak wrote holds one). `SegmentPropertyState`
    /// returns the text unchanged to a string read and parses it with
    /// `new BigDecimal` only when a number is read
    /// (`Conversions.convert(value, DECIMAL)`), so a text that does not
    /// parse throws its `NumberFormatException` then, not when the row is
    /// read.
    StoredDecimal(String),
    /// A BOOLEAN.
    Boolean(bool),
    /// A DATE in its ISO-8601 string form, as Oak stores and compares it
    /// (QL §11.3).
    Date(String),
    /// A BINARY.
    Binary(BinaryReference),
}

/// A property value as the query engine handles it: a literal, a bind
/// value, a property of a row or an index column.
///
/// A single value (`is_array == false`) has exactly one entry in `values`;
/// an array has any number, all of `property_type`.
#[derive(Debug, Clone, PartialEq)]
pub struct PropertyValue {
    /// `getType()` without the array flag.
    pub property_type: PropertyType,
    /// The values, in the property's order.
    pub values: Vec<Value>,
    /// `isArray()`.
    pub is_array: bool,
}

impl PropertyValue {
    /// A single value of `property_type` (`PropertyValues.newString` and
    /// its siblings).
    #[must_use]
    pub fn single(property_type: PropertyType, value: Value) -> Self {
        Self {
            property_type,
            values: vec![value],
            is_array: false,
        }
    }

    /// An array of `property_type` (`PropertyValues.newString(List)` and
    /// its siblings, `PropertyStates.createProperty` over a list).
    #[must_use]
    pub fn array(property_type: PropertyType, values: Vec<Value>) -> Self {
        Self {
            property_type,
            values,
            is_array: true,
        }
    }
}

// The conversion tests live here, beside the types, so that
// `conversion.rs` keeps to its subject; its own tests cover its helpers.
#[cfg(test)]
mod tests {
    use super::conversion::{
        DATE_NULL_CALENDAR, ILLEGAL_STATE, NO_STORE, NULL_POINTER, NUMBER_FORMAT, Origin,
        ValueError, can_convert, cast, convert, text, type_name,
    };
    use super::*;
    use crate::query::QueryError;

    // The JCR tags Oak's `hashCode` and type order use.
    #[test]
    fn property_types_carry_the_jcr_tags() {
        assert_eq!(PropertyType::String as u8, 1);
        assert_eq!(PropertyType::Decimal as u8, 12);
        let value = PropertyValue::single(PropertyType::Name, Value::String("nt:base".into()));
        assert!(!value.is_array);
        assert_eq!(value.values.len(), 1);
        let empty = PropertyValue::array(PropertyType::Long, Vec::new());
        assert!(empty.is_array);
    }

    fn single(property_type: PropertyType, value: Value) -> PropertyValue {
        PropertyValue::single(property_type, value)
    }

    fn string(property_type: PropertyType, text: &str) -> PropertyValue {
        single(property_type, Value::String(text.into()))
    }

    fn decimal(text: &str) -> Value {
        Value::Decimal(JavaBigDecimal::parse(text).expect("a decimal"))
    }

    /// A conversion's outcome as `Type:text`, or `!class: message`.
    fn render(outcome: Result<PropertyValue, ValueError>) -> String {
        match outcome {
            Ok(value) => {
                let texts: Vec<String> = value
                    .values
                    .iter()
                    .map(|value| text(value, NO_STORE).expect("in memory").into_lossy())
                    .collect();
                format!("{}:{}", value.property_type.jcr_name(), texts.join(","))
            }
            Err(error) => format!("!{error}"),
        }
    }

    const TARGETS: [Option<PropertyType>; 13] = [
        Some(PropertyType::String),
        Some(PropertyType::Binary),
        Some(PropertyType::Long),
        Some(PropertyType::Double),
        Some(PropertyType::Date),
        Some(PropertyType::Boolean),
        Some(PropertyType::Name),
        Some(PropertyType::Path),
        Some(PropertyType::Reference),
        Some(PropertyType::WeakReference),
        Some(PropertyType::Uri),
        Some(PropertyType::Decimal),
        None,
    ];

    /// The outcomes of one source against [`TARGETS`] in order, `-` for
    /// Oak's "Unsupported conversion".
    fn expect(source: &str, outcomes: [&str; 13]) -> Vec<String> {
        TARGETS
            .iter()
            .zip(outcomes)
            .map(|(target, outcome)| match outcome {
                "-" => format!(
                    "!java.lang.IllegalArgumentException: Unsupported conversion from property \
                     type {source} to property type {}",
                    type_name(*target)
                ),
                other => other.to_owned(),
            })
            .collect()
    }

    /// Every source type against every target and UNDEFINED, as
    /// `ValueConverter.convert` with a `null` mapper converts in-memory
    /// values (QL §11.2): STRING, BINARY, LONG, DOUBLE, DATE, BOOLEAN,
    /// NAME, PATH, REFERENCE, WEAKREFERENCE, URI, DECIMAL, `undefined`.
    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one row of thirteen outcomes per source type"
    )]
    fn every_conversion_pair() {
        const NFE: &str = "!java.lang.NumberFormatException: For input string: ";
        const NAD: &str = "!java.lang.IllegalArgumentException: Not a date string: ";
        const BAD: &str = " is neither a decimal digit number, decimal point, nor \"e\" notation \
                           exponential mark.";
        let bad = |first: char| format!("!java.lang.NumberFormatException: Character {first}{BAD}");
        let (nad12, nadtrue) = (format!("{NAD}12"), format!("{NAD}true"));
        let date = "2020-01-01T01:00:00.000+01:00";
        let (date_string, date_binary, date_date) = (
            format!("String:{date}"),
            format!("Binary:{date}"),
            format!("Date:{date}"),
        );
        let epoch12 = "Date:1970-01-01T00:00:00.012Z";
        let texts = |text: &str| {
            (
                format!("{NFE}\"{text}\""),
                format!("{NAD}{text}"),
                [
                    format!("String:{text}"),
                    format!("Binary:{text}"),
                    format!("Name:{text}"),
                    format!("Path:{text}"),
                    format!("Reference:{text}"),
                    format!("WeakReference:{text}"),
                ],
            )
        };
        let (name_nfe, name_nad, [n_s, n_b, n_n, n_p, ..]) = texts("jcr:content");
        let (path_nfe, path_nad, [p_s, p_b, p_n, p_p, ..]) = texts("/a/b");
        let (ref_nfe, ref_nad, [r_s, r_b, _, _, r_r, r_w]) = texts("r1");
        let (uri_nfe, uri_nad, [u_s, u_b, u_n, u_p, ..]) = texts("a/b");
        let (bad_j, bad_slash, bad_r, bad_a, bad_t) =
            (bad('j'), bad('/'), bad('r'), bad('a'), bad('t'));
        let true_nfe = format!("{NFE}\"true\"");
        let twelve = [
            "String:12",
            "Binary:12",
            "Long:12",
            "Double:12.0",
            &nad12,
            "Boolean:false",
            "Name:12",
            "Path:12",
            "Reference:12",
            "WeakReference:12",
            "URI:12",
            "Decimal:12",
            "-",
        ];
        let cases: Vec<(PropertyValue, Vec<String>)> = vec![
            (string(PropertyType::String, "12"), expect("String", twelve)),
            (
                single(
                    PropertyType::Binary,
                    Value::Binary(BinaryReference::Bytes(b"12".to_vec())),
                ),
                expect("Binary", twelve),
            ),
            (
                single(PropertyType::Long, Value::Long(12)),
                expect(
                    "Long",
                    [
                        "String:12",
                        "Binary:12",
                        "Long:12",
                        "Double:12.0",
                        epoch12,
                        "Boolean:false",
                        "-",
                        "-",
                        "-",
                        "-",
                        "-",
                        "Decimal:12",
                        "-",
                    ],
                ),
            ),
            (
                single(PropertyType::Double, Value::Double(12.5)),
                expect(
                    "Double",
                    [
                        "String:12.5",
                        "Binary:12.5",
                        "Long:12",
                        "Double:12.5",
                        epoch12,
                        "Boolean:false",
                        "-",
                        "-",
                        "-",
                        "-",
                        "-",
                        "Decimal:12.5",
                        "-",
                    ],
                ),
            ),
            (
                single(PropertyType::Date, Value::Date(date.into())),
                expect(
                    "Date",
                    [
                        &date_string,
                        &date_binary,
                        "Long:1577836800000",
                        "Double:1.5778368E12",
                        &date_date,
                        "Boolean:false",
                        "-",
                        "-",
                        "-",
                        "-",
                        "-",
                        "Decimal:1577836800000",
                        "-",
                    ],
                ),
            ),
            (
                single(PropertyType::Boolean, Value::Boolean(true)),
                expect(
                    "Boolean",
                    [
                        "String:true",
                        "Binary:true",
                        &true_nfe,
                        &true_nfe,
                        &nadtrue,
                        "Boolean:true",
                        "-",
                        "-",
                        "-",
                        "-",
                        "-",
                        &bad_t,
                        "-",
                    ],
                ),
            ),
            (
                string(PropertyType::Name, "jcr:content"),
                expect(
                    "Name",
                    [
                        &n_s,
                        &n_b,
                        &name_nfe,
                        &name_nfe,
                        &name_nad,
                        "Boolean:false",
                        &n_n,
                        &n_p,
                        "-",
                        "-",
                        "URI:./jcr:content",
                        &bad_j,
                        "-",
                    ],
                ),
            ),
            (
                string(PropertyType::Path, "/a/b"),
                expect(
                    "Path",
                    [
                        &p_s,
                        &p_b,
                        &path_nfe,
                        &path_nfe,
                        &path_nad,
                        "Boolean:false",
                        &p_n,
                        &p_p,
                        "-",
                        "-",
                        "URI:.//a/b",
                        &bad_slash,
                        "-",
                    ],
                ),
            ),
            (
                string(PropertyType::Reference, "r1"),
                expect(
                    "Reference",
                    [
                        &r_s,
                        &r_b,
                        &ref_nfe,
                        &ref_nfe,
                        &ref_nad,
                        "Boolean:false",
                        "-",
                        "-",
                        &r_r,
                        &r_w,
                        "-",
                        &bad_r,
                        "-",
                    ],
                ),
            ),
            (
                string(PropertyType::WeakReference, "r1"),
                expect(
                    "WeakReference",
                    [
                        &r_s,
                        &r_b,
                        &ref_nfe,
                        &ref_nfe,
                        &ref_nad,
                        "Boolean:false",
                        "-",
                        "-",
                        &r_r,
                        &r_w,
                        "-",
                        &bad_r,
                        "-",
                    ],
                ),
            ),
            (
                string(PropertyType::Uri, "a/b"),
                expect(
                    "URI",
                    [
                        &u_s,
                        &u_b,
                        &uri_nfe,
                        &uri_nfe,
                        &uri_nad,
                        "Boolean:false",
                        &u_n,
                        &u_p,
                        "-",
                        "-",
                        "URI:a/b",
                        &bad_a,
                        "-",
                    ],
                ),
            ),
            (
                single(PropertyType::Decimal, decimal("12.70")),
                expect(
                    "Decimal",
                    [
                        "String:12.70",
                        "Binary:12.70",
                        "Long:12",
                        "Double:12.7",
                        epoch12,
                        "Boolean:false",
                        "-",
                        "-",
                        "-",
                        "-",
                        "-",
                        "Decimal:12.70",
                        "-",
                    ],
                ),
            ),
        ];
        assert_eq!(cases.len(), 12, "every source type");
        for (value, expected) in cases {
            for (target, expected) in TARGETS.iter().zip(expected) {
                let outcome = convert(&value, *target, None, Origin::Memory, NO_STORE);
                assert_eq!(
                    render(outcome),
                    expected,
                    "{} to {}",
                    value.property_type.jcr_name(),
                    type_name(*target)
                );
            }
        }
    }

    /// `canConvert`, which the outcomes above follow wherever a value
    /// converts.
    #[test]
    fn can_convert_follows_oak() {
        use PropertyType::{Boolean, Date, Long, Name, Path, Reference, Uri, WeakReference};
        assert!(can_convert(None, Some(Long)) && can_convert(Some(Long), None));
        assert!(can_convert(Some(Boolean), Some(Date)));
        assert!(can_convert(Some(PropertyType::String), Some(Reference)));
        assert!(can_convert(Some(Name), Some(Uri)) && can_convert(Some(Uri), Some(Path)));
        assert!(can_convert(Some(WeakReference), Some(Reference)));
        assert!(!can_convert(Some(Long), Some(Name)));
        assert!(!can_convert(Some(Reference), Some(Uri)));
        assert!(!can_convert(Some(Date), Some(WeakReference)));
    }

    /// QL §4.9, §14 #11 and §16: `CAST` of a string literal, with the
    /// image's texts.
    #[test]
    fn casts_throw_the_image_texts() {
        let literal = string(PropertyType::String, "x");
        let failure = |target| cast(&literal, target).expect_err("x does not convert");
        let long = failure(Some(PropertyType::Long));
        assert!(long.is_illegal_argument());
        assert_eq!(
            long.into_query_error(),
            QueryError::new(NUMBER_FORMAT, "For input string: \"x\"")
        );
        assert_eq!(
            failure(Some(PropertyType::Double)).to_string(),
            "java.lang.NumberFormatException: For input string: \"x\""
        );
        assert_eq!(
            failure(Some(PropertyType::Decimal)).to_string(),
            "java.lang.NumberFormatException: Character x is neither a decimal digit number, \
             decimal point, nor \"e\" notation exponential mark."
        );
        assert_eq!(
            failure(Some(PropertyType::Date)).to_string(),
            "java.lang.IllegalArgumentException: Not a date string: x"
        );
        assert_eq!(
            failure(None).to_string(),
            "java.lang.IllegalArgumentException: Unsupported conversion from property type \
             String to property type undefined"
        );
        let date = cast(
            &string(PropertyType::String, "2019-01-01T00:00:00.000Z"),
            Some(PropertyType::Date),
        );
        assert_eq!(render(date), "Date:2019-01-01T00:00:00.000Z");
        // `Double.parseDouble("")`, and `new BigDecimal("")` with its null
        // message.
        let empty = string(PropertyType::String, "");
        assert_eq!(
            render(cast(&empty, Some(PropertyType::Double))),
            "!java.lang.NumberFormatException: empty String"
        );
        let null_message = cast(&empty, Some(PropertyType::Decimal)).expect_err("empty");
        assert_eq!(
            null_message,
            ValueError::java_without_message(NUMBER_FORMAT)
        );
        assert_eq!(null_message.into_query_error().message, "");
    }

    /// QI §7 (§2.3.3), observed in the image by task 1318
    /// (`property_conversions`): `getValue(Type.LONG)` of stored
    /// properties.
    #[test]
    fn stored_values_read_as_long_as_in_the_image() {
        let long = |value: &PropertyValue| {
            value
                .value_as(PropertyType::Long, Origin::Segment, NO_STORE)
                .map_err(|error| error.to_string())
        };
        let nfe = |text: &str| {
            Err(format!(
                "java.lang.NumberFormatException: For input string: \"{text}\""
            ))
        };
        assert_eq!(
            long(&single(PropertyType::Boolean, Value::Boolean(true))),
            nfe("true")
        );
        assert_eq!(
            long(&single(PropertyType::Date, Value::Date("x".into()))),
            Err(format!(
                "java.lang.NullPointerException: {DATE_NULL_CALENDAR}"
            ))
        );
        assert_eq!(
            long(&single(PropertyType::Decimal, decimal("12.7"))),
            Ok(Value::Long(12))
        );
        assert_eq!(
            long(&single(PropertyType::Double, Value::Double(f64::NAN))),
            Ok(Value::Long(0))
        );
        assert_eq!(long(&string(PropertyType::String, "")), nfe(""));
        for values in [Vec::new(), vec![Value::Long(1), Value::Long(2)]] {
            let multi = PropertyValue::array(PropertyType::Long, values);
            assert_eq!(
                multi.value_as(PropertyType::Long, Origin::Segment, NO_STORE),
                Err(ValueError::java_without_message(ILLEGAL_STATE))
            );
        }
        assert_eq!(long(&string(PropertyType::Name, "a:b")), nfe("a:b"));
        assert_eq!(long(&string(PropertyType::String, "x")), nfe("x"));
        // DOUBLE and DECIMAL reads of a bad DATE go through `toLong()`.
        let bad = single(PropertyType::Date, Value::Date("x".into()));
        for target in [PropertyType::Double, PropertyType::Decimal] {
            assert_eq!(
                bad.value_as(target, Origin::Memory, NO_STORE),
                Err(ValueError::java(NULL_POINTER, DATE_NULL_CALENDAR))
            );
        }
        let saturated = single(PropertyType::Double, Value::Double(1e300));
        assert_eq!(long(&saturated), Ok(Value::Long(i64::MAX)));
    }

    /// The reads where an in-memory state and a `SegmentPropertyState`
    /// differ.
    #[test]
    fn memory_and_segment_reads_differ_where_oak_does() {
        let date = |text: &str| Ok(Value::Date(text.to_owned()));
        let twelve = single(PropertyType::Long, Value::Long(12));
        assert_eq!(
            twelve.value_as(PropertyType::Date, Origin::Memory, NO_STORE),
            date("1970-01-01T00:00:00.012Z")
        );
        assert_eq!(
            twelve.value_as(PropertyType::Date, Origin::Segment, NO_STORE),
            date("12")
        );
        let text = string(PropertyType::String, "x");
        assert_eq!(
            text.value_as(PropertyType::Date, Origin::Segment, NO_STORE),
            date("x")
        );
        let multi = PropertyValue::array(PropertyType::Long, vec![Value::Long(12), Value::Long(1)]);
        assert_eq!(
            multi.value_as(PropertyType::String, Origin::Memory, NO_STORE),
            Err(ValueError::java(
                ILLEGAL_STATE,
                "Type must be an array type"
            ))
        );
        // `ComparisonImpl.convertToType` of a stored array: not an
        // `IllegalArgumentException`, so it propagates.
        let error = convert(
            &multi,
            Some(PropertyType::String),
            None,
            Origin::Segment,
            NO_STORE,
        )
        .expect_err("an array has no single STRING");
        assert!(!error.is_illegal_argument());
        // `MultiPropertyState`: the whole read formats, the indexed read
        // does not.
        assert_eq!(
            multi.values_as(PropertyType::Date, Origin::Memory, NO_STORE),
            Ok(vec![
                Value::Date("1970-01-01T00:00:00.012Z".into()),
                Value::Date("1970-01-01T00:00:00.001Z".into())
            ])
        );
        assert_eq!(
            multi.value_at(0, PropertyType::Date, Origin::Memory, NO_STORE),
            date("12")
        );
        assert_eq!(
            twelve.value_at(0, PropertyType::Date, Origin::Memory, NO_STORE),
            date("1970-01-01T00:00:00.012Z")
        );
        assert_eq!(
            multi.value_at(1, PropertyType::Double, Origin::Segment, NO_STORE),
            Ok(Value::Double(1.0))
        );
        // The same type is never converted, so an array reads as itself.
        assert_eq!(
            convert(
                &multi,
                Some(PropertyType::Long),
                None,
                Origin::Segment,
                NO_STORE
            ),
            Ok(multi.clone())
        );
    }
}
