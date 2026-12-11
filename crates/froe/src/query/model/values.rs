//! Property values as the query engine handles them: Oak's
//! `PropertyValue` (`oak-store-spi` `plugins/memory/PropertyStateValue.java`
//! over a `PropertyState`) — a JCR type, one or more values and whether the
//! property is an array (QL §11).
//!
//! Data only. `convert-and-compare-values` (task 1319) adds the behaviour
//! in child modules of this one: `ValueConverter` / `Conversions`
//! (QL §11.2), `compareTo`, `equals` and `hashCode` (QL §11.3), and the
//! `BigDecimal` subset DECIMAL literals need (QL §4.9).
//!
//! What Oak's `PropertyStateValue` does, for the tasks that implement it
//! (Apache Jackrabbit Oak 1.90.0, read at the tag):
//!
//! * `hashCode()` = `getType().tag() ^ getInternalString().hashCode()`,
//!   where `getInternalString()` joins `getValue(Type.STRINGS)` with `,`
//!   (no space) — so an array and its single-valued twin hash alike, and a
//!   BINARY hashes through its STRING conversion (`Conversions`, which 1319
//!   specifies);
//! * `equals(o)` = `compareTo(o) == 0`;
//! * `compareTo`: different type tags order by
//!   `Integer.signum(other.tag - this.tag)`; equal tags compare value by
//!   value (a shorter list that is a prefix orders first) as BOOLEAN,
//!   DECIMAL, DOUBLE, LONG, BINARY (byte streams), DATE (QL §11.3) or, for
//!   every other type, `String.compareTo`;
//! * `toString()` = `getInternalString()`.
//!
//! `PropertyValue` is `Comparable`, so in a Java hash collection keys of
//! equal hash in a tree slot order by `compareTo` and no identity-hash tie
//! arises for it (contrast the AST's operands and constraints).

use crate::content::value::BinaryValue;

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

/// The content of a BINARY value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BinaryReference {
    /// A binary property of the store: inline in a segment or held by an
    /// external blob store under its identifier.
    Stored(BinaryValue),
    /// A binary made by the query itself: a string literal or bind value
    /// cast or converted to BINARY, as its bytes.
    Bytes(Vec<u8>),
}

/// One value of a [`PropertyValue`].
///
/// NAME, PATH, REFERENCE, WEAKREFERENCE and URI values are
/// [`Value::String`]s, read through their [`PropertyValue::property_type`];
/// the other variants match the JCR type of the same name.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// A STRING value, or a NAME, PATH, REFERENCE, WEAKREFERENCE or URI in
    /// its Oak string form.
    String(String),
    /// A LONG.
    Long(i64),
    /// A DOUBLE.
    Double(f64),
    /// A DECIMAL.
    Decimal(JavaBigDecimal),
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
