//! `PropertyStateValue.compareTo`, `equals`, `hashCode` and `toString`
//! (QL §11.3, QE §7.2, §7.4), `PropertyValues.match`/`notMatch`, and the
//! Java hash-collection view of values and static operands
//! ([`JavaHashed`]), from `oak-store-spi` `plugins/memory/
//! PropertyStateValue.java` and `PropertyValues.java` and `oak-core`
//! `query/ast/LiteralImpl.java`/`BindVariableValueImpl.java` (Apache
//! Jackrabbit Oak 1.90.0, read at the tag).
//!
//! A value compares through its own type's read (`getValue(Type.LONGS)`
//! and so on), which in-memory and segment states answer alike, so these
//! take no [`super::conversion::Origin`]. Only a stored binary needs
//! [`BinaryContent`].

use std::cmp::Ordering;

use super::conversion::{BinaryContent, NoStore, ValueError, bytes, cast, stored_decimal, text};
use super::{JavaText, PropertyType, PropertyValue, Value};
use crate::hashing::utf16_string_hash;
use crate::java_hash::JavaHashed;
use crate::query::model::ast::StaticOperand;

/// `java.lang.StringIndexOutOfBoundsException`.
const STRING_INDEX_OUT_OF_BOUNDS: &str = "java.lang.StringIndexOutOfBoundsException";

/// `p1.compareTo(p2)`: a different type orders by
/// `Integer.signum(p2.tag - p1.tag)` (the higher tag first); one type
/// compares value by value, the first difference deciding and a list that
/// runs out first ordering **after** the other (QE §7.2).
pub(crate) fn compare(
    first: &PropertyValue,
    second: &PropertyValue,
    binaries: &dyn BinaryContent,
) -> Result<Ordering, ValueError> {
    let (tag, other_tag) = (first.property_type as u8, second.property_type as u8);
    if tag != other_tag {
        return Ok(other_tag.cmp(&tag));
    }
    if first.property_type == PropertyType::Date {
        return compare_as_date(&first.values, &second.values, binaries);
    }
    let mut left = first.values.iter();
    let mut right = second.values.iter();
    loop {
        let order = match (left.next(), right.next()) {
            (None, None) => return Ok(Ordering::Equal),
            (None, Some(_)) => return Ok(Ordering::Greater),
            (Some(_), None) => return Ok(Ordering::Less),
            (Some(a), Some(b)) => compare_values(first.property_type, a, b, binaries)?,
        };
        if order != Ordering::Equal {
            return Ok(order);
        }
    }
}

/// One pair of values of `property_type`.
fn compare_values(
    property_type: PropertyType,
    first: &Value,
    second: &Value,
    binaries: &dyn BinaryContent,
) -> Result<Ordering, ValueError> {
    Ok(match (first, second) {
        (Value::Boolean(a), Value::Boolean(b)) => a.cmp(b),
        (Value::Decimal(a), Value::Decimal(b)) => a.compare_to(b),
        // `getValue(DECIMALS)` parses a stored DECIMAL's text, throwing
        // for one that does not parse.
        (Value::StoredDecimal(a), Value::Decimal(b)) => stored_decimal(a)?.compare_to(b),
        (Value::Decimal(a), Value::StoredDecimal(b)) => a.compare_to(&stored_decimal(b)?),
        (Value::StoredDecimal(a), Value::StoredDecimal(b)) => {
            let a = stored_decimal(a)?;
            a.compare_to(&stored_decimal(b)?)
        }
        (Value::Double(a), Value::Double(b)) => java_double_compare(*a, *b),
        (Value::Long(a), Value::Long(b)) => a.cmp(b),
        // `compareBinaries`: unsigned bytes, a stream that ends first
        // ordering first.
        _ if property_type == PropertyType::Binary => {
            bytes(first, binaries)?.cmp(&bytes(second, binaries)?)
        }
        _ => text(first, binaries)?.cmp(&text(second, binaries)?),
    })
}

/// `Double.compare`: `-0.0 < 0.0`, every NaN equal and above everything.
fn java_double_compare(first: f64, second: f64) -> Ordering {
    match first.partial_cmp(&second) {
        Some(Ordering::Equal) | None => {
            let canonical = |value: f64| {
                if value.is_nan() {
                    0x7ff8_0000_0000_0000_i64
                } else {
                    value.to_bits() as i64
                }
            };
            canonical(first).cmp(&canonical(second))
        }
        Some(order) => order,
    }
}

