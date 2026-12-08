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
use crate::error::Result;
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
}

impl NodeChange<'_> {
    /// Whether any segment of the path is hidden.
    pub(crate) fn is_hidden(&self) -> bool {
        self.path.segments().any(|segment| segment.starts_with(':'))
    }
}

/// Calls `visit` for every node `changes` touch, reading the stored and the
/// written records through `provider`.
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
            })?,
            ChangeScope::Subtree => {
                if let Some(before) = before {
                    walk(&change.path, before, &mut |path, node| {
                        visit(NodeChange {
                            path,
                            before: Some(node),
                            after: None,
                        })
                    })?;
                }
                if let Some(after) = after {
                    walk(&change.path, after, &mut |path, node| {
                        visit(NodeChange {
                            path,
                            before: None,
                            after: Some(node),
                        })
                    })?;
                }
            }
        }
    }
    Ok(())
}

/// Visits `root` and every descendant, parents first, with an explicit
/// stack so a deep subtree cannot exhaust the thread's.
fn walk<'provider, E: From<crate::error::Error>>(
    path: &ContentPath,
    root: NodeState<'provider>,
    visit: &mut dyn FnMut(ContentPath, NodeState<'provider>) -> std::result::Result<(), E>,
) -> std::result::Result<(), E> {
    let mut pending = vec![(path.clone(), root)];
    while let Some((path, node)) = pending.pop() {
        let children: Result<Vec<(String, NodeState<'provider>)>> = node.child_node_entries();
        let children = children?;
        visit(path.clone(), node)?;
        for (name, child) in children.into_iter().rev() {
            pending.push((path.stored_child(&name), child));
        }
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
