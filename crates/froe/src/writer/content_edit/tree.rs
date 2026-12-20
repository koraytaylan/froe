//! The edit tree: a batch's operations resolved in order against an
//! overlay of the stored content root, then written bottom-up so every
//! touched node is rewritten exactly once.
//!
//! The overlay is a path trie of [`EditedNode`]s. A node enters it only
//! when an operation names it or a descendant; everything else is read
//! straight from the store and, when written, preserved by record
//! identity. Each operation reads the effects of the ones before it, as
//! successive JCR `Session` calls before one `save()` do.
//!
//! The overlay records only *effective* change: setting a property to the
//! value it already stores, or restoring a node's mixins, cancels the
//! entry rather than adding one, so a batch whose every operation is a
//! no-op resolves to an unchanged tree and the caller moves no head
//! ([`EditTree::is_unchanged`]).
//!
//! The session-layer effects of an operation — the `:childOrder` updates,
//! autocreated items, the mixin bookkeeping of `TreeUtil.addMixin`, the
//! `:source-path` of a move and the rebuild of a copy — happen here, as
//! the JCR session layer performs them before the commit hooks run
//! (specification §5.4–§5.7). The hooks themselves judge the written
//! result in a later stage.
//!
//! One tree is one *segment* of a batch: the operations between two save
//! boundaries (`write-session-semantics.md` §0), resolved against the head
//! the previous segment committed. A `copy` commits on its own, so it is
//! always the only operation of its tree; the pipeline splits the batch.

pub(crate) mod access_control;
mod authorizables;
mod binary;
mod blob_id_tracker;
mod child_order;
mod commit_writes;
mod data_store;
pub(crate) mod internal;
mod java_names;
mod locks;
mod oak_map;
mod order_sequence;
mod session;
mod session_builder;
mod structure;
mod types;
mod versioning;
mod write;

#[cfg(test)]
mod session_order_tests;
#[cfg(test)]
mod structure_tests;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashSet};

use crate::content::node::NodeState;
use crate::content::provider::SegmentProvider;
use crate::content::value::BinaryValue;
use crate::error::{Error, Result};
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::model::{
    BinarySource, Condition, ContentPath, NodeSpec, Operation, TypedProperty, TypedValue,
};
use crate::writer::content_edit::node_types::NodeTypeRegistry;
use crate::writer::content_edit::problem::{EditError, EditProblem, EditResult};
use crate::writer::content_edit::session::values::{GeneratedValue, SessionValues};
use crate::writer::content_edit::snapshot::typed_property;
use crate::writer::content_edit::version::CheckedInPolicy;

pub(crate) use binary::{BinaryFiles, create_binaries, uses_external_blob_store};
pub(crate) use blob_id_tracker::track_blob_identifiers;
pub(crate) use child_order::{
    append_to_child_order_of_root_write, names_property, ordered_children,
};
pub(crate) use commit_writes::{CommitWrites, commit_writes};
pub use data_store::{DEFAULT_MIN_RECORD_LENGTH, DataStoreOptions};
pub(crate) use data_store::{
    DataStore, ExternalBlobProblem, ExternalSource, VerifiedRecord, external_content,
    external_length, external_source,
};
pub(crate) use session_builder::SessionBuilder;
pub use write::{ChangeScope, ContentChange, WrittenBinary, WrittenContent};

/// The hidden property Oak keeps the order of an orderable node's children
/// in.
pub(crate) const CHILD_ORDER: &str = ":childOrder";

/// The hidden property `MemoryNodeBuilder.moveTo` annotates a moved node
/// with.
pub(crate) const SOURCE_PATH: &str = ":source-path";

/// A child entry of an edited node.
#[derive(Clone, Debug)]
pub(crate) enum EditedChild {
    /// The child is present, possibly changed.
    Present(Box<EditedNode>),
    /// The stored child of this name is removed.
    Removed,
}

/// Child map of an [`EditedNode`], wrapped so deep overlay subtrees drop
/// iteratively without preventing field-level moves out of `EditedNode`
/// (such as `..EditedNode::default()`).
#[derive(Clone, Debug, Default)]
pub(crate) struct EditedChildren {
    entries: BTreeMap<String, EditedChild>,
    /// A builder rebuild listed each present child exactly once. Any
    /// mutable access to the child map conservatively invalidates this.
    order_complete: bool,
}