/// `compareAsDate`: for each pair, when neither text starts with `+` or
/// `-` and their zones (`substring(23)`) are equal, the texts' order is
/// **returned at once** (equal or not, the later values unread);
/// otherwise the instants `ISO8601.parse` reads, or the texts when either
/// does not parse, the first difference deciding. A text too short for
/// `charAt(0)` or `substring(23)` throws as the image's JDK does.
fn compare_as_date(
    first: &[Value],
    second: &[Value],
    binaries: &dyn BinaryContent,
) -> Result<Ordering, ValueError> {
    let mut left = first.iter();
    let mut right = second.iter();
    loop {
        let (a, b) = match (left.next(), right.next()) {
            (None, None) => return Ok(Ordering::Equal),
            (None, Some(_)) => return Ok(Ordering::Greater),
            (Some(_), None) => return Ok(Ordering::Less),
            (Some(a), Some(b)) => (text(a, binaries)?, text(b, binaries)?),
        };
        let (units_a, units_b) = (a.units(), b.units());
        let signed = |units: &[u16]| {
            units
                .first()
                .map(|&unit| unit == u16::from(b'+') || unit == u16::from(b'-'))
                .ok_or_else(|| {
                    ValueError::java(
                        STRING_INDEX_OUT_OF_BOUNDS,
                        "Index 0 out of bounds for length 0",
                    )
                })
        };
        let (signed_a, signed_b) = (signed(&units_a)?, signed(&units_b)?);
        if !signed_a && !signed_b && zone(&units_a)? == zone(&units_b)? {
            return Ok(a.cmp(&b));
        }
        // A text with an unpaired surrogate never parses as a date.
        let parse = |text: &JavaText| {
            text.as_str()
                .and_then(crate::java::parse_epoch_milliseconds)
        };
        let order = match (parse(&a), parse(&b)) {
            (Some(x), Some(y)) => x.cmp(&y),
            _ => a.cmp(&b),
        };
        if order != Ordering::Equal {
            return Ok(order);
        }
    }
}

/// `text.substring(23)`, the zone after `yyyy-MM-ddTHH:mm:ss.SSS`.
fn zone(units: &[u16]) -> Result<&[u16], ValueError> {
    units.get(23..).ok_or_else(|| {
        ValueError::java(
            STRING_INDEX_OUT_OF_BOUNDS,
            format!(
                "Range [23, {length}) out of bounds for length {length}",
                length = units.len()
            ),
        )
    })
}

/// `equals`: `compareTo == 0` (so `1.0` and `1.00` DECIMAL are equal, and
/// LONG `1` and STRING `'1'` are not).
pub(crate) fn equal(
    first: &PropertyValue,
    second: &PropertyValue,
    binaries: &dyn BinaryContent,
) -> Result<bool, ValueError> {
    Ok(compare(first, second, binaries)? == Ordering::Equal)
}

/// `toString()` (`getInternalString()`): the STRING reads of the values
/// joined by `,` with no space.
pub(crate) fn internal_string(
    value: &PropertyValue,
    binaries: &dyn BinaryContent,
) -> Result<JavaText, ValueError> {
    let mut units: Vec<u16> = Vec::new();
    for (position, value) in value.values.iter().enumerate() {
        if position > 0 {
            units.push(u16::from(b','));
        }
        units.extend_from_slice(&text(value, binaries)?.units());
    }
    Ok(JavaText::from_units(&units))
}

/// `hashCode()`: `tag ^ getInternalString().hashCode()`. Values equal by
/// [`equal`] whose strings differ (dates in different zones, decimals of
/// different scales) hash apart, as in Oak (QE §7.4).
pub(crate) fn hash_code(
    value: &PropertyValue,
    binaries: &dyn BinaryContent,
) -> Result<i32, ValueError> {
    Ok(i32::from(value.property_type as u8) ^ internal_string(value, binaries)?.hash_code())
}

