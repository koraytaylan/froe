//! The session's checked-out precondition (`write-versioning.md` §1.3,
//! §5.2): `set`, `remove-property` and `set-mixins` on a node whose
//! session walk finds a checked-in versionable node fail with
//! `VersionException` — or, in automatic versioning's trial run, record
//! that node so it is checked out first.

use crate::writer::content_edit::model::ContentPath;
use crate::writer::content_edit::problem::EditResult;
use crate::writer::content_edit::version::view::session_rule;
use crate::writer::content_edit::version::{CheckedIn, CheckedInPolicy};

use super::EditTree;

impl EditTree<'_> {
    /// What the session rule does from now on.
    pub(crate) fn set_checked_in_policy(&mut self, policy: CheckedInPolicy) {
        self.checked_in = policy;
    }

    /// The checked-in nodes the session rule recorded.
    pub(crate) fn take_checked_in(&mut self) -> Vec<CheckedIn> {
        self.checked_in.take()
    }

    /// The session rule for `property` (name and multiplicity) of the
    /// node at `path`, or for its mixins (`None`).
    pub(super) fn check_checked_out(
        &mut self,
        path: &ContentPath,
        property: Option<(&str, bool)>,
    ) -> EditResult<()> {
        let policy = &self.checked_in;
        let found = session_rule(self, &self.registry, path, property, &|node| {
            policy.assumes_checked_out(node)
        })?;
        let Some(checked_in) = found else {
            return Ok(());
        };
        let details = format!("Node {path} is checked in.");
        self.checked_in
            .fail("VersionException", path, &checked_in, details)
    }
}
