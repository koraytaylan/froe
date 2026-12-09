//! Namespace registration (`write-registration-and-blobs.md` §2): the
//! registry API's writes, `NamespaceEditor`'s checks on every commit that
//! touches `/jcr:system/rep:namespaces`, and the `rep:nsdata` it rebuilds.
//!
//! `rep:nsdata` is rebuilt from the mapping properties in template order
//! (§0.1) through a Java `HashMap`, and its `rep:prefixes` and `rep:uris`
//! are `HashSet`s presized by `SetUtils.toSet("")` — all three orders are
//! the [`JavaHashMap`] replay of what Oak's collections iterate (§2.3).

use std::fmt::Write as _;

use crate::content::node::{NodeState, PropertyValues};
use crate::content::property::{PropertyType, PropertyValue};
use crate::content::provider::SegmentProvider;
use crate::index::strict_strings;
use crate::java_hash::JavaHashMap;
use crate::writer::content_edit::model::{TypedProperty, TypedValue};
use crate::writer::content_edit::problem::{EditError, EditResult};
use crate::writer::content_edit::tree::{EditedNode, set_property};

use super::memory::{MemoryNode, multiple};

/// The path of the namespace registry.
pub(super) const NAMESPACES_PATH: &str = "/jcr:system/rep:namespaces";

/// The prefixes no mapping of which may be removed.
const PERMANENT_PREFIXES: [&str; 4] = ["jcr", "nt", "mix", "sv"];

fn namespace_exception(details: impl Into<String>) -> EditError {
    EditError::rule(
        "NamespaceRegistry",
        NAMESPACES_PATH,
        format!("NamespaceException: {}", details.into()),
    )
}

fn editor_failure(rule: &'static str, details: impl std::fmt::Display) -> EditError {
    EditError::rule(rule, NAMESPACES_PATH, details.to_string())
}

/// The single `STRING` value of `property`.
fn string_value(property: &crate::content::node::PropertyState) -> Option<&str> {
    match (&property.property_type, &property.values) {
        (PropertyType::String, PropertyValues::Single(PropertyValue::String(text))) => Some(text),
        _ => None,
    }
}

/// The rule of a failure Oak raises as an unchecked exception from the
/// tree API, which no caller catches — a CND import's namespace
/// declaration included.
pub(crate) const TREE_FAILURE_RULE: &str = "MutableTree";

/// `registerNamespace` when `/jcr:system/rep:namespaces` does not exist:
/// the two empty-name checks, then `namespaces.setProperty` on the missing
/// tree throws `IllegalStateException` (`MutableTree.beforeWrite`).
pub(super) fn register_without_registry(prefix: &str, uri: &str) -> EditResult<()> {
    if prefix.is_empty() && uri.is_empty() {
        return Ok(());
    }
    if prefix.is_empty() || uri.is_empty() {
        return Err(namespace_exception(
            "Cannot remap the default empty namespace",
        ));
    }
    Err(EditError::rule(
        TREE_FAILURE_RULE,
        NAMESPACES_PATH,
        format!("IllegalStateException: The tree for {NAMESPACES_PATH} does not exist"),
    ))
}

/// `unregisterNamespace` when `/jcr:system/rep:namespaces` does not exist:
/// no mapping can be removed.
pub(super) fn unregister_without_registry(prefix: &str) -> EditResult<()> {
    Err(namespace_exception(if prefix.is_empty() {
        "Cannot unregister the default empty namespace".to_owned()
    } else {
        format!("Namespace mapping from {prefix} can not be unregistered")
    }))
}

/// `ReadWriteNamespaceRegistry.registerNamespace` on the registry node
/// `namespaces` (stored as `stored`): `false` when the call is a no-op and
/// commits nothing.
pub(super) fn register(
    provider: &dyn SegmentProvider,
    stored: &NodeState<'_>,
    namespaces: &mut EditedNode,
    prefix: &str,
    uri: &str,
) -> EditResult<bool> {
    if prefix.is_empty() && uri.is_empty() {
        return Ok(false);
    }
    if prefix.is_empty() || uri.is_empty() {
        return Err(namespace_exception(
            "Cannot remap the default empty namespace",
        ));
    }
    if stored
        .property(prefix)?
        .as_ref()
        .and_then(string_value)
        .is_some_and(|mapped| mapped == uri)
    {
        return Ok(false);
    }
    if prefix.contains(':') {
        return Err(editor_failure(
            "NS-4",
            format!("NAMESPACE 4: Not a valid namespace prefix: {prefix}"),
        ));
    }
    if let Err(reason) = crate::writer::content_edit::model::validate_item_name(prefix) {
        return Err(EditError::rule(
            "NameValidator",
            NAMESPACES_PATH,
            format!("name 3: the prefix {prefix:?} {reason}"),
        ));
    }
    for property in stored.stored_properties()? {
        if string_value(&property) == Some(uri) {
            set_property(provider, namespaces, &property.name, None)?;
        }
    }
    set_property(
        provider,
        namespaces,
        prefix,
        Some(TypedProperty::single(TypedValue::String(uri.to_owned()))),
    )?;
    Ok(true)
}

