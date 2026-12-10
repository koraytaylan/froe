//! Overlay access for froe's own bookkeeping: the hidden index storage a
//! batch maintains, addressed by raw name segments (`:index`, keys,
//! `:references`) that no operation could name.

use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::error::Result;
use crate::segment::record::RecordIdentifier;

use super::{EditTree, EditedChild, EditedNode, NodeTypeRegistry};

impl<'provider> EditTree<'provider> {
    /// An overlay over the content root `root`, whose writing replaces the
    /// `root` child of the super-root `head`.
    pub(crate) fn over_root(
        provider: &'provider dyn SegmentProvider,
        head: RecordIdentifier,
        root: RecordIdentifier,
    ) -> Result<Self> {
        Ok(Self {
            provider,
            head,
            registry: NodeTypeRegistry::new(&NodeState::new(provider, root))?,
            root: EditedNode::stored(root),
            new_binaries_refused: false,
            batch_head: head,
            session: super::SessionBuilder::default(),
            values: crate::writer::content_edit::session::values::SessionValues::default(),
            boundary: super::SegmentState::Fresh,
            checked_in: crate::writer::content_edit::version::CheckedInPolicy::Refuse,
            users: crate::writer::content_edit::users::UserState::default(),
            java_names: super::java_names::WrittenRoots::default(),
        })
    }

    /// The overlay node at `segments`, entered into the overlay; with
    /// `create`, missing nodes on the way are added (without a primary
    /// type, as Oak's index storage nodes are).
    pub(crate) fn node_at_segments(
        &mut self,
        segments: &[&str],
        create: bool,
    ) -> Result<Option<&mut EditedNode>> {
        let provider = self.provider;
        let mut node = &mut self.root;
        for name in segments {
            if !node.children.contains_key(*name) {
                let stored = match node.base {
                    Some(base) => NodeState::new(provider, base).child_node(name)?,
                    None => None,
                };
                match stored {
                    Some(child) => {
                        node.children.insert(
                            (*name).to_owned(),
                            EditedChild::Present(Box::new(EditedNode::stored(
                                child.record_identifier(),
                            ))),
                        );
                    }
                    None if create => {
                        node.children.insert(
                            (*name).to_owned(),
                            EditedChild::Present(Box::new(EditedNode {
                                placed: true,
                                ..EditedNode::default()
                            })),
                        );
                    }
                    None => return Ok(None),
                }
            }
            if create && matches!(node.children.get(*name), Some(EditedChild::Removed)) {
                node.children.insert(
                    (*name).to_owned(),
                    EditedChild::Present(Box::new(EditedNode {
                        placed: true,
                        ..EditedNode::default()
                    })),
                );
            }
            node = match node.children.get_mut(*name) {
                Some(EditedChild::Present(child)) => child,
                _ => return Ok(None),
            };
        }
        Ok(Some(node))
    }
}

/// Every property name an overlay node carries, hidden ones included.
pub(crate) fn property_names_of(
    provider: &dyn SegmentProvider,
    node: &EditedNode,
) -> Result<Vec<String>> {
    let mut names = Vec::new();
    if let Some(base) = node.base {
        for property in NodeState::new(provider, base).stored_properties()? {
            if !matches!(node.properties.get(&property.name), Some(None)) {
                names.push(property.name);
            }
        }
    }
    for (name, change) in &node.properties {
        if change.is_some() && !names.contains(name) {
            names.push(name.clone());
        }
    }
    Ok(names)
}

/// Whether an overlay node has any child.
pub(crate) fn has_children(provider: &dyn SegmentProvider, node: &EditedNode) -> Result<bool> {
    if node
        .children
        .values()
        .any(|child| matches!(child, EditedChild::Present(_)))
    {
        return Ok(true);
    }
    match node.base {
        Some(base) => {
            for (name, _) in NodeState::new(provider, base).child_node_entries()? {
                if !node.children.contains_key(&name) {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        None => Ok(false),
    }
}

/// Removes child `name` of `parent`, whatever it is.
pub(crate) fn remove_child(
    provider: &dyn SegmentProvider,
    parent: &mut EditedNode,
    name: &str,
) -> Result<()> {
    super::detach_child(provider, parent, name)?;
    Ok(())
}

impl EditTree<'_> {
    /// Puts the written record `record` at `parent/name`, replacing
    /// whatever child of that name the overlay or the base holds: a whole
    /// storage subtree a rebuild wrote.
    pub(crate) fn graft(
        &mut self,
        parent: &[&str],
        name: &str,
        record: RecordIdentifier,
    ) -> Result<()> {
        if let Some(parent) = self.node_at_segments(parent, true)? {
            parent.children.insert(
                name.to_owned(),
                EditedChild::Present(Box::new(EditedNode {
                    base: Some(record),
                    placed: true,
                    ..EditedNode::default()
                })),
            );
        }
        Ok(())
    }
}

/// The names of the children of the overlay node at `segments`, hidden
/// ones included; empty when there is no such node.
pub(crate) fn present_child_names_at(
    tree: &mut EditTree<'_>,
    segments: &[String],
) -> Result<Vec<String>> {
    let segments: Vec<&str> = segments.iter().map(String::as_str).collect();
    let provider = tree.provider();
    match tree.node_at_segments(&segments, false)? {
        Some(node) => super::present_child_names(provider, node),
        None => Ok(Vec::new()),
    }
}

/// Removes child `name` of the overlay node at `segments`, if both exist.
pub(crate) fn remove_child_at(
    tree: &mut EditTree<'_>,
    segments: &[String],
    name: &str,
) -> Result<()> {
    let segments: Vec<&str> = segments.iter().map(String::as_str).collect();
    let provider = tree.provider();
    if let Some(node) = tree.node_at_segments(&segments, false)? {
        remove_child(provider, node, name)?;
    }
    Ok(())
}

/// The property `name` of the overlay node at `segments`, as the overlay
/// holds it; `None` when either is absent.
pub(crate) fn property_at(
    tree: &mut EditTree<'_>,
    segments: &[String],
    name: &str,
) -> Result<Option<crate::writer::content_edit::model::TypedProperty>> {
    let segments: Vec<&str> = segments.iter().map(String::as_str).collect();
    let provider = tree.provider();
    match tree.node_at_segments(&segments, false)? {
        Some(node) => super::edited_property(provider, node, name),
        None => Ok(None),
    }
}
