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
//! Oak commits a workspace copy on its own, from the persisted head: a
//! save boundary (`write-session-semantics.md` §0, §5). The pipeline gives
//! each copy a tree of its own over the head the operations before it
//! committed, so the copy reads the stored state, and the operations after
//! it see the copy as persisted content — a later move of it is an
//! ordinary move, annotated with `:source-path`.
//!
//! Every builder write an operation stands for is replayed into the
//! session's child-order model in Oak's order, including the flushes a
//! move's `:source-path` walk makes (§4.3).

use std::collections::{HashMap, HashSet};

use crate::content::node::NodeState;
use crate::content::property::PropertyType;
use crate::content::provider::SegmentProvider;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::model::{ContentPath, TypedProperty, TypedValue};
use crate::writer::content_edit::node_types::{NodeType, NodeTypeRegistry};
use crate::writer::content_edit::problem::{EditError, EditProblem, EditResult};
use crate::writer::content_edit::session::values::SessionValues;
use crate::writer::content_edit::snapshot::typed_property;

use super::child_order::{append_to_child_order, ordered_child_names, set_child_order};
use super::session::{
    Session, Supplied, add_mixin, autocreate, child_type, effective_types_of, place_child,
};
use super::session_builder::SessionBuilder;
use super::{
    CHILD_ORDER, EditTree, EditedChild, EditedNode, NodeView, SOURCE_PATH, detach_child,
    existing_in, mixins_of, primary_type_of, set_mixin_property, set_primary_type_of, set_property,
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
    /// The checks `SessionDelegate.move` and `MutableRoot.move` make; a
    /// copy (`into_itself_allowed`) has no check of its destination
    /// against its source.
    fn check_relocation(
        &self,
        from: &ContentPath,
        to: &ContentPath,
        into_itself_allowed: bool,
    ) -> EditResult<()> {
        if from.is_root() || to.is_root() {
            return Err(EditError::refused(EditProblem::RootNotEditable));
        }
        if self.exists(to)? {
            return Err(exists_error(to));
        }
        if !into_itself_allowed && to.is_same_or_descendant_of(from) {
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

    /// `MemoryNodeBuilder.getSourcePath`, with the flushes its
    /// `getSourcePathAnnotation` makes: `getNodeState()` on the moved node
    /// and then each ancestor — a child flush each, which is one builder
    /// write — until one carries a session annotation; reaching the root
    /// without one, a root flush. The source is that annotation extended by
    /// the relative path, or the node's own path.
    fn source_path(&mut self, path: &ContentPath) -> EditResult<String> {
        let segments: Vec<&str> = path.segments().collect();
        let mut prefixes = vec![ContentPath::root()];
        for name in &segments {
            let next = prefixes[prefixes.len() - 1].stored_child(name);
            prefixes.push(next);
        }
        for depth in (0..prefixes.len()).rev() {
            if depth == 0 {
                self.session.flush_root();
                self.replay_flushes()?;
            } else {
                self.session.update(&prefixes[depth]);
            }
            if let Some(mut source) = self.source_path_annotation(&prefixes[depth])? {
                for name in &segments[depth..] {
                    if source != "/" {
                        source.push('/');
                    }
                    source.push_str(name);
                }
                return Ok(source);
            }
        }
        Ok(path.as_str().to_owned())
    }

    /// `getSourcePathAnnotation`: the node's `:source-path` when it differs
    /// from the one the segment's base has at the same path — a move
    /// earlier in this segment set it — and `None` otherwise.
    fn source_path_annotation(&self, path: &ContentPath) -> EditResult<Option<String>> {
        let current = self.property(path, SOURCE_PATH)?;
        let base = match self.stored_view(path)? {
            Some(node) => node.property(SOURCE_PATH)?.map(typed_property),
            None => None,
        };
        if current == base {
            return Ok(None);
        }
        let Some(current) = current else {
            return Ok(None);
        };
        // `getValue(Type.STRING)` of a single value.
        match current.values() {
            [
                TypedValue::String(text)
                | TypedValue::Date(text)
                | TypedValue::Name(text)
                | TypedValue::Path(text)
                | TypedValue::Reference(text)
                | TypedValue::WeakReference(text)
                | TypedValue::Uri(text)
                | TypedValue::Decimal(text),
            ] if !current.is_multiple() => Ok(Some(text.clone())),
            _ => Err(EditError::rule(
                "MoveDetector",
                path.as_str(),
                ":source-path is not a single text value",
            )),
        }
    }

    /// `MutableRoot.move` → `MutableTree.moveTo` → `MemoryNodeBuilder.moveTo`,
    /// with every builder write in order: the source-path walk, the
    /// annotation, the moved node's flush, `setChildNode` at the target,
    /// `remove()` of the source, then `updateChildOrder(false)` on the old
    /// parent and the new one.
    pub(super) fn move_node(&mut self, from: &ContentPath, to: &ContentPath) -> EditResult<()> {
        self.check_relocation(from, to, false)?;
        // `SessionDelegate.move` checks the source's and the destination's
        // parents (§10.2), not the moved node.
        let (from_parent, _) = Self::split(from)?;
        let (to_parent, _) = Self::split(to)?;
        self.check_not_protected(&from_parent)?;
        self.check_not_protected(&to_parent)?;
        let source = self.source_path(from)?;
        // `isTransientlyAdded`: nothing at the source path in the segment's
        // base.
        let transiently_added = match ContentPath::parse(&source) {
            Ok(source) => self.stored_view(&source)?.is_none(),
            Err(_) => true,
        };
        let provider = self.provider;
        let (from_parent, from_name) = Self::split(from)?;
        let (to_parent, to_name) = Self::split(to)?;
        if !transiently_added {
            self.session.update(from);
            let node = existing_in(provider, &mut self.root, from)?;
            set_property(
                provider,
                node,
                SOURCE_PATH,
                Some(TypedProperty::single(TypedValue::String(source))),
            )?;
        }
        self.session.update(from);
        self.session.update(to);
        self.session.update(from);

        let parent = existing_in(provider, &mut self.root, &from_parent)?;
        let mut node =
            detach_child(provider, parent, &from_name)?.ok_or_else(|| not_found(from))?;
        node.placed = true;
        let parent = existing_in(provider, &mut self.root, &to_parent)?;
        place_child(parent, &to_name, node);
        self.rebuild_child_order(&from_parent)?;
        self.rebuild_child_order(&to_parent)?;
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
        // `JackrabbitNode.rename` is an `ItemWriteOperation` on the node
        // itself: a protected node is refused (`write-access-control.md`
        // §5.1).
        self.check_not_protected(path)?;
        self.check_relocation(path, &to, false)?;
        let next = if self.parent_is_orderable(&parent_path)? {
            // `parent.getNodes()`: hidden children are not siblings.
            let names: Vec<String> = self
                .child_names(&parent_path)?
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
        self.check_not_protected(&parent_path)?;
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
        if self
            .existing_node_mut(parent_path)?
            .try_reorder(name, before)
        {
            self.session.update(parent_path);
            return Ok(());
        }

        let listed = self.child_order_at(parent_path)?.unwrap_or_default();
        let rebuild = before.is_none_or(|target| !listed.iter().any(|child| child == target));
        let children = if rebuild {
            ordered_child_names(&listed, self.builder_child_names(parent_path)?)
        } else {
            listed
        };
        let mut names = Vec::with_capacity(children.len());
        let mut found = false;
        for child in children {
            if Some(child.as_str()) == before {
                names.push(name.to_owned());
                found = true;
            }
            if child != name {
                names.push(child);
            }
        }
        if before.is_none() {
            names.push(name.to_owned());
        } else if !found {
            return Err(not_found(parent_path));
        }
        self.session.update(parent_path);
        let provider = self.provider;
        let parent = self.existing_node_mut(parent_path)?;
        set_child_order(provider, parent, names)?;
        parent.children.order_complete = rebuild;
        Ok(())
    }

    /// `WorkspaceDelegate.copy`: from the segment's base, which is the
    /// persisted head the copy commits on (the tree holds nothing else).
    pub(super) fn copy_node(&mut self, from: &ContentPath, to: &ContentPath) -> EditResult<()> {
        self.check_relocation(from, to, true)?;
        let (to_parent, to_name) = Self::split(to)?;
        self.check_not_protected(&to_parent)?;
        let source = self.stored_view(from)?.ok_or_else(|| not_found(from))?;
        if to.is_same_or_descendant_of(from) {
            // `WorkspaceCopy.copy` iterates the live source's children while
            // it adds below them, so each level copies the copy just made:
            // the recursion has no end and overflows any stack (measured in
            // the image: 1 497 levels on a 512 KiB stack, 14 734 on 4 MiB).
            return Err(EditError::rule(
                "StackOverflowError",
                from.as_str(),
                format!(
                    "java.lang.StackOverflowError: WorkspaceCopy.copy recurses without end \
                     copying {from} into itself at {to}"
                ),
            ));
        }
        let parent_types = {
            let (session, root) = self.session_parts();
            let parent = existing_in(session.provider, root, &to_parent)?;
            effective_types_of(&session, parent)?
        };
        let mut copier = Copier {
            provider: self.provider,
            registry: &self.registry,
            translated: HashMap::new(),
            session: SessionBuilder::default(),
            values: &mut self.values,
        };
        let mut copy = copier.copy(&source, to, &parent_types)?;
        copier.remap(&source, &mut copy, to)?;
        copy.placed = true;
        let provider = self.provider;
        self.session.update(to);
        let parent = existing_in(provider, &mut self.root, &to_parent)?;
        place_child(parent, &to_name, copy);
        append_to_child_order(provider, &mut self.session, parent, &to_parent, &to_name)?;
        Ok(())
    }
}

struct Copier<'copy, 'provider> {
    provider: &'provider dyn SegmentProvider,
    registry: &'copy NodeTypeRegistry<'provider>,
    translated: HashMap<String, String>,
    /// The copy's own session: Oak builds it in a fresh root whose order
    /// nothing reads, so the model is only fed.
    session: SessionBuilder,
    /// The batch's user, clock and generated-value log.
    values: &'copy mut SessionValues,
}

const MAX_COPY_DEPTH: usize = 256;
const MAX_COPY_VISITS: usize = 1_000_000;

fn enter_source_node(
    source: &NodeState<'_>,
    active_records: &mut HashSet<RecordIdentifier>,
    depth: usize,
    visits: &mut usize,
) -> EditResult<RecordIdentifier> {
    if depth >= MAX_COPY_DEPTH {
        return Err(EditError::Store(crate::Error::InvalidFormat {
            details: format!("copy traversal exceeds maximum depth of {MAX_COPY_DEPTH}"),
        }));
    }
    *visits += 1;
    if *visits > MAX_COPY_VISITS {
        return Err(EditError::Store(crate::Error::InvalidFormat {
            details: format!("copy traversal exceeds {MAX_COPY_VISITS} nodes"),
        }));
    }
    let record = source.record_identifier();
    if !active_records.insert(record) {
        return Err(EditError::Store(crate::Error::InvalidFormat {
            details: format!(
                "node record {record} is contained in its own subtree; the node records form a \
                 cycle"
            ),
        }));
    }
    Ok(record)
}

impl<'provider> Copier<'_, 'provider> {
    /// The child names a copy iterates the source in: `getChildren()` of
    /// the source in a fresh root — its `NAMES` `:childOrder`, then the
    /// unlisted children in stored order (`OrderedChildnameIterator` over
    /// an untouched builder) — hidden children excluded.
    fn source_children(source: &NodeState<'_>) -> EditResult<Vec<String>> {
        let stored: Vec<String> = source
            .child_node_entries()?
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        let order = source
            .property(CHILD_ORDER)?
            .map(typed_property)
            .filter(|order| order.is_multiple() && order.property_type() == PropertyType::Name)
            .map(|order| {
                order
                    .values()
                    .iter()
                    .filter_map(|value| match value {
                        TypedValue::Name(name) => Some(name.clone()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            });
        let ordered = match order {
            Some(order) => ordered_child_names(&order, stored),
            None => stored,
        };
        Ok(ordered
            .into_iter()
            .filter(|name| !name.starts_with(':'))
            .collect())
    }

    /// `WorkspaceCopy.copy` of `source` to `path`, under a parent whose
    /// effective types are `parent_types`: `TreeUtil.addChild` with the
    /// source's primary type (the parent's default child type when it has
    /// none), its properties, its mixins, a fresh `jcr:uuid`, its children.
    fn copy(
        &mut self,
        source: &NodeState<'_>,
        path: &ContentPath,
        parent_types: &[std::rc::Rc<NodeType<'provider>>],
    ) -> EditResult<EditedNode> {
        let mut active_records = HashSet::new();
        let mut visits = 0;
        self.copy_bounded(
            source,
            path,
            parent_types,
            &mut active_records,
            0,
            &mut visits,
        )
    }

    fn copy_bounded(
        &mut self,
        source: &NodeState<'_>,
        path: &ContentPath,
        parent_types: &[std::rc::Rc<NodeType<'provider>>],
        active_records: &mut HashSet<RecordIdentifier>,
        depth: usize,
        visits: &mut usize,
    ) -> EditResult<EditedNode> {
        let record = enter_source_node(source, active_records, depth, visits)?;
        let result = self.copy_node(source, path, parent_types, active_records, depth, visits);
        active_records.remove(&record);
        result
    }

    fn copy_node(
        &mut self,
        source: &NodeState<'_>,
        path: &ContentPath,
        parent_types: &[std::rc::Rc<NodeType<'provider>>],
        active_records: &mut HashSet<RecordIdentifier>,
        depth: usize,
        visits: &mut usize,
    ) -> EditResult<EditedNode> {
        let template = source.template()?;
        let node_type = child_type(
            self.registry,
            parent_types,
            path,
            template.primary_type.as_deref(),
        )?;
        let mut node = EditedNode::stored(source.record_identifier());
        let provider = self.provider;
        set_primary_type_of(provider, &mut node, &node_type.name)?;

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
        let mut session = Session {
            provider,
            registry: self.registry,
            builder: &mut self.session,
            values: self.values,
            autocreate_types: Vec::new(),
        };
        autocreate(&mut session, &mut node, &node_type, path, &supplied)?;
        set_mixin_property(provider, &mut node, None)?;
        for mixin in &template.mixin_types {
            add_mixin(&mut session, &mut node, path, mixin, &supplied)?;
        }
        let child_types = effective_types_of(&session, &node)?;

        if let Some(identifier) = properties
            .iter()
            .find(|property| property.name == "jcr:uuid")
        {
            let fresh = self.values.identifier(path, "jcr:uuid")?;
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
        let names = Self::source_children(source)?;
        for name in &names {
            let child_path = path.stored_child(name);
            let child_source = source
                .child_node(name)?
                .ok_or_else(|| not_found(&child_path))?;
            let child = self.copy_bounded(
                &child_source,
                &child_path,
                &child_types,
                active_records,
                depth + 1,
                visits,
            )?;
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
        let mut active_records = HashSet::new();
        let mut visits = 0;
        self.remap_bounded(source, node, path, &mut active_records, 0, &mut visits)
    }

    fn remap_bounded(
        &self,
        source: &NodeState<'_>,
        node: &mut EditedNode,
        path: &ContentPath,
        active_records: &mut HashSet<RecordIdentifier>,
        depth: usize,
        visits: &mut usize,
    ) -> EditResult<()> {
        if self.translated.is_empty() {
            return Ok(());
        }
        let record = enter_source_node(source, active_records, depth, visits)?;
        let result = self.remap_node(source, node, path, active_records, depth, visits);
        active_records.remove(&record);
        result
    }

    fn remap_node(
        &self,
        source: &NodeState<'_>,
        node: &mut EditedNode,
        path: &ContentPath,
        active_records: &mut HashSet<RecordIdentifier>,
        depth: usize,
        visits: &mut usize,
    ) -> EditResult<()> {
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
            self.remap_bounded(
                &child_source,
                &mut child,
                &child_path,
                active_records,
                depth + 1,
                visits,
            )?;
            if !child.is_unchanged() {
                node.children
                    .insert(name, EditedChild::Present(Box::new(child)));
            }
        }
        Ok(())
    }
}
