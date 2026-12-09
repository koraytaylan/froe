//! A node type template written as the type node Oak stores
//! (`write-registration-and-blobs.md` §3.2: `NodeTypeTemplateImpl.writeTo`
//! and the item definition templates' `writeTo`), and the mapping of a
//! template's JCR names to Oak names that precedes it.

use crate::content::property::PropertyType;
use crate::writer::content_edit::model::{
    ChildDefinitionTemplate, NodeTypeTemplate, PropertyDefinitionTemplate, TypedProperty,
    TypedValue,
};
use crate::writer::content_edit::node_types::type_name;
use crate::writer::content_edit::problem::{EditError, EditResult};

use super::memory::{MemoryNode, multiple};
use super::names::NamespaceMappings;

/// The residual item name.
const RESIDUAL: &str = "*";

const PROPERTY_DEFINITION: &str = "jcr:propertyDefinition";
const CHILD_DEFINITION: &str = "jcr:childNodeDefinition";

/// `ConstraintViolationException("Invalid name: …")`.
pub(super) fn invalid_name(name: &str) -> EditError {
    EditError::rule(
        "NodeTypeManager",
        "/jcr:system/jcr:nodeTypes",
        format!("ConstraintViolationException: Invalid name: {name:?}"),
    )
}

/// `ValueFormatException` from the value factory that made a template's
/// default value.
fn invalid_value(message: &str) -> EditError {
    EditError::rule(
        "ValueFactory",
        "/jcr:system/jcr:nodeTypes",
        format!("ValueFormatException: {message}"),
    )
}

/// `template` with every name mapped to its Oak name; default values of
/// type `NAME` are mapped too, `PATH` ones mapped as the value factory
/// does ([`super::jcr_path::oak_path`]) and `URI` ones checked by
/// `java.net.URI`.
pub(super) fn resolve(
    template: &NodeTypeTemplate,
    namespaces: &NamespaceMappings,
) -> EditResult<NodeTypeTemplate> {
    let map = |name: &str| namespaces.oak_name(name).ok_or_else(|| invalid_name(name));
    let map_item = |name: &str| {
        if name == RESIDUAL {
            Ok(RESIDUAL.to_owned())
        } else {
            map(name)
        }
    };
    let mut resolved = template.clone();
    resolved.name = map(&template.name)?;
    resolved.supertypes = template
        .supertypes
        .iter()
        .map(|name| map(name))
        .collect::<EditResult<_>>()?;
    resolved.primary_item = template.primary_item.as_deref().map(map).transpose()?;
    for property in &mut resolved.properties {
        property.name = map_item(&property.name)?;
        if let Some(values) = &property.default_values {
            property.default_values = Some(resolve_values(values, namespaces)?);
        }
    }
    for child in &mut resolved.children {
        child.name = map_item(&child.name)?;
        if let Some(required) = &child.required_primary_types {
            child.required_primary_types = Some(
                required
                    .iter()
                    .map(|name| map(name))
                    .collect::<EditResult<_>>()?,
            );
        }
        child.default_primary_type = child.default_primary_type.as_deref().map(map).transpose()?;
    }
    Ok(resolved)
}

fn resolve_values(
    values: &TypedProperty,
    namespaces: &NamespaceMappings,
) -> EditResult<TypedProperty> {
    let mapped = values
        .values()
        .iter()
        .map(|value| match value {
            TypedValue::Name(name) => namespaces
                .oak_name(name)
                .map(TypedValue::Name)
                .ok_or_else(|| invalid_name(name)),
            TypedValue::Path(path) => super::jcr_path::oak_path(path, namespaces)
                .map(TypedValue::Path)
                .ok_or_else(|| invalid_value(&format!("Invalid path: {path}"))),
            TypedValue::Uri(uri) if !crate::java::is_valid_java_uri(uri) => {
                Err(invalid_value(&format!("Invalid value {uri} for type URI")))
            }
            other => Ok(other.clone()),
        })
        .collect::<EditResult<Vec<_>>>()?;
    Ok(multiple(values.property_type(), mapped))
}

