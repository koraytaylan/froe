//! Versioning, as `docs/analysis/write-versioning.md` specifies it: what
//! Oak's `VersionHook` and `VersionablePathHook` write for every commit a
//! batch stands for, the explicit version operations, and froe's
//! automatic versioning — *a change on a versionable node creates a new
//! version*.
//!
//! The submodules, by section of the specification:
//!
//! * [`opv`] — on-parent-version resolution (§1.2);
//! * [`view`] — reading a node through a hook's overlay, and the shared
//!   predicates: versionable (§1.1), the two checked-out walks (§1.3);
//! * [`storage`] — the version-storage layout, `getOrCreateVersionHistory`
//!   and the root version (§2.1–§2.3), `VersionablePathHook` (§2.4), the
//!   orphaned-history cleaner (§4.3);
//! * [`frozen`] — the frozen node of a check-in (§3.4), and the frozen
//!   state `F` automatic versioning compares (§5.2);
//! * [`checkin`] — check-in, version names, successors, check-out (§3.1–
//!   §3.6), labels and version removal (§3.7–§3.8);
//! * [`restore`] — single-version restore (§3.9);
//! * [`editor`] — `VersionEditor` and the collector and cleaner over one
//!   commit's diff (§4.1–§4.6);
//! * [`operations`] — the explicit operations as the commits they stand
//!   for (§5.7);
//! * [`auto`] — which versionable nodes a batch versions, and the order of
//!   the check-outs and check-ins around its content commits (§5.2–§5.6).
//!
//! Every identifier the hooks draw is a version 4 UUID, every time the
//! batch's clock (§5.6), and each is logged with the session's generated
//! values.

pub(crate) mod auto;
mod checkin;
pub(crate) mod editor;
mod frozen;
pub(crate) mod operations;
mod opv;
mod restore;
pub(crate) mod storage;
pub(crate) mod view;

#[cfg(test)]
mod tests;

use std::cell::Cell;

use crate::writer::content_edit::model::{ContentPath, TypedProperty, TypedValue};
use crate::writer::content_edit::problem::{EditError, EditProblem};

/// `VersionConstants.VERSION_STORE_PATH`.
pub(crate) const VERSION_STORAGE: &str = "/jcr:system/jcr:versionStorage";

/// The workspace name `VersionablePathHook` keys a history's path by: the
/// Sling repository's default workspace.
pub(crate) const WORKSPACE_NAME: &str = "default";

/// `VersionConstants.VERSION_PROPERTY_NAMES` (§4.1): maintained by Oak,
/// never by the batch.
pub(crate) const VERSION_PROPERTY_NAMES: [&str; 16] = [
    "jcr:activity",
    "jcr:activityTitle",
    "jcr:baseVersion",
    "jcr:childVersionHistory",
    "jcr:configuration",
    "jcr:copiedFrom",
    "jcr:frozenMixinTypes",
    "jcr:frozenPrimaryType",
    "jcr:frozenUuid",
    "jcr:isCheckedOut",
    "jcr:mergeFailed",
    "jcr:predecessors",
    "jcr:root",
    "jcr:successors",
    "jcr:versionableUuid",
    "jcr:versionHistory",
];

/// `jcr:isCheckedOut`.
pub(crate) const IS_CHECKED_OUT: &str = "jcr:isCheckedOut";
/// `jcr:versionHistory`.
pub(crate) const VERSION_HISTORY: &str = "jcr:versionHistory";
/// `jcr:baseVersion`.
pub(crate) const BASE_VERSION: &str = "jcr:baseVersion";
/// `jcr:predecessors`.
pub(crate) const PREDECESSORS: &str = "jcr:predecessors";
/// `jcr:successors`.
pub(crate) const SUCCESSORS: &str = "jcr:successors";
/// `jcr:rootVersion`.
pub(crate) const ROOT_VERSION: &str = "jcr:rootVersion";
/// `jcr:versionLabels`.
pub(crate) const VERSION_LABELS: &str = "jcr:versionLabels";
/// `jcr:frozenNode`.
pub(crate) const FROZEN_NODE: &str = "jcr:frozenNode";
/// The prefix `VersionManagerImpl.restore` gives `jcr:baseVersion`.
pub(crate) const RESTORE_PREFIX: &str = "restore-";

/// What versioning did, as the plan and the outcome report it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VersionEventKind {
    /// A version history and its root version were created (§2.1).
    HistoryCreated,
    /// An empty history was removed with its versionable (§4.3).
    HistoryRemoved,
    /// A versionable node was checked out (§3.5).
    Checkout,
    /// A version was created (§3.1); the detail is its name.
    Checkin,
    /// A versionable node was restored (§3.9); the detail is the version.
    Restore,
    /// A label was set (§3.7); the detail is `label=version`.
    LabelAdded,
    /// A label was removed; the detail is the label.
    LabelRemoved,
    /// A version was removed (§3.8); the detail is its name.
    VersionRemoved,
}

