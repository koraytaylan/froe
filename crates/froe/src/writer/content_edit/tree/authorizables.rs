//! The overlay writes Oak's user manager makes through the session's root
//! (`write-user-management.md` §2–§4): `TreeUtil.addChild` in its
//! three-argument form (the folders, the membership overflow nodes, profile
//! nodes) and its five-argument form with autocreation (the authorizable
//! node), raw property writes that bypass the session's definition and
//! protection checks, and `Tree.remove()`.
//!
//! These are API writes, not session calls: the commit's hooks judge them,
//! the session's protection rule does not.

use crate::writer::content_edit::model::{ContentPath, TypedProperty};
use crate::writer::content_edit::problem::{EditError, EditProblem, EditResult};
use crate::writer::content_edit::session::values::SessionValues;
use crate::writer::content_edit::users::{UserEvent, UserState};

use super::child_order::{append_to_child_order, remove_from_child_order, start_child_order};
use super::session::{Supplied, autocreate, child_type, effective_types_of};
use super::{
    EditTree, EditedChild, EditedNode, detach_child, existing_in, set_primary_type_of, set_property,
};

impl EditTree<'_> {
    /// The user manager's state over this tree: the authorizables created
    /// in it and what the calls reported.
    pub(crate) fn user_state(&mut self) -> &mut UserState {
        &mut self.users
    }

    /// The user manager's state, read.
    pub(crate) fn user_state_view(&self) -> &UserState {
        &self.users
    }

    /// What the user-management calls reported, in order.
    pub(crate) fn take_user_events(&mut self) -> Vec<UserEvent> {
        self.users.take_events()
    }

    /// The session's user, clock and generated-value log.
    pub(crate) fn session_values(&mut self) -> &mut SessionValues {
        &mut self.values
    }

    /// `TreeUtil.addChild(parent, name, type)`: `parent.addChild(name)` —
    /// the parent's `:childOrder` gets the name — and `jcr:primaryType`,
    /// nothing else: no autocreated item, no `:childOrder` of its own.
    pub(crate) fn add_typed_child(
        &mut self,
        parent_path: &ContentPath,
        name: &str,
        primary_type: &str,
    ) -> EditResult<ContentPath> {
        let path = parent_path.stored_child(name);
        self.session.update(&path);
        let provider = self.provider;
        let parent = existing_in(provider, &mut self.root, parent_path)?;
        append_to_child_order(provider, &mut self.session, parent, parent_path, name)?;
        // `child.setProperty(jcr:primaryType)`: a counted write of its own.
        self.session.update(&path);
        let parent = existing_in(provider, &mut self.root, parent_path)?;
        let mut child = EditedNode {
            placed: true,
            ..EditedNode::default()
        };
        set_primary_type_of(provider, &mut child, primary_type)?;
        parent
            .children
            .insert(name.to_owned(), EditedChild::Present(Box::new(child)));
        Ok(path)
    }

    /// `TreeUtil.addChild(parent, name, type, typeRoot, userId)`: the type
    /// checked, the child added, an empty `:childOrder` when the type is
    /// orderable, then the type's autocreated items — except the ones
    /// `supplied` names, which are written with their given values.
    pub(crate) fn add_autocreated_child(
        &mut self,
        parent_path: &ContentPath,
        name: &str,
        primary_type: &str,
        supplied: &[(String, TypedProperty)],
    ) -> EditResult<ContentPath> {
        let path = parent_path.stored_child(name);
        let provider = self.provider;
        let (mut session, root) = self.session_parts();
        let parent = existing_in(provider, root, parent_path)?;
        let parent_types = effective_types_of(&session, parent)?;
        let node_type = child_type(session.registry, &parent_types, &path, Some(primary_type))?;
        session.builder.update(&path);
        append_to_child_order(provider, session.builder, parent, parent_path, name)?;
        let mut child = EditedNode {
            placed: true,
            primary_type: Some(node_type.name.clone()),
            ..EditedNode::default()
        };
        if node_type.orderable {
            start_child_order(provider, session.builder, &mut child, &path)?;
        }
        for (property, value) in supplied {
            set_property(provider, &mut child, property, Some(value.clone()))?;
        }
        let supplied_names = Supplied {
            properties: supplied.iter().map(|(name, _)| name.as_str()).collect(),
        };
        autocreate(&mut session, &mut child, &node_type, &path, &supplied_names)?;
        parent
            .children
            .insert(name.to_owned(), EditedChild::Present(Box::new(child)));
        Ok(path)
    }

    /// `Tree.setProperty` (`Some`) or `Tree.removeProperty` (`None`) on the
    /// node at `path`, with no definition or protection check. Returns
    /// whether the property existed.
    pub(crate) fn write_property(
        &mut self,
        path: &ContentPath,
        name: &str,
        value: Option<TypedProperty>,
    ) -> EditResult<bool> {
        self.session.update(path);
        let provider = self.provider;
        let node = existing_in(provider, &mut self.root, path)?;
        Ok(super::set_property_with_session(
            provider,
            node,
            name,
            value,
            Some(&self.values),
        )?)
    }

    /// `Tree.remove()` of the node at `path`: its subtree goes, the
    /// parent's `:childOrder` loses the name.
    pub(crate) fn remove_tree(&mut self, path: &ContentPath) -> EditResult<()> {
        let (parent_path, name) = Self::split(path)?;
        if !self.exists(path)? {
            return Err(EditError::refused(EditProblem::NodeNotFound {
                path: path.as_str().to_owned(),
            }));
        }
        self.session.update(path);
        let provider = self.provider;
        let parent = existing_in(provider, &mut self.root, &parent_path)?;
        detach_child(provider, parent, &name)?;
        remove_from_child_order(provider, &mut self.session, parent, &parent_path, &name)?;
        Ok(())
    }

    /// Whether the overlay holds a change at or below `path` that the
    /// stored content does not: the node is new, or it or a descendant was
    /// written in this tree.
    pub(crate) fn is_changed_in_session(&self, path: &ContentPath) -> bool {
        let mut node = &self.root;
        for name in path.segments() {
            match node.children.get(name) {
                Some(EditedChild::Present(child)) => node = child,
                Some(EditedChild::Removed) => return true,
                None => return false,
            }
        }
        node.placed || !node.is_unchanged()
    }
}