impl std::ops::Deref for EditedChildren {
    type Target = BTreeMap<String, EditedChild>;

    fn deref(&self) -> &Self::Target {
        &self.entries
    }
}

impl std::ops::DerefMut for EditedChildren {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.order_complete = false;
        &mut self.entries
    }
}

impl IntoIterator for EditedChildren {
    type Item = (String, EditedChild);
    type IntoIter = std::collections::btree_map::IntoIter<String, EditedChild>;

    fn into_iter(mut self) -> Self::IntoIter {
        std::mem::take(&mut self.entries).into_iter()
    }
}

impl<'a> IntoIterator for &'a EditedChildren {
    type Item = (&'a String, &'a EditedChild);
    type IntoIter = std::collections::btree_map::Iter<'a, String, EditedChild>;

    fn into_iter(self) -> Self::IntoIter {
        self.entries.iter()
    }
}

impl<'a> IntoIterator for &'a mut EditedChildren {
    type Item = (&'a String, &'a mut EditedChild);
    type IntoIter = std::collections::btree_map::IterMut<'a, String, EditedChild>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

impl Drop for EditedChildren {
    fn drop(&mut self) {
        if self.entries.is_empty() {
            return;
        }
        let mut pending = Vec::new();
        drain_edited_children(&mut self.entries, &mut pending);
        while let Some(mut node) = pending.pop() {
            drain_edited_children(&mut node.children.entries, &mut pending);
        }
    }
}

fn drain_edited_children(
    children: &mut BTreeMap<String, EditedChild>,
    pending: &mut Vec<EditedNode>,
) {
    for (_, child) in std::mem::take(children) {
        if let EditedChild::Present(boxed) = child {
            pending.push(*boxed);
        }
    }
}

/// One node of the overlay: the record it derives from, and what the batch
/// changed about it.
#[derive(Clone, Debug, Default)]
pub(crate) struct EditedNode {
    /// The record the node starts from: the stored node at this path, the
    /// source of a move or copy, or `None` for a node the batch adds.
    pub(crate) base: Option<RecordIdentifier>,
    /// Whether the node was put at this path by the batch — added, moved
    /// or copied here — rather than being the stored node at this path.
    pub(crate) placed: bool,
    /// The primary type: of a node without a base, or one written in
    /// place of the base node's (`set-primary-type`, a default type
    /// `TypeEditor` writes) when it differs from it.
    pub(crate) primary_type: Option<String>,
    /// The `jcr:mixinTypes` written in place of the base node's, when it
    /// differs: `Some(None)` for none, `Some(Some(list))` for a `NAMES`
    /// list — empty after the last mixin is removed, as Oak writes it.
    #[expect(
        clippy::option_option,
        reason = "keep, remove and write — an empty NAMES list included — are three cases"
    )]
    pub(crate) mixins: Option<Option<Vec<String>>>,
    /// Property changes: `Some` sets, `None` removes a base property.
    pub(crate) properties: BTreeMap<String, Option<TypedProperty>>,
    /// Live names for `:childOrder`. Read changes through `effective_property`.
    pub(crate) child_order_index: Option<Box<child_order::ChildOrderIndex>>,
    /// Children the batch entered, added or removed.
    pub(crate) children: EditedChildren,
}

impl EditedNode {
    pub(crate) fn stored(base: RecordIdentifier) -> Self {
        Self {
            base: Some(base),
            ..Self::default()
        }
    }

    /// Whether the node's own state — type, mixins, properties — differs
    /// from what is stored at its path.
    pub(crate) fn own_state_changed(&self) -> bool {
        self.placed
            || self.mixins.is_some()
            || (self.base.is_some() && self.primary_type.is_some())
            || !self.properties.is_empty()
    }

    /// Whether writing this node would reproduce its base record.
    pub(crate) fn is_unchanged(&self) -> bool {
        let mut pending = vec![self];
        while let Some(node) = pending.pop() {
            if node.base.is_none()
                || node.mixins.is_some()
                || node.primary_type.is_some()
                || !node.properties.is_empty()
            {
                return false;
            }
            for child in node.children.values() {
                match child {
                    EditedChild::Present(child_node) => {
                        if child_node.placed {
                            return false;
                        }
                        pending.push(child_node);
                    }
                    EditedChild::Removed => return false,
                }
            }
        }
        true
    }
}

