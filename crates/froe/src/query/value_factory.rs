//! The JCR caller's `ValueFactory.createValue(text, type)` for the types
//! it carries as text (`oak-store-spi`
//! `plugins/value/jcr/PartialValueFactory.createValue(String, int)`, read
//! from Oak 1.90.0's source), over the admin session of the pinned image:
//! the value a `bindValue` then binds, or the `ValueFormatException` the
//! factory throws (CLI follow-up of plan 0013, closing the gap task 1366
//! recorded). Probed in `tests/fixtures/query-probe-follow-up-2`, the `vf`
//! lines of `out/out.tsv`.
//!
//! * `NAME`: the session's `getOakNameOrNull` (an expanded `{uri}local`
//!   name mapped through the store's namespace registry), then
//!   `JcrNameParser.validate`; `Invalid name: <text>`.
//! * `PATH`: an identifier path `[…]` kept as given; anything else the
//!   session's `getOakPath`, then `JcrPathParser.validate`; `Invalid path:
//!   <text>`.
//! * `REFERENCE`, `WEAKREFERENCE`: `UUIDUtils.isValidUUID`
//!   (`UUID.fromString` accepts it); `Invalid reference value <text>`,
//!   `Invalid weak reference value <text>`.
//! * `URI`: `new java.net.URI(text)` (froe's clean-room `java.net.URI`,
//!   `docs/clean-room/spec-java-net-uri-url.md`); `Invalid value <text>
//!   for type URI`, caused by the `URISyntaxException`.
//!
//! Probed in the pinned image (probe follow-up 2 of plan 0013): each text
//! the tests below name, with the class, message and cause the image's
//! factory gave.

use crate::content::NodeState;
use crate::query::QueryError;
use crate::query::indexes::property::{STORE_UNREADABLE_RULE, unreadable};
use crate::query::model::values::{PropertyType, PropertyValue, Value};
use crate::writer::content_edit::SessionNamespaces;

/// `javax.jcr.ValueFormatException`.
const VALUE_FORMAT_EXCEPTION: &str = "javax.jcr.ValueFormatException";
/// `java.net.URISyntaxException`.
const URI_SYNTAX_EXCEPTION: &str = "java.net.URISyntaxException";

/// The admin session's value factory over a store's namespace registry.
pub struct ValueFactory {
    /// The registry, read once (as a session holds it).
    namespaces: SessionNamespaces,
}

impl ValueFactory {
    /// The value factory of the head whose super-root is `super_root`.
    ///
    /// # Errors
    ///
    /// A refusal when the head has no repository root or its namespace
    /// registry cannot be read.
    pub fn new(super_root: &NodeState<'_>) -> Result<Self, QueryError> {
        let root = super_root
            .child_node("root")
            .map_err(|error| unreadable(&error))?
            .ok_or_else(|| {
                QueryError::refused(STORE_UNREADABLE_RULE, "the head has no repository root")
            })?;
        let namespaces = SessionNamespaces::read(&root).map_err(|error| unreadable(&error))?;
        Ok(Self { namespaces })
    }

    /// `createValue(text, property_type)` for a type the factory keeps as
    /// text (`STRING`, `NAME`, `PATH`, `REFERENCE`, `WEAKREFERENCE`,
    /// `URI`): the value, with a name or path in its Oak form. `None` for
    /// any other type, which the caller converts itself.
    ///
    /// # Errors
    ///
    /// The `ValueFormatException` the factory throws, raised by the
    /// caller before Oak sees the query.
    pub fn create_text_value(
        &self,
        property_type: PropertyType,
        text: &str,
    ) -> Option<Result<PropertyValue, QueryError>> {
        let invalid = |message: String| Err(value_format(message));
        let value = match property_type {
            PropertyType::String => Ok(text.to_owned()),
            PropertyType::Name => self
                .namespaces
                .value_name(text)
                .map_or_else(|| invalid(format!("Invalid name: {text}")), Ok),
            PropertyType::Path => self
                .namespaces
                .value_path(text)
                .map_or_else(|| invalid(format!("Invalid path: {text}")), Ok),
            PropertyType::Reference | PropertyType::WeakReference
                if crate::writer::content_edit::is_valid_uuid(text) =>
            {
                Ok(text.to_owned())
            }
            PropertyType::Reference => invalid(format!("Invalid reference value {text}")),
            PropertyType::WeakReference => invalid(format!("Invalid weak reference value {text}")),
            PropertyType::Uri => match crate::java::net::Uri::parse_str(text) {
                Ok(_) => Ok(text.to_owned()),
                Err(error) => Err(value_format(format!("Invalid value {text} for type URI"))
                    .caused_by(QueryError::new(
                        URI_SYNTAX_EXCEPTION,
                        crate::query::model::values::JavaText::from_units(&error.message()),
                    ))),
            },
            PropertyType::Binary
            | PropertyType::Long
            | PropertyType::Double
            | PropertyType::Decimal
            | PropertyType::Boolean
            | PropertyType::Date => return None,
        };
        Some(value.map(|text| PropertyValue::single(property_type, Value::String(text.into()))))
    }
}

/// The factory's `ValueFormatException`, which reaches the caller
/// unmapped.
fn value_format(message: String) -> QueryError {
    QueryError::new(VALUE_FORMAT_EXCEPTION, message).while_iterating()
}

#[cfg(test)]
#[path = "value_factory_tests.rs"]
mod tests;
