use super::{ConstraintError, DecimalValue, values_satisfy};
use crate::content::node::{PropertyState, PropertyValues};
use crate::content::property::{PropertyType, PropertyValue};
use crate::content::value::BinaryValue;
use crate::segment::identifier::SegmentIdentifier;
use crate::segment::record::RecordIdentifier;

fn property(property_type: PropertyType, values: Vec<PropertyValue>) -> PropertyState {
    PropertyState {
        name: "p".to_owned(),
        property_type,
        values: PropertyValues::Multiple(values),
    }
}

fn satisfies(property_type: PropertyType, value: PropertyValue, constraints: &[&str]) -> bool {
    let constraints: Vec<String> = constraints.iter().map(|text| (*text).to_owned()).collect();
    values_satisfy(&property(property_type, vec![value]), &constraints).unwrap()
}

#[test]
fn long_ranges_honour_inclusive_exclusive_and_open_bounds() {
    let long = |value| PropertyValue::Long(value);
    assert!(satisfies(PropertyType::Long, long(1), &["[1,5]"]));
    assert!(!satisfies(PropertyType::Long, long(1), &["(1,5]"]));
    assert!(satisfies(PropertyType::Long, long(5), &["(1,5]"]));
    assert!(!satisfies(PropertyType::Long, long(5), &["(1,5)"]));
    assert!(satisfies(PropertyType::Long, long(i64::MAX), &["[0,]"]));
    assert!(satisfies(PropertyType::Long, long(i64::MIN), &["(,0)"]));
    // No trimming: a bound with a space does not parse, so the constraint
    // matches nothing; nor does a string that is not a range.
    assert!(!satisfies(PropertyType::Long, long(3), &["[1, 5]"]));
    assert!(!satisfies(PropertyType::Long, long(3), &["1..5"]));
    // Any constraint accepting any value passes.
    assert!(satisfies(PropertyType::Long, long(9), &["[1,5]", "[8,10]"]));
}

#[test]
fn binary_ranges_test_the_length() {
    let inline = PropertyValue::Binary(BinaryValue::Inline {
        length: 10,
        record_identifier: RecordIdentifier::new(SegmentIdentifier::new(1, 2), 3),
    });
    assert!(satisfies(PropertyType::Binary, inline.clone(), &["[0,10]"]));
    assert!(!satisfies(PropertyType::Binary, inline, &["[0,10)"]));
    let external = PropertyValue::Binary(BinaryValue::External {
        blob_identifier: "abc#2048".to_owned(),
    });
    assert!(satisfies(PropertyType::Binary, external, &["[1024,]"]));
    let unknown = PropertyValue::Binary(BinaryValue::External {
        blob_identifier: "abc".to_owned(),
    });
    assert!(matches!(
        values_satisfy(
            &property(PropertyType::Binary, vec![unknown]),
            &["[0,]".to_owned()]
        ),
        // Read from the data store, which this check is not given.
        Err(ConstraintError::ExternalBlobStore(_))
    ));
}

#[test]
fn double_bounds_are_trimmed_by_parse_double_and_nan_passes_ranges() {
    let double = |value| PropertyValue::Double(value);
    assert!(satisfies(PropertyType::Double, double(1.5), &["[ 1.5 ,2]"]));
    assert!(!satisfies(PropertyType::Double, double(1.5), &["(1.5,2]"]));
    assert!(satisfies(
        PropertyType::Double,
        double(f64::NAN),
        &["[0,1]"]
    ));
    // Primitive `<` with `Double.equals`: -0.0 is not below 0.0, and not
    // equal to it either, so it passes an exclusive 0.0 bound…
    assert!(satisfies(PropertyType::Double, double(-0.0), &["(0.0,1]"]));
    // …but not an exclusive -0.0 one.
    assert!(!satisfies(PropertyType::Double, double(-0.0), &["(,-0.0)"]));
    assert!(satisfies(
        PropertyType::Double,
        double(16.0),
        &["[0x1p4,Infinity]"]
    ));
}

#[test]
fn decimal_bounds_compare_numerically_whatever_their_scale() {
    let decimal = |text: &str| PropertyValue::Decimal(text.to_owned());
    assert!(satisfies(
        PropertyType::Decimal,
        decimal("1.50"),
        &["[1.5,2]"]
    ));
    assert!(!satisfies(
        PropertyType::Decimal,
        decimal("1.50"),
        &["(1.5,2]"]
    ));
    assert!(satisfies(
        PropertyType::Decimal,
        decimal("1E+3"),
        &["(999.99,1000.00]"]
    ));
    assert!(!satisfies(PropertyType::Decimal, decimal("-1"), &["[0,]"]));
    assert!(!satisfies(PropertyType::Decimal, decimal("1"), &["[ 0,]"]));
    let parse = |text| DecimalValue::parse(text).unwrap();
    assert_eq!(
        parse("-0.001").compare(&parse("-0.01")),
        std::cmp::Ordering::Greater
    );
    assert_eq!(
        parse("0").compare(&parse("-0.0")),
        std::cmp::Ordering::Equal
    );
}

