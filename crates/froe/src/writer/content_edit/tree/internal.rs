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
