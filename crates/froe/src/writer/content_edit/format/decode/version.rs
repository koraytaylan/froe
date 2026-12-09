//! Decoding the explicit version operations (`write-versioning.md` §5.7).
//! A version name and a label are item names: a child of the history and a
//! property of its `jcr:versionLabels`.

use super::super::json::Json;
use super::super::{Decoded, Located};
use super::{Fields, wrong_shape};
use crate::writer::content_edit::model::{Operation, VersionAction};

/// The version operation `name`, decoded from `fields`; `None` when `name`
/// is not a version operation.
pub(super) fn decode_version(name: &str, fields: &mut Fields) -> Option<Decoded<Operation>> {
    matches!(
        name,
        "checkin"
            | "checkout"
            | "checkpoint"
            | "restore"
            | "add-version-label"
            | "remove-version-label"
            | "remove-version"
    )
    .then(|| decode_action(name, fields))
}

/// The version operation `name`, which is one.
fn decode_action(name: &str, fields: &mut Fields) -> Decoded<Operation> {
    let path = fields.path("path")?;
    let action = match name {
        "checkin" => VersionAction::Checkin,
        "checkout" => VersionAction::Checkout,
        "checkpoint" => VersionAction::Checkpoint,
        "restore" => VersionAction::Restore {
            version: fields.item_name("version")?,
        },
        "add-version-label" => VersionAction::AddLabel {
            version: fields.item_name("version")?,
            label: fields.item_name("label")?,
            move_label: move_flag(fields)?,
        },
        "remove-version-label" => VersionAction::RemoveLabel {
            label: fields.item_name("label")?,
        },
        "remove-version" => VersionAction::RemoveVersion {
            version: fields.item_name("version")?,
        },
        _ => unreachable!("only version operation names reach here"),
    };
    Ok(Operation::Version { path, action })
}

/// An `add-version-label`'s optional `move`, `false` when absent.
fn move_flag(fields: &mut Fields) -> Decoded<bool> {
    let field = fields.field("move");
    match fields.take("move") {
        None => Ok(false),
        Some(Json::Boolean(flag)) => Ok(flag),
        Some(other) => Err::<bool, Located>(wrong_shape(&field, "a boolean", &other)),
    }
}
