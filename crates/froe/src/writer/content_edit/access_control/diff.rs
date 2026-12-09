//! The commit's diff as `PermissionHook` and the access-control
//! validators see it: `after.compareAgainstBaseState(before)` from the
//! root, every hidden child skipped (`VisibleValidator`, the hook's own
//! hidden-name check), a subtree whose record is the same on both sides
//! not entered, and an added or deleted subtree reported node by node
//! when the visitor descends.
//!
//! Unlike the change list the writer reports, this diff passes through
//! every node on the way to a change — an ACL whose entry changed is
//! reported changed, as Oak's diff reports it.

use std::collections::{HashMap, HashSet};

use crate::content::node::NodeState;
use crate::writer::content_edit::model::ContentPath;
use crate::writer::content_edit::problem::EditResult;

/// Whether the walk goes below a reported node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Descend {
    Into,
    Skip,
}

/// One reported node: its path and its states before and after the
/// commit (`None` on the side where it does not exist). The root is
/// reported with both states.
pub(crate) struct DiffNode<'provider> {
    pub(crate) path: ContentPath,
    pub(crate) before: Option<NodeState<'provider>>,
    pub(crate) after: Option<NodeState<'provider>>,
}

type Pending<'provider> = DiffNode<'provider>;

/// Walks the diff from `before` to `after`, parents first, with an
/// explicit stack.
pub(crate) fn walk<'provider>(
    before: NodeState<'provider>,
    after: NodeState<'provider>,
    mut visit: impl FnMut(&DiffNode<'provider>) -> EditResult<Descend>,
) -> EditResult<()> {
    let mut pending: Vec<Pending<'provider>> = vec![DiffNode {
        path: ContentPath::root(),
        before: Some(before),
        after: Some(after),
    }];
    while let Some(node) = pending.pop() {
        if let (Some(before), Some(after)) = (&node.before, &node.after)
            && before.record_identifier() == after.record_identifier()
        {
            continue;
        }
        if visit(&node)? == Descend::Skip {
            continue;
        }
        let before_children = match &node.before {
            Some(state) => state.child_node_entries()?,
            None => Vec::new(),
        };
        let after_children = match &node.after {
            Some(state) => state.child_node_entries()?,
            None => Vec::new(),
        };
        let before_by_name: HashMap<&str, NodeState<'provider>> = before_children
            .iter()
            .map(|(name, state)| (name.as_str(), *state))
            .collect();
        let after_names: HashSet<&str> = after_children
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        let mut children = Vec::new();
        for (name, child) in &after_children {
            if name.starts_with(':') {
                continue;
            }
            let before = before_by_name.get(name.as_str()).copied();
            children.push(DiffNode {
                path: node.path.stored_child(name),
                before,
                after: Some(*child),
            });
        }
        for (name, child) in &before_children {
            if name.starts_with(':') || after_names.contains(name.as_str()) {
                continue;
            }
            children.push(DiffNode {
                path: node.path.stored_child(name),
                before: Some(*child),
                after: None,
            });
        }
        pending.extend(children.into_iter().rev());
    }
    Ok(())
}