/// A node as an operation sees it: in the overlay, or only in the store.
pub(crate) enum NodeView<'tree, 'provider> {
    Edited(&'tree EditedNode),
    Stored(NodeState<'provider>),
}

/// The batch resolved against the stored content root.
pub struct EditTree<'provider> {
    provider: &'provider dyn SegmentProvider,
    head: RecordIdentifier,
    root: EditedNode,
    registry: NodeTypeRegistry<'provider>,
    new_binaries_refused: bool,
    /// The head the whole batch was resolved against, which `test-head`
    /// names; `head` is this segment's base.
    batch_head: RecordIdentifier,
    /// The session builder's touched children, for in-session child order.
    session: SessionBuilder,
    /// The session's user and clock, and what it generated.
    values: SessionValues,
    /// What the tree has applied, for the save-boundary rule.
    boundary: SegmentState,
    /// What the session rule does with a checked-in node
    /// (`write-versioning.md` §5.2).
    checked_in: CheckedInPolicy,
    /// The user manager's state (`write-user-management.md` §6.3).
    users: crate::writer::content_edit::users::UserState,
    /// The authorizable roots' children as Oak last wrote them.
    java_names: java_names::WrittenRoots,
}

/// Where a tree stands with respect to the save boundary a `copy` is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SegmentState {
    /// No operation applied yet.
    #[default]
    Fresh,
    /// Transient session operations applied.
    Transient,
    /// A `copy`, `lock` or `unlock`, which commits on its own, applied.
    Committed,
}

impl<'provider> EditTree<'provider> {
    /// An empty overlay over the content root of the super-root `head`.
    pub fn new(provider: &'provider dyn SegmentProvider, head: RecordIdentifier) -> Result<Self> {
        let root = NodeState::new(provider, head)
            .child_node("root")?
            .ok_or_else(|| Error::InvalidFormat {
                details: "the super-root has no \"root\" child node".to_owned(),
            })?;
        Ok(Self {
            provider,
            head,
            registry: NodeTypeRegistry::new(&root)?,
            root: EditedNode::stored(root.record_identifier()),
            new_binaries_refused: false,
            batch_head: head,
            session: SessionBuilder::default(),
            values: SessionValues::default(),
            boundary: SegmentState::Fresh,
            checked_in: CheckedInPolicy::Refuse,
            users: crate::writer::content_edit::users::UserState::default(),
            java_names: java_names::WrittenRoots::default(),
        })
    }

    /// Gives the session the user id and clock the batch runs with.
    pub(crate) fn set_session_values(&mut self, values: SessionValues) {
        self.session.binary_files = values.binary_files.clone();
        self.values = values;
    }

    /// Every value the tree generated, in order.
    pub(crate) fn take_generated(&mut self) -> Vec<GeneratedValue> {
        self.values.take_log()
    }

    /// Names the head the whole batch started from, for `test-head`, when
    /// this tree resolves a later segment of it.
    pub(crate) fn set_batch_head(&mut self, batch_head: RecordIdentifier) {
        self.batch_head = batch_head;
    }

    /// Resolves `operations` in order against the content root of `head`,
    /// as one segment: a `copy` must be the only operation.
    pub fn resolve(
        provider: &'provider dyn SegmentProvider,
        head: RecordIdentifier,
        operations: &[Operation],
    ) -> EditResult<Self> {
        let mut tree = Self::new(provider, head)?;
        for (index, operation) in operations.iter().enumerate() {
            tree.apply(index, operation)?;
        }
        Ok(tree)
    }

    /// The super-root the overlay was built over.
    #[must_use]
    pub fn head(&self) -> RecordIdentifier {
        self.head
    }

    /// The stored content root.
    #[must_use]
    pub fn base_root(&self) -> RecordIdentifier {
        self.root
            .base
            .unwrap_or_else(|| unreachable!("the root is always stored"))
    }

    /// Whether the batch resolved to no change at all.
    #[must_use]
    pub fn is_unchanged(&self) -> bool {
        self.root.is_unchanged()
    }

    pub(crate) fn root(&self) -> &EditedNode {
        &self.root
    }

