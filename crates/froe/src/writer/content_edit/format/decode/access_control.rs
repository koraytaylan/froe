//! Decoding the access-control operations (`write-access-control.md` §5.2).
//! A `path` or `effectivePath` of `null` addresses the repository level;
//! restrictions are typed properties by name, `value` for the single-valued
//! map and `values` for the multi-valued one.

use super::super::json::Json;
use super::super::{Decoded, FormatProblem, Located};
use super::{Fields, checked_name, decode_property, name_list, wrong_shape};
use crate::writer::content_edit::model::{
    AccessControlEntry, ContentPath, Operation, PolicyAction, PrincipalEntry,
    PrincipalPolicyAction, TypedProperty,
};

/// The access-control operation `name`, decoded from `fields`; `None` when
/// `name` is not one.
pub(super) fn decode_access_control(name: &str, fields: &mut Fields) -> Option<Decoded<Operation>> {
    Some(match name {
        "add-ace" | "remove-ace" | "order-ace" | "set-acl" | "remove-acl" => {
            decode_policy_operation(name, fields)
        }
        "add-principal-entry"
        | "remove-principal-entry"
        | "order-principal-entry"
        | "set-principal-policy"
        | "remove-principal-policy" => decode_principal_operation(name, fields),
        _ => return None,
    })
}

fn decode_policy_operation(name: &str, fields: &mut Fields) -> Decoded<Operation> {
    let path = optional_path(fields, "path")?;
    let action = match name {
        "add-ace" => PolicyAction::AddEntry(entry_fields(fields)?),
        "remove-ace" => PolicyAction::RemoveEntry(entry_fields(fields)?),
        "order-ace" => {
            let entry = entry_object(&fields.field("entry"), fields.require("entry")?)?;
            let before_field = fields.field("before");
            let before = match fields.require("before")? {
                Json::Null => None,
                value => Some(entry_object(&before_field, value)?),
            };
            PolicyAction::OrderEntry { entry, before }
        }
        "set-acl" => {
            let field = fields.field("entries");
            PolicyAction::SetEntries(array(&field, fields.require("entries")?, entry_object)?)
        }
        _ => PolicyAction::RemovePolicy,
    };
    Ok(Operation::AccessControl { path, action })
}

fn decode_principal_operation(name: &str, fields: &mut Fields) -> Decoded<Operation> {
    let principal = fields.string("principal")?;
    let action = match name {
        "add-principal-entry" => PrincipalPolicyAction::AddEntry(principal_entry_fields(fields)?),
        "remove-principal-entry" => {
            PrincipalPolicyAction::RemoveEntry(principal_entry_fields(fields)?)
        }
        "order-principal-entry" => {
            let entry = principal_entry_object(&fields.field("entry"), fields.require("entry")?)?;
            let before_field = fields.field("before");
            let before = match fields.require("before")? {
                Json::Null => None,
                value => Some(principal_entry_object(&before_field, value)?),
            };
            PrincipalPolicyAction::OrderEntry { entry, before }
        }
        "set-principal-policy" => {
            let field = fields.field("entries");
            PrincipalPolicyAction::SetEntries(array(
                &field,
                fields.require("entries")?,
                principal_entry_object,
            )?)
        }
        _ => PrincipalPolicyAction::RemovePolicy,
    };
    Ok(Operation::PrincipalPolicy { principal, action })
}

/// A required field holding an absolute path or `null`.
fn optional_path(fields: &mut Fields, name: &str) -> Decoded<Option<ContentPath>> {
    let field = fields.field(name);
    match fields.require(name)? {
        Json::Null => Ok(None),
        Json::String(text) => ContentPath::parse(&text)
            .map(Some)
            .map_err(|problem| Located::at(&field, FormatProblem::InvalidPath(problem))),
        other => Err(wrong_shape(&field, "a path or null", &other)),
    }
}

fn array<T>(field: &str, value: Json, decode: fn(&str, Json) -> Decoded<T>) -> Decoded<Vec<T>> {
    let Json::Array(items) = value else {
        return Err(wrong_shape(field, "an array of entries", &value));
    };
    items
        .into_iter()
        .enumerate()
        .map(|(index, item)| decode(&format!("{field}[{index}]"), item))
        .collect()
}

fn entry_object(field: &str, value: Json) -> Decoded<AccessControlEntry> {
    let mut fields = Fields::of(value, field)?;
    let entry = entry_fields(&mut fields)?;
    fields.finish()?;
    Ok(entry)
}

fn principal_entry_object(field: &str, value: Json) -> Decoded<PrincipalEntry> {
    let mut fields = Fields::of(value, field)?;
    let entry = principal_entry_fields(&mut fields)?;
    fields.finish()?;
    Ok(entry)
}

/// An entry's `principal`, `allow`, `privileges` and optional
/// `restrictions`.
fn entry_fields(fields: &mut Fields) -> Decoded<AccessControlEntry> {
    let principal = fields.string("principal")?;
    let allow_field = fields.field("allow");
    let allow = match fields.require("allow")? {
        Json::Boolean(allow) => allow,
        other => return Err(wrong_shape(&allow_field, "a boolean", &other)),
    };
    Ok(AccessControlEntry {
        principal,
        allow,
        privileges: privileges(fields)?,
        restrictions: restrictions(fields)?,
    })
}

/// A principal entry's `effectivePath`, `privileges` and optional
/// `restrictions`.
fn principal_entry_fields(fields: &mut Fields) -> Decoded<PrincipalEntry> {
    Ok(PrincipalEntry {
        effective_path: optional_path(fields, "effectivePath")?,
        privileges: privileges(fields)?,
        restrictions: restrictions(fields)?,
    })
}

fn privileges(fields: &mut Fields) -> Decoded<Vec<String>> {
    let field = fields.field("privileges");
    name_list(&field, fields.require("privileges")?)
}

fn restrictions(fields: &mut Fields) -> Decoded<Vec<(String, TypedProperty)>> {
    let field = fields.field("restrictions");
    let Some(value) = fields.take("restrictions") else {
        return Ok(Vec::new());
    };
    let Json::Object(entries) = value else {
        return Err(wrong_shape(&field, "an object", &value));
    };
    let mut restrictions: Vec<(String, TypedProperty)> = Vec::with_capacity(entries.len());
    for (name, value) in entries {
        let restriction_field = format!("{field}.{name}");
        let name = checked_name(&restriction_field, name)?;
        restrictions.push((name, decode_property(&restriction_field, value)?));
    }
    Ok(restrictions)
}
