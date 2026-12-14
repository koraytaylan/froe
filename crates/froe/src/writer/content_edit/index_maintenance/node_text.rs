//! `AbstractNodeState.toString` of a stored node, the text Oak puts into a
//! message that formats a `SegmentNodeState` with `%s`
//! (`IndexUtils.getAsyncLaneName`'s `", definition %s"`).
//!
//! From `oak-store-spi` 1.90.0:
//!
//! * a node is `{`, its properties then its children each after `" "` or
//!   `", "`, then `" }"`; after `oak.children.cap` children (default 100,
//!   a JVM system property froe takes at its default) `"..."` ends the list;
//! * a property is `AbstractPropertyState.toString`: `name = [n binaries]`,
//!   `name = {size bytes}` (`-1` when the size cannot be read), otherwise
//!   `name = ` and `getValue(getType())` — a `List` for a multi-valued
//!   property, printed `[a, b]`, a `Long`, `Double`, `Boolean` or
//!   `BigDecimal` by its own `toString`, any other type its stored string;
//! * a child is `AbstractChildNodeEntry.toString`: `name : {…}` when it has
//!   no children of its own, `name = { ... }` otherwise.
//!
//! Properties come in the `SegmentNodeState`'s order (the primary type, the
//! mixins, then the template's), children in the child map's.

use crate::content::node::{NodeState, PropertyState, PropertyValues};
use crate::content::property::{PropertyType, PropertyValue, double_to_text};
use crate::content::value::BinaryValue;
use crate::writer::content_edit::model::canonical_decimal;
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::content_edit::tree::{DataStore, ExternalBlobProblem, external_length};

/// `AbstractNodeState.CHILDREN_CAP`'s default.
const CHILDREN_CAP: usize = 100;

/// `AbstractNodeState.toString(node)`, binary sizes read through
/// `data_store` as `DataStoreBlobStore.getBlobLength` reads them.
pub(super) fn node_state_text(
    node: &NodeState<'_>,
    data_store: Option<&DataStore>,
    path: &str,
) -> EditResult<String> {
    let mut text = String::from("{");
    let mut separator = " ";
    for property in node.properties()? {
        text.push_str(separator);
        separator = ", ";
        text.push_str(&property_text(&property, data_store, path)?);
    }
    for (count, (name, child)) in node.child_node_entries()?.into_iter().enumerate() {
        if count == CHILDREN_CAP {
            text.push_str("...");
            break;
        }
        text.push_str(separator);
        separator = ", ";
        text.push_str(&name);
        if child.child_node_count()? == 0 {
            text.push_str(" : ");
            text.push_str(&node_state_text(&child, data_store, path)?);
        } else {
            text.push_str(" = { ... }");
        }
    }
    text.push_str(" }");
    Ok(text)
}

/// `AbstractPropertyState.toString(property)`.
fn property_text(
    property: &PropertyState,
    data_store: Option<&DataStore>,
    path: &str,
) -> EditResult<String> {
    let name = &property.name;
    Ok(match (&property.values, property.property_type) {
        (PropertyValues::Multiple(values), PropertyType::Binary) => {
            format!("{name} = [{} binaries]", values.len())
        }
        (PropertyValues::Single(value), PropertyType::Binary) => {
            format!(
                "{name} = {{{} bytes}}",
                binary_size(value, data_store, path)?
            )
        }
        (PropertyValues::Single(value), _) => format!("{name} = {}", value_text(value)),
        (PropertyValues::Multiple(values), _) => format!(
            "{name} = [{}]",
            values.iter().map(value_text).collect::<Vec<_>>().join(", ")
        ),
    })
}

/// One value as `getValue` returns it, printed.
fn value_text(value: &PropertyValue) -> String {
    match value {
        PropertyValue::Long(value) => value.to_string(),
        PropertyValue::Double(value) => double_to_text(*value),
        PropertyValue::Boolean(value) => value.to_string(),
        // `Conversions.convert(value).toDecimal()`: `new BigDecimal(text)`.
        PropertyValue::Decimal(text) => canonical_decimal(text).unwrap_or_else(|| text.clone()),
        other => other.as_text().unwrap_or_default(),
    }
}

/// `AbstractPropertyState.getBinarySize`: the blob's length, `-1` when
/// reading it throws. An external id without its length, with no data
/// store named, is a length only the deployment's blob store knows.
fn binary_size(
    value: &PropertyValue,
    data_store: Option<&DataStore>,
    path: &str,
) -> EditResult<i64> {
    let PropertyValue::Binary(binary) = value else {
        return Ok(-1);
    };
    match binary {
        BinaryValue::Inline { length, .. } => Ok(i64::try_from(*length).unwrap_or(i64::MAX)),
        BinaryValue::External { blob_identifier } => {
            match external_length(data_store, blob_identifier) {
                Ok(length) => Ok(i64::try_from(length).unwrap_or(i64::MAX)),
                Err(ExternalBlobProblem::Unreadable(_) | ExternalBlobProblem::NotFound(_)) => {
                    Ok(-1)
                }
                Err(ExternalBlobProblem::NoDataStore(details)) => Err(EditError::rule(
                    "R-external-blob-store",
                    path,
                    format!("Oak's failure message prints the definition, whose {details}"),
                )),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::property_text;
    use crate::content::node::{PropertyState, PropertyValues};
    use crate::content::property::{PropertyType, PropertyValue};
    use crate::content::value::BinaryValue;

    fn external(identifier: &str) -> PropertyValue {
        PropertyValue::Binary(BinaryValue::External {
            blob_identifier: identifier.to_owned(),
        })
    }

    fn text(values: PropertyValues, property_type: PropertyType) -> String {
        let property = PropertyState {
            name: "p".to_owned(),
            property_type,
            values,
        };
        property_text(&property, None, "/oak:index/d").unwrap()
    }

    /// `AbstractPropertyState.toString` for binaries: a count for an array,
    /// the length a single one's id carries otherwise.
    #[test]
    fn binaries_print_their_count_or_their_size() {
        assert_eq!(
            text(
                PropertyValues::Multiple(vec![external("0x01#1"), external("0x02#1")]),
                PropertyType::Binary
            ),
            "p = [2 binaries]"
        );
        assert_eq!(
            text(
                PropertyValues::Single(external(&format!("{}#20000", "a".repeat(64)))),
                PropertyType::Binary
            ),
            "p = {20000 bytes}"
        );
        assert_eq!(
            text(
                PropertyValues::Single(external("0x0a0b0c")),
                PropertyType::Binary
            ),
            "p = {3 bytes}"
        );
        assert_eq!(
            text(
                PropertyValues::Multiple(vec![PropertyValue::Long(1), PropertyValue::Long(-2)]),
                PropertyType::Long
            ),
            "p = [1, -2]"
        );
    }

    /// A record id without its length, and no data store: only the
    /// deployment's blob store knows the size Oak would print.
    #[test]
    fn a_size_only_the_blob_store_knows_is_refused() {
        let property = PropertyState {
            name: "p".to_owned(),
            property_type: PropertyType::Binary,
            values: PropertyValues::Single(external(&"b".repeat(64))),
        };
        let refused = property_text(&property, None, "/oak:index/d").unwrap_err();
        assert!(
            refused.to_string().contains("R-external-blob-store"),
            "{refused}"
        );
    }
}