    pub(crate) fn provider(&self) -> &'provider dyn SegmentProvider {
        self.provider
    }

    /// Applies one operation, `index` being its position for error reports.
    pub fn apply(&mut self, index: usize, operation: &Operation) -> EditResult<()> {
        crate::writer::content_edit::hooks::check_operation(operation)
            .and_then(|()| self.apply_operation(operation))
            .and_then(|()| self.replay_flushes())
            .map_err(|error| error.at_operation(index))
    }

    /// A `copy`, `lock` or `unlock` commits on its own (specification §0):
    /// it must meet a fresh tree and end it. The pipeline splits a batch so it always
    /// does; a caller that does not is refused rather than given a copy of
    /// stale content.
    fn enter_segment(&mut self, operation: &Operation) -> EditResult<()> {
        let commits_on_its_own = operation.commits_on_its_own();
        self.boundary = match (self.boundary, commits_on_its_own) {
            (SegmentState::Fresh, true) => SegmentState::Committed,
            (SegmentState::Fresh | SegmentState::Transient, false) => SegmentState::Transient,
            _ => {
                return Err(EditError::rule(
                    "save-boundary",
                    "/",
                    "a copy, lock or unlock commits on its own: resolve it in a tree of its \
                     own, after the operations before it are written",
                ));
            }
        };
        Ok(())
    }

    fn apply_operation(&mut self, operation: &Operation) -> EditResult<()> {
        self.enter_segment(operation)?;
        match operation {
            Operation::Test { path, condition } => self.test(path, condition),
            Operation::TestHead { head } => {
                if *head == self.batch_head {
                    Ok(())
                } else {
                    Err(EditError::refused(EditProblem::PreconditionFailed {
                        path: "/".to_owned(),
                        details: format!("head is {}, not {head}", self.batch_head),
                    }))
                }
            }
            Operation::Set {
                path,
                name,
                property,
            } => self.set(path, name, property),
            Operation::RemoveProperty { path, name } => self.remove_property(path, name),
            Operation::AddNode { path, node } => self.add_node(path, node),
            Operation::RemoveNode { path } => self.remove_node(path),
            Operation::SetMixins { path, mixins } => self.set_mixins(path, mixins),
            Operation::SetPrimaryType { path, primary_type } => {
                self.set_primary_type(path, primary_type)
            }
            Operation::Lock { path, deep } => self.lock(path, *deep),
            Operation::Unlock { path } => self.unlock(path),
            Operation::Move { from, to } => self.move_node(from, to),
            Operation::Copy { from, to } => self.copy_node(from, to),
            Operation::Rename { path, name } => self.rename(path, name),
            Operation::OrderBefore { path, before } => self.order_before(path, before.as_deref()),
            Operation::RegisterNamespace { .. }
            | Operation::UnregisterNamespace { .. }
            | Operation::RegisterNodeTypes { .. }
            | Operation::UnregisterNodeTypes { .. }
            | Operation::RegisterPrivilege { .. } => Err(EditError::rule(
                "save-boundary",
                "/",
                "a registration commits through the registry's own root: the pipeline \
                 performs it, not an edit tree",
            )),
            Operation::AccessControl { path, action } => {
                crate::writer::content_edit::access_control::policies::edit_policy_as_client(
                    self,
                    path.as_ref(),
                    action,
                )
            }
            Operation::PrincipalPolicy { principal, action } => {
                crate::writer::content_edit::access_control::principal::edit_principal_policy(
                    self, principal, action,
                )
            }
            Operation::UserManagement { id, action } => {
                crate::writer::content_edit::users::apply(self, id, action)
            }
            Operation::Version { .. } => Err(EditError::rule(
                "save-boundary",
                "/",
                "a version operation commits through the version manager: the pipeline \
                 performs it, not an edit tree",
            )),
        }
    }

    /// Refuses a `{"record":…}` binary that is not an inline binary of the
    /// stated length here: writing an identifier the store cannot resolve
    /// would publish a dangling reference.
    fn check_binaries(&self, property: &TypedProperty) -> EditResult<()> {
        for value in property.values() {
            let TypedValue::Binary(BinarySource::Preserved { record, length }) = value else {
                continue;
            };
            let found = match crate::content::value::read_binary_value(self.provider, *record) {
                Ok(BinaryValue::Inline { length: stored, .. }) if stored == *length => continue,
                Ok(BinaryValue::Inline { length: stored, .. }) => {
                    format!("an inline binary of {stored} bytes")
                }
                Ok(BinaryValue::External { .. }) => "an external binary reference".to_owned(),
                Err(error) => format!("unreadable: {error}"),
            };
            return Err(EditError::refused(EditProblem::BinaryRecordMismatch {
                record: *record,
                found,
            }));
        }
        Ok(())
    }

    fn check_spec_binaries(&self, spec: &NodeSpec) -> EditResult<()> {
        for (_, property) in &spec.properties {
            self.check_binaries(property)?;
            self.check_new_binaries(property)?;
        }
        for (_, child) in &spec.children {
            self.check_spec_binaries(child)?;
        }
        Ok(())
    }

    fn test(&self, path: &ContentPath, condition: &Condition) -> EditResult<()> {
        let view = self.view(path)?;
        let failed = |details: String| {
            Err(EditError::refused(EditProblem::PreconditionFailed {
                path: path.as_str().to_owned(),
                details,
            }))
        };
        match (condition, view) {
            (Condition::Exists(expected), view) => match (expected, view.is_some()) {
                (true, false) => failed("the node does not exist".to_owned()),
                (false, true) => failed("the node exists".to_owned()),
                _ => Ok(()),
            },
            (_, None) => failed("the node does not exist".to_owned()),
            (Condition::PropertyAbsent { name }, Some(view)) => {
                match self.view_property(&view, name)? {
                    None => Ok(()),
                    Some(_) => failed(format!("property {name} is present")),
                }
            }
            (Condition::PropertyEquals { name, property }, Some(view)) => {
                match self.view_property(&view, name)? {
                    Some(found) if found == *property => Ok(()),
                    Some(found) => failed(format!(
                        "property {name} is {}",
                        crate::writer::content_edit::format::print_property(&found)
                    )),
                    None => failed(format!("property {name} is absent")),
                }
            }
        }
    }

    /// The node at `path` as the batch has left it so far.
    pub(crate) fn view(&self, path: &ContentPath) -> Result<Option<NodeView<'_, 'provider>>> {
        let mut current = NodeView::Edited(&self.root);
        for name in path.segments() {
            current = match current {
                NodeView::Edited(node) => match node.children.get(name) {
                    Some(EditedChild::Present(child)) => NodeView::Edited(child),
                    Some(EditedChild::Removed) => return Ok(None),
                    None => match node.base {
                        Some(base) => match NodeState::new(self.provider, base).child_node(name)? {
                            Some(child) => NodeView::Stored(child),
                            None => return Ok(None),
                        },
                        None => return Ok(None),
                    },
                },
                NodeView::Stored(node) => match node.child_node(name)? {
                    Some(child) => NodeView::Stored(child),
                    None => return Ok(None),
                },
            };
        }
        Ok(Some(current))
    }

    /// The node at `path` in the stored content, ignoring the batch.
    pub(crate) fn stored_view(&self, path: &ContentPath) -> Result<Option<NodeState<'provider>>> {
        crate::writer::content_edit::snapshot::node_at(
            NodeState::new(self.provider, self.base_root()),
            path,
        )
    }

    /// A property of a viewed node, including the synthesized
    /// `jcr:primaryType` and `jcr:mixinTypes` a `test` may name.
    fn view_property(
        &self,
        view: &NodeView<'_, 'provider>,
        name: &str,
    ) -> Result<Option<TypedProperty>> {
        match view {
            NodeView::Stored(node) => Ok(node.property(name)?.map(typed_property)),
            NodeView::Edited(node) => edited_property(self.provider, node, name),
        }
    }

    /// Whether a node exists at `path` as the batch has left it so far.
    pub fn exists(&self, path: &ContentPath) -> Result<bool> {
        Ok(self.view(path)?.is_some())
    }

    /// A property of the node at `path` as the batch has left it so far;
    /// `None` when the node or the property is absent.
    pub fn property(&self, path: &ContentPath, name: &str) -> Result<Option<TypedProperty>> {
        match self.view(path)? {
            Some(view) => self.view_property(&view, name),
            None => Ok(None),
        }
    }

    /// The overlay node at `path`, entering it (and its ancestors) into the
    /// overlay; refused when the node does not exist.
    pub(crate) fn existing_node_mut(&mut self, path: &ContentPath) -> EditResult<&mut EditedNode> {
        existing_in(self.provider, &mut self.root, path)
    }

    /// The parent path and name of a non-root `path`.
    pub(crate) fn split(path: &ContentPath) -> EditResult<(ContentPath, String)> {
        match (path.parent(), path.name()) {
            (Some(parent), Some(name)) => Ok((parent, name.to_owned())),
            _ => Err(EditError::refused(EditProblem::RootNotEditable)),
        }
    }

    fn remove_node(&mut self, path: &ContentPath) -> EditResult<()> {
        let (parent_path, name) = Self::split(path)?;
        if !self.exists(path)? {
            return Err(EditError::refused(EditProblem::NodeNotFound {
                path: path.as_str().to_owned(),
            }));
        }
        self.check_not_protected(path)?;
        // `MemoryNodeBuilder.remove()`: the removed node is connected, its
        // name kept as a missing key; then the parent's `:childOrder`.
        self.session.update(path);
        let provider = self.provider;
        let parent = existing_in(provider, &mut self.root, &parent_path)?;
        detach_child(provider, parent, &name)?;
        child_order::remove_from_child_order(
            provider,
            &mut self.session,
            parent,
            &parent_path,
            &name,
        )?;
        Ok(())
    }
}

