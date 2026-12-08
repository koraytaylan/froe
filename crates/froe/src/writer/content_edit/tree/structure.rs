//! Move, rename, reorder and copy, as the JCR session layer performs them
//! (specification §5.4–§5.6).
//!
//! A **move** detaches the subtree and attaches it at the target, sharing
//! every descendant by record identity; the moved node gains the hidden
//! `:source-path` Oak's `MemoryNodeBuilder.moveTo` writes, unless it was
//! added in this batch. A **rename** is a move within the parent followed,
//! on an orderable parent, by putting the node back where it was. A
//! **copy** rebuilds the subtree as `WorkspaceDelegate.copy` does — fresh
//! `jcr:uuid` values with references inside the copy remapped, hidden,
//! version and lock properties and hidden children dropped, `:childOrder`
//! kept only under an orderable primary type — and shares by identity every
//! node those rules leave unchanged.
//!
//! Oak commits a workspace copy on its own, from the persisted state,
//! before the session's pending changes are saved. froe applies it inside
//! the batch, so it reads the source from the stored state and refuses a
//! copy whose source, target or target parent an earlier operation of the
//! batch already changed: for those, the two orders could disagree.

use std::collections::HashMap;

use crate::content::node::NodeState;
use crate::content::property::PropertyType;
use crate::content::provider::SegmentProvider;
use crate::writer::content_edit::model::{ContentPath, TypedProperty, TypedValue};
use crate::writer::content_edit::node_types::NodeTypeRegistry;
use crate::writer::content_edit::problem::{EditError, EditProblem, EditResult};
use crate::writer::content_edit::snapshot::typed_property;

use super::session::{
    Supplied, add_mixin, append_to_child_order, autocreate, child_order, fresh_uuid,
    ordered_child_names, place_child, primary_type, rebuild_child_order,
};
use super::{
    CHILD_ORDER, EditTree, EditedChild, EditedNode, NodeView, SOURCE_PATH, child_names_of,
    detach_child, mixins_of, primary_type_of, set_mixins_of, set_property,
};

/// `VersionConstants.VERSION_PROPERTY_NAMES`: never copied.
const VERSION_PROPERTY_NAMES: [&str; 16] = [
    "jcr:activity",
    "jcr:activityTitle",
    "jcr:baseVersion",
    "jcr:childVersionHistory",
    "jcr:configuration",
    "jcr:copiedFrom",
    "jcr:frozenMixinTypes",
    "jcr:frozenPrimaryType",
    "jcr:frozenUuid",
    "jcr:isCheckedOut",
    "jcr:mergeFailed",
    "jcr:predecessors",
    "jcr:root",
    "jcr:successors",
    "jcr:versionableUuid",
    "jcr:versionHistory",
];

/// `LockConstants.LOCK_PROPERTY_NAMES`: never copied.
const LOCK_PROPERTY_NAMES: [&str; 2] = ["jcr:lockIsDeep", "jcr:lockOwner"];

fn not_found(path: &ContentPath) -> EditError {
    EditError::refused(EditProblem::NodeNotFound {
        path: path.as_str().to_owned(),
    })
}

fn exists_error(path: &ContentPath) -> EditError {
    EditError::refused(EditProblem::NodeExists {
        path: path.as_str().to_owned(),
    })
}

