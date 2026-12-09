//! Decoding the registration operations (`write-registration-and-blobs.md`
//! §2.6, §3.8, §4.5). Names stay as given: they are JCR names resolved
//! against the repository's namespaces when the operation commits, and a
//! definition's name may be the residual `*`, which no item name may be.

use super::super::json::Json;
use super::super::{Decoded, FormatProblem, Located};
use super::{Fields, decode_property, property_type_named, wrong_shape};
use crate::writer::content_edit::model::{
    ChildDefinitionTemplate, NodeTypeSource, NodeTypeTemplate, OnParentVersion, Operation,
    PropertyDefinitionTemplate,
};

/// The registration operation `name`, decoded from `fields`; `None` when
/// `name` is not a registration operation.
pub(super) fn decode_registration(name: &str, fields: &mut Fields) -> Option<Decoded<Operation>> {
    Some(match name {
        "register-namespace" => (|| {
            Ok(Operation::RegisterNamespace {
                prefix: fields.string("prefix")?,
                uri: fields.string("uri")?,
            })
        })(),
        "unregister-namespace" => fields
            .string("prefix")
            .map(|prefix| Operation::UnregisterNamespace { prefix }),
        "register-node-types" => decode_node_types(fields),
        "unregister-node-types" => {
            let field = fields.field("names");
            fields
                .require("names")
                .and_then(|names| strings(&field, names))
                .map(|names| Operation::UnregisterNodeTypes { names })
        }
        "register-privilege" => (|| {
            Ok(Operation::RegisterPrivilege {
                name: fields.string("name")?,
                is_abstract: flag(fields, "abstract", false)?,
                aggregates: optional_strings(fields, "aggregates")?.unwrap_or_default(),
            })
        })(),
        _ => return None,
    })
}

fn decode_node_types(fields: &mut Fields) -> Decoded<Operation> {
    let source = match (fields.take("cnd"), fields.take("types")) {
        (Some(Json::String(text)), None) => NodeTypeSource::Cnd {
            text,
            reregister_existing: flag(fields, "reregisterExisting", false)?,
        },
        (Some(other), None) => return Err(wrong_shape(&fields.field("cnd"), "a string", &other)),
        (None, Some(Json::Array(items))) => {
            let field = fields.field("types");
            let types = items
                .into_iter()
                .enumerate()
                .map(|(index, item)| decode_type(&format!("{field}[{index}]"), item))
                .collect::<Decoded<Vec<_>>>()?;
            NodeTypeSource::Templates {
                types,
                allow_update: flag(fields, "allowUpdate", false)?,
            }
        }
        (None, Some(other)) => {
            return Err(wrong_shape(&fields.field("types"), "an array", &other));
        }
        _ => {
            return Err(Located::at(
                "cnd",
                FormatProblem::WrongShape {
                    expected: "exactly one of cnd, types",
                },
            ));
        }
    };
    Ok(Operation::RegisterNodeTypes { source })
}

fn decode_type(field: &str, value: Json) -> Decoded<NodeTypeTemplate> {
    let mut fields = Fields::of(value, field)?;
    let defaults = NodeTypeTemplate::new("");
    let template = NodeTypeTemplate {
        name: fields.string("name")?,
        supertypes: optional_strings(&mut fields, "supertypes")?.unwrap_or_default(),
        mixin: flag(&mut fields, "mixin", defaults.mixin)?,
        orderable: flag(&mut fields, "orderable", defaults.orderable)?,
        is_abstract: flag(&mut fields, "abstract", defaults.is_abstract)?,
        queryable: flag(&mut fields, "queryable", defaults.queryable)?,
        primary_item: optional_string(&mut fields, "primaryItem")?,
        properties: items(&mut fields, "properties", decode_property_definition)?,
        children: items(&mut fields, "children", decode_child_definition)?,
    };
    fields.finish()?;
    Ok(template)
}