#[test]
fn date_ranges_need_both_bounds() {
    let date = |text: &str| PropertyValue::Date(text.to_owned());
    let range = "[2024-01-01T00:00:00.000Z,2024-12-31T23:59:59.999Z]";
    assert!(satisfies(
        PropertyType::Date,
        date("2024-06-01T02:00:00.000+02:00"),
        &[range]
    ));
    assert!(!satisfies(
        PropertyType::Date,
        date("2025-01-01T00:00:00.000Z"),
        &[range]
    ));
    // An empty DATE bound is invalid: the constraint never matches.
    assert!(!satisfies(
        PropertyType::Date,
        date("2024-06-01T00:00:00.000Z"),
        &["[2024-01-01T00:00:00.000Z,]"]
    ));
}

#[test]
fn boolean_name_path_and_reference_constraints() {
    assert!(satisfies(
        PropertyType::Boolean,
        PropertyValue::Boolean(true),
        &["true"]
    ));
    assert!(!satisfies(
        PropertyType::Boolean,
        PropertyValue::Boolean(true),
        &["TRUE"]
    ));
    assert!(!satisfies(
        PropertyType::Boolean,
        PropertyValue::Boolean(false),
        &["true"]
    ));
    let name = |text: &str| PropertyValue::Name(text.to_owned());
    assert!(satisfies(
        PropertyType::Name,
        name("nt:folder"),
        &["nt:folder"]
    ));
    assert!(!satisfies(
        PropertyType::Name,
        name("nt:file"),
        &["nt:folder"]
    ));
    let path = |text: &str| PropertyValue::Path(text.to_owned());
    assert!(satisfies(PropertyType::Path, path("/a/b"), &["/a/*"]));
    assert!(satisfies(PropertyType::Path, path("/a"), &["/a/*"]));
    assert!(!satisfies(PropertyType::Path, path("/ab"), &["/a/*"]));
    assert!(!satisfies(PropertyType::Path, path("/a"), &["/*"]));
    assert!(satisfies(PropertyType::Path, path("x"), &["*"]));
    assert!(satisfies(
        PropertyType::Reference,
        PropertyValue::Reference("anything".to_owned()),
        &["/nowhere"]
    ));
}

#[test]
fn no_values_or_no_constraints_pass() {
    let empty = property(PropertyType::Long, Vec::new());
    assert_eq!(values_satisfy(&empty, &["[1,2]".to_owned()]), Ok(true));
    let one = property(PropertyType::Long, vec![PropertyValue::Long(7)]);
    assert_eq!(values_satisfy(&one, &[]), Ok(true));
}

#[test]
fn string_constraints_match_the_whole_value_as_java_does() {
    let string = |text: &str| PropertyValue::String(text.to_owned());
    assert!(satisfies(PropertyType::String, string("abc"), &["[a-z]+"]));
    assert!(!satisfies(
        PropertyType::String,
        string("abc1"),
        &["[a-z]+"]
    ));
    assert!(satisfies(
        PropertyType::Uri,
        PropertyValue::Uri("https://x".to_owned()),
        &["https://.*"]
    ));
}

#[test]
fn an_invalid_pattern_fails_only_when_the_loop_reaches_it() {
    let value = property(
        PropertyType::String,
        vec![PropertyValue::String("a".to_owned())],
    );
    // An earlier constraint accepts: the invalid one is never tested.
    assert_eq!(
        values_satisfy(&value, &["a".to_owned(), "(".to_owned()]),
        Ok(true)
    );
    // Reached: Oak's NullPointerException fails the commit.
    assert!(matches!(
        values_satisfy(&value, &["b".to_owned(), "(".to_owned()]),
        Err(ConstraintError::Oak(_))
    ));
}

#[test]
fn an_external_binarys_length_comes_from_its_id_or_its_blob_store() {
    let external = |identifier: &str| {
        PropertyValue::Binary(BinaryValue::External {
            blob_identifier: identifier.to_owned(),
        })
    };
    // `#length` and in-memory `0x` ids carry the length.
    assert!(satisfies(
        PropertyType::Binary,
        external("0x010203"),
        &["[3,3]"]
    ));
    let digest = "b".repeat(64);
    assert!(!satisfies(
        PropertyType::Binary,
        external(&format!("{digest}#5")),
        &["[6,]"]
    ));
    // Any other id is read from the data store, which this check is not
    // given.
    let constraints = vec!["[0,]".to_owned()];
    assert!(matches!(
        values_satisfy(
            &property(PropertyType::Binary, vec![external(&digest)]),
            &constraints
        ),
        Err(ConstraintError::ExternalBlobStore(_))
    ));
}