impl EditTree<'_> {
    /// The checks `SessionDelegate.move` and `MutableRoot.move` make.
    fn check_relocation(&self, from: &ContentPath, to: &ContentPath) -> EditResult<()> {
        if from.is_root() || to.is_root() {
            return Err(EditError::refused(EditProblem::RootNotEditable));
        }
        if self.exists(to)? {
            return Err(exists_error(to));
        }
        if to.is_same_or_descendant_of(from) {
            return Err(EditError::refused(EditProblem::IntoItself {
                from: from.as_str().to_owned(),
                to: to.as_str().to_owned(),
            }));
        }
        if !self.exists(from)? {
            return Err(not_found(from));
        }
        let (parent, _) = Self::split(to)?;
        if !self.exists(&parent)? {
            return Err(not_found(&parent));
        }
        Ok(())
    }

    /// `MemoryNodeBuilder.getSourcePath`: the annotation of the nearest
    /// ancestor-or-self moved in this batch, extended by the relative path,
    /// else the current path.
    fn source_path(&self, path: &ContentPath) -> String {
        let segments: Vec<&str> = path.segments().collect();
        let mut node = &self.root;
        let mut annotated: Option<(String, usize)> = node.moved_from.clone().map(|from| (from, 0));
        for (depth, name) in segments.iter().enumerate() {
            match node.children.get(*name) {
                Some(EditedChild::Present(child)) => {
                    node = child;
                    if let Some(from) = &node.moved_from {
                        annotated = Some((from.clone(), depth + 1));
                    }
                }
                _ => break,
            }
        }
        match annotated {
            Some((from, depth)) => {
                let mut source = from;
                for name in &segments[depth..] {
                    if source != "/" {
                        source.push('/');
                    }
                    source.push_str(name);
                }
                source
            }
            None => path.as_str().to_owned(),
        }
    }

    pub(super) fn move_node(&mut self, from: &ContentPath, to: &ContentPath) -> EditResult<()> {
        self.check_relocation(from, to)?;
        // After Oak's copy commit the copy is in the session's base state,
        // so a move of it is annotated with `:source-path`; froe's stored
        // state does not hold it, and refuses rather than guess.
        if let Some(copied) = self
            .copied
            .iter()
            .find(|copied| from.is_same_or_descendant_of(copied))
        {
            return Err(EditError::rule(
                "R-copy",
                from.as_str(),
                format!(
                    "{} was copied earlier in this batch; move or rename it in a later batch",
                    copied.as_str()
                ),
            ));
        }
        let source = self.source_path(from);
        let transiently_added = match ContentPath::parse(&source) {
            Ok(source) => self.stored_view(&source)?.is_none(),
            Err(_) => true,
        };
        let provider = self.provider;
        let (from_parent, from_name) = Self::split(from)?;
        let (to_parent, to_name) = Self::split(to)?;

        let parent = self.existing_node_mut(&from_parent)?;
        let mut node =
            detach_child(provider, parent, &from_name)?.ok_or_else(|| not_found(from))?;
        rebuild_child_order(provider, parent, &from_parent)?;

        node.placed = true;
        if !transiently_added {
            set_property(
                provider,
                &mut node,
                SOURCE_PATH,
                Some(TypedProperty::single(TypedValue::String(source.clone()))),
            )?;
            node.moved_from = Some(source);
        }
        let parent = self.existing_node_mut(&to_parent)?;
        place_child(parent, &to_name, node);
        rebuild_child_order(provider, parent, &to_parent)?;
        Ok(())
    }

    /// Whether the parent of `path` is orderable: its primary type or any
    /// mixin has orderable child nodes (`NodeImpl.isOrderable`).
    fn parent_is_orderable(&self, parent: &ContentPath) -> EditResult<bool> {
        let (primary, mixins) = match self.view(parent)?.ok_or_else(|| not_found(parent))? {
            NodeView::Edited(node) => (
                primary_type_of(self.provider, node)?,
                mixins_of(self.provider, node)?,
            ),
            NodeView::Stored(node) => {
                let template = node.template()?;
                (template.primary_type.clone(), template.mixin_types.clone())
            }
        };
        Ok(self
            .registry
            .effective_is_orderable(primary.as_deref(), &mixins)?)
    }

    /// `getChildNames()` of the parent at `path`, whose order must be
    /// pinned: by a `:childOrder` missing at most one child, or by the
    /// parent having at most one child.
    fn pinned_child_names(&mut self, path: &ContentPath) -> EditResult<Vec<String>> {
        let provider = self.provider;
        let node = self.existing_node_mut(path)?;
        if let Some(order) = child_order(provider, node, path)? {
            ordered_child_names(provider, node, &order, path)
        } else {
            let names = child_names_of(provider, node)?;
            if names.len() > 1 {
                return Err(EditError::rule(
                    "R-child-order",
                    path.as_str(),
                    "an orderable node without :childOrder; the order Oak would build it \
                     from is not pinned",
                ));
            }
            Ok(names)
        }
    }

    /// `NodeImpl.rename`.
    pub(super) fn rename(&mut self, path: &ContentPath, new_name: &str) -> EditResult<()> {
        let (parent_path, old_name) = Self::split(path)?;
        if old_name == new_name {
            return if self.exists(path)? {
                Ok(())
            } else {
                Err(not_found(path))
            };
        }
        let to = parent_path.child(new_name).map_err(|_| {
            EditError::rule(
                "NameValidator",
                parent_path.as_str(),
                format!("invalid name {new_name}"),
            )
        })?;
        self.check_relocation(path, &to)?;
        let next = if self.parent_is_orderable(&parent_path)? {
            // `parent.getNodes()`: hidden children are not siblings.
            let names: Vec<String> = self
                .pinned_child_names(&parent_path)?
                .into_iter()
                .filter(|name| !name.starts_with(':'))
                .collect();
            let position = names.iter().position(|name| *name == old_name);
            position.and_then(|position| names.get(position + 1).cloned())
        } else {
            None
        };
        self.move_node(path, &to)?;
        if let Some(next) = next {
            self.reorder(&parent_path, new_name, Some(&next))?;
        }
        Ok(())
    }

    /// `Node.orderBefore` on the parent of `path`.
    pub(super) fn order_before(
        &mut self,
        path: &ContentPath,
        before: Option<&str>,
    ) -> EditResult<()> {
        let (parent_path, name) = Self::split(path)?;
        if !self.exists(path)? {
            return Err(not_found(path));
        }
        if !self.parent_is_orderable(&parent_path)? {
            return Err(EditError::refused(EditProblem::NotOrderable {
                path: parent_path.as_str().to_owned(),
            }));
        }
        if let Some(before) = before {
            let sibling = parent_path.child(before).map_err(|_| {
                EditError::rule(
                    "NameValidator",
                    parent_path.as_str(),
                    format!("invalid name {before}"),
                )
            })?;
            if !self.exists(&sibling)? {
                return Err(not_found(&sibling));
            }
            if before == name {
                return Ok(());
            }
        }
        self.reorder(&parent_path, &name, before)
    }

    /// `AbstractMutableTree.orderBefore`: insert `name` before `before`
    /// using the parent's `:childOrder` as it stands, falling back to
    /// `getChildNames()` when `before` is not listed (always, when `before`
    /// is `None`).
    fn reorder(
        &mut self,
        parent_path: &ContentPath,
        name: &str,
        before: Option<&str>,
    ) -> EditResult<()> {
        let provider = self.provider;
        let listed = {
            let parent = self.existing_node_mut(parent_path)?;
            child_order(provider, parent, parent_path)?.unwrap_or_default()
        };
        let mut names = Vec::new();
        let mut found = false;
        for listed_name in &listed {
            if Some(listed_name.as_str()) == before {
                names.push(name.to_owned());
                found = true;
            }
            if listed_name != name {
                names.push(listed_name.clone());
            }
        }
        if !found {
            names.clear();
            for child in self.pinned_child_names(parent_path)? {
                if Some(child.as_str()) == before {
                    names.push(name.to_owned());
                    found = true;
                }
                if child != name {
                    names.push(child);
                }
            }
        }
        if before.is_none() {
            names.push(name.to_owned());
            found = true;
        }
        if !found {
            return Err(not_found(parent_path));
        }
        let parent = self.existing_node_mut(parent_path)?;
        set_property(
            provider,
            parent,
            CHILD_ORDER,
            Some(super::names_property(names)),
        )?;
        Ok(())
    }

    /// Whether the batch left the node at `path` exactly as stored: every
    /// node on the way is the stored one and nothing at or below it
    /// changed.
    fn untouched(&self, path: &ContentPath) -> bool {
        let mut node = &self.root;
        for name in path.segments() {
            match node.children.get(name) {
                None => return true,
                Some(EditedChild::Removed) => return false,
                Some(EditedChild::Present(child)) if child.placed => return false,
                Some(EditedChild::Present(child)) => node = child,
            }
        }
        node.is_unchanged()
    }

    /// Whether the node at `path` is the stored one with its own state and
    /// its set of children unchanged (descendants may differ).
    fn own_state_untouched(&self, path: &ContentPath) -> bool {
        let mut node = &self.root;
        for name in path.segments() {
            match node.children.get(name) {
                None => return true,
                Some(EditedChild::Removed) => return false,
                Some(EditedChild::Present(child)) if child.placed => return false,
                Some(EditedChild::Present(child)) => node = child,
            }
        }
        !node.own_state_changed()
            && node.children.values().all(|child| match child {
                EditedChild::Present(child) => !child.placed,
                EditedChild::Removed => false,
            })
    }

    /// `WorkspaceDelegate.copy`, inside the batch.
    pub(super) fn copy_node(&mut self, from: &ContentPath, to: &ContentPath) -> EditResult<()> {
        self.check_relocation(from, to)?;
        let (to_parent, to_name) = Self::split(to)?;
        let overlapping = if !self.untouched(from) {
            Some(from)
        } else if !self.own_state_untouched(&to_parent) || !self.untouched(to) {
            Some(&to_parent)
        } else {
            None
        };
        if let Some(path) = overlapping {
            return Err(EditError::rule(
                "R-copy",
                path.as_str(),
                "Oak commits a workspace copy on its own, from the stored state; put the copy \
                 before the operations that change its source or target parent",
            ));
        }
        let source = self.stored_view(from)?.ok_or_else(|| not_found(from))?;
        let mut copier = Copier {
            provider: self.provider,
            registry: &self.registry,
            translated: HashMap::new(),
        };
        let mut copy = copier.copy(&source, to)?;
        copier.remap(&source, &mut copy, to)?;
        copy.placed = true;
        let provider = self.provider;
        let parent = self.existing_node_mut(&to_parent)?;
        place_child(parent, &to_name, copy);
        append_to_child_order(provider, parent, &to_name)?;
        self.copied.push(to.clone());
        Ok(())
    }
}

