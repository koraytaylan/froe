//! How the JCR session layer finds the definition an item matches, and
//! whether it is protected (`write-session-semantics.md` §2.1, §10.1,
//! §10.2): `NodeDelegate.findMatchingPropertyDefinition`,
//! `findMatchingChildNodeDefinition`, `isProtected` for nodes and
//! properties, and `TreeUtil.getDefaultChildType`.
//!
//! These read the compiled registry the way the session does, which is not
//! always the way `TypeEditor` does: a fuzzy match on array-ness, the
//! short-cut that refuses any fuzzy match of a protected named definition,
//! and `nt:base` standing in for a missing primary type.

use std::rc::Rc;

use crate::content::property::PropertyType;
use crate::error::Result;
use crate::writer::content_edit::node_types::{
    ChildDefinition, NodeType, NodeTypeRegistry, PropertyDefinition, property_key,
};

/// The type nodes of one node, in the order the session consults them.
pub(crate) type NodeTypes<'provider> = Vec<Rc<NodeType<'provider>>>;

/// `NodeDelegate.getNodeTypes`: the primary type — `nt:base` when the node
/// has no `NAME` `jcr:primaryType` — then each mixin, skipping a type the
/// registry does not hold (its tree does not exist, so nothing matches it).
pub(crate) fn node_types<'provider>(
    registry: &NodeTypeRegistry<'provider>,
    primary: Option<&str>,
    mixins: &[String],
) -> Result<NodeTypes<'provider>> {
    let mut types = Vec::with_capacity(1 + mixins.len());
    for name in
        std::iter::once(primary.unwrap_or("nt:base")).chain(mixins.iter().map(String::as_str))
    {
        if let Some(node_type) = registry.get(name)? {
            types.push(node_type);
        }
    }
    Ok(types)
}

/// `TreeUtil.getEffectiveType`: the primary type and the mixins whose type
/// nodes exist, with no `nt:base` for a missing primary type.
pub(crate) fn effective_types<'provider>(
    registry: &NodeTypeRegistry<'provider>,
    primary: Option<&str>,
    mixins: &[String],
) -> Result<NodeTypes<'provider>> {
    let mut types = Vec::with_capacity(1 + mixins.len());
    for name in primary.into_iter().chain(mixins.iter().map(String::as_str)) {
        if let Some(node_type) = registry.get(name)? {
            types.push(node_type);
        }
    }
    Ok(types)
}

/// Each type's name followed by its supertypes, each name once: the type
/// names a child-node definition is keyed by.
pub(crate) fn type_names(types: &[Rc<NodeType<'_>>]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for node_type in types {
        for name in std::iter::once(&node_type.name).chain(node_type.supertypes.iter()) {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
    }
    names
}

fn undefined_key(multiple: bool) -> &'static str {
    if multiple { "UNDEFINEDS" } else { "UNDEFINED" }
}

