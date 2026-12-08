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
//! What this stage judges is what the operation itself needs — the node
//! exists, the parent exists, the target is free, a preserved binary is
//! what it claims to be, a `test` holds. Node types, references, index
//! constraints and the hooks froe refuses to emulate are later stages.

mod write;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fmt;

use crate::content::node::NodeState;
use crate::content::property::PropertyType;
use crate::content::provider::SegmentProvider;
use crate::content::value::BinaryValue;
use crate::error::{Error, Result};
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::model::{
    BinarySource, Condition, ContentPath, NodeSpec, Operation, TypedProperty, TypedValue,
};
use crate::writer::content_edit::snapshot::typed_property;

pub use write::{ContentChange, WrittenContent};

/// Why an operation cannot be applied to the content it meets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditProblem {
    /// The node an operation addresses does not exist (at that point in
    /// the batch).
    NodeNotFound {
        /// The missing node.
        path: String,
    },
    /// `add-node` names a node that already exists.
    NodeExists {
        /// The existing node.
        path: String,
    },
    /// `remove-property` names a property the node does not carry.
    PropertyNotFound {
        /// The node.
        path: String,
        /// The missing property.
        name: String,
    },
    /// The content root cannot be removed or added.
    RootNotEditable,
    /// A `{"record":…}` binary does not name an inline binary of the
    /// stated length in this store.
    BinaryRecordMismatch {
        /// The record named.
        record: RecordIdentifier,
        /// What the store holds there, described.
        found: String,
    },
    /// A `test` operation's condition is false.
    PreconditionFailed {
        /// The node tested (or `/` for a head test).
        path: String,
        /// What was expected and what was found.
        details: String,
    },
    /// The operation lands with a later task of plan 0011.
    NotYetSupported {
        /// The operation's name in the edit format.
        operation: &'static str,
    },
}

impl fmt::Display for EditProblem {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditProblem::NodeNotFound { path } => write!(formatter, "no node at {path}"),
            EditProblem::NodeExists { path } => {
                write!(formatter, "a node already exists at {path}")
            }
            EditProblem::PropertyNotFound { path, name } => {
                write!(formatter, "{path} has no property {name}")
            }
            EditProblem::RootNotEditable => {
                write!(formatter, "the content root cannot be added or removed")
            }
            EditProblem::BinaryRecordMismatch { record, found } => write!(
                formatter,
                "binary record {record} is not the binary named: {found}"
            ),
            EditProblem::PreconditionFailed { path, details } => {
                write!(formatter, "test failed at {path}: {details}")
            }
            EditProblem::NotYetSupported { operation } => {
                write!(formatter, "operation {operation} is not supported yet")
            }
        }
    }
}

/// A batch that cannot be resolved: a store failure, or an operation the
/// content refuses.
#[derive(Debug)]
pub enum EditError {
    /// Reading or writing the store failed.
    Store(Error),
    /// Operation `operation` (zero-based, in batch order) was refused.
    Refused {
        /// The operation's position in the batch.
        operation: usize,
        /// Why.
        problem: EditProblem,
    },
}

impl fmt::Display for EditError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditError::Store(error) => error.fmt(formatter),
            EditError::Refused { operation, problem } => {
                write!(formatter, "operation {}: {problem}", operation + 1)
            }
        }
    }
}

impl std::error::Error for EditError {}

impl From<Error> for EditError {
    fn from(error: Error) -> Self {
        EditError::Store(error)
    }
}

/// A child entry of an edited node.
#[derive(Clone, Debug)]
pub(crate) enum EditedChild {
    /// The child is present, possibly changed.
    Present(Box<EditedNode>),
    /// The stored child of this name is removed.
    Removed,
}

/// One node of the overlay: the stored node it derives from, and what the
/// batch changed about it.
#[derive(Clone, Debug, Default)]
pub(crate) struct EditedNode {
    /// The stored node record, or `None` for a node the batch adds.
    pub(crate) base: Option<RecordIdentifier>,
    /// The primary type of an added node. A stored node keeps its own.
    pub(crate) added_primary_type: Option<String>,
    /// Replacement mixin types, when they differ from the base node's.
    pub(crate) mixins: Option<Vec<String>>,
    /// Property changes: `Some` sets, `None` removes a stored property.
    pub(crate) properties: BTreeMap<String, Option<TypedProperty>>,
    /// Children the batch entered, added or removed.
    pub(crate) children: BTreeMap<String, EditedChild>,
}

impl EditedNode {
    fn stored(base: RecordIdentifier) -> Self {
        Self {
            base: Some(base),
            ..Self::default()
        }
    }

    /// Whether the node's own state — type, mixins, properties — differs
    /// from its base.
    pub(crate) fn own_state_changed(&self) -> bool {
        self.base.is_none() || self.mixins.is_some() || !self.properties.is_empty()
    }