/// `ReadWriteNamespaceRegistry.unregisterNamespace`.
pub(super) fn unregister(
    provider: &dyn SegmentProvider,
    stored: &NodeState<'_>,
    namespaces: &mut EditedNode,
    prefix: &str,
) -> EditResult<()> {
    if prefix.is_empty() {
        return Err(namespace_exception(
            "Cannot unregister the default empty namespace",
        ));
    }
    if stored.property(prefix)?.is_none() {
        return Err(namespace_exception(format!(
            "Namespace mapping from {prefix} can not be unregistered"
        )));
    }
    set_property(provider, namespaces, prefix, None)?;
    Ok(())
}

/// `NamespaceEditor` over one commit's `rep:namespaces`, before and after
/// (either may be missing): fails as Oak's commit does, and returns
/// whether `rep:nsdata` is to be rebuilt.
pub(crate) fn namespace_editor(
    before: Option<&NodeState<'_>>,
    after: Option<&NodeState<'_>>,
) -> EditResult<bool> {
    let before_properties = match before {
        Some(node) => node.properties()?,
        None => Vec::new(),
    };
    let after_properties = match after {
        Some(node) => node.properties()?,
        None => Vec::new(),
    };
    let registered_uris = match before {
        Some(node) => match node.child_node("rep:nsdata")? {
            Some(data) => strict_strings(data.property("rep:uris")?.as_ref()).unwrap_or_default(),
            None => Vec::new(),
        },
        None => Vec::new(),
    };
    let has_xml = before_properties
        .iter()
        .any(|property| property.name == "xml");
    let mut modified = false;
    for property in &after_properties {
        match before_properties
            .iter()
            .find(|old| old.name == property.name)
        {
            Some(old) if old == property => {}
            Some(_) => {
                return Err(editor_failure(
                    "NS-5",
                    format!(
                        "NAMESPACE 5: Namespace modification not allowed: {}",
                        property.name
                    ),
                ));
            }
            None if property.name == "jcr:primaryType" => {}
            None => {
                property_added(property, has_xml, &registered_uris)?;
                modified = true;
            }
        }
    }
    for property in &before_properties {
        if after_properties.iter().all(|new| new.name != property.name) {
            if PERMANENT_PREFIXES.contains(&property.name.as_str()) {
                return Err(editor_failure(
                    "NS-5",
                    format!(
                        "NAMESPACE 5: Namespace modification not allowed: {}",
                        property.name
                    ),
                ));
            }
            modified = true;
        }
    }
    if let (Some(before), Some(after)) = (before, after)
        && let (Some(old), Some(new)) = (
            before.child_node("rep:nsdata")?,
            after.child_node("rep:nsdata")?,
        )
        && old.record_identifier() != new.record_identifier()
        && MemoryNode::read(&old)? != MemoryNode::read(&new)?
    {
        modified = true;
    }
    Ok(modified)
}

/// `NamespaceEditor.propertyAdded` for a mapping property.
fn property_added(
    property: &crate::content::node::PropertyState,
    has_xml: bool,
    registered_uris: &[String],
) -> EditResult<()> {
    let name = &property.name;
    if name.contains(':') {
        return Err(editor_failure(
            "NS-4",
            format!("NAMESPACE 4: Not a valid namespace prefix: {name}"),
        ));
    }
    let Some(uri) = string_value(property) else {
        return Err(editor_failure(
            "NS-2",
            format!("NAMESPACE 2: Invalid namespace mapping: {name}"),
        ));
    };
    if name.to_lowercase().starts_with("xml") && has_xml {
        return Err(editor_failure(
            "NS-3",
            format!("NAMESPACE 3: XML prefixes are reserved: {name}"),
        ));
    }
    if registered_uris.iter().any(|registered| registered == uri) {
        return Err(editor_failure(
            "NS-5",
            format!("NAMESPACE 5: Namespace modification not allowed: {name}"),
        ));
    }
    Ok(())
}