struct Copier<'copy, 'provider> {
    provider: &'provider dyn SegmentProvider,
    registry: &'copy NodeTypeRegistry<'provider>,
    translated: HashMap<String, String>,
}

impl Copier<'_, '_> {
    /// The child names a copy iterates the source in: `getChildren()`,
    /// hidden children excluded. The order matters only where the copy
    /// records it (an orderable primary type) and must then be pinned.
    fn source_children(
        source: &NodeState<'_>,
        path: &ContentPath,
        recorded: bool,
    ) -> EditResult<Vec<String>> {
        let mut visible: Vec<String> = source
            .child_node_entries()?
            .into_iter()
            .map(|(name, _)| name)
            .filter(|name| !name.starts_with(':'))
            .collect();
        let order = match source.property(CHILD_ORDER)? {
            Some(order) => match typed_property(order) {
                property
                    if property.is_multiple() && property.property_type() == PropertyType::Name =>
                {
                    Some(
                        property
                            .values()
                            .iter()
                            .filter_map(|value| match value {
                                TypedValue::Name(name) => Some(name.clone()),
                                _ => None,
                            })
                            .collect::<Vec<_>>(),
                    )
                }
                _ => None,
            },
            None => None,
        };
        let unpinned = match &order {
            Some(order) => {
                let mut ordered: Vec<String> = order
                    .iter()
                    .filter(|name| visible.contains(name))
                    .cloned()
                    .collect();
                ordered.dedup();
                let unlisted: Vec<String> = visible
                    .iter()
                    .filter(|name| !ordered.contains(name))
                    .cloned()
                    .collect();
                let unpinned = unlisted.len() > 1;
                ordered.extend(unlisted);
                visible = ordered;
                unpinned
            }
            None => visible.len() > 1,
        };
        if recorded && unpinned {
            return Err(EditError::rule(
                "R-child-order",
                path.as_str(),
                "the copy's :childOrder would follow the source's unpinned child order",
            ));
        }
        Ok(visible)
    }