    /// Whether writing this node would reproduce its base record.
    pub(crate) fn is_unchanged(&self) -> bool {
        !self.own_state_changed()
            && self.children.values().all(|child| match child {
                EditedChild::Present(node) => node.is_unchanged(),
                EditedChild::Removed => false,
            })
    }
}

/// A node as an operation sees it: in the overlay, or only in the store.
enum NodeView<'tree, 'provider> {
    Edited(&'tree EditedNode),
    Stored(NodeState<'provider>),
}

/// The batch resolved against the stored content root.
pub struct EditTree<'provider> {
    provider: &'provider dyn SegmentProvider,
    head: RecordIdentifier,
    root: EditedNode,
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
            root: EditedNode::stored(root.record_identifier()),
        })
    }

    /// Resolves `operations` in order against the content root of `head`.
    pub fn resolve(
        provider: &'provider dyn SegmentProvider,
        head: RecordIdentifier,
        operations: &[Operation],
    ) -> std::result::Result<Self, EditError> {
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
    pub fn apply(
        &mut self,
        index: usize,
        operation: &Operation,
    ) -> std::result::Result<(), EditError> {
        self.apply_operation(operation)
            .map_err(|failure| match failure {
                EditError::Refused { problem, .. } => EditError::Refused {
                    operation: index,
                    problem,
                },
                EditError::Store(error) => EditError::Store(error),
            })
    }

    fn apply_operation(&mut self, operation: &Operation) -> std::result::Result<(), EditError> {
        match operation {
            Operation::Test { path, condition } => self.test(path, condition),
            Operation::TestHead { head } => {
                if *head == self.head {
                    Ok(())
                } else {
                    Err(refused(EditProblem::PreconditionFailed {
                        path: "/".to_owned(),
                        details: format!("head is {}, not {head}", self.head),
                    }))
                }
            }
            Operation::Set {
                path,
                name,
                property,
            } => {
                self.check_binaries(property)?;
                let provider = self.provider;
                let node = self.existing_node_mut(path)?;
                set_property(provider, node, name, Some(property.clone()))?;
                Ok(())
            }
            Operation::RemoveProperty { path, name } => {
                let provider = self.provider;
                let node = self.existing_node_mut(path)?;
                if !set_property(provider, node, name, None)? {
                    return Err(refused(EditProblem::PropertyNotFound {
                        path: path.as_str().to_owned(),
                        name: name.clone(),
                    }));
                }
                Ok(())
            }
            Operation::AddNode { path, node } => self.add_node(path, node),
            Operation::RemoveNode { path } => self.remove_node(path),
            Operation::SetMixins { path, mixins } => {
                let provider = self.provider;
                let node = self.existing_node_mut(path)?;
                // What the node would carry without an override: the base
                // node's mixins, or none for a node the batch adds.
                let unchanged = match node.base {
                    Some(base) => NodeState::new(provider, base)
                        .template()?
                        .mixin_types
                        .clone(),
                    None => Vec::new(),
                };
                node.mixins = (*mixins != unchanged).then(|| mixins.clone());
                Ok(())
            }
            Operation::Move { .. } => not_yet("move"),
            Operation::Copy { .. } => not_yet("copy"),
            Operation::Rename { .. } => not_yet("rename"),
            Operation::OrderBefore { .. } => not_yet("order-before"),
        }
    }

    /// Refuses a `{"record":…}` binary that is not an inline binary of the
    /// stated length here: writing an identifier the store cannot resolve
    /// would publish a dangling reference.
    fn check_binaries(&self, property: &TypedProperty) -> std::result::Result<(), EditError> {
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
            return Err(refused(EditProblem::BinaryRecordMismatch {
                record: *record,
                found,
            }));
        }
        Ok(())
    }

    fn test(
        &self,
        path: &ContentPath,
        condition: &Condition,
    ) -> std::result::Result<(), EditError> {
        let view = self.view(path)?;
        let failed = |details: String| {
            Err(refused(EditProblem::PreconditionFailed {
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
    fn view(&self, path: &ContentPath) -> Result<Option<NodeView<'_, 'provider>>> {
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
    fn existing_node_mut(
        &mut self,
        path: &ContentPath,
    ) -> std::result::Result<&mut EditedNode, EditError> {
        let segments: Vec<&str> = path.segments().collect();
        enter(self.provider, &mut self.root, &segments)?.ok_or_else(|| {
            refused(EditProblem::NodeNotFound {
                path: path.as_str().to_owned(),
            })
        })
    }

    fn add_node(
        &mut self,
        path: &ContentPath,
        spec: &NodeSpec,
    ) -> std::result::Result<(), EditError> {
        let (Some(parent_path), Some(name)) = (path.parent(), path.name()) else {
            return Err(refused(EditProblem::RootNotEditable));
        };
        if self.exists(path)? {
            return Err(refused(EditProblem::NodeExists {
                path: path.as_str().to_owned(),
            }));
        }
        check_spec_binaries(self, spec)?;
        let name = name.to_owned();
        let parent = self.existing_node_mut(&parent_path)?;
        parent
            .children
            .insert(name, EditedChild::Present(Box::new(added_node(spec))));
        Ok(())
    }

    fn remove_node(&mut self, path: &ContentPath) -> std::result::Result<(), EditError> {
        let (Some(parent_path), Some(name)) = (path.parent(), path.name()) else {
            return Err(refused(EditProblem::RootNotEditable));
        };
        if !self.exists(path)? {
            return Err(refused(EditProblem::NodeNotFound {
                path: path.as_str().to_owned(),
            }));
        }
        let provider = self.provider;
        let parent = self.existing_node_mut(&parent_path)?;
        let stored = match parent.base {
            Some(base) => NodeState::new(provider, base).child_node(name)?.is_some(),
            None => false,
        };
        if stored {
            parent
                .children
                .insert(name.to_owned(), EditedChild::Removed);
        } else {
            parent.children.remove(name);
        }
        Ok(())
    }
}

fn refused(problem: EditProblem) -> EditError {
    EditError::Refused {
        operation: 0,
        problem,
    }
}

fn not_yet(operation: &'static str) -> std::result::Result<(), EditError> {
    Err(refused(EditProblem::NotYetSupported { operation }))
}

fn check_spec_binaries(tree: &EditTree<'_>, spec: &NodeSpec) -> std::result::Result<(), EditError> {
    for (_, property) in &spec.properties {
        tree.check_binaries(property)?;
    }
    for (_, child) in &spec.children {
        check_spec_binaries(tree, child)?;
    }
    Ok(())
}

/// The overlay node an `add-node` creates, with its nested children.
fn added_node(spec: &NodeSpec) -> EditedNode {
    EditedNode {
        base: None,
        added_primary_type: spec.primary_type.clone(),
        mixins: (!spec.mixins.is_empty()).then(|| spec.mixins.clone()),
        properties: spec
            .properties
            .iter()
            .map(|(name, property)| (name.clone(), Some(property.clone())))
            .collect(),
        children: spec
            .children
            .iter()
            .map(|(name, child)| {
                (
                    name.clone(),
                    EditedChild::Present(Box::new(added_node(child))),
                )
            })
            .collect(),
    }
}

/// Descends `segments` below `node`, entering stored nodes into the
/// overlay on the way; `None` when a segment does not exist.
fn enter<'node>(
    provider: &dyn SegmentProvider,
    node: &'node mut EditedNode,
    segments: &[&str],
) -> Result<Option<&'node mut EditedNode>> {
    let Some((first, rest)) = segments.split_first() else {
        return Ok(Some(node));
    };
    if !node.children.contains_key(*first) {
        let Some(base) = node.base else {
            return Ok(None);
        };
        let Some(child) = NodeState::new(provider, base).child_node(first)? else {
            return Ok(None);
        };
        node.children.insert(
            (*first).to_owned(),
            EditedChild::Present(Box::new(EditedNode::stored(child.record_identifier()))),
        );
    }
    match node.children.get_mut(*first) {
        Some(EditedChild::Present(child)) => enter(provider, child, rest),
        _ => Ok(None),
    }
}

/// The stored property of the node's base, as the edit model reads it.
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

/// A property of an overlay node: its change if it has one, its base
/// otherwise, with the type names synthesized from the overlay.
fn edited_property(
    provider: &dyn SegmentProvider,
    node: &EditedNode,
    name: &str,
) -> Result<Option<TypedProperty>> {
    match name {
        "jcr:primaryType" if node.base.is_none() => {
            return Ok(node
                .added_primary_type
                .clone()
                .map(|name| TypedProperty::single(TypedValue::Name(name))));
        }
        "jcr:mixinTypes" if node.mixins.is_some() || node.base.is_none() => {
            let mixins = node.mixins.clone().unwrap_or_default();
            return Ok((!mixins.is_empty()).then(|| {
                TypedProperty::multiple(
                    PropertyType::Name,
                    mixins.into_iter().map(TypedValue::Name).collect(),
                )
                .unwrap_or_else(|_| unreachable!("every mixin is a NAME value"))
            }));
        }
        _ => {}
    }
    match node.properties.get(name) {
        Some(change) => Ok(change.clone()),
        None => base_property(provider, node, name),
    }
}

/// Sets (`Some`) or removes (`None`) a property on an overlay node,
/// recording only a change from the base. Returns whether the property
/// existed before, which `remove-property` requires.
fn set_property(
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
    Ok(existed)
}