/// `Text.escapeIllegalJcrChars` over UTF-16 code units, with upper-case
/// hexadecimal digits.
pub(crate) fn encode_uri(uri: &str) -> String {
    let length = uri.encode_utf16().count();
    let mut encoded = String::with_capacity(uri.len() * 2);
    let mut position = 0;
    for character in uri.chars() {
        let escape = "%/:[]*|\t\r\n".contains(character)
            || (character == '.' && length < 3)
            || (character == ' ' && (position == 0 || position + 1 == length));
        if escape {
            let _ = write!(encoded, "%{:02X}", u32::from(character));
        } else {
            encoded.push(character);
        }
        position += character.len_utf16();
    }
    encoded
}

/// `Namespaces.buildIndexNode`: the `rep:nsdata` node for the mapping
/// properties of `namespaces`, read in template order.
pub(super) fn namespace_data(namespaces: &NodeState<'_>) -> EditResult<MemoryNode> {
    let mut mappings: JavaHashMap<String> = JavaHashMap::new();
    for property in namespaces.properties()? {
        if let Some(uri) = string_value(&property)
            && !property.name.contains(':')
        {
            mappings.insert(property.name.clone(), uri.to_owned());
        }
    }
    // `SetUtils.toSet("")`: presized for one element, a table of two.
    let mut prefixes: JavaHashMap<()> = JavaHashMap::with_initial_capacity(2);
    let mut uris: JavaHashMap<()> = JavaHashMap::with_initial_capacity(2);
    prefixes.insert(String::new(), ());
    uris.insert(String::new(), ());
    for (prefix, uri) in mappings.iter() {
        prefixes.insert(prefix.to_owned(), ());
        uris.insert(uri.clone(), ());
    }
    let strings = |set: &JavaHashMap<()>| {
        multiple(
            PropertyType::String,
            set.keys()
                .map(|value| TypedValue::String(value.to_owned()))
                .collect(),
        )
    };
    let mut data = MemoryNode::typed("rep:Unstructured");
    data.set("rep:prefixes", strings(&prefixes));
    data.set("rep:uris", strings(&uris));
    for (prefix, uri) in mappings.iter() {
        let encoded = encode_uri(uri);
        if encoded.is_empty() {
            // `data.setProperty(encodeUri(""), prefix)`: `MutableNodeState`'s
            // `checkValidName` throws, and the commit fails.
            return Err(EditError::rule(
                "IllegalArgumentException",
                NAMESPACES_PATH,
                format!(
                    "Invalid name: — the prefix {prefix} maps the empty URI, whose rep:nsdata \
                     entry would have an empty name"
                ),
            ));
        }
        data.set_string(&encoded, prefix);
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::{encode_uri, namespace_data};
    use crate::content::node::NodeState;
    use crate::writer::content_edit::fixture::{Node, write, writer};
    use crate::writer::content_edit::problem::{EditError, EditProblem};

    #[test]
    fn a_mapping_to_the_empty_uri_fails_as_oaks_builder_does() {
        let mut segments = writer();
        let namespaces = write(
            &mut segments,
            &Node::typed("rep:Unstructured").string("ex", ""),
        );
        let segments = segments.finish().unwrap();
        let Err(EditError::Refused {
            problem: EditProblem::Refused { rule, details, .. },
            ..
        }) = namespace_data(&NodeState::new(&segments, namespaces))
        else {
            panic!("the empty URI's entry has no name");
        };
        assert_eq!(rule, "IllegalArgumentException");
        assert!(details.starts_with("Invalid name: "), "{details}");
    }

    #[test]
    fn uris_are_escaped_as_jackrabbit_text_does() {
        assert_eq!(
            encode_uri("http://www.jcp.org/jcr/1.0"),
            "http%3A%2F%2Fwww.jcp.org%2Fjcr%2F1.0"
        );
        assert_eq!(encode_uri("internal"), "internal");
        assert_eq!(encode_uri("a.b"), "a.b");
        assert_eq!(encode_uri(".b"), "%2Eb");
        assert_eq!(encode_uri(" a b "), "%20a b%20");
        assert_eq!(encode_uri("x[1]*|%\t"), "x%5B1%5D%2A%7C%25%09");
    }
}
