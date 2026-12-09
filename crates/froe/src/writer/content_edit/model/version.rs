//! The explicit version operations (`write-versioning.md` §5.7): each one a
//! `VersionManager` or `VersionHistory` call on a versionable node, which
//! commits on its own.

/// What an explicit version operation does to the versionable node it
/// names.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum VersionAction {
    /// `VersionManager.checkin`: a new version of the node's state, the
    /// node left checked in.
    Checkin,
    /// `VersionManager.checkout`.
    Checkout,
    /// `VersionManager.checkpoint`: a check-in, then a check-out.
    Checkpoint,
    /// `VersionManager.restore(path, version, false)`: the node's state
    /// replaced by a version's, the node left checked in.
    Restore {
        /// The version's name in the node's history.
        version: String,
    },
    /// `VersionHistory.addVersionLabel(version, label, move)`.
    AddLabel {
        /// The version's name.
        version: String,
        /// The label.
        label: String,
        /// Whether a label already on another version moves.
        move_label: bool,
    },
    /// `VersionHistory.removeVersionLabel(label)`.
    RemoveLabel {
        /// The label.
        label: String,
    },
    /// `VersionHistory.removeVersion(version)`.
    RemoveVersion {
        /// The version's name.
        version: String,
    },
}

impl VersionAction {
    /// The operation's `op` name in the edit format.
    #[must_use]
    pub fn operation_name(&self) -> &'static str {
        match self {
            VersionAction::Checkin => "checkin",
            VersionAction::Checkout => "checkout",
            VersionAction::Checkpoint => "checkpoint",
            VersionAction::Restore { .. } => "restore",
            VersionAction::AddLabel { .. } => "add-version-label",
            VersionAction::RemoveLabel { .. } => "remove-version-label",
            VersionAction::RemoveVersion { .. } => "remove-version",
        }
    }
}