/// The overlay node at `path` below `root`, entering it (and its
/// ancestors) into the overlay; refused when the node does not exist.
pub(crate) fn existing_in<'node>(
    provider: &dyn SegmentProvider,
    root: &'node mut EditedNode,
    path: &ContentPath,
) -> EditResult<&'node mut EditedNode> {
    let segments: Vec<&str> = path.segments().collect();
    enter(provider, root, &segments)?.ok_or_else(|| {
        EditError::refused(EditProblem::NodeNotFound {
            path: path.as_str().to_owned(),
        })
    })
}

/// Removes child `name` from `parent`, returning it as an overlay node:
/// a stored child becomes a [`EditedChild::Removed`] entry, an overlay
/// child is taken out. `None` when there is no such child.
pub(crate) fn detach_child(
    provider: &dyn SegmentProvider,
    parent: &mut EditedNode,
    name: &str,
) -> Result<Option<EditedNode>> {
    let stored = match parent.base {
        Some(base) => NodeState::new(provider, base).child_node(name)?,
        None => None,
    };
    let taken = match parent.children.remove(name) {
        Some(EditedChild::Present(node)) => Some(*node),
        Some(EditedChild::Removed) => None,
        None => stored
            .as_ref()
            .map(|child| EditedNode::stored(child.record_identifier())),
    };
    // A stored child's name stays as a removal even when an overlay child
    // took its place: what is written must drop the stored one.
    if stored.is_some() && taken.is_some() {
        parent
            .children
            .insert(name.to_owned(), EditedChild::Removed);
    }
    Ok(taken)
}

