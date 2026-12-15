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

use std::collections::{HashMap, HashSet};

use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::error::Error;
use crate::segment::record::RecordIdentifier;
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

const MAX_WALK_DEPTH: usize = 1024;
const MAX_WALK_VISITS: usize = 1_000_000;

enum Step<'provider> {
    Complete {
        before: Option<RecordIdentifier>,
        after: Option<RecordIdentifier>,
    },
    Visit {
        path: ContentPath,
        before: Option<NodeState<'provider>>,
        after: Option<NodeState<'provider>>,
        walked_parent: Option<NodeState<'provider>>,
        depth: usize,
    },
}

fn enter_side(
    node: Option<&NodeState<'_>>,
    active: &mut HashSet<RecordIdentifier>,
) -> std::result::Result<Option<RecordIdentifier>, Error> {
    let Some(node) = node else {
        return Ok(None);
    };
    let record = node.record_identifier();
    if !active.insert(record) {
        return Err(Error::InvalidFormat {
            details: format!(
                "node record {record} is contained in its own subtree; the node records form a \
                 cycle"
            ),
        });
    }
    Ok(Some(record))
}

/// Visits a subtree's nodes on both sides, parents first, with an explicit
/// stack so a deep subtree cannot exhaust the thread's.
fn walk<'provider, E: From<Error>>(
    path: &ContentPath,
    before: Option<NodeState<'provider>>,
    after: Option<NodeState<'provider>>,
    visit: &mut dyn FnMut(NodeChange<'provider>) -> std::result::Result<(), E>,
) -> std::result::Result<(), E> {
    let mut active_before = HashSet::new();
    let mut active_after = HashSet::new();
    let mut visits = 0usize;
    let mut pending = vec![Step::Visit {
        path: path.clone(),
        before,
        after,
        walked_parent: None,
        depth: 0,
    }];
    while let Some(step) = pending.pop() {
        let (path, before, after, walked_parent, depth) = match step {
            Step::Complete { before, after } => {
                if let Some(record) = before {
                    active_before.remove(&record);
                }
                if let Some(record) = after {
                    active_after.remove(&record);
                }
                continue;
            }
            Step::Visit {
                path,
                before,
                after,
                walked_parent,
                depth,
            } => (path, before, after, walked_parent, depth),
        };
        if let (Some(before), Some(after)) = (&before, &after)
            && before.record_identifier() == after.record_identifier()
        {
            continue;
        }
        if depth >= MAX_WALK_DEPTH {
            return Err(E::from(Error::InvalidFormat {
                details: format!("change walk exceeds maximum depth of {MAX_WALK_DEPTH}"),
            }));
        }
        visits += 1;
        if visits > MAX_WALK_VISITS {
            return Err(E::from(Error::InvalidFormat {
                details: format!("change walk exceeds {MAX_WALK_VISITS} nodes"),
            }));
        }
        let before_id = enter_side(before.as_ref(), &mut active_before)?;
        let after_id = enter_side(after.as_ref(), &mut active_after)?;
        pending.push(Step::Complete {
            before: before_id,
            after: after_id,
        });
        let before_children: Vec<(String, NodeState<'provider>)> = match &before {
            Some(node) => node.child_node_entries()?,
            None => Vec::new(),
        };
        let after_children: Vec<(String, NodeState<'provider>)> = match &after {
            Some(node) => node.child_node_entries()?,
            None => Vec::new(),
        };
        let mut after_by_name: HashMap<&str, NodeState<'provider>> =
            HashMap::with_capacity(after_children.len());
        for (name, child) in &after_children {
            // Preserve `iter().find(...)` first-match semantics if duplicate names exist.
            after_by_name.entry(name.as_str()).or_insert(*child);
        }
        let before_names: HashSet<&str> = before_children
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        let mut children = Vec::with_capacity(before_children.len());
        for (name, child) in &before_children {
            let other = after_by_name.get(name.as_str()).copied();
            children.push(Step::Visit {
                path: path.stored_child(name),
                before: Some(*child),
                after: other,
                walked_parent: after,
                depth: depth + 1,
            });
        }
        for (name, child) in &after_children {
            if !before_names.contains(name.as_str()) {
                children.push(Step::Visit {
                    path: path.stored_child(name),
                    before: None,
                    after: Some(*child),
                    walked_parent: after,
                    depth: depth + 1,
                });
            }
        }
        visit(NodeChange {
            path,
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

    #[test]
    fn wide_node_subtree_walk_matches_20000_children_in_exact_order() {
        use std::time::Instant;

        use crate::writer::content_edit::fixture::{node, path};
        use crate::writer::content_edit::tree::{ChangeScope, ContentChange};

        let mut wide = Node::typed("nt:folder");
        for i in 0..20_000 {
            wide = wide.child(&format!("n{i:05}"), Node::typed("nt:folder"));
        }
        let (mut segments, head) = store(
            &standard_types(),
            vec![("content", Node::typed("nt:folder").child("wide", wide))],
        );
        let written = apply(
            &mut segments,
            head,
            &[
                r#"{"op":"remove-node","path":"/content/wide/n00000"}"#,
                r#"{"op":"set","path":"/content/wide/n10000","property":"p","value":{"type":"String","value":"v"}}"#,
                r#"{"op":"add-node","path":"/content/wide/n20000","primaryType":"nt:folder"}"#,
            ],
        )
        .unwrap()
        .unwrap();

        let wide_path = path("/content/wide");
        let before_wide = node(&segments, head, "/content/wide").unwrap();
        let after_wide = node(&segments, written.head, "/content/wide").unwrap();
        let expected_before_order: Vec<(String, bool, bool)> = before_wide
            .child_node_entries()
            .unwrap()
            .into_iter()
            .filter_map(|(name, _)| match name.as_str() {
                "n00000" => Some((format!("/content/wide/{name}"), true, false)),
                "n10000" => Some((format!("/content/wide/{name}"), true, true)),
                _ => None,
            })
            .collect();

        let changes = [ContentChange {
            path: wide_path,
            before: Some(before_wide.record_identifier()),
            after: Some(after_wide.record_identifier()),
            scope: ChangeScope::Subtree,
        }];
        let start = Instant::now();
        let mut seen = Vec::new();
        for_each_node_change::<crate::error::Error>(&segments, &changes, |change| {
            seen.push((
                change.path.as_str().to_owned(),
                change.before.is_some(),
                change.after.is_some(),
            ));
            Ok(())
        })
        .unwrap();
        let elapsed = start.elapsed();

        let mut expected = vec![("/content/wide".to_owned(), true, true)];
        expected.extend(expected_before_order);
        expected.push(("/content/wide/n20000".to_owned(), false, true));
        assert_eq!(seen, expected);
        assert!(
            elapsed.as_secs_f64() < 5.0,
            "20_000-child walk took too long: {elapsed:?}"
        );
    }
}