fn decode_property_definition(field: &str, value: Json) -> Decoded<PropertyDefinitionTemplate> {
    let mut fields = Fields::of(value, field)?;
    let name = fields.string("name")?;
    let defaults = PropertyDefinitionTemplate::new(&name);
    let required_type = match fields.take("requiredType") {
        None => defaults.required_type,
        Some(Json::String(type_name)) if type_name == "Undefined" => None,
        Some(Json::String(type_name)) => Some(property_type_named(
            &fields.field("requiredType"),
            &type_name,
        )?),
        Some(other) => {
            return Err(wrong_shape(
                &fields.field("requiredType"),
                "a type name",
                &other,
            ));
        }
    };
    let default_values = match fields.take("defaultValues") {
        None | Some(Json::Null) => None,
        Some(value) => {
            let values_field = fields.field("defaultValues");
            let property = decode_property(&values_field, value)?;
            if !property.is_multiple() {
                return Err(Located::at(
                    &values_field,
                    FormatProblem::WrongShape {
                        expected: "a multi-valued property ({\"type\":…,\"values\":[…]})",
                    },
                ));
            }
            Some(property)
        }
    };
    let template = PropertyDefinitionTemplate {
        required_type,
        multiple: flag(&mut fields, "multiple", defaults.multiple)?,
        mandatory: flag(&mut fields, "mandatory", defaults.mandatory)?,
        auto_created: flag(&mut fields, "autoCreated", defaults.auto_created)?,
        protected: flag(&mut fields, "protected", defaults.protected)?,
        on_parent_version: on_parent_version(&mut fields)?,
        value_constraints: optional_strings(&mut fields, "valueConstraints")?,
        default_values,
        query_operators: optional_strings(&mut fields, "queryOperators")?
            .unwrap_or_else(|| defaults.query_operators.clone()),
        full_text_searchable: flag(
            &mut fields,
            "fullTextSearchable",
            defaults.full_text_searchable,
        )?,
        query_orderable: flag(&mut fields, "queryOrderable", defaults.query_orderable)?,
        name,
    };
    fields.finish()?;
    Ok(template)
}

fn decode_child_definition(field: &str, value: Json) -> Decoded<ChildDefinitionTemplate> {
    let mut fields = Fields::of(value, field)?;
    let template = ChildDefinitionTemplate {
        name: fields.string("name")?,
        required_primary_types: optional_strings(&mut fields, "requiredPrimaryTypes")?,
        default_primary_type: optional_string(&mut fields, "defaultPrimaryType")?,
        same_name_siblings: flag(&mut fields, "sameNameSiblings", false)?,
        mandatory: flag(&mut fields, "mandatory", false)?,
        auto_created: flag(&mut fields, "autoCreated", false)?,
        protected: flag(&mut fields, "protected", false)?,
        on_parent_version: on_parent_version(&mut fields)?,
    };
    fields.finish()?;
    Ok(template)
}

fn on_parent_version(fields: &mut Fields) -> Decoded<OnParentVersion> {
    let field = fields.field("onParentVersion");
    match fields.take("onParentVersion") {
        None => Ok(OnParentVersion::default()),
        Some(Json::String(name)) => OnParentVersion::from_name(&name).ok_or_else(|| {
            Located::at(
                &field,
                FormatProblem::WrongShape {
                    expected: "one of COPY, VERSION, INITIALIZE, COMPUTE, IGNORE, ABORT",
                },
            )
        }),
        Some(other) => Err(wrong_shape(&field, "a string", &other)),
    }
}

/// An optional boolean field, `default` when absent.
fn flag(fields: &mut Fields, name: &str, default: bool) -> Decoded<bool> {
    match fields.take(name) {
        None => Ok(default),
        Some(Json::Boolean(value)) => Ok(value),
        Some(other) => Err(wrong_shape(&fields.field(name), "a boolean", &other)),
    }
}

/// An optional string field; absent and `null` are `None`.
fn optional_string(fields: &mut Fields, name: &str) -> Decoded<Option<String>> {
    match fields.take(name) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::String(text)) => Ok(Some(text)),
        Some(other) => Err(wrong_shape(&fields.field(name), "a string or null", &other)),
    }
}

/// An optional array of strings; absent and `null` are `None`.
fn optional_strings(fields: &mut Fields, name: &str) -> Decoded<Option<Vec<String>>> {
    let field = fields.field(name);
    match fields.take(name) {
        None | Some(Json::Null) => Ok(None),
        Some(value) => strings(&field, value).map(Some),
    }
}

fn strings(field: &str, value: Json) -> Decoded<Vec<String>> {
    let Json::Array(items) = value else {
        return Err(wrong_shape(field, "an array of strings", &value));
    };
    items
        .into_iter()
        .enumerate()
        .map(|(index, item)| match item {
            Json::String(text) => Ok(text),
            other => Err(wrong_shape(
                &format!("{field}[{index}]"),
                "a string",
                &other,
            )),
        })
        .collect()
}

/// An optional array of objects, each decoded by `decode`; absent is
/// empty.
fn items<Item>(
    fields: &mut Fields,
    name: &str,
    decode: fn(&str, Json) -> Decoded<Item>,
) -> Decoded<Vec<Item>> {
    let field = fields.field(name);
    match fields.take(name) {
        None => Ok(Vec::new()),
        Some(Json::Array(values)) => values
            .into_iter()
            .enumerate()
            .map(|(index, value)| decode(&format!("{field}[{index}]"), value))
            .collect(),
        Some(other) => Err(wrong_shape(&field, "an array", &other)),
    }
}
