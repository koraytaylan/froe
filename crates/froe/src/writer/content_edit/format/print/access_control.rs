//! Printing the access-control operations, the inverse of their decoding:
//! `allow` is always printed, `restrictions` only when there are some.

use super::{push_key, push_names, push_property, push_string};
use crate::writer::content_edit::model::{
    AccessControlEntry, ContentPath, PolicyAction, PrincipalEntry, PrincipalPolicyAction,
    TypedProperty,
};

/// Appends a node-based policy operation's fields after `{"op":`.
pub(super) fn push_policy(buffer: &mut String, path: Option<&ContentPath>, action: &PolicyAction) {
    push_string(buffer, action.operation_name());
    push_optional_path(buffer, "path", path);
    match action {
        PolicyAction::AddEntry(entry) | PolicyAction::RemoveEntry(entry) => {
            push_entry_fields(buffer, entry);
        }
        PolicyAction::OrderEntry { entry, before } => {
            buffer.push(',');
            push_key(buffer, "entry");
            push_entry(buffer, entry);
            buffer.push(',');
            push_key(buffer, "before");
            match before {
                Some(before) => push_entry(buffer, before),
                None => buffer.push_str("null"),
            }
        }
        PolicyAction::SetEntries(entries) => {
            buffer.push(',');
            push_key(buffer, "entries");
            push_list(buffer, entries, push_entry);
        }
        PolicyAction::RemovePolicy => {}
    }
}

/// Appends a principal-based policy operation's fields after `{"op":`.
pub(super) fn push_principal_policy(
    buffer: &mut String,
    principal: &str,
    action: &PrincipalPolicyAction,
) {
    push_string(buffer, action.operation_name());
    buffer.push(',');
    push_key(buffer, "principal");
    push_string(buffer, principal);
    match action {
        PrincipalPolicyAction::AddEntry(entry) | PrincipalPolicyAction::RemoveEntry(entry) => {
            push_principal_entry_fields(buffer, entry);
        }
        PrincipalPolicyAction::OrderEntry { entry, before } => {
            buffer.push(',');
            push_key(buffer, "entry");
            push_principal_entry(buffer, entry);
            buffer.push(',');
            push_key(buffer, "before");
            match before {
                Some(before) => push_principal_entry(buffer, before),
                None => buffer.push_str("null"),
            }
        }
        PrincipalPolicyAction::SetEntries(entries) => {
            buffer.push(',');
            push_key(buffer, "entries");
            push_list(buffer, entries, push_principal_entry);
        }
        PrincipalPolicyAction::RemovePolicy => {}
    }
}

fn push_optional_path(buffer: &mut String, key: &str, path: Option<&ContentPath>) {
    buffer.push(',');
    push_key(buffer, key);
    match path {
        Some(path) => push_string(buffer, path.as_str()),
        None => buffer.push_str("null"),
    }
}

fn push_list<T>(buffer: &mut String, items: &[T], push: fn(&mut String, &T)) {
    buffer.push('[');
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            buffer.push(',');
        }
        push(buffer, item);
    }
    buffer.push(']');
}

fn push_entry(buffer: &mut String, entry: &AccessControlEntry) {
    let mut fields = String::new();
    push_entry_fields(&mut fields, entry);
    buffer.push('{');
    buffer.push_str(&fields[1..]);
    buffer.push('}');
}

fn push_principal_entry(buffer: &mut String, entry: &PrincipalEntry) {
    let mut fields = String::new();
    push_principal_entry_fields(&mut fields, entry);
    buffer.push('{');
    buffer.push_str(&fields[1..]);
    buffer.push('}');
}

/// An entry's fields, each preceded by a comma.
fn push_entry_fields(buffer: &mut String, entry: &AccessControlEntry) {
    buffer.push(',');
    push_key(buffer, "principal");
    push_string(buffer, &entry.principal);
    buffer.push(',');
    push_key(buffer, "allow");
    buffer.push_str(if entry.allow { "true" } else { "false" });
    push_privileges_and_restrictions(buffer, &entry.privileges, &entry.restrictions);
}

/// A principal entry's fields, each preceded by a comma.
fn push_principal_entry_fields(buffer: &mut String, entry: &PrincipalEntry) {
    push_optional_path(buffer, "effectivePath", entry.effective_path.as_ref());
    push_privileges_and_restrictions(buffer, &entry.privileges, &entry.restrictions);
}

fn push_privileges_and_restrictions(
    buffer: &mut String,
    privileges: &[String],
    restrictions: &[(String, TypedProperty)],
) {
    buffer.push(',');
    push_key(buffer, "privileges");
    push_names(buffer, privileges);
    if restrictions.is_empty() {
        return;
    }
    buffer.push(',');
    push_key(buffer, "restrictions");
    buffer.push('{');
    for (index, (name, property)) in restrictions.iter().enumerate() {
        if index > 0 {
            buffer.push(',');
        }
        push_key(buffer, name);
        push_property(buffer, property);
    }
    buffer.push('}');
}