    fn copy(&mut self, source: &NodeState<'_>, path: &ContentPath) -> EditResult<EditedNode> {
        let template = source.template()?;
        let node_type = primary_type(self.registry, path, template.primary_type.as_deref())?;
        let mut node = EditedNode::stored(source.record_identifier());
        let provider = self.provider;

        // What the copy drops: hidden, version and lock properties.
        let mut supplied = Vec::new();
        let properties = source.stored_properties()?;
        for property in &properties {
            let name = property.name.as_str();
            if name.starts_with(':')
                || VERSION_PROPERTY_NAMES.contains(&name)
                || LOCK_PROPERTY_NAMES.contains(&name)
            {
                set_property(provider, &mut node, name, None)?;
            } else {
                supplied.push(name);
            }
        }
        let supplied = Supplied {
            properties: supplied,
        };

        // `TreeUtil.addChild`'s autocreation, then the mixins one by one.
        autocreate(provider, &mut node, &node_type, path, &supplied)?;
        set_mixins_of(provider, &mut node, Vec::new())?;
        for mixin in &template.mixin_types {
            add_mixin(provider, self.registry, &mut node, path, mixin, &supplied)?;
        }

        if let Some(identifier) = properties
            .iter()
            .find(|property| property.name == "jcr:uuid")
        {
            let fresh = fresh_uuid()?;
            // `property.getValue(Type.STRING)`: the identifier as text,
            // whatever type it is stored as.
            if let crate::content::node::PropertyValues::Single(old) = &identifier.values {
                self.translated
                    .entry(crate::writer::content_edit::node_types::value_text(old))
                    .or_insert_with(|| fresh.clone());
            }
            set_property(
                provider,
                &mut node,
                "jcr:uuid",
                Some(TypedProperty::single(TypedValue::String(fresh))),
            )?;
        }

        // Hidden children are dropped; visible ones are copied in order.
        for (name, _) in source.child_node_entries()? {
            if name.starts_with(':') {
                node.children.insert(name, EditedChild::Removed);
            }
        }
        let names = Self::source_children(source, path, node_type.orderable)?;
        for name in &names {
            let child_path = path.stored_child(name);
            let child_source = source
                .child_node(name)?
                .ok_or_else(|| not_found(&child_path))?;
            let child = self.copy(&child_source, &child_path)?;
            if !child.is_unchanged() {
                node.children
                    .insert(name.clone(), EditedChild::Present(Box::new(child)));
            }
        }
        if node_type.orderable {
            set_property(
                provider,
                &mut node,
                CHILD_ORDER,
                Some(super::names_property(names)),
            )?;
        }
        Ok(node)
    }

