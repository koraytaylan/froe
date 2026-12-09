//! Printing the explicit version operations, the inverse of their
//! decoding; `move` is always printed.

use super::{push_key, push_string};
use crate::writer::content_edit::model::{ContentPath, VersionAction};

fn push_text_field(buffer: &mut String, key: &str, text: &str) {
    buffer.push(',');
    push_key(buffer, key);
    push_string(buffer, text);
}

/// Appends a version operation's fields after `{"op":`.
pub(super) fn push_version(buffer: &mut String, path: &ContentPath, action: &VersionAction) {
    push_string(buffer, action.operation_name());
    push_text_field(buffer, "path", path.as_str());
    match action {
        VersionAction::Checkin | VersionAction::Checkout | VersionAction::Checkpoint => {}
        VersionAction::Restore { version } | VersionAction::RemoveVersion { version } => {
            push_text_field(buffer, "version", version);
        }
        VersionAction::AddLabel {
            version,
            label,
            move_label,
        } => {
            push_text_field(buffer, "version", version);
            push_text_field(buffer, "label", label);
            buffer.push(',');
            push_key(buffer, "move");
            buffer.push_str(if *move_label { "true" } else { "false" });
        }
        VersionAction::RemoveLabel { label } => push_text_field(buffer, "label", label),
    }
}
