//! JSON outcome for apply and the one-shot edit commands.

use std::fmt::{self, Write as _};

use super::{StagedBatch, created_records, has_writes, scope_name};

/// The `rebuilds` and `index_actions` arrays of the JSON report.
fn json_index_lifecycle(json: &mut fmt::Formatter<'_>, staged: &StagedBatch) -> fmt::Result {
    json.write_str(",\"rebuilds\":[")?;
    for (index, rebuilt) in staged.index.rebuilt.iter().enumerate() {
        if index > 0 {
            json.write_char(',')?;
        }
        write!(
            json,
            "{{\"path\":{},\"owner\":{},\"nodes_visited\":{},\"entries\":{}}}",
            json_string(&rebuilt.path),
            json_string(&rebuilt.owner),
            rebuilt.nodes_visited,
            rebuilt.entries
        )?;
    }
    json.write_str("],\"index_actions\":[")?;
    for (index, action) in staged.index.actions.iter().enumerate() {
        if index > 0 {
            json.write_char(',')?;
        }
        write!(
            json,
            "{{\"path\":{},\"action\":{}}}",
            json_string(&action.path),
            json_string(&action.action)
        )?;
    }
    json.write_char(']')
}

/// Record creation and binary values saved in the tree are separate effects.
fn json_binaries(json: &mut fmt::Formatter<'_>, staged: &StagedBatch) -> fmt::Result {
    json.write_str(",\"created_binaries\":[")?;
    for (index, identifier) in created_records(staged).enumerate() {
        if index > 0 {
            json.write_char(',')?;
        }
        json.write_str(&json_string(identifier))?;
    }
    json.write_char(']')?;
    json.write_str(",\"binaries\":[")?;
    for (index, binary) in staged.binaries.iter().enumerate() {
        if index > 0 {
            json.write_char(',')?;
        }
        write!(
            *json,
            "{{\"path\":{},\"property\":{},\"length\":{},\"crc32\":\"{:08x}\",\"blob_id\":{}}}",
            json_string(binary.path.as_str()),
            json_string(&binary.property),
            binary.length,
            binary.crc32,
            binary
                .blob_identifier
                .as_deref()
                .map_or_else(|| "null".to_owned(), json_string)
        )?;
    }
    json.write_char(']')
}

/// The JSON `users` array: what the user-management calls reported.
fn json_users(json: &mut fmt::Formatter<'_>, staged: &StagedBatch) -> fmt::Result {
    json.write_str(",\"users\":[")?;
    for (index, event) in staged.users.iter().enumerate() {
        if index > 0 {
            json.write_char(',')?;
        }
        let detail = event
            .detail
            .as_deref()
            .map_or_else(|| "null".to_owned(), json_string);
        write!(
            json,
            "{{\"kind\":{},\"id\":{},\"path\":{},\"detail\":{detail}}}",
            json_string(event.kind.name()),
            json_string(&event.id),
            json_string(&event.path)
        )?;
    }
    json.write_char(']')
}

/// The JSON `permissions` array: what `PermissionHook` wrote and removed.
fn json_permissions(json: &mut fmt::Formatter<'_>, staged: &StagedBatch) -> fmt::Result {
    json.write_str(",\"permissions\":[")?;
    for (index, change) in staged.permissions.iter().enumerate() {
        if index > 0 {
            json.write_char(',')?;
        }
        write!(
            json,
            "{{\"kind\":{},\"principal\":{},\"path\":{},\"entries\":{}}}",
            json_string(change.kind.name()),
            json_string(&change.principal),
            json_string(&change.path),
            change.entries
        )?;
    }
    json.write_char(']')
}

/// The JSON `versioning` array: what versioning did, in commit order.
fn json_versioning(json: &mut fmt::Formatter<'_>, staged: &StagedBatch) -> fmt::Result {
    json.write_str(",\"versioning\":[")?;
    for (index, event) in staged.versioning.iter().enumerate() {
        if index > 0 {
            json.write_char(',')?;
        }
        let detail = event
            .detail
            .as_deref()
            .map_or_else(|| "null".to_owned(), json_string);
        write!(
            json,
            "{{\"kind\":{},\"path\":{},\"detail\":{detail}}}",
            json_string(event.kind.name()),
            json_string(&event.path)
        )?;
    }
    json.write_char(']')
}