/// `PropertyValues.match(p1, p2)`: false for different types; an array
/// against a single value matches when the array **contains** it (by
/// STRING text, or by content for BINARY); otherwise `compareTo == 0`.
pub(crate) fn matches(
    first: &PropertyValue,
    second: &PropertyValue,
    binaries: &dyn BinaryContent,
) -> Result<bool, ValueError> {
    if first.property_type != second.property_type {
        return Ok(false);
    }
    match (first.is_array, second.is_array) {
        (true, false) => contains(first, second, binaries),
        (false, true) => contains(second, first, binaries),
        _ => equal(first, second, binaries),
    }
}

/// `PropertyValues.notMatch(p1, p2)`: true for different types; an array
/// of more than one value never equals a single value; an array of at
/// most one value against a single value when it does not contain it;
/// otherwise `compareTo != 0`.
pub(crate) fn not_matches(
    first: &PropertyValue,
    second: &PropertyValue,
    binaries: &dyn BinaryContent,
) -> Result<bool, ValueError> {
    if first.property_type != second.property_type {
        return Ok(true);
    }
    let (array, single) = match (first.is_array, second.is_array) {
        (true, false) => (first, second),
        (false, true) => (second, first),
        _ => return Ok(!equal(first, second, binaries)?),
    };
    if array.count() > 1 {
        return Ok(true);
    }
    Ok(!contains(array, single, binaries)?)
}

