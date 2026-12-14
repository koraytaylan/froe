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

use std::collections::HashSet;

use crate::content::map::compare::{ChildChange, child_node_changes};
use crate::content::node::NodeState;
use crate::error::Error;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::model::ContentPath;
use crate::writer::content_edit::problem::{EditError, EditResult};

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

const MAX_DIFF_DEPTH: usize = 1024;
const MAX_DIFF_VISITS: usize = 1_000_000;

enum Step<'provider> {
    Complete {
        before: Option<RecordIdentifier>,
        after: Option<RecordIdentifier>,
    },
    Visit {
        node: DiffNode<'provider>,
        depth: usize,
    },
}

fn enter_side(
    node: Option<&NodeState<'_>>,
    active: &mut HashSet<RecordIdentifier>,
) -> EditResult<Option<RecordIdentifier>> {
    let Some(node) = node else {
        return Ok(None);
    };
    let record = node.record_identifier();
    if !active.insert(record) {
        return Err(EditError::Store(Error::InvalidFormat {
            details: format!(
                "node record {record} is contained in its own subtree; the node records form a \
                 cycle"
            ),
        }));
    }
    Ok(Some(record))
}

/// Walks the diff from `before` to `after`, parents first, with an
/// explicit stack.
pub(crate) fn walk<'provider>(
    before: NodeState<'provider>,
    after: NodeState<'provider>,
    mut visit: impl FnMut(&DiffNode<'provider>) -> EditResult<Descend>,
) -> EditResult<()> {
    let mut active_before = HashSet::new();
    let mut active_after = HashSet::new();
    let mut visits = 0usize;
    let mut pending = vec![Step::Visit {
        node: DiffNode {
            path: ContentPath::root(),
            before: Some(before),
            after: Some(after),
        },
        depth: 0,
    }];
    while let Some(step) = pending.pop() {
        let (node, depth) = match step {
            Step::Complete { before, after } => {
                if let Some(record) = before {
                    active_before.remove(&record);
                }
                if let Some(record) = after {
                    active_after.remove(&record);
                }
                continue;
            }
            Step::Visit { node, depth } => (node, depth),
        };
        if let (Some(before), Some(after)) = (&node.before, &node.after)
            && before.record_identifier() == after.record_identifier()
        {
            continue;
        }
        if depth >= MAX_DIFF_DEPTH {
            return Err(EditError::Store(Error::InvalidFormat {
                details: format!("access-control diff exceeds maximum depth of {MAX_DIFF_DEPTH}"),
            }));
        }
        visits += 1;
        if visits > MAX_DIFF_VISITS {
            return Err(EditError::Store(Error::InvalidFormat {
                details: format!("access-control diff exceeds {MAX_DIFF_VISITS} nodes"),
            }));
        }
        let before_id = enter_side(node.before.as_ref(), &mut active_before)?;
        let after_id = enter_side(node.after.as_ref(), &mut active_after)?;
        pending.push(Step::Complete {
            before: before_id,
            after: after_id,
        });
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
        let children: Vec<Step<'provider>> = reported
            .into_iter()
            .filter(|(name, _, _)| !name.starts_with(':'))
            .map(|(name, before, after)| Step::Visit {
                node: DiffNode {
                    path: node.path.stored_child(&name),
                    before,
                    after,
                },
                depth: depth + 1,
            })
            .collect();
        pending.extend(children.into_iter().rev());
    }
    Ok(())
}