impl VersionEventKind {
    /// The kind's name in reports.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            VersionEventKind::HistoryCreated => "history-created",
            VersionEventKind::HistoryRemoved => "history-removed",
            VersionEventKind::Checkout => "checkout",
            VersionEventKind::Checkin => "checkin",
            VersionEventKind::Restore => "restore",
            VersionEventKind::LabelAdded => "label-added",
            VersionEventKind::LabelRemoved => "label-removed",
            VersionEventKind::VersionRemoved => "version-removed",
        }
    }
}

/// One thing versioning did, in the order the commits did it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionEvent {
    /// What happened.
    pub kind: VersionEventKind,
    /// The versionable node — for a removed history, the history.
    pub path: String,
    /// The version name, label or version the event names, if any.
    pub detail: Option<String>,
}

/// A checked-in versionable node that made an edit fail: where the
/// checked-out walk stopped (§1.3, §5.2's **R**).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CheckedIn {
    /// Its path in the state the walk read.
    pub(crate) path: ContentPath,
    /// Its `jcr:uuid`, by which automatic versioning tracks it.
    pub(crate) identifier: Option<String>,
}

/// What a read-only failure does: fails the commit with Oak's code, or —
/// in the trial run of automatic versioning — is recorded so the node can
/// be checked out first, the edit then proceeding as if it had been.
#[derive(Debug, Default)]
pub(crate) enum CheckedInPolicy {
    /// Fail with Oak's code.
    #[default]
    Refuse,
    /// Record the checked-in node and carry on.
    Collect(Vec<CheckedIn>),
}

impl CheckedInPolicy {
    /// Records `checked_in`, or returns the refusal `code` raises.
    pub(crate) fn fail(
        &mut self,
        code: &'static str,
        path: &ContentPath,
        checked_in: &CheckedIn,
        details: String,
    ) -> crate::writer::content_edit::problem::EditResult<()> {
        match self {
            CheckedInPolicy::Refuse => Err(EditError::refused(EditProblem::CheckedIn {
                code,
                path: path.as_str().to_owned(),
                checked_in: checked_in.path.as_str().to_owned(),
                details,
            })),
            CheckedInPolicy::Collect(found) => {
                if !found.contains(checked_in) {
                    found.push(checked_in.clone());
                }
                Ok(())
            }
        }
    }

    /// Whether the policy records rather than fails.
    pub(crate) fn collects(&self) -> bool {
        matches!(self, CheckedInPolicy::Collect(_))
    }

    /// Whether `checked_in` was recorded: the walk then treats it as
    /// checked out.
    pub(crate) fn assumes_checked_out(&self, path: &ContentPath) -> bool {
        match self {
            CheckedInPolicy::Refuse => false,
            CheckedInPolicy::Collect(found) => found.iter().any(|node| node.path == *path),
        }
    }

    /// The recorded nodes.
    pub(crate) fn take(&mut self) -> Vec<CheckedIn> {
        match self {
            CheckedInPolicy::Refuse => Vec::new(),
            CheckedInPolicy::Collect(found) => std::mem::take(found),
        }
    }
}

/// The batch's clock for `jcr:created` (§5.6): one reading `t` for every
/// root version, and strictly increasing check-in times
/// `t_k = max(t_{k−1} + 1, created(base version) + 1, t)`.
#[derive(Clone, Debug)]
pub(crate) struct VersionClock {
    start: i64,
    offset_minutes: i32,
    last: Cell<i64>,
}

impl VersionClock {
    /// A clock reading `start` (epoch milliseconds) in the zone
    /// `offset_minutes` east of UTC.
    pub(crate) fn new(start: i64, offset_minutes: i32) -> Self {
        Self {
            start,
            offset_minutes,
            last: Cell::new(start),
        }
    }

    /// The zone dates are written in.
    pub(crate) fn offset_minutes(&self) -> i32 {
        self.offset_minutes
    }

    /// The time of a root version.
    pub(crate) fn root_version_time(&self) -> i64 {
        self.start
    }

    /// The time of the next check-in, whose base version was created at
    /// `base_created` (epoch milliseconds) when known.
    pub(crate) fn check_in_time(&self, base_created: Option<i64>) -> i64 {
        let mut time = self.last.get().saturating_add(1).max(self.start);
        if let Some(base) = base_created {
            time = time.max(base.saturating_add(1));
        }
        self.last.set(time);
        time
    }
}