    /// `updateReferences`: every REFERENCE and WEAKREFERENCE property of
    /// the source (version properties aside) gets its copied identifiers
    /// replaced by their fresh ones, type, shape and order kept.
    fn remap(
        &self,
        source: &NodeState<'_>,
        node: &mut EditedNode,
        path: &ContentPath,
    ) -> EditResult<()> {
        if self.translated.is_empty() {
            return Ok(());
        }
        for property in source.stored_properties()? {
            if !matches!(
                property.property_type,
                PropertyType::Reference | PropertyType::WeakReference
            ) || VERSION_PROPERTY_NAMES.contains(&property.name.as_str())
                || property.name.starts_with(':')
            {
                continue;
            }
            let name = property.name.clone();
            let typed = typed_property(property);
            let values: Vec<TypedValue> = typed
                .values()
                .iter()
                .map(|value| match value {
                    TypedValue::Reference(id) => TypedValue::Reference(
                        self.translated
                            .get(id)
                            .cloned()
                            .unwrap_or_else(|| id.clone()),
                    ),
                    TypedValue::WeakReference(id) => TypedValue::WeakReference(
                        self.translated
                            .get(id)
                            .cloned()
                            .unwrap_or_else(|| id.clone()),
                    ),
                    other => other.clone(),
                })
                .collect();
            let remapped = if typed.is_multiple() {
                TypedProperty::multiple(typed.property_type(), values)
                    .unwrap_or_else(|_| unreachable!("the values keep their type"))
            } else {
                TypedProperty::single(
                    values
                        .into_iter()
                        .next()
                        .unwrap_or_else(|| unreachable!("a single value")),
                )
            };
            set_property(self.provider, node, &name, Some(remapped))?;
        }
        for (name, child_source) in source.child_node_entries()? {
            if name.starts_with(':') {
                continue;
            }
            let child_path = path.stored_child(&name);
            let mut child = match node.children.remove(&name) {
                Some(EditedChild::Present(child)) => *child,
                Some(EditedChild::Removed) => continue,
                None => EditedNode::stored(child_source.record_identifier()),
            };
            self.remap(&child_source, &mut child, &child_path)?;
            if !child.is_unchanged() {
                node.children
                    .insert(name, EditedChild::Present(Box::new(child)));
            }
        }
        Ok(())
    }
}
