//! The overlay writes the access-control manager makes through the
//! session's root (`write-access-control.md` §2.5, §4.3): a raw mixin
//! append, `TreeUtil.addChild`'s three-argument form with the parent's
//! `:childOrder`, the removal of a policy node, and a node rewritten to
//! exactly the content a fresh `addChild` and its property writes leave.
//!
//! Oak's `setPolicy` removes every entry and adds them again; a rewrite
//! that reproduces the stored content node for node leaves no diff. Here
//! each node is brought in place to its new content, so an unchanged entry
//! stays unchanged and a changed one is a changed node, exactly as Oak's
//! diff reports the remove-and-add.

use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::error::Result;
use crate::writer::content_edit::access_control::Item;
use crate::writer::content_edit::model::{ContentPath, TypedProperty};
use crate::writer::content_edit::node_types::NodeTypeRegistry;
use crate::writer::content_edit::problem::EditResult;

use super::child_order::{append_to_child_order, remove_from_child_order};
use super::internal::property_names_of;
use super::session::{Supplied, add_mixin};
use super::{
    EditTree, EditedChild, EditedNode, NodeView, detach_child, edited_property, existing_in,
    mixin_property_of, mixins_of, present_child_names, primary_type_of, set_mixin_property,
    set_primary_type_of, set_property,
};

/// The content a policy write leaves at one node: its primary type, its
/// properties (a `:childOrder` among them when the node has one) and its
/// children, nothing else.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PolicyNode {
    pub(crate) primary_type: String,
    pub(crate) properties: Vec<(String, TypedProperty)>,
    pub(crate) children: Vec<(String, PolicyNode)>,
}

/// Which children a rewrite replaces: an ACL's visible ones
/// (`getChildren()`, hidden ones untouched), or all of a fresh node's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Replaced {
    Visible,
    All,
}

impl<'provider> EditTree<'provider> {
    /// The session's node type registry.
    pub(crate) fn registry(&self) -> &NodeTypeRegistry<'provider> {
        &self.registry
    }

    /// The node at `path` as the session sees it, read for the
    /// access-control code; `None` when it does not exist.
    pub(crate) fn item(&self, path: &ContentPath) -> EditResult<Option<Item>> {
        Ok(match self.view(path)? {
            None => None,
            Some(NodeView::Stored(state)) => Some(Item::of_state(&state)?),
            Some(NodeView::Edited(node)) => Some(edited_item(self.provider, node)?),
        })
    }

    /// The visible children of the node at `path`, in `getChildren()`
    /// order.
    pub(crate) fn visible_child_names(&self, path: &ContentPath) -> EditResult<Vec<String>> {
        Ok(self
            .child_names(path)?
            .into_iter()
            .filter(|name| !name.starts_with(':'))
            .collect())
    }

    /// `createAclTree`'s mixin write: `mixin` appended to `jcr:mixinTypes`
    /// as a raw property write — no autocreation, no redundancy check.
    pub(crate) fn append_mixin_raw(&mut self, path: &ContentPath, mixin: &str) -> EditResult<()> {
        self.session.update(path);
        let provider = self.provider;
        let node = existing_in(provider, &mut self.root, path)?;
        let mut mixins = mixin_property_of(provider, node)?.unwrap_or_default();
        mixins.push(mixin.to_owned());
        set_mixin_property(provider, node, Some(mixins))?;
        Ok(())
    }

    /// `TreeUtil.addMixin` through the session, as the principal-based
    /// manager calls it.
    pub(crate) fn add_mixin_checked(&mut self, path: &ContentPath, mixin: &str) -> EditResult<()> {
        let provider = self.provider;
        let (mut session, root) = self.session_parts();
        let node = existing_in(provider, root, path)?;
        add_mixin(&mut session, node, path, mixin, &Supplied::none())
    }

    /// Whether the node at `path` is of `type_name` through its primary
    /// type or a mixin (`isNodeType`).
    pub(crate) fn is_node_of_type(&self, path: &ContentPath, type_name: &str) -> EditResult<bool> {
        match self.item(path)? {
            Some(item) => Ok(item.is_of_type(&self.registry, type_name)?),
            None => Ok(false),
        }
    }

    /// `TreeUtil.addChild(parent, name, type)` when the child is missing —
    /// the parent's `:childOrder` gets the name — then the child rewritten
    /// to `content`'s type and properties with its visible children
    /// replaced (`setPolicy` on an existing ACL keeps the node and replaces
    /// its children).
    pub(crate) fn write_acl(
        &mut self,
        parent_path: &ContentPath,
        name: &str,
        content: &PolicyNode,
    ) -> EditResult<()> {
        let path = parent_path.stored_child(name);
        if !self.exists(&path)? {
            self.add_bare_child(parent_path, name)?;
        }
        self.session.update(&path);
        let provider = self.provider;
        let node = existing_in(provider, &mut self.root, &path)?;
        for (property, value) in &content.properties {
            set_property(provider, node, property, Some(value.clone()))?;
        }
        if primary_type_of(provider, node)?.is_none() {
            set_primary_type_of(provider, node, &content.primary_type)?;
        }
        replace_children(provider, node, &content.children, Replaced::Visible)?;
        Ok(())
    }

    /// `child.remove()` followed by `TreeUtil.addChild(parent, name, type)`
    /// and the writes `content` lists: the node at `parent/name` holds
    /// exactly `content`, and moves to the end of the parent's
    /// `:childOrder`.
    pub(crate) fn write_fresh_child(
        &mut self,
        parent_path: &ContentPath,
        name: &str,
        content: &PolicyNode,
    ) -> EditResult<()> {
        let path = parent_path.stored_child(name);
        if self.exists(&path)? {
            self.session.update(&path);
            let provider = self.provider;
            let parent = existing_in(provider, &mut self.root, parent_path)?;
            append_to_child_order(provider, &mut self.session, parent, parent_path, name)?;
        } else {
            self.add_bare_child(parent_path, name)?;
        }
        self.session.update(&path);
        let provider = self.provider;
        let node = existing_in(provider, &mut self.root, &path)?;
        rewrite(provider, node, content)?;
        Ok(())
    }

    /// `tree.remove()` of the node at `path`: the parent's `:childOrder`
    /// loses the name.
    pub(crate) fn remove_policy_node(&mut self, path: &ContentPath) -> EditResult<()> {
        let (parent_path, name) = Self::split(path)?;
        self.session.update(path);
        let provider = self.provider;
        let parent = existing_in(provider, &mut self.root, &parent_path)?;
        detach_child(provider, parent, &name)?;
        remove_from_child_order(provider, &mut self.session, parent, &parent_path, &name)?;
        Ok(())
    }

    /// `parent.addChild(name)`: an empty node, the parent's `:childOrder`
    /// updated.
    fn add_bare_child(&mut self, parent_path: &ContentPath, name: &str) -> EditResult<()> {
        let path = parent_path.stored_child(name);
        self.session.update(&path);
        let provider = self.provider;
        let parent = existing_in(provider, &mut self.root, parent_path)?;
        append_to_child_order(provider, &mut self.session, parent, parent_path, name)?;
        parent.children.insert(
            name.to_owned(),
            EditedChild::Present(Box::new(EditedNode {
                placed: true,
                ..EditedNode::default()
            })),
        );
        Ok(())
    }
}

