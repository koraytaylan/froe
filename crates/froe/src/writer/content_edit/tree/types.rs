//! A node's types changed through the session (`write-session-semantics.md`
//! §2, §3): `NodeDelegate.setMixins` with `updateMixins`' removal of the
//! items a removed mixin defined, and `Node.setPrimaryType`.

use std::rc::Rc;

use crate::content::property::PropertyType;
use crate::writer::content_edit::model::ContentPath;
use crate::writer::content_edit::node_types::NodeType;
use crate::writer::content_edit::problem::{EditError, EditProblem, EditResult};
use crate::writer::content_edit::session::definitions::{
    find_matching_child_definition, find_matching_property_definition, node_types, type_names,
};

use super::child_order::remove_from_child_order;
use super::internal::property_names_of;
use super::session::{Supplied, add_mixin, autocreate, session_refusal};
use super::{
    CHILD_ORDER, EditTree, detach_child, edited_property, existing_in, mixins_of, names_property,
    set_mixins_of, set_primary_type_of, set_property,
};

/// A visible child of a node whose mixins changed, with what the clean-up
/// needs to know of it.
struct VisibleChild {
    name: String,
    /// Its types' names and supertypes; `None` when one of its types is not
    /// registered, which Oak's `Tree.getChild(null)` fails on.
    type_names: Option<Vec<String>>,
}