/// Descends `segments` below `node`, entering stored nodes into the
/// overlay on the way; `None` when a segment does not exist.
fn enter<'node>(
    provider: &dyn SegmentProvider,
    node: &'node mut EditedNode,
    segments: &[&str],
) -> Result<Option<&'node mut EditedNode>> {
    let mut current = node;
    for &segment in segments {
        if !current.children.contains_key(segment) {
            let Some(base) = current.base else {
                return Ok(None);
            };
            let Some(child) = NodeState::new(provider, base).child_node(segment)? else {
                return Ok(None);
            };
            current.children.insert(
                segment.to_owned(),
                EditedChild::Present(Box::new(EditedNode::stored(child.record_identifier()))),
            );
        }
        match current.children.get_mut(segment) {
            Some(EditedChild::Present(child)) => current = child,
            _ => return Ok(None),
        }
    }
    Ok(Some(current))
}

/// The base node's property, as the edit model reads it.
fn base_property(
    provider: &dyn SegmentProvider,
    node: &EditedNode,
    name: &str,
) -> Result<Option<TypedProperty>> {
    match node.base {
        Some(base) => Ok(NodeState::new(provider, base)
            .property(name)?
            .map(typed_property)),
        None => Ok(None),
    }
}

/// The primary type of an overlay node: its `NAME` `jcr:primaryType`.
pub(crate) fn primary_type_of(
    provider: &dyn SegmentProvider,
    node: &EditedNode,
) -> Result<Option<String>> {
    match (&node.primary_type, node.base) {
        (Some(primary), _) => Ok(Some(primary.clone())),
        (None, Some(base)) => Ok(NodeState::new(provider, base)
            .template()?
            .primary_type
            .clone()),
        (None, None) => Ok(None),
    }
}