/// A single `REFERENCE`.
pub(crate) fn reference(identifier: &str) -> TypedProperty {
    TypedProperty::single(TypedValue::Reference(identifier.to_owned()))
}

/// A `REFERENCES` list, possibly empty.
pub(crate) fn references(identifiers: &[String]) -> TypedProperty {
    TypedProperty::multiple(
        crate::content::property::PropertyType::Reference,
        identifiers
            .iter()
            .map(|identifier| TypedValue::Reference(identifier.clone()))
            .collect(),
    )
    .unwrap_or_else(|_| unreachable!("every value is a REFERENCE"))
}

/// A single `STRING`.
pub(crate) fn string(text: &str) -> TypedProperty {
    TypedProperty::single(TypedValue::String(text.to_owned()))
}

/// A single `NAME`.
pub(crate) fn name(text: &str) -> TypedProperty {
    TypedProperty::single(TypedValue::Name(text.to_owned()))
}

/// A single `BOOLEAN`.
pub(crate) fn boolean(value: bool) -> TypedProperty {
    TypedProperty::single(TypedValue::Boolean(value))
}

/// The text of every value of `property`, as `getValue(STRING)` reads
/// each.
pub(crate) fn texts(property: &TypedProperty) -> Vec<String> {
    property.values().iter().map(value_text).collect()
}

/// One value's text, as `getValue(STRING)` reads it.
pub(crate) fn value_text(value: &TypedValue) -> String {
    match value {
        TypedValue::String(text)
        | TypedValue::Date(text)
        | TypedValue::Name(text)
        | TypedValue::Path(text)
        | TypedValue::Reference(text)
        | TypedValue::WeakReference(text)
        | TypedValue::Uri(text)
        | TypedValue::Decimal(text) => text.clone(),
        TypedValue::Long(number) => number.to_string(),
        TypedValue::Double(number) => crate::content::property::double_to_text(*number),
        TypedValue::Boolean(truth) => truth.to_string(),
        TypedValue::Binary(_) => String::new(),
    }
}

/// The text of a single-valued property, as `getValue(STRING)` reads it;
/// `None` for a multi-valued one.
pub(crate) fn single_text(property: &TypedProperty) -> Option<String> {
    match (property.is_multiple(), property.values()) {
        (false, [value]) => Some(value_text(value)),
        _ => None,
    }
}

/// `java.lang.NullPointerException`.
pub(crate) const NULL_POINTER_EXCEPTION: &str = "NullPointerException";
/// `java.lang.IllegalStateException`.
pub(crate) const ILLEGAL_STATE_EXCEPTION: &str = "IllegalStateException";
/// `java.lang.IllegalArgumentException`.
pub(crate) const ILLEGAL_ARGUMENT_EXCEPTION: &str = "IllegalArgumentException";

/// A runtime exception Oak's version code throws out of the commit
/// (`write-versioning.md` §7), named as Java names it, with Oak's message
/// where it has one: the commit fails, and froe refuses the batch with
/// that name.
pub(crate) fn oak_runtime_failure(
    path: &ContentPath,
    exception: &'static str,
    details: impl Into<String>,
) -> EditError {
    EditError::rule(exception, path.as_str(), details)
}

/// `Utils.uuidFromNode` on a node without `jcr:uuid`:
/// `IllegalArgumentException("Not referenceable")`.
pub(crate) fn not_referenceable(path: &ContentPath) -> EditError {
    oak_runtime_failure(path, ILLEGAL_ARGUMENT_EXCEPTION, "Not referenceable")
}

/// The dereference of a missing property or lookup result
/// (`getProperty(…).getValue(…)`, `PathUtils.getName(null)`): a
/// `NullPointerException`, described by what was missing.
pub(crate) fn null_pointer(path: &ContentPath, details: impl Into<String>) -> EditError {
    oak_runtime_failure(path, NULL_POINTER_EXCEPTION, details)
}

/// A state froe's own version code never leaves — a node it just wrote or
/// read being gone, a call it splits arriving whole. No input reaches it,
/// so it is not a refusal: it reports a broken invariant of froe.
pub(crate) fn internal_failure(path: &ContentPath, details: &str) -> EditError {
    EditError::Store(crate::error::Error::InvalidFormat {
        details: format!("internal error in froe's version code at {path}: {details}"),
    })
}

/// The path of the child `name` of `parent`, whatever the name.
pub(crate) fn child_path(parent: &ContentPath, name: &str) -> ContentPath {
    parent.stored_child(name)
}

/// Whether `path` is at or below version storage.
pub(crate) fn is_in_version_storage(path: &ContentPath) -> bool {
    let mut segments = path.segments();
    segments.next() == Some("jcr:system") && segments.next() == Some("jcr:versionStorage")
}
