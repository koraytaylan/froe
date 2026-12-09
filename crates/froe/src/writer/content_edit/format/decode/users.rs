//! Decoding the user-management operations (`write-user-management.md`
//! §9). An authorizable is named by `id` (`group` for the membership
//! operations); a password is `password` (plaintext) or `passwordHash` (the
//! configured hash shape), never both; the creation pins are optional.

use super::super::json::Json;
use super::super::{Decoded, FormatProblem, Located};
use super::{Fields, decode_property, wrong_shape};
use crate::writer::content_edit::model::{
    CreationPins, Operation, Password, UserAction, is_configured_password_hash, is_random_node_name,
};
use crate::writer::content_edit::session::values::parse_now;

/// The user-management operation `name`, decoded from `fields`; `None`
/// when `name` is not one.
pub(super) fn decode_users(name: &str, fields: &mut Fields) -> Option<Decoded<Operation>> {
    let decoded = match name {
        "create-user" | "create-system-user" | "create-group" => decode_creation(name, fields),
        "add-members" | "remove-members" => decode_membership(name, fields),
        "set-password" | "disable-user" | "grant-impersonation" | "revoke-impersonation" => {
            decode_user_call(name, fields)
        }
        "set-authorizable-property" | "remove-authorizable-property" | "remove-authorizable" => {
            decode_authorizable_call(name, fields)
        }
        _ => return None,
    };
    Some(decoded)
}

fn decode_creation(name: &str, fields: &mut Fields) -> Decoded<Operation> {
    let id = fields.string("id")?;
    let action = match name {
        "create-user" => UserAction::CreateUser {
            password: optional_password(fields)?,
            principal: optional_string(fields, "principal")?,
            intermediate_path: optional_string(fields, "intermediatePath")?,
            pins: pins(fields)?,
        },
        "create-system-user" => UserAction::CreateSystemUser {
            intermediate_path: optional_string(fields, "intermediatePath")?,
            pins: pins(fields)?,
        },
        _ => UserAction::CreateGroup {
            principal: optional_string(fields, "principal")?,
            intermediate_path: optional_string(fields, "intermediatePath")?,
            pins: pins(fields)?,
        },
    };
    Ok(Operation::UserManagement { id, action })
}

fn decode_membership(name: &str, fields: &mut Fields) -> Decoded<Operation> {
    let id = fields.string("group")?;
    let field = fields.field("members");
    let Json::Array(items) = fields.require("members")? else {
        return Err(Located::at(
            &field,
            FormatProblem::WrongShape {
                expected: "an array of IDs",
            },
        ));
    };
    let mut members = Vec::with_capacity(items.len());
    for (index, item) in items.into_iter().enumerate() {
        let item_field = format!("{field}[{index}]");
        match item {
            Json::String(member) if !member.is_empty() => members.push(member),
            other => return Err(wrong_shape(&item_field, "a non-empty ID", &other)),
        }
    }
    let action = if name == "add-members" {
        UserAction::AddMembers(members)
    } else {
        UserAction::RemoveMembers(members)
    };
    Ok(Operation::UserManagement { id, action })
}

fn decode_user_call(name: &str, fields: &mut Fields) -> Decoded<Operation> {
    let id = fields.string("id")?;
    let action = match name {
        "set-password" => match optional_password(fields)? {
            Some(password) => UserAction::SetPassword(password),
            None => {
                return Err(Located::at(
                    &fields.field("password"),
                    FormatProblem::MissingField,
                ));
            }
        },
        "disable-user" => {
            let field = fields.field("reason");
            match fields.require("reason")? {
                Json::Null => UserAction::Disable(None),
                Json::String(reason) => UserAction::Disable(Some(reason)),
                other => return Err(wrong_shape(&field, "a string or null", &other)),
            }
        }
        "grant-impersonation" => UserAction::GrantImpersonation(fields.string("principal")?),
        _ => UserAction::RevokeImpersonation(fields.string("principal")?),
    };
    Ok(Operation::UserManagement { id, action })
}

fn decode_authorizable_call(name: &str, fields: &mut Fields) -> Decoded<Operation> {
    let id = fields.string("id")?;
    let action = match name {
        "set-authorizable-property" => UserAction::SetProperty {
            relative_path: relative_path(fields)?,
            property: decode_property(&fields.field("value"), fields.require("value")?)?,
        },
        "remove-authorizable-property" => UserAction::RemoveProperty {
            relative_path: relative_path(fields)?,
        },
        _ => UserAction::Remove,
    };
    Ok(Operation::UserManagement { id, action })
}

/// A `property` path relative to the authorizable: not empty, not
/// absolute (`AuthorizablePropertiesImpl.getOakPath`).
fn relative_path(fields: &mut Fields) -> Decoded<String> {
    let field = fields.field("property");
    let text = fields.string("property")?;
    if text.is_empty() || text.starts_with('/') {
        return Err(Located::at(
            &field,
            FormatProblem::WrongShape {
                expected: "a relative path",
            },
        ));
    }
    Ok(text)
}

/// An optional string field.
fn optional_string(fields: &mut Fields, name: &str) -> Decoded<Option<String>> {
    let field = fields.field(name);
    match fields.take(name) {
        None => Ok(None),
        Some(Json::String(text)) => Ok(Some(text)),
        Some(other) => Err(wrong_shape(&field, "a string", &other)),
    }
}

/// The optional `password` or `passwordHash`, at most one of them.
fn optional_password(fields: &mut Fields) -> Decoded<Option<Password>> {
    let plain = optional_string(fields, "password")?;
    let hash_field = fields.field("passwordHash");
    let hash = optional_string(fields, "passwordHash")?;
    match (plain, hash) {
        (Some(_), Some(_)) => Err(Located::at(&hash_field, FormatProblem::UnknownField)),
        (Some(plain), None) => Ok(Some(Password::Plain(plain))),
        (None, Some(hash)) if is_configured_password_hash(&hash) => Ok(Some(Password::Hash(hash))),
        (None, Some(_)) => Err(Located::at(
            &hash_field,
            FormatProblem::WrongShape {
                expected: "a hash {SHA-256}<16 hex>-1000-<64 hex>",
            },
        )),
        (None, None) => Ok(None),
    }
}

/// The optional `nodeName`, `created` and `createdBy` pins (§8.3).
fn pins(fields: &mut Fields) -> Decoded<CreationPins> {
    let name_field = fields.field("nodeName");
    let node_name = optional_string(fields, "nodeName")?;
    if let Some(name) = &node_name
        && !is_random_node_name(name)
    {
        return Err(Located::at(
            &name_field,
            FormatProblem::WrongShape {
                expected: "21 characters of A-Z, a-z, 0-9, - and _",
            },
        ));
    }
    let created_field = fields.field("created");
    let created = optional_string(fields, "created")?;
    if let Some(created) = &created
        && parse_now(created).is_none()
    {
        return Err(Located::at(
            &created_field,
            FormatProblem::WrongShape {
                expected: "a date as Jackrabbit's ISO8601.format writes it",
            },
        ));
    }
    Ok(CreationPins {
        node_name,
        created,
        created_by: optional_string(fields, "createdBy")?,
    })
}