/// Sets an overlay node's primary type, recording only a change from the
/// base.
pub(crate) fn set_primary_type_of(
    provider: &dyn SegmentProvider,
    node: &mut EditedNode,
    primary: &str,
) -> Result<()> {
    let base = match node.base {
        Some(base) => NodeState::new(provider, base)
            .template()?
            .primary_type
            .clone(),
        None => None,
    };
    node.primary_type =
        (node.base.is_none() || base.as_deref() != Some(primary)).then(|| primary.to_owned());
    Ok(())
}

/// The `jcr:mixinTypes` of an overlay node: `None` when it has none.
pub(crate) fn mixin_property_of(
    provider: &dyn SegmentProvider,
    node: &EditedNode,
) -> Result<Option<Vec<String>>> {
    match (&node.mixins, node.base) {
        (Some(mixins), _) => Ok(mixins.clone()),
        (None, Some(base)) => {
            let template = NodeState::new(provider, base).template()?;
            Ok(template
                .has_mixin_types
                .then(|| template.mixin_types.clone()))
        }
        (None, None) => Ok(None),
    }
}

/// The mixin types of an overlay node, in stored order.
pub(crate) fn mixins_of(provider: &dyn SegmentProvider, node: &EditedNode) -> Result<Vec<String>> {
    Ok(mixin_property_of(provider, node)?.unwrap_or_default())
}

/// The names of an overlay node's children, hidden ones included, in no
/// order the session layer gives them ([`EditTree::child_names`] is that
/// order): the base node's that remain, then the ones the batch added.
pub(crate) fn present_child_names(
    provider: &dyn SegmentProvider,
    node: &EditedNode,
) -> Result<Vec<String>> {
    let mut names = Vec::new();
    let mut in_base = HashSet::new();
    if let Some(base) = node.base {
        for (name, _) in NodeState::new(provider, base).child_node_entries()? {
            match node.children.get_key_value(&name) {
                Some((_, EditedChild::Removed)) => continue,
                Some((key, EditedChild::Present(_))) => {
                    in_base.insert(key.as_str());
                }
                None => {}
            }
            names.push(name);
        }
    }
    for (name, child) in &node.children {
        if matches!(child, EditedChild::Present(_)) && !in_base.contains(name.as_str()) {
            names.push(name.clone());
        }
    }
    Ok(names)
}

/// A property of an overlay node: its change if it has one, its base
/// otherwise, with the type names synthesized from the overlay.
pub(crate) fn edited_property(
    provider: &dyn SegmentProvider,
    node: &EditedNode,
    name: &str,
) -> Result<Option<TypedProperty>> {
    match name {
        "jcr:primaryType" if node.base.is_none() || node.primary_type.is_some() => {
            return Ok(node
                .primary_type
                .clone()
                .map(|name| TypedProperty::single(TypedValue::Name(name))));
        }
        "jcr:mixinTypes" if node.mixins.is_some() || node.base.is_none() => {
            return Ok(node.mixins.clone().flatten().map(names_property));
        }
        _ => {}
    }
    match node.properties.get(name) {
        Some(change) => Ok(change
            .as_ref()
            .map(|property| node.effective_property(name, property).into_owned())),
        None => base_property(provider, node, name),
    }
}

/// Sets (`Some`) or removes (`None`) a property on an overlay node,
/// recording only a change from the base. Returns whether the property
/// existed before, which `remove-property` requires.
pub(crate) fn set_property(
    provider: &dyn SegmentProvider,
    node: &mut EditedNode,
    name: &str,
    value: Option<TypedProperty>,
) -> Result<bool> {
    let base = base_property(provider, node, name)?;
    let existed = match node.properties.get(name) {
        Some(change) => change.is_some(),
        None => base.is_some(),
    };
    if base == value {
        node.properties.remove(name);
    } else {
        node.properties.insert(name.to_owned(), value);
    }
    if name == CHILD_ORDER {
        node.children.order_complete = false;
        node.child_order_index = child_order::ChildOrderIndex::for_parent(node, base.as_ref());
    }
    Ok(existed)
}

