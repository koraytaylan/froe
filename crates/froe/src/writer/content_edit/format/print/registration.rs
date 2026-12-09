//! Printing the registration operations, the inverse of their decoding.
//! Every template field is printed, defaults included, so a printed
//! template states exactly what is registered.

use super::{push_key, push_names, push_property, push_string};
use crate::writer::content_edit::model::{
    ChildDefinitionTemplate, NodeTypeSource, NodeTypeTemplate, Operation,
    PropertyDefinitionTemplate,
};

/// Appends the fields of a registration operation after `{"op":`;
/// `false` when `operation` is not one.
pub(super) fn push_registration(buffer: &mut String, operation: &Operation) -> bool {
    match operation {
        Operation::RegisterNamespace { prefix, uri } => {
            push_string(buffer, "register-namespace");
            push_text_field(buffer, "prefix", prefix);
            push_text_field(buffer, "uri", uri);
        }
        Operation::UnregisterNamespace { prefix } => {
            push_string(buffer, "unregister-namespace");
            push_text_field(buffer, "prefix", prefix);
        }
        Operation::RegisterNodeTypes { source } => {
            push_string(buffer, "register-node-types");
            push_source(buffer, source);
        }
        Operation::UnregisterNodeTypes { names } => {
            push_string(buffer, "unregister-node-types");
            buffer.push(',');
            push_key(buffer, "names");
            push_names(buffer, names);
        }
        Operation::RegisterPrivilege {
            name,
            is_abstract,
            aggregates,
        } => {
            push_string(buffer, "register-privilege");
            push_text_field(buffer, "name", name);
            push_flag(buffer, "abstract", *is_abstract);
            buffer.push(',');
            push_key(buffer, "aggregates");
            push_names(buffer, aggregates);
        }
        _ => return false,
    }
    true
}

fn push_source(buffer: &mut String, source: &NodeTypeSource) {
    match source {
        NodeTypeSource::Cnd {
            text,
            reregister_existing,
        } => {
            push_text_field(buffer, "cnd", text);
            push_flag(buffer, "reregisterExisting", *reregister_existing);
        }
        NodeTypeSource::Templates {
            types,
            allow_update,
        } => {
            push_flag(buffer, "allowUpdate", *allow_update);
            buffer.push(',');
            push_key(buffer, "types");
            buffer.push('[');
            for (index, template) in types.iter().enumerate() {
                if index > 0 {
                    buffer.push(',');
                }
                push_type(buffer, template);
            }
            buffer.push(']');
        }
    }
}

fn push_type(buffer: &mut String, template: &NodeTypeTemplate) {
    buffer.push('{');
    push_key(buffer, "name");
    push_string(buffer, &template.name);
    buffer.push(',');
    push_key(buffer, "supertypes");
    push_names(buffer, &template.supertypes);
    push_flag(buffer, "mixin", template.mixin);
    push_flag(buffer, "orderable", template.orderable);
    push_flag(buffer, "abstract", template.is_abstract);
    push_flag(buffer, "queryable", template.queryable);
    push_optional_text(buffer, "primaryItem", template.primary_item.as_deref());
    buffer.push(',');
    push_key(buffer, "properties");
    buffer.push('[');
    for (index, property) in template.properties.iter().enumerate() {
        if index > 0 {
            buffer.push(',');
        }
        push_property_definition(buffer, property);
    }
    buffer.push_str("],");
    push_key(buffer, "children");
    buffer.push('[');
    for (index, child) in template.children.iter().enumerate() {
        if index > 0 {
            buffer.push(',');
        }
        push_child_definition(buffer, child);
    }
    buffer.push_str("]}");
}

fn push_property_definition(buffer: &mut String, definition: &PropertyDefinitionTemplate) {
    buffer.push('{');
    push_key(buffer, "name");
    push_string(buffer, &definition.name);
    push_text_field(
        buffer,
        "requiredType",
        definition
            .required_type
            .map_or("Undefined", |property_type| property_type.jcr_name()),
    );
    push_flag(buffer, "multiple", definition.multiple);
    push_flag(buffer, "mandatory", definition.mandatory);
    push_flag(buffer, "autoCreated", definition.auto_created);
    push_flag(buffer, "protected", definition.protected);
    push_text_field(
        buffer,
        "onParentVersion",
        definition.on_parent_version.name(),
    );
    push_optional_names(
        buffer,
        "valueConstraints",
        definition.value_constraints.as_deref(),
    );
    buffer.push(',');
    push_key(buffer, "defaultValues");
    match &definition.default_values {
        Some(values) => push_property(buffer, values),
        None => buffer.push_str("null"),
    }
    buffer.push(',');
    push_key(buffer, "queryOperators");
    push_names(buffer, &definition.query_operators);
    push_flag(
        buffer,
        "fullTextSearchable",
        definition.full_text_searchable,
    );
    push_flag(buffer, "queryOrderable", definition.query_orderable);
    buffer.push('}');
}

fn push_child_definition(buffer: &mut String, definition: &ChildDefinitionTemplate) {
    buffer.push('{');
    push_key(buffer, "name");
    push_string(buffer, &definition.name);
    push_optional_names(
        buffer,
        "requiredPrimaryTypes",
        definition.required_primary_types.as_deref(),
    );
    push_optional_text(
        buffer,
        "defaultPrimaryType",
        definition.default_primary_type.as_deref(),
    );
    push_flag(buffer, "sameNameSiblings", definition.same_name_siblings);
    push_flag(buffer, "mandatory", definition.mandatory);
    push_flag(buffer, "autoCreated", definition.auto_created);
    push_flag(buffer, "protected", definition.protected);
    push_text_field(
        buffer,
        "onParentVersion",
        definition.on_parent_version.name(),
    );
    buffer.push('}');
}

fn push_text_field(buffer: &mut String, key: &str, text: &str) {
    buffer.push(',');
    push_key(buffer, key);
    push_string(buffer, text);
}

fn push_flag(buffer: &mut String, key: &str, value: bool) {
    buffer.push(',');
    push_key(buffer, key);
    buffer.push_str(if value { "true" } else { "false" });
}

fn push_optional_text(buffer: &mut String, key: &str, text: Option<&str>) {
    buffer.push(',');
    push_key(buffer, key);
    match text {
        Some(text) => push_string(buffer, text),
        None => buffer.push_str("null"),
    }
}

fn push_optional_names(buffer: &mut String, key: &str, names: Option<&[String]>) {
    buffer.push(',');
    push_key(buffer, key);
    match names {
        Some(names) => push_names(buffer, names),
        None => buffer.push_str("null"),
    }
}
