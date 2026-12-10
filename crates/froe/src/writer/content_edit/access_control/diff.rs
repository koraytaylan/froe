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

use crate::content::map::compare::{ChildChange, child_node_changes};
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
        // In the order Oak's diff reports them: a node on both sides
        // through `SegmentNodeState.compareAgainstBaseState` (map records
        // compared in hash order, a diff record's own entry last); an added
        // or deleted node's children in their enumeration order.
        let reported: Vec<ChildChange<'provider>> = match (&node.before, &node.after) {
            (Some(before), Some(after)) => child_node_changes(before, after)?,
            (None, Some(after)) => after
                .child_node_entries()?
                .into_iter()
                .map(|(name, child)| (name, None, Some(child)))
                .collect(),
            (Some(before), None) => before
                .child_node_entries()?
                .into_iter()
                .map(|(name, child)| (name, Some(child), None))
                .collect(),
            (None, None) => Vec::new(),
        };
        let children: Vec<DiffNode<'provider>> = reported
            .into_iter()
            .filter(|(name, _, _)| !name.starts_with(':'))
            .map(|(name, before, after)| DiffNode {
                path: node.path.stored_child(&name),
                before,
                after,
            })
            .collect();
        pending.extend(children.into_iter().rev());
    }
    Ok(())
}