fn json_entries(
    json: &mut fmt::Formatter<'_>,
    entries: &[froe::writer::content_edit::IndexEntry],
) -> fmt::Result {
    for (index, entry) in entries.iter().enumerate() {
        if index > 0 {
            json.write_char(',')?;
        }
        write!(
            json,
            "[{},{}]",
            json_string(&entry.key),
            json_string(&entry.path)
        )?;
    }
    Ok(())
}

pub(super) struct JsonReport<'a> {
    pub(super) staged: &'a StagedBatch,
    pub(super) review: &'a super::EditReview,
    pub(super) published: Option<froe::segment::record::RecordIdentifier>,
    pub(super) dry_run: bool,
    pub(super) warning: Option<&'a str>,
}

impl fmt::Display for JsonReport<'_> {
    fn fmt(&self, json: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            staged,
            review,
            published,
            dry_run,
            warning,
        } = self;
        json.write_str("{")?;
        write!(
            json,
            "\"dry_run\":{dry_run},\"head_before\":\"{}\"",
            staged.head_before
        )?;
        if let Some(head) = published {
            write!(json, ",\"head_after\":\"{head}\"")?;
        } else {
            json.write_str(",\"head_after\":null")?;
        }
        // A staging record belongs to a temporary writer and cannot identify
        // the future commit. Retain the key for consumers of earlier reports.
        write!(
            json,
            ",\"would_change\":{},\"would_write_storage\":{},\"planned_head\":null",
            staged.head_after.is_some(),
            has_writes(staged)
        )?;
        json.write_str(",\"apply_warning\":")?;
        json.write_str(&warning.map_or_else(|| "null".to_owned(), json_string))?;
        json.write_str(",\"changes\":[")?;
        for (index, change) in staged.changes.iter().enumerate() {
            if index > 0 {
                json.write_char(',')?;
            }
            write!(
                json,
                "{{\"path\":{},\"change\":\"{}\"}}",
                json_string(change.path.as_str()),
                scope_name(
                    change.before.is_some(),
                    change.after.is_some(),
                    change.scope
                )
            )?;
        }
        json.write_str("],\"indexes\":[")?;
        for (index, delta) in staged.index.maintained.iter().enumerate() {
            if index > 0 {
                json.write_char(',')?;
            }
            write!(json, "{{\"path\":{},\"added\":[", json_string(&delta.path))?;
            json_entries(json, &delta.added)?;
            json.write_str("],\"removed\":[")?;
            json_entries(json, &delta.removed)?;
            json.write_str("]}")?;
        }
        json.write_str("],\"lanes\":[")?;
        for (index, (path, lane)) in staged.index.on_lane.iter().enumerate() {
            if index > 0 {
                json.write_char(',')?;
            }
            write!(
                json,
                "{{\"path\":{},\"lane\":{}}}",
                json_string(path),
                json_string(lane)
            )?;
        }
        json.write_char(']')?;
        json_index_lifecycle(json, staged)?;
        json_binaries(json, staged)?;
        json_versioning(json, staged)?;
        json_permissions(json, staged)?;
        json_users(json, staged)?;
        super::review::json(json, review)?;
        json.write_str(",\"generated\":[")?;
        for (index, value) in staged.generated.iter().enumerate() {
            if index > 0 {
                json.write_char(',')?;
            }
            write!(
                json,
                "{{\"path\":{},\"property\":{},\"kind\":{},\"value\":{}}}",
                json_string(value.path.as_str()),
                json_string(&value.property),
                json_string(value.kind.name()),
                json_string(&value.value)
            )?;
        }
        json.write_str("]}")
    }
}

fn is_bidi_format_char(character: char) -> bool {
    matches!(
        character,
        '\u{061c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
    )
}

/// A JSON string literal.
pub(super) fn json_string(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    for character in text.chars() {
        match character {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            control if control.is_control() || is_bidi_format_char(control) => {
                let _ = write!(quoted, "\\u{:04x}", control as u32);
            }
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    quoted
}
