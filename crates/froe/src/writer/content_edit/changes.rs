//! The per-node view of a written batch: what every commit hook and index
//! editor Oak runs would be handed.
//!
//! The writer lists a subtree change once, at its root
//! ([`ChangeScope::Subtree`]). Oak's diff hands every node of an added,
//! removed, moved or copied subtree to every editor that descends, so
//! this walk expands each such change into one [`NodeChange`] per node —
//! the removed subtree's nodes at their old paths, the arrived subtree's
//! at their new ones — once, for every consumer: the refusal scan, the
//! validators and the index stage (specification §2, invariant 2).
//!
//! Hidden children are walked too: `NameValidator` sees them. Consumers
//! that Oak wraps in `VisibleEditor` skip them by path.

use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::writer::content_edit::model::ContentPath;
use crate::writer::content_edit::tree::{ChangeScope, ContentChange};

/// One node's change: its state before and after the batch at one path.
pub(crate) struct NodeChange<'provider> {
    /// The path.
    pub(crate) path: ContentPath,
    /// The node before the batch; `None` when it arrived.
    pub(crate) before: Option<NodeState<'provider>>,
    /// The node after the batch; `None` when it left.
    pub(crate) after: Option<NodeState<'provider>>,
    /// The parent's after state the walk descended from, for a node below
    /// a subtree change's root: the node Oak's editor holds as the parent,
    /// which a lookup by path can miss — two entries of one key, or a name
    /// only Java holds, whose path finds its namesake.
    pub(crate) walked_parent: Option<NodeState<'provider>>,
}

impl NodeChange<'_> {
    /// Whether any segment of the path is hidden.
    pub(crate) fn is_hidden(&self) -> bool {
        self.path.segments().any(|segment| segment.starts_with(':'))
    }
}

/// Calls `visit` for every node `changes` touch, reading the stored and the
/// written records through `provider`.
///
/// A subtree change is expanded the way Oak's diff reports it: a node that
/// exists on both sides is one change with both states (so an identifier
/// that stayed is not reported as removed and re-added), one on a single
/// side is a removal or an addition, and a subtree whose record is the same
/// on both sides is not entered at all.
pub(crate) fn for_each_node_change<'provider, E: From<crate::error::Error>>(
    provider: &'provider dyn SegmentProvider,
    changes: &[ContentChange],
    mut visit: impl FnMut(NodeChange<'provider>) -> std::result::Result<(), E>,
) -> std::result::Result<(), E> {
    for change in changes {
        let before = change.before.map(|record| NodeState::new(provider, record));
        let after = change.after.map(|record| NodeState::new(provider, record));
        match change.scope {
            ChangeScope::Node => visit(NodeChange {
                path: change.path.clone(),
                before,
                after,
                walked_parent: None,
            })?,
            ChangeScope::Subtree => walk(&change.path, before, after, &mut visit)?,
        }
    }
    Ok(())
}

type Pending<'provider> = (
    ContentPath,
    Option<NodeState<'provider>>,
    Option<NodeState<'provider>>,
    Option<NodeState<'provider>>,
);

/// Visits a subtree's nodes on both sides, parents first, with an explicit
/// stack so a deep subtree cannot exhaust the thread's.
fn walk<'provider, E: From<crate::error::Error>>(
    path: &ContentPath,
    before: Option<NodeState<'provider>>,
    after: Option<NodeState<'provider>>,
    visit: &mut dyn FnMut(NodeChange<'provider>) -> std::result::Result<(), E>,
) -> std::result::Result<(), E> {
    let mut pending: Vec<Pending<'provider>> = vec![(path.clone(), before, after, None)];
    while let Some((path, before, after, walked_parent)) = pending.pop() {
        if let (Some(before), Some(after)) = (&before, &after)
            && before.record_identifier() == after.record_identifier()
        {
            continue;
        }
        let before_children: Vec<(String, NodeState<'provider>)> = match &before {
            Some(node) => node.child_node_entries()?,
            None => Vec::new(),
        };
        let after_children: Vec<(String, NodeState<'provider>)> = match &after {
            Some(node) => node.child_node_entries()?,
            None => Vec::new(),
        };
        let mut children: Vec<Pending<'provider>> = Vec::new();
        for (name, child) in &before_children {
            let other = after_children
                .iter()
                .find(|(other, _)| other == name)
                .map(|(_, node)| *node);
            children.push((path.stored_child(name), Some(*child), other, after));
        }
        for (name, child) in &after_children {
            if !before_children.iter().any(|(other, _)| other == name) {
                children.push((path.stored_child(name), None, Some(*child), after));
            }
        }
        visit(NodeChange {
            path: path.clone(),
            before,
            after,
            walked_parent,
        })?;
        pending.extend(children.into_iter().rev());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::for_each_node_change;
    use crate::writer::content_edit::fixture::{Node, apply, standard_types, store};

    #[test]
    fn subtree_changes_expand_to_every_node_at_its_old_and_new_path() {
        let (mut store, head) = store(
            &standard_types(),
            vec![(
                "content",
                Node::typed("nt:folder")
                    .child(
                        "a",
                        Node::typed("nt:folder").child(
                            "b",
                            Node::typed("nt:folder").child(":hidden", Node::typed("nt:folder")),
                        ),
                    )
                    .child(
                        "gone",
                        Node::typed("nt:folder").child("child", Node::typed("nt:folder")),
                    )
                    .child("edited", Node::typed("nt:folder")),
            )],
        );
        let written = apply(
            &mut store,
            head,
            &[
                r#"{"op":"move","from":"/content/a","to":"/content/moved"}"#,
                r#"{"op":"remove-node","path":"/content/gone"}"#,
                r#"{"op":"set","path":"/content/edited","property":"p","value":{"type":"String","value":"v"}}"#,
            ],
        )
        .unwrap()
        .unwrap();
        let mut seen = Vec::new();
        for_each_node_change::<crate::error::Error>(&store, &written.changes, |change| {
            seen.push((
                change.path.as_str().to_owned(),
                change.before.is_some(),
                change.after.is_some(),
                change.is_hidden(),
            ));
            Ok(())
        })
        .unwrap();
        assert_eq!(
            seen,
            [
                ("/content/a".to_owned(), true, false, false),
                ("/content/a/b".to_owned(), true, false, false),
                ("/content/a/b/:hidden".to_owned(), true, false, true),
                ("/content/edited".to_owned(), true, true, false),
                ("/content/gone".to_owned(), true, false, false),
                ("/content/gone/child".to_owned(), true, false, false),
                ("/content/moved".to_owned(), false, true, false),
                ("/content/moved/b".to_owned(), false, true, false),
                ("/content/moved/b/:hidden".to_owned(), false, true, true),
            ]
        );
    }
}