impl EditTree<'_> {
    /// `NodeImpl.setMixins` → `NodeDelegate.setMixins`: with no mixins, all
    /// requested are added; otherwise the existing ones not requested are
    /// removed and the requested ones not existing added.
    pub(super) fn set_mixins(
        &mut self,
        path: &ContentPath,
        requested: &[String],
    ) -> EditResult<()> {
        self.check_not_protected(path)?;
        self.existing_node_mut(path)?;
        self.check_checked_out(path, None)?;
        let provider = self.provider;
        let existing = mixins_of(provider, self.existing_node_mut(path)?)?;
        let mut to_add: Vec<String> = Vec::new();
        for mixin in requested {
            if !to_add.contains(mixin) {
                to_add.push(mixin.clone());
            }
        }
        let to_remove: Vec<String> = existing
            .iter()
            .filter(|mixin| !to_add.contains(mixin))
            .cloned()
            .collect();
        to_add.retain(|mixin| !existing.contains(mixin));
        self.update_mixins(path, &to_add, &to_remove)
    }

    /// `NodeDelegate.updateMixins(add, removed)`.
    fn update_mixins(
        &mut self,
        path: &ContentPath,
        to_add: &[String],
        removed: &[String],
    ) -> EditResult<()> {
        let provider = self.provider;
        {
            let (mut session, root) = self.session_parts();
            let node = existing_in(provider, root, path)?;
            for mixin in to_add {
                add_mixin(&mut session, node, path, mixin, &Supplied::none())?;
            }
            if removed.is_empty() {
                return Ok(());
            }
            let current = mixins_of(provider, node)?;
            let mut mixins: Vec<String> = current
                .iter()
                .filter(|mixin| !removed.contains(mixin))
                .cloned()
                .collect();
            if mixins.len() != current.len() {
                // `mixins.addAll(add)`: every requested mixin, the implied
                // ones `addMixin` skipped included (Oak's own FIXME).
                for mixin in to_add {
                    if !mixins.contains(mixin) {
                        mixins.push(mixin.clone());
                    }
                }
                session.builder.update(path);
                set_mixins_of(provider, node, mixins)?;
            }
        }
        self.remove_items_of_removed_mixins(path, removed)
    }

    /// `updateMixins`' clean-up: every visible property and child that
    /// matched a definition of a removed mixin is removed when no remaining
    /// type defines it, or when the removed definition was protected and the
    /// remaining one is not.
    fn remove_items_of_removed_mixins(
        &mut self,
        path: &ContentPath,
        removed: &[String],
    ) -> EditResult<()> {
        let provider = self.provider;
        let mut removed_types: Vec<Rc<NodeType<'_>>> = Vec::new();
        for mixin in removed {
            if let Some(node_type) = self.registry.get(mixin)? {
                removed_types.push(node_type);
            }
        }
        let (primary, mixins) = self.types_at(path)?;
        let remaining = node_types(&self.registry, primary.as_deref(), &mixins)?;
        let children = self.visible_children(path)?;

        let node = existing_in(provider, &mut self.root, path)?;
        for name in property_names_of(provider, node)? {
            if name.starts_with(':') {
                continue;
            }
            let Some(property) = edited_property(provider, node, &name)? else {
                continue;
            };
            let (property_type, multiple) = (property.property_type(), property.is_multiple());
            let Some(old) = find_matching_property_definition(
                &removed_types,
                &name,
                property_type,
                multiple,
                true,
            )?
            else {
                continue;
            };
            let new = find_matching_property_definition(
                &remaining,
                &name,
                property_type,
                multiple,
                true,
            )?;
            if new.is_none_or(|new| old.protected && !new.protected) {
                set_property(provider, node, &name, None)?;
                self.session.update(path);
            }
        }

        for child in children {
            let Some(child_type_names) = child.type_names else {
                return Err(EditError::rule(
                    "Session",
                    path.stored_child(&child.name).as_str(),
                    "a child whose node type is not registered: Oak fails the mixin clean-up",
                ));
            };
            let Some(old) =
                find_matching_child_definition(&removed_types, &child.name, &child_type_names)?
            else {
                continue;
            };
            let new = find_matching_child_definition(&remaining, &child.name, &child_type_names)?;
            if new.is_none_or(|new| old.protected && !new.protected) {
                let child_path = path.stored_child(&child.name);
                self.session.update(&child_path);
                let node = existing_in(provider, &mut self.root, path)?;
                detach_child(provider, node, &child.name)?;
                remove_from_child_order(provider, &mut self.session, node, path, &child.name)?;
            }
        }
        Ok(())
    }

    /// `Tree.getChildren()` of the node at `path`: its visible children in
    /// `getChildNames()` order, each with its type names.
    fn visible_children(&self, path: &ContentPath) -> EditResult<Vec<VisibleChild>> {
        let mut children = Vec::new();
        for name in self.child_names(path)? {
            if name.starts_with(':') {
                continue;
            }
            let (primary, mixins) = self.types_at(&path.stored_child(&name))?;
            let mut registered = true;
            for type_name in primary.iter().chain(mixins.iter()) {
                registered &= self.registry.get(type_name)?.is_some();
            }
            let types = node_types(&self.registry, primary.as_deref(), &mixins)?;
            children.push(VisibleChild {
                name,
                type_names: registered.then(|| type_names(&types)),
            });
        }
        Ok(children)
    }

    /// `NodeImpl.setPrimaryType` (§3.1): the type must exist and be a
    /// concrete primary type; `jcr:primaryType` is set past its protection
    /// but needs a matching definition of the node's current types; the new
    /// type's items are autocreated; its own orderable flag rewrites
    /// `:childOrder` from `getChildNames()` or removes it. Nothing of the old
    /// type is removed: `TypeEditor` validates the result.
    pub(super) fn set_primary_type(&mut self, path: &ContentPath, name: &str) -> EditResult<()> {
        self.check_not_protected(path)?;
        let invalid = |reason| {
            EditError::refused(EditProblem::InvalidNodeType {
                path: path.as_str().to_owned(),
                name: name.to_owned(),
                reason,
            })
        };
        let node_type = self
            .registry
            .get(name)?
            .ok_or_else(|| invalid("does not exist"))?;
        if node_type.is_abstract {
            return Err(invalid("is abstract"));
        }
        if node_type.is_mixin {
            return Err(invalid("is a mixin, not a primary type"));
        }
        let provider = self.provider;
        let (primary, mixins) = self.types_at(path)?;
        if self
            .property(path, "jcr:primaryType")?
            .is_some_and(|existing| existing.is_multiple())
        {
            return Err(session_refusal(
                path,
                "ValueFormatException: can not assign a single value to multi-valued property \
                 jcr:primaryType",
            ));
        }
        let current = node_types(&self.registry, primary.as_deref(), &mixins)?;
        if find_matching_property_definition(
            &current,
            "jcr:primaryType",
            PropertyType::Name,
            false,
            true,
        )?
        .is_none()
        {
            return Err(session_refusal(
                path,
                "ConstraintViolationException: no matching property definition for \
                 jcr:primaryType",
            ));
        }
        {
            let (mut session, root) = self.session_parts();
            let node = existing_in(provider, root, path)?;
            set_primary_type_of(provider, node, name)?;
            session.builder.update(path);
            autocreate(&mut session, node, &node_type, path, &Supplied::none())?;
        }
        if node_type.orderable {
            let names = self.child_names(path)?;
            self.session.update(path);
            let node = existing_in(provider, &mut self.root, path)?;
            set_property(provider, node, CHILD_ORDER, Some(names_property(names)))?;
        } else {
            self.session.connect(path);
            let node = existing_in(provider, &mut self.root, path)?;
            if set_property(provider, node, CHILD_ORDER, None)? {
                self.session.update(path);
            }
        }
        Ok(())
    }
}