/// `IterableUtils.contains(array.getValue(STRINGS), single.getValue(STRING))`,
/// or over the blobs (`Blob.equals`: equal content) for BINARY.
fn contains(
    array: &PropertyValue,
    single: &PropertyValue,
    binaries: &dyn BinaryContent,
) -> Result<bool, ValueError> {
    let Some(wanted) = single.values.first() else {
        return Ok(false);
    };
    if array.property_type == PropertyType::Binary {
        let wanted = bytes(wanted, binaries)?;
        for value in &array.values {
            if bytes(value, binaries)? == wanted {
                return Ok(true);
            }
        }
    } else {
        let wanted = text(wanted, binaries)?;
        for value in &array.values {
            if text(value, binaries)? == wanted {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// A value as a key of a Java hash collection: Oak's `PropertyStateValue`.
///
/// Keys are literals and bind values, which hold no stored binary and
/// whose comparisons never throw (their DATEs are `ISO8601.format`
/// output). Should one fail all the same — froe's error, not an Oak
/// outcome — the hash covers the type alone and the keys are unequal.
///
/// `compareTo` is offered for tree slots, though the image's `HashMap`
/// never calls it for `PropertyStateValue`, which is `Comparable` only
/// through its interface: the probe
/// `tests/fixtures/clean-room/q13-tree-bin-equals/` (case
/// `tree-bin/interface`, `compare-to=false`, `sequences=many`) shows the
/// image orders keys of equal hash by the JVM's identity hashes, which
/// change from run to run (`java_hash/tree_bin_equals_tests.rs`, point 4).
///
/// froe's `java_compare_to` order in a tree slot is still one valid Oak
/// outcome where it is a strict total order over the slot's keys (no two
/// keys order `Equal`, which the slot records as `tied`): identity hashes
/// are arbitrary, so some run assigns them in exactly that order, and the
/// tree, and so the slot's iteration order, is then the one froe builds.
/// Where two keys tie, the slot is flagged as not the image's order (spec
/// §4.6 of `docs/clean-room/spec-java-hash-collections.md`).
impl JavaHashed for PropertyValue {
    fn java_hash_code(&self) -> i32 {
        hash_code(self, &NoStore).unwrap_or(i32::from(self.property_type as u8))
    }

    fn java_equals(&self, other: &Self) -> bool {
        matches!(equal(self, other, &NoStore), Ok(true))
    }

    fn java_compare_to(&self, other: &Self) -> Option<Ordering> {
        Some(compare(self, other, &NoStore).unwrap_or(Ordering::Equal))
    }
}

/// A static operand as a key of a Java hash collection (`InImpl`'s
/// `HashSet`, QL §10.2): `LiteralImpl` hashes and equals by its value,
/// `BindVariableValueImpl` by its name (`String.hashCode`), and the two
/// are never equal. A pending [`StaticOperand::Cast`] stands for the
/// literal its conversion gives (Oak's parser converts at once); one that
/// cannot convert never reaches a set in Oak, and hashes as its operand.
///
/// `StaticOperandImpl` is not `Comparable`: ties in a tree slot follow
/// the identity-hash decision (plan 0013 STATUS), with `java_hash`'s one
/// order.
impl JavaHashed for StaticOperand {
    fn java_hash_code(&self) -> i32 {
        match self {
            Self::Literal(value) => value.java_hash_code(),
            Self::BindVariable(name) => utf16_string_hash(name),
            Self::Cast { value, target } => match cast(value, *target) {
                Ok(converted) => converted.java_hash_code(),
                Err(_) => value.java_hash_code(),
            },
        }
    }

    fn java_equals(&self, other: &Self) -> bool {
        match (literal(self), literal(other)) {
            (Some(a), Some(b)) => a.java_equals(&b),
            (None, None) => matches!(
                (self, other),
                (Self::BindVariable(a), Self::BindVariable(b)) if a == b
            ),
            _ => false,
        }
    }
}

/// The literal value a static operand stands for; `None` for a bind
/// variable.
fn literal(operand: &StaticOperand) -> Option<PropertyValue> {
    match operand {
        StaticOperand::Literal(value) => Some(value.clone()),
        StaticOperand::BindVariable(_) => None,
        StaticOperand::Cast { value, target } => {
            Some(cast(value, *target).unwrap_or_else(|_| value.clone()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::conversion::{NO_STORE, Origin, convert};
    use super::super::{BinaryReference, JavaBigDecimal, decimal};
    use super::*;

    fn single(property_type: PropertyType, value: Value) -> PropertyValue {
        PropertyValue::single(property_type, value)
    }

    fn long(value: i64) -> PropertyValue {
        single(PropertyType::Long, Value::Long(value))
    }

    fn string(text: &str) -> PropertyValue {
        single(PropertyType::String, Value::String(text.into()))
    }

    fn date(text: &str) -> PropertyValue {
        single(PropertyType::Date, Value::Date(text.to_owned()))
    }

    fn dates(texts: &[&str]) -> PropertyValue {
        let values = texts
            .iter()
            .map(|text| Value::Date((*text).to_owned()))
            .collect();
        PropertyValue::array(PropertyType::Date, values)
    }

    fn number(text: &str) -> PropertyValue {
        let value = JavaBigDecimal::parse(text).expect("a decimal");
        single(PropertyType::Decimal, Value::Decimal(value))
    }

    fn order(first: &PropertyValue, second: &PropertyValue) -> Ordering {
        compare(first, second, NO_STORE).expect("comparable")
    }

    /// `ComparisonImpl`: the literal converted to the row's type
    /// (`convertValueToType`), then `compareTo`.
    fn greater(row: &PropertyValue, literal: &PropertyValue) -> bool {
        let literal = convert(
            literal,
            Some(row.property_type),
            None,
            Origin::Memory,
            NO_STORE,
        )
        .expect("converts");
        order(row, &literal) == Ordering::Greater
    }

    /// QL §14 #8–#10: `[n] > 1.5`, `[n] > +1.5` (Oak negates it) and a
    /// DATE against a cast literal.
    #[test]
    fn literals_compare_after_conversion_to_the_row_type() {
        let rows = [long(1), long(2), long(10)];
        let above = |literal: &PropertyValue| {
            rows.iter()
                .filter(|row| greater(row, literal))
                .map(|row| row.values[0].clone())
                .collect::<Vec<_>>()
        };
        // 1.5 reads as LONG 1 (`longValue()`).
        assert_eq!(above(&number("1.5")), [Value::Long(2), Value::Long(10)]);
        let Value::Decimal(one_and_a_half) = &number("1.5").values[0] else {
            unreachable!()
        };
        let plus = single(
            PropertyType::Decimal,
            Value::Decimal(decimal::negate(one_and_a_half)),
        );
        assert_eq!(
            above(&plus),
            [Value::Long(1), Value::Long(2), Value::Long(10)]
        );
        let cast = super::super::conversion::cast(
            &string("2019-01-01T00:00:00.000Z"),
            Some(PropertyType::Date),
        )
        .expect("a date");
        assert!(greater(&date("2020-01-01T00:00:00.000Z"), &cast));
        assert!(!greater(&date("2018-12-31T23:59:59.999Z"), &cast));
    }

    /// QE §14 #17–#19: a higher tag first, a list that runs out first
    /// after, strings by UTF-16 unit.
    #[test]
    fn order_by_type_tag_prefix_and_utf16() {
        assert_eq!(order(&long(5), &string("5")), Ordering::Less);
        assert_eq!(order(&string("5"), &long(1000)), Ordering::Greater);
        assert_eq!(order(&number("1"), &long(1)), Ordering::Less);
        let one = PropertyValue::array(PropertyType::Long, vec![Value::Long(1)]);
        let one_two =
            PropertyValue::array(PropertyType::Long, vec![Value::Long(1), Value::Long(2)]);
        assert_eq!(order(&one, &one_two), Ordering::Greater);
        assert_eq!(order(&one_two, &one), Ordering::Less);
        let empty = PropertyValue::array(PropertyType::Long, Vec::new());
        assert_eq!(order(&empty, &one), Ordering::Greater);
        assert_eq!(order(&one, &long(1)), Ordering::Equal);
        let titles = ["B", "a", "b", "z", "é", "\u{1F600}", "\u{FFFF}"];
        for pair in titles.windows(2) {
            assert_eq!(
                order(&string(pair[0]), &string(pair[1])),
                Ordering::Less,
                "{pair:?}"
            );
        }
    }

    #[test]
    fn numbers_and_booleans_order_as_java() {
        let double = |value: f64| single(PropertyType::Double, Value::Double(value));
        assert_eq!(order(&double(-0.0), &double(0.0)), Ordering::Less);
        assert_eq!(
            order(&double(f64::INFINITY), &double(f64::NAN)),
            Ordering::Less
        );
        assert_eq!(
            order(&double(f64::NAN), &double(-f64::NAN)),
            Ordering::Equal
        );
        assert_eq!(order(&double(1.5), &double(1.5)), Ordering::Equal);
        assert_eq!(order(&number("1.0"), &number("1.00")), Ordering::Equal);
        assert_eq!(order(&number("-2"), &number("1E+1")), Ordering::Less);
        let boolean = |value: bool| single(PropertyType::Boolean, Value::Boolean(value));
        assert_eq!(order(&boolean(false), &boolean(true)), Ordering::Less);
        let binary = |bytes: &[u8]| {
            single(
                PropertyType::Binary,
                Value::Binary(BinaryReference::Bytes(bytes.to_vec())),
            )
        };
        assert_eq!(order(&binary(&[0x80]), &binary(&[0x7f])), Ordering::Greater);
        assert_eq!(order(&binary(b"ab"), &binary(b"abc")), Ordering::Less);
    }

    /// QE §7.2 `compareAsDate`.
    #[test]
    fn dates_compare_as_text_or_instant() {
        let utc = "2020-01-01T00:00:00.000Z";
        let paris = "2020-01-01T01:00:00.000+01:00";
        assert_eq!(order(&date(utc), &date(paris)), Ordering::Equal);
        assert_eq!(
            order(&date("2020-01-01T00:30:00.000+01:00"), &date(utc)),
            Ordering::Less
        );
        // Same zone: text order, returned at once for the first pair.
        assert_eq!(
            order(
                &dates(&[utc, "2021-01-01T00:00:00.000Z"]),
                &dates(&[utc, "2020-06-01T00:00:00.000Z"])
            ),
            Ordering::Equal
        );
        assert_eq!(
            order(
                &dates(&[utc, utc]),
                &dates(&[paris, "2019-01-01T00:00:00.000Z"])
            ),
            Ordering::Greater
        );
        // A sign forces the instants.
        assert_eq!(
            order(&date("+2020-01-01T00:00:00.000Z"), &date(paris)),
            Ordering::Equal
        );
        // Unparsable on either side: the texts.
        assert_eq!(
            order(&date("2020-01-01T00:00:00.000Zx"), &date(utc)),
            Ordering::Greater
        );
        let failure = |first: &str, second: &str| {
            compare(&date(first), &date(second), NO_STORE)
                .expect_err("too short")
                .to_string()
        };
        assert_eq!(
            failure("12", utc),
            "java.lang.StringIndexOutOfBoundsException: Range [23, 2) out of bounds for length 2"
        );
        assert_eq!(
            failure(utc, ""),
            "java.lang.StringIndexOutOfBoundsException: Index 0 out of bounds for length 0"
        );
        assert_eq!(order(&date("-12"), &date(utc)), Ordering::Less);
    }

    /// QE §7.4: equal by `compareTo`, hashed apart by their strings.
    #[test]
    fn hash_codes_follow_the_internal_string() {
        let hash = |value: &PropertyValue| hash_code(value, NO_STORE).expect("hashes");
        assert_eq!(hash(&string("a")), 1 ^ i32::from(b'a'));
        assert_eq!(hash(&long(1)), 3 ^ i32::from(b'1'));
        let array = PropertyValue::array(
            PropertyType::String,
            vec![Value::String("a".into()), Value::String("b".into())],
        );
        assert_eq!(internal_string(&array, NO_STORE).expect("text"), "a,b");
        assert_eq!(hash(&array), 1 ^ utf16_string_hash("a,b"));
        let one = PropertyValue::array(PropertyType::Long, vec![Value::Long(1)]);
        assert_eq!(hash(&one), hash(&long(1)));
        assert!(equal(&number("1.0"), &number("1.00"), NO_STORE).expect("equal"));
        assert_ne!(hash(&number("1.0")), hash(&number("1.00")));
        let (utc, paris) = (
            date("2020-01-01T00:00:00.000Z"),
            date("2020-01-01T01:00:00.000+01:00"),
        );
        assert!(utc.java_equals(&paris));
        assert_ne!(utc.java_hash_code(), paris.java_hash_code());
        assert!(!long(1).java_equals(&string("1")));
        assert_eq!(utc.java_compare_to(&paris), Some(Ordering::Equal));
    }

    /// `PropertyValues.match`/`notMatch` (QL §11.3).
    #[test]
    fn arrays_match_by_containment() {
        let tags = PropertyValue::array(
            PropertyType::String,
            vec![Value::String("x".into()), Value::String("y".into())],
        );
        let check = |first: &PropertyValue, second: &PropertyValue| {
            (
                matches(first, second, NO_STORE).expect("matches"),
                not_matches(first, second, NO_STORE).expect("not matches"),
            )
        };
        assert_eq!(check(&tags, &string("y")), (true, true));
        assert_eq!(check(&string("z"), &tags), (false, true));
        assert_eq!(check(&tags, &long(1)), (false, true));
        let lone = PropertyValue::array(PropertyType::String, vec![Value::String("x".into())]);
        assert_eq!(check(&lone, &string("x")), (true, false));
        assert_eq!(check(&lone, &string("y")), (false, true));
        assert_eq!(check(&string("x"), &string("x")), (true, false));
        // Containment compares texts, so scales differ; single values do not.
        let decimals = PropertyValue::array(PropertyType::Decimal, number("1.0").values);
        assert_eq!(check(&decimals, &number("1.00")), (false, true));
        assert_eq!(check(&number("1.0"), &number("1.00")), (true, false));
        let empty = PropertyValue::array(PropertyType::String, Vec::new());
        assert_eq!(check(&empty, &string("x")), (false, true));
    }

    /// `LiteralImpl` and `BindVariableValueImpl` as hash keys.
    #[test]
    fn static_operands_hash_as_oak() {
        let literal = StaticOperand::Literal(long(5));
        assert_eq!(literal.java_hash_code(), 3 ^ i32::from(b'5'));
        let cast = StaticOperand::Cast {
            value: string("5"),
            target: Some(PropertyType::Long),
        };
        assert!(literal.java_equals(&cast) && cast.java_equals(&literal));
        assert_eq!(cast.java_hash_code(), literal.java_hash_code());
        let bind = StaticOperand::BindVariable("v".into());
        assert_eq!(bind.java_hash_code(), utf16_string_hash("v"));
        assert!(bind.java_equals(&StaticOperand::BindVariable("v".into())));
        assert!(!bind.java_equals(&StaticOperand::BindVariable("w".into())));
        assert!(!bind.java_equals(&literal) && !literal.java_equals(&bind));
        assert!(!StaticOperand::Literal(string("5")).java_equals(&literal));
        assert_eq!(literal.java_compare_to(&bind), None);
        let failed = StaticOperand::Cast {
            value: string("x"),
            target: Some(PropertyType::Long),
        };
        assert_eq!(failed.java_hash_code(), string("x").java_hash_code());
    }
}