/// `NodeTypeTemplateImpl.writeTo(parent, allowUpdate)` for a resolved
/// template: the type node as it stands after the call, given the node
/// stored under its name (`None` when there is none).
pub(super) fn write_type(
    existing: Option<&MemoryNode>,
    template: &NodeTypeTemplate,
    allow_update: bool,
) -> EditResult<MemoryNode> {
    let mut node = match existing {
        None => MemoryNode::typed("nt:nodeType"),
        Some(_) if !allow_update => {
            return Err(EditError::rule(
                "NodeTypeManager",
                format!("/jcr:system/jcr:nodeTypes/{}", template.name),
                format!(
                    "NodeTypeExistsException: Node type {} already exists",
                    template.name
                ),
            ));
        }
        Some(existing) => existing.clone(),
    };
    node.set_name("jcr:nodeTypeName", &template.name);
    if template.supertypes.is_empty() {
        node.remove("jcr:supertypes");
    } else {
        node.set_names("jcr:supertypes", template.supertypes.clone());
    }
    node.set_boolean("jcr:isAbstract", template.is_abstract);
    node.set_boolean("jcr:isQueryable", template.queryable);
    node.set_boolean("jcr:isMixin", template.mixin);
    node.set_boolean("jcr:hasOrderableChildNodes", template.orderable);
    match &template.primary_item {
        Some(name) => node.set_name("jcr:primaryItemName", name),
        None => node.remove("jcr:primaryItemName"),
    }
    write_definitions(
        &mut node,
        PROPERTY_DEFINITION,
        "nt:propertyDefinition",
        template.properties.iter().map(write_property_definition),
    );
    write_definitions(
        &mut node,
        CHILD_DEFINITION,
        "nt:childNodeDefinition",
        template.children.iter().map(write_child_definition),
    );
    Ok(node)
}

/// `writeItemDefinitions`: every child named `name` or `name[…` removed,
/// then one child per definition, `name`, `name[2]`, `name[3]`, …
fn write_definitions(
    node: &mut MemoryNode,
    name: &str,
    primary_type: &str,
    definitions: impl Iterator<Item = MemoryNode>,
) {
    let indexed = format!("{name}[");
    node.children
        .retain(|child, _| child != name && !child.starts_with(&indexed));
    for (position, mut definition) in definitions.enumerate() {
        definition.set_name("jcr:primaryType", primary_type);
        let child_name = if position == 0 {
            name.to_owned()
        } else {
            format!("{name}[{}]", position + 1)
        };
        node.children.insert(child_name, definition);
    }
}

/// `ItemDefinitionTemplate.writeTo`: the attributes every definition has.
fn write_item(node: &mut MemoryNode, name: &str, flags: [bool; 3], on_parent_version: &str) {
    if name != RESIDUAL {
        node.set_name("jcr:name", name);
    }
    let [auto_created, mandatory, protected] = flags;
    node.set_boolean("jcr:autoCreated", auto_created);
    node.set_boolean("jcr:mandatory", mandatory);
    node.set_boolean("jcr:protected", protected);
    node.set_string("jcr:onParentVersion", on_parent_version);
}

fn write_property_definition(definition: &PropertyDefinitionTemplate) -> MemoryNode {
    let mut node = MemoryNode::default();
    write_item(
        &mut node,
        &definition.name,
        [
            definition.auto_created,
            definition.mandatory,
            definition.protected,
        ],
        definition.on_parent_version.name(),
    );
    node.set_string(
        "jcr:requiredType",
        definition.required_type.map_or("UNDEFINED", type_name),
    );
    node.set_boolean("jcr:multiple", definition.multiple);
    node.set_boolean("jcr:isFullTextSearchable", definition.full_text_searchable);
    node.set_boolean("jcr:isQueryOrderable", definition.query_orderable);
    node.set_names(
        "jcr:availableQueryOperators",
        definition.query_operators.clone(),
    );
    if let Some(constraints) = &definition.value_constraints {
        node.set(
            "jcr:valueConstraints",
            multiple(
                PropertyType::String,
                constraints
                    .iter()
                    .cloned()
                    .map(TypedValue::String)
                    .collect(),
            ),
        );
    }
    if let Some(values) = &definition.default_values {
        // `PropertyStates.createProperty(name, values)`: the first value's
        // array type, `STRINGS` when there is none.
        let property_type = if values.values().is_empty() {
            PropertyType::String
        } else {
            values.property_type()
        };
        node.set(
            "jcr:defaultValues",
            multiple(property_type, values.values().to_vec()),
        );
    }
    node
}

fn write_child_definition(definition: &ChildDefinitionTemplate) -> MemoryNode {
    let mut node = MemoryNode::default();
    write_item(
        &mut node,
        &definition.name,
        [
            definition.auto_created,
            definition.mandatory,
            definition.protected,
        ],
        definition.on_parent_version.name(),
    );
    node.set_boolean("jcr:sameNameSiblings", definition.same_name_siblings);
    if let Some(required) = &definition.required_primary_types {
        node.set_names("jcr:requiredPrimaryTypes", required.clone());
    }
    if let Some(default) = &definition.default_primary_type {
        node.set_name("jcr:defaultPrimaryType", default);
    }
    node
}