/// The [`Item`] of an overlay node.
fn edited_item(provider: &dyn SegmentProvider, node: &EditedNode) -> Result<Item> {
    let mut properties = Vec::new();
    for name in property_names_of(provider, node)? {
        if name.starts_with(':') {
            continue;
        }
        if let Some(property) = edited_property(provider, node, &name)? {
            properties.push((name, property));
        }
    }
    Ok(Item {
        primary_type: primary_type_of(provider, node)?,
        mixins: mixins_of(provider, node)?,
        properties,
    })
}

/// Brings `node` to exactly `content`: its type, no mixins, only
/// `content`'s properties and children.
pub(crate) fn rewrite(
    provider: &dyn SegmentProvider,
    node: &mut EditedNode,
    content: &PolicyNode,
) -> Result<()> {
    set_primary_type_of(provider, node, &content.primary_type)?;
    set_mixin_property(provider, node, None)?;
    for name in property_names_of(provider, node)? {
        if !content
            .properties
            .iter()
            .any(|(property, _)| *property == name)
        {
            set_property(provider, node, &name, None)?;
        }
    }
    for (name, value) in &content.properties {
        set_property(provider, node, name, Some(value.clone()))?;
    }
    replace_children(provider, node, &content.children, Replaced::All)
}

/// Removes `node`'s replaced children that `children` does not name, and
/// rewrites or adds each one it does.
fn replace_children(
    provider: &dyn SegmentProvider,
    node: &mut EditedNode,
    children: &[(String, PolicyNode)],
    replaced: Replaced,
) -> Result<()> {
    for name in present_child_names(provider, node)? {
        let kept = children.iter().any(|(child, _)| *child == name);
        let in_scope = replaced == Replaced::All || !name.starts_with(':');
        if in_scope && !kept {
            detach_child(provider, node, &name)?;
        }
    }
    for (name, content) in children {
        rewrite(provider, child_for_rewrite(provider, node, name)?, content)?;
    }
    Ok(())
}

/// The overlay child `name` of `node` to rewrite: the present one,
/// entered from the base when needed, or a new placed node.
pub(crate) fn child_for_rewrite<'node>(
    provider: &dyn SegmentProvider,
    node: &'node mut EditedNode,
    name: &str,
) -> Result<&'node mut EditedNode> {
    let stored = match (node.children.get(name), node.base) {
        (None, Some(base)) => NodeState::new(provider, base).child_node(name)?,
        _ => None,
    };
    let replacement = match node.children.get(name) {
        Some(EditedChild::Present(_)) => None,
        Some(EditedChild::Removed) | None => Some(match stored {
            Some(stored) => EditedNode::stored(stored.record_identifier()),
            None => EditedNode {
                placed: true,
                ..EditedNode::default()
            },
        }),
    };
    if let Some(replacement) = replacement {
        node.children
            .insert(name.to_owned(), EditedChild::Present(Box::new(replacement)));
    }
    match node.children.get_mut(name) {
        Some(EditedChild::Present(child)) => Ok(child),
        _ => unreachable!("the child was just made present"),
    }
}
