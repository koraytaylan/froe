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
            quoted_json(&rebuilt.path),
            quoted_json(&rebuilt.owner),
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
            quoted_json(&action.path),
            quoted_json(&action.action)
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
        write!(json, "{}", quoted_json(identifier))?;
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
            quoted_json(binary.path.as_str()),
            quoted_json(&binary.property),
            binary.length,
            binary.crc32,
            OptionalJson(binary.blob_identifier.as_deref())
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
        let detail = OptionalJson(event.detail.as_deref());
        write!(
            json,
            "{{\"kind\":{},\"id\":{},\"path\":{},\"detail\":{detail}}}",
            quoted_json(event.kind.name()),
            quoted_json(&event.id),
            quoted_json(&event.path)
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
            quoted_json(change.kind.name()),
            quoted_json(&change.principal),
            quoted_json(&change.path),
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
        let detail = OptionalJson(event.detail.as_deref());
        write!(
            json,
            "{{\"kind\":{},\"path\":{},\"detail\":{detail}}}",
            quoted_json(event.kind.name()),
            quoted_json(&event.path)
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
            quoted_json(&entry.key),
            quoted_json(&entry.path)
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
        write!(json, "{}", OptionalJson(*warning))?;
        json.write_str(",\"changes\":[")?;
        for (index, change) in staged.changes.iter().enumerate() {
            if index > 0 {
                json.write_char(',')?;
            }
            write!(
                json,
                "{{\"path\":{},\"change\":\"{}\"}}",
                quoted_json(change.path.as_str()),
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
            write!(json, "{{\"path\":{},\"added\":[", quoted_json(&delta.path))?;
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
                quoted_json(path),
                quoted_json(lane)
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
                quoted_json(value.path.as_str()),
                quoted_json(&value.property),
                quoted_json(value.kind.name()),
                quoted_json(&value.value)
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

/// A JSON string literal, escaping into the destination without allocating.
pub(super) fn quoted_json(text: &str) -> impl fmt::Display + '_ {
    QuotedJson(text)
}

struct QuotedJson<'a>(&'a str);

impl fmt::Display for QuotedJson<'_> {
    fn fmt(&self, json: &mut fmt::Formatter<'_>) -> fmt::Result {
        json.write_char('"')?;
        let mut start = 0;
        for (index, character) in self.0.char_indices() {
            let escape = match character {
                '"' => Some("\\\""),
                '\\' => Some("\\\\"),
                '\n' => Some("\\n"),
                '\r' => Some("\\r"),
                '\t' => Some("\\t"),
                control if control.is_control() || is_bidi_format_char(control) => None,
                _ => continue,
            };
            json.write_str(&self.0[start..index])?;
            if let Some(escape) = escape {
                json.write_str(escape)?;
            } else {
                write!(json, "\\u{:04x}", character as u32)?;
            }
            start = index + character.len_utf8();
        }
        json.write_str(&self.0[start..])?;
        json.write_char('"')
    }
}

struct OptionalJson<'a>(Option<&'a str>);

impl fmt::Display for OptionalJson<'_> {
    fn fmt(&self, json: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(text) => quoted_json(text).fmt(json),
            None => json.write_str("null"),
        }
    }
}

/// An owned JSON string literal, for constructing one-shot edit input.
pub(super) fn json_string(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    write!(quoted, "{}", quoted_json(text)).expect("formatting a String cannot fail");
    quoted
}
