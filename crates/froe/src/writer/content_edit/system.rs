//! `/jcr:system` (`write-registration-and-blobs.md`): which of its items a
//! session may edit (§1), and the registries — namespaces (§2), node types
//! (§3), privileges (§4) — written through their registration calls, each
//! its own commit (§5), with the commit hooks those writes trigger.

mod cnd;
pub(crate) mod commit;
mod compile;
mod jcr_path;
mod memory;
mod names;
mod namespaces;
mod privileges;
pub(crate) mod registration;
mod scan;
mod stream_tokenizer;
mod templates;
mod type_diff;

#[cfg(test)]
pub(crate) mod tests;

pub(crate) use jcr_path::SessionPath;

use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::error::Result;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::model::{ContentPath, Operation};
use crate::writer::content_edit::problem::{EditError, EditResult};

/// The children of `/jcr:system` whose definitions are protected: a
/// session can edit nothing at or below them (§1.2, §1.4).
const PROTECTED_CHILDREN: [&str; 5] = [
    "jcr:versionStorage",
    "jcr:activities",
    "jcr:configurations",
    "jcr:nodeTypes",
    "rep:privileges",
];

/// The permission store, which `PermissionStoreValidatorProvider` keeps
/// unchanged.
const PERMISSION_STORE: &str = "rep:permissionStore";

/// The content root of the super-root `head`.
pub(crate) fn content_root(
    provider: &dyn SegmentProvider,
    head: RecordIdentifier,
) -> Result<NodeState<'_>> {
    NodeState::new(provider, head)
        .child_node("root")?
        .ok_or_else(|| crate::error::Error::InvalidFormat {
            details: "the super-root has no \"root\" child node".to_owned(),
        })
}

/// The Oak name a session maps the JCR name `name` to under the content
/// root `root` — `NamePathMapperImpl.getOakName` for a session without
/// local remappings — or `None` where it throws
/// `RepositoryException("Invalid jcr name …")`.
pub(crate) fn session_oak_name(root: &NodeState<'_>, name: &str) -> Result<Option<String>> {
    Ok(jcr_path::global_oak_name(
        &names::NamespaceMappings::read(root)?,
        name,
    ))
}

/// `NamePathMapperImpl.getOakPath(path)` of a session under the content
/// root `root`.
pub(crate) fn session_oak_path(root: &NodeState<'_>, path: &str) -> Result<SessionPath> {
    Ok(jcr_path::session_path(
        path,
        &names::NamespaceMappings::read(root)?,
    ))
}

/// The child `name` of `/jcr:system` below the content root `root`.
pub(crate) fn system_node<'provider>(
    root: &NodeState<'provider>,
    name: &str,
) -> Result<Option<NodeState<'provider>>> {
    match root.child_node("jcr:system")? {
        Some(system) => system.child_node(name),
        None => Ok(None),
    }
}

/// The child of `/jcr:system` that `path` is at or below.
fn system_child(path: &ContentPath) -> Option<&str> {
    let mut segments = path.segments();
    (segments.next() == Some("jcr:system"))
        .then(|| segments.next())
        .flatten()
}

fn is_protected(path: &ContentPath) -> bool {
    system_child(path).is_some_and(|child| PROTECTED_CHILDREN.contains(&child))
}

fn is_permission_store(path: &ContentPath) -> bool {
    system_child(path) == Some(PERMISSION_STORE)
}

fn protected(path: &ContentPath) -> EditError {
    EditError::rule(
        "R-system-protected",
        path.as_str(),
        "Item is protected: the definitions of version storage, activities, \
         configurations, node types and privileges below /jcr:system are protected",
    )
}

fn permission_store(path: &ContentPath) -> EditError {
    EditError::rule(
        "R-permission-store",
        path.as_str(),
        "Constraint 41: Attempt to modify permission store.",
    )
}

/// The §1.4 refusals an operation earns by the paths it names: the
/// session's protection checks on the protected subtrees, and the
/// permission store, which no commit may change.
pub(crate) fn check_operation_paths(operation: &Operation) -> EditResult<()> {
    // (path the session checks for protection, path whose subtree changes)
    let checks: Vec<(Option<ContentPath>, Option<&ContentPath>)> = match operation {
        Operation::Set { path, .. }
        | Operation::RemoveProperty { path, .. }
        | Operation::RemoveNode { path }
        | Operation::Rename { path, .. }
        | Operation::SetMixins { path, .. }
        | Operation::SetPrimaryType { path, .. }
        | Operation::Lock { path, .. }
        | Operation::Unlock { path }
        | Operation::AccessControl {
            path: Some(path), ..
        } => vec![(Some(path.clone()), Some(path))],
        Operation::AddNode { path, .. } => vec![(path.parent(), Some(path))],
        Operation::OrderBefore { path, .. } => {
            vec![(path.parent(), path.parent().as_ref().map(|_| path))]
        }
        Operation::Move { from, to } => {
            vec![(Some(from.clone()), Some(from)), (to.parent(), Some(to))]
        }
        Operation::Copy { to, .. } => vec![(to.parent(), Some(to))],
        _ => Vec::new(),
    };
    for (checked, changed) in checks {
        if let Some(checked) = checked
            && is_protected(&checked)
        {
            return Err(protected(&checked));
        }
        if let Some(changed) = changed
            && is_permission_store(changed)
        {
            let order_before_of_store = matches!(operation, Operation::OrderBefore { .. })
                && changed
                    .parent()
                    .is_some_and(|parent| !is_permission_store(&parent));
            if !order_before_of_store {
                return Err(permission_store(changed));
            }
        }
    }
    Ok(())
}

/// The §1.3–§1.4 refusals for one node a commit changed: any change at or
/// below the permission store; and, for a session's commit, any change
/// below a protected child of `/jcr:system`, or of one that existed
/// before (a protected child the session adds is accepted itself, §1.2).
pub(crate) fn check_changed_node(
    path: &ContentPath,
    existed: bool,
    registration: bool,
) -> EditResult<()> {
    if is_permission_store(path) {
        return Err(permission_store(path));
    }
    if !registration && is_protected(path) {
        let is_child_itself = path.segments().count() == 2;
        if !is_child_itself || existed {
            return Err(protected(path));
        }
    }
    Ok(())
}
