//! `lock` and `unlock` (`write-session-semantics.md` §6): Oak's
//! `LockManager` commits each on its own, from the persisted head, so the
//! pipeline gives each a tree of its own — a save boundary.
//!
//! A lock is two properties, `jcr:lockIsDeep` and `jcr:lockOwner`, written
//! past their protection; Oak enforces no lock on later writes, and the
//! timeout and owner information a caller passes are ignored.

use crate::content::node::{NodeState, PropertyValues};
use crate::content::property::PropertyValue;
use crate::writer::content_edit::model::{ContentPath, TypedProperty, TypedValue};
use crate::writer::content_edit::problem::{EditError, EditProblem, EditResult};
use crate::writer::content_edit::session::definitions::effective_types;

use super::session::session_refusal;
use super::{EditTree, existing_in, set_property};

const LOCK_IS_DEEP: &str = "jcr:lockIsDeep";
const LOCK_OWNER: &str = "jcr:lockOwner";

/// A `BOOLEAN` `jcr:lockIsDeep`'s value.
fn deep_flag(node: &NodeState<'_>) -> EditResult<Option<bool>> {
    Ok(match node.property(LOCK_IS_DEEP)? {
        Some(property) => match property.values {
            PropertyValues::Single(PropertyValue::Boolean(deep)) => Some(deep),
            _ => None,
        },
        None => None,
    })
}

fn lock_refusal(path: &ContentPath, details: &str) -> EditError {
    session_refusal(path, format!("LockException: {details}"))
}

impl EditTree<'_> {
    /// The stored node at `path`, which a lock operation reads from the
    /// persisted head (the segment's base).
    fn persisted(&self, path: &ContentPath) -> EditResult<NodeState<'_>> {
        self.stored_view(path)?.ok_or_else(|| {
            EditError::refused(EditProblem::NodeNotFound {
                path: path.as_str().to_owned(),
            })
        })
    }

    /// `TreeUtil.isNodeType(tree, mix:lockable)`: the primary type, a
    /// mixin, or a supertype of either.
    fn is_lockable(&self, node: &NodeState<'_>) -> EditResult<bool> {
        let template = node.template()?;
        let types = effective_types(
            &self.registry,
            template.primary_type.as_deref(),
            &template.mixin_types,
        )?;
        Ok(types
            .iter()
            .any(|node_type| node_type.is_node_type("mix:lockable")))
    }

    /// `LockManager.lock(path, deep, false, …)` → `NodeDelegate.lock`.
    pub(super) fn lock(&mut self, path: &ContentPath, deep: bool) -> EditResult<()> {
        let node = self.persisted(path)?;
        if !self.is_lockable(&node)? {
            return Err(lock_refusal(path, "the node is not lockable"));
        }
        if node.property(LOCK_IS_DEEP)?.is_some() {
            return Err(lock_refusal(path, "the node is already locked"));
        }
        let mut ancestor = path.parent();
        while let Some(at) = ancestor {
            if deep_flag(&self.persisted(&at)?)? == Some(true) {
                return Err(lock_refusal(
                    path,
                    &format!("the node is indirectly locked by {at}"),
                ));
            }
            ancestor = at.parent();
        }
        if deep {
            let mut pending: Vec<NodeState<'_>> = vec![node];
            while let Some(current) = pending.pop() {
                for (name, child) in current.child_node_entries()? {
                    if name.starts_with(':') {
                        continue;
                    }
                    if deep_flag(&child)?.is_some() {
                        return Err(lock_refusal(
                            path,
                            "lock conflicts with a lock below the node",
                        ));
                    }
                    pending.push(child);
                }
            }
        }
        let owner = self.values.user(path, LOCK_OWNER);
        let provider = self.provider;
        let node = existing_in(provider, &mut self.root, path)?;
        set_property(
            provider,
            node,
            LOCK_IS_DEEP,
            Some(TypedProperty::single(TypedValue::Boolean(deep))),
        )?;
        set_property(
            provider,
            node,
            LOCK_OWNER,
            Some(TypedProperty::single(TypedValue::String(owner))),
        )?;
        self.session.update(path);
        self.session.update(path);
        Ok(())
    }

    /// `addLockToken(path)` — which holds only when the node is lockable
    /// and carries a `BOOLEAN` `jcr:lockIsDeep` — then `LockManager.unlock`:
    /// both lock properties removed.
    pub(super) fn unlock(&mut self, path: &ContentPath) -> EditResult<()> {
        let node = self.persisted(path)?;
        if !self.is_lockable(&node)? || deep_flag(&node)?.is_none() {
            return Err(lock_refusal(path, "the node is not locked"));
        }
        let provider = self.provider;
        let node = existing_in(provider, &mut self.root, path)?;
        for name in [LOCK_IS_DEEP, LOCK_OWNER] {
            if set_property(provider, node, name, None)? {
                self.session.update(path);
            }
        }
        Ok(())
    }
}