/// `NodeDelegate.findMatchingPropertyDefinition`: for each type, the named
/// definition keyed by the property's type, then by `UNDEFINED(S)`; a named
/// definition of the same array-ness that is protected ends the search with
/// no match; then the residual definitions the same way. Without
/// `exact`, the first named or residual definition of the same array-ness
/// is the fuzzy match returned when nothing matches exactly.
pub(crate) fn find_matching_property_definition(
    types: &[Rc<NodeType<'_>>],
    name: &str,
    property_type: PropertyType,
    multiple: bool,
    exact: bool,
) -> Result<Option<PropertyDefinition>> {
    let key = property_key(property_type, multiple);
    let undefined = undefined_key(multiple);
    let mut fuzzy: Option<PropertyDefinition> = None;
    for node_type in types {
        let definitions = node_type.named_property_definitions(name)?;
        for wanted in [key.as_str(), undefined] {
            if let Some(definition) = definitions
                .iter()
                .find(|definition| definition.key == wanted)
            {
                return Ok(Some(definition.clone()));
            }
        }
        for definition in &definitions {
            if definition.multiple == multiple {
                if definition.protected {
                    return Ok(None);
                }
                if !exact && fuzzy.is_none() {
                    fuzzy = Some(definition.clone());
                }
            }
        }
    }
    for node_type in types {
        let definitions = node_type.residual_property_definitions()?;
        for wanted in [key.as_str(), undefined] {
            if let Some(definition) = definitions
                .iter()
                .find(|definition| definition.key == wanted)
            {
                return Ok(Some(definition.clone()));
            }
        }
        if !exact && fuzzy.is_none() {
            fuzzy = definitions
                .iter()
                .find(|definition| definition.multiple == multiple)
                .cloned();
        }
    }
    Ok(fuzzy)
}

/// `NodeDelegate.findMatchingChildNodeDefinition`: for each type and each
/// of the child's type names, the named definition keyed by that name, then
/// the residual ones the same way.
pub(crate) fn find_matching_child_definition(
    types: &[Rc<NodeType<'_>>],
    name: &str,
    child_type_names: &[String],
) -> Result<Option<ChildDefinition>> {
    for node_type in types {
        let definitions = node_type.named_child_definitions(name)?;
        for type_name in child_type_names {
            if let Some(definition) = definitions
                .iter()
                .find(|definition| definition.required_type == *type_name)
            {
                return Ok(Some(definition.clone()));
            }
        }
    }
    for node_type in types {
        let definitions = node_type.residual_child_definitions()?;
        for type_name in child_type_names {
            if let Some(definition) = definitions
                .iter()
                .find(|definition| definition.required_type == *type_name)
            {
                return Ok(Some(definition.clone()));
            }
        }
    }
    Ok(None)
}

/// The session's escaped name of a property definition.
fn escaped(name: &str) -> &str {
    match name {
        "jcr:primaryType" => "rep:primaryType",
        "jcr:mixinTypes" => "rep:mixinTypes",
        "jcr:uuid" => "rep:uuid",
        other => other,
    }
}

/// `NodeDelegate.isProtected(name, type)` for a property of a node with
/// `types`: listed in a type's `rep:protectedProperties`, or matching a
/// protected residual definition (by its type, then `UNDEFINED(S)`) of a
/// type that has protected residual properties.
pub(crate) fn is_property_protected(
    types: &[Rc<NodeType<'_>>],
    name: &str,
    property_type: PropertyType,
    multiple: bool,
) -> Result<bool> {
    if types.iter().any(|node_type| {
        node_type
            .protected_properties
            .iter()
            .any(|listed| listed == name || listed == escaped(name))
    }) {
        return Ok(true);
    }
    let key = property_key(property_type, multiple);
    for node_type in types {
        if !node_type.has_protected_residual_properties {
            continue;
        }
        let definitions = node_type.residual_property_definitions()?;
        let found = definitions
            .iter()
            .find(|definition| definition.key == key)
            .or_else(|| {
                definitions
                    .iter()
                    .find(|definition| definition.key == undefined_key(multiple))
            });
        if found.is_some_and(|definition| definition.protected) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `NodeDelegate.isProtected()` for a node named `name` whose own type
/// names are `node_type_names`, under a parent with `parent_types`: listed
/// in a parent type's `rep:protectedChildNodes`, or matching a protected
/// residual definition of a parent type that has protected residual child
/// nodes. The root is never protected; the caller does not ask for it.
pub(crate) fn is_node_protected(
    parent_types: &[Rc<NodeType<'_>>],
    name: &str,
    node_type_names: &[String],
) -> Result<bool> {
    if parent_types.iter().any(|node_type| {
        node_type
            .protected_child_nodes
            .iter()
            .any(|listed| listed == name)
    }) {
        return Ok(true);
    }
    for node_type in parent_types {
        if !node_type.has_protected_residual_child_nodes {
            continue;
        }
        for definition in node_type.residual_child_definitions()? {
            if definition.protected && node_type_names.contains(&definition.required_type) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// `TreeUtil.getDefaultChildType`: over the parent's effective types, the
/// first `jcr:defaultPrimaryType` of all the named definitions for `name`,
/// then of all the residual ones.
pub(crate) fn default_child_type(
    parent_types: &[Rc<NodeType<'_>>],
    name: &str,
) -> Result<Option<String>> {
    for node_type in parent_types {
        for definition in node_type.named_child_definitions(name)? {
            if let Some(default) = definition.default_primary_type {
                return Ok(Some(default));
            }
        }
    }
    for node_type in parent_types {
        for definition in node_type.residual_child_definitions()? {
            if let Some(default) = definition.default_primary_type {
                return Ok(Some(default));
            }
        }
    }
    Ok(None)
}

/// A definition's `jcr:requiredType` as a property type, or `None` for
/// `UNDEFINED` (or none at all), which imposes no type.
pub(crate) fn required_property_type(definition: &PropertyDefinition) -> Option<PropertyType> {
    let required = definition.required_type.as_deref()?;
    (1..=12)
        .filter_map(PropertyType::from_tag)
        .find(|candidate| {
            crate::writer::content_edit::node_types::type_name(*candidate)
                .eq_ignore_ascii_case(required)
        })
}
