//! Printing the user-management operations, the inverse of their decoding:
//! optional fields only when present.

use super::{push_key, push_property, push_string};
use crate::writer::content_edit::model::{CreationPins, Password, UserAction};

/// Appends a user-management operation's fields after `{"op":`.
pub(super) fn push(buffer: &mut String, id: &str, action: &UserAction) {
    push_string(buffer, action.operation_name());
    push_field(buffer, action.identifier_field(), id);
    match action {
        UserAction::CreateUser {
            password,
            principal,
            intermediate_path,
            pins,
        } => {
            if let Some(password) = password {
                push_password(buffer, password);
            }
            push_optional(buffer, "principal", principal.as_deref());
            push_optional(buffer, "intermediatePath", intermediate_path.as_deref());
            push_pins(buffer, pins);
        }
        UserAction::CreateSystemUser {
            intermediate_path,
            pins,
        } => {
            push_optional(buffer, "intermediatePath", intermediate_path.as_deref());
            push_pins(buffer, pins);
        }
        UserAction::CreateGroup {
            principal,
            intermediate_path,
            pins,
        } => {
            push_optional(buffer, "principal", principal.as_deref());
            push_optional(buffer, "intermediatePath", intermediate_path.as_deref());
            push_pins(buffer, pins);
        }
        UserAction::AddMembers(members) | UserAction::RemoveMembers(members) => {
            buffer.push(',');
            push_key(buffer, "members");
            buffer.push('[');
            for (index, member) in members.iter().enumerate() {
                if index > 0 {
                    buffer.push(',');
                }
                push_string(buffer, member);
            }
            buffer.push(']');
        }
        UserAction::SetPassword(password) => push_password(buffer, password),
        UserAction::Disable(reason) => {
            buffer.push(',');
            push_key(buffer, "reason");
            match reason {
                Some(reason) => push_string(buffer, reason),
                None => buffer.push_str("null"),
            }
        }
        UserAction::GrantImpersonation(principal) | UserAction::RevokeImpersonation(principal) => {
            push_field(buffer, "principal", principal);
        }
        UserAction::SetProperty {
            relative_path,
            property,
        } => {
            push_field(buffer, "property", relative_path);
            buffer.push(',');
            push_key(buffer, "value");
            push_property(buffer, property);
        }
        UserAction::RemoveProperty { relative_path } => {
            push_field(buffer, "property", relative_path);
        }
        UserAction::Remove => {}
    }
}

fn push_field(buffer: &mut String, key: &str, value: &str) {
    buffer.push(',');
    push_key(buffer, key);
    push_string(buffer, value);
}

fn push_optional(buffer: &mut String, key: &str, value: Option<&str>) {
    if let Some(value) = value {
        push_field(buffer, key, value);
    }
}

fn push_password(buffer: &mut String, password: &Password) {
    match password {
        Password::Plain(plain) => push_field(buffer, "password", plain),
        Password::Hash(hash) => push_field(buffer, "passwordHash", hash),
    }
}

fn push_pins(buffer: &mut String, pins: &CreationPins) {
    push_optional(buffer, "nodeName", pins.node_name.as_deref());
    push_optional(buffer, "created", pins.created.as_deref());
    push_optional(buffer, "createdBy", pins.created_by.as_deref());
}