/// Sets an overlay node's `jcr:mixinTypes` to the `NAMES` list `mixins`.
pub(crate) fn set_mixins_of(
    provider: &dyn SegmentProvider,
    node: &mut EditedNode,
    mixins: Vec<String>,
) -> Result<()> {
    set_mixin_property(provider, node, Some(mixins))
}

/// Sets (`Some`) or removes (`None`) an overlay node's `jcr:mixinTypes`,
/// recording only a change from the base.
pub(crate) fn set_mixin_property(
    provider: &dyn SegmentProvider,
    node: &mut EditedNode,
    mixins: Option<Vec<String>>,
) -> Result<()> {
    let base = match node.base {
        Some(base) => {
            let template = NodeState::new(provider, base).template()?;
            template
                .has_mixin_types
                .then(|| template.mixin_types.clone())
        }
        None => None,
    };
    node.mixins = (mixins != base).then_some(mixins);
    Ok(())
}

#[cfg(test)]
mod enter_tests {
    use std::fmt::Write as _;

    use super::*;
    use crate::writer::content_edit::fixture::{standard_types, store};
    use crate::writer::memory_segments::MemorySegments;
    use crate::writer::record_writer::RecordWriter;
    use crate::writer::segment_builder::GarbageCollectionGeneration;

    #[test]
    fn existing_in_traverses_deep_tree_on_256k_stack() {
        const DEPTH: usize = 3_000;

        let handle = std::thread::Builder::new()
            .name("existing-in-3000-256k".to_owned())
            .stack_size(256 * 1024)
            .spawn(|| {
                let (segments, head) = store(&standard_types(), vec![]);
                let generation = GarbageCollectionGeneration {
                    generation: 1,
                    full_generation: 1,
                    is_compacted: false,
                };

                let mut chain = EditedNode {
                    primary_type: Some("nt:unstructured".to_owned()),
                    placed: true,
                    ..EditedNode::default()
                };
                chain.properties.insert(
                    "marker".to_owned(),
                    Some(TypedProperty::single(TypedValue::String("leaf".to_owned()))),
                );
                for depth in (1..DEPTH).rev() {
                    let mut parent = EditedNode {
                        primary_type: Some("nt:unstructured".to_owned()),
                        placed: true,
                        ..EditedNode::default()
                    };
                    parent
                        .children
                        .insert(format!("n{depth}"), EditedChild::Present(Box::new(chain)));
                    chain = parent;
                }

                let mut tree = EditTree::new(&segments, head).expect("new edit tree");
                tree.root
                    .children
                    .insert("n0".to_owned(), EditedChild::Present(Box::new(chain)));

                let mut deep_path_text = String::new();
                for depth in 0..DEPTH {
                    write!(&mut deep_path_text, "/n{depth}").expect("write deep path segment");
                }
                let deep_path = ContentPath::parse(&deep_path_text).expect("valid deep path");
                let missing_path = ContentPath::parse(&format!("{deep_path_text}/missing"))
                    .expect("valid missing path");

                // 1. Traverse an in-memory overlay chain of 3,000 levels.
                let found = existing_in(&segments, &mut tree.root, &deep_path)
                    .expect("existing_in finds 3,000-deep overlay node");
                assert!(found.properties.contains_key("marker"));

                let err = existing_in(&segments, &mut tree.root, &missing_path)
                    .expect_err("missing child below leaf must be refused");
                assert!(matches!(
                    err,
                    EditError::Refused {
                        problem: EditProblem::NodeNotFound { .. },
                        ..
                    }
                ));

                // 2. Write the 3,000-level tree and traverse it from stored records.
                let mut writer = RecordWriter::new(MemorySegments::default(), generation);
                let written = tree
                    .write(&mut writer)
                    .expect("write deep tree")
                    .expect("tree changed");
                let written_segments = writer.finish().expect("finish segment writer");

                let mut stored_root = EditedNode::stored(written.root);
                let entered = existing_in(&written_segments, &mut stored_root, &deep_path)
                    .expect("existing_in enters 3,000-deep stored node");
                let prop = edited_property(&written_segments, entered, "marker")
                    .expect("read marker")
                    .expect("marker exists");
                assert_eq!(
                    prop,
                    TypedProperty::single(TypedValue::String("leaf".to_owned()))
                );

                drop(stored_root);
                drop(tree);
            })
            .expect("spawn 256 KiB stack thread");

        handle
            .join()
            .expect("256 KiB stack thread must complete without stack overflow");
    }
}
