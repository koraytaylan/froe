//! Writing a resolved edit tree: bottom-up, each overlay node once, every
//! untouched property slot, child map and subtree preserved by identity.

use crate::content::node::NodeState;
use crate::content::property::double_to_text;
use crate::content::provider::SegmentProvider;
use crate::error::Result;
use crate::segment::record::RecordIdentifier;
use crate::writer::commit::{
    ChildEdits, NodeEdits, TypeEdits, rewrite_node_with_child_edits,
    rewrite_node_with_type_and_edits,
};
use crate::writer::content_edit::model::{BinarySource, ContentPath, TypedProperty, TypedValue};
use crate::writer::record_writer::{
    PropertyToWrite, PropertyValuesToWrite, RecordWriter, SegmentSink,
};

use super::{EditTree, EditedChild, EditedNode};

/// One node whose own state the batch changed: added, removed, or with
/// different properties or mixins. A node that is only on the spine — its
/// record is new because a descendant changed — is not listed.
///
/// A removed node is listed once, at the root of the removed subtree;
/// the subtree walk that expands it for the index stage belongs to the
/// structural operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentChange {
    /// The node's path.
    pub path: ContentPath,
    /// The stored node record before the batch; `None` when added.
    pub before: Option<RecordIdentifier>,
    /// The written node record after the batch; `None` when removed.
    pub after: Option<RecordIdentifier>,
}

/// What writing a changed edit tree produced.
#[derive(Clone, Debug)]
pub struct WrittenContent {
    /// The new content root.
    pub root: RecordIdentifier,
    /// The new super-root: the old one with `root` replaced.
    pub head: RecordIdentifier,
    /// Every node whose own state changed, parents before children.
    pub changes: Vec<ContentChange>,
    /// How many node records the write produced, super-root included.
    pub nodes_written: usize,
}

impl EditTree<'_> {
    /// Writes the changed nodes bottom-up and the super-root above them.
    /// `None` when the batch changed nothing: the caller moves no head.
    pub fn write<Sink: SegmentSink>(
        &self,
        writer: &mut RecordWriter<Sink>,
    ) -> Result<Option<WrittenContent>> {
        if self.is_unchanged() {
            return Ok(None);
        }
        let mut context = WriteContext {
            provider: self.provider(),
            writer,
            changes: Vec::new(),
            nodes_written: 0,
        };
        let root = context.write_node(&ContentPath::root(), self.root(), None)?;
        let mut super_root_edits = ChildEdits::new();
        super_root_edits.insert("root".to_owned(), Some(root));
        let head = rewrite_node_with_child_edits(
            context.provider,
            context.writer,
            Some(self.head()),
            &super_root_edits,
        )?;
        context.nodes_written += 1;
        let mut changes = context.changes;
        changes.sort_by(|first, second| first.path.as_str().cmp(second.path.as_str()));
        Ok(Some(WrittenContent {
            root,
            head,
            changes,
            nodes_written: context.nodes_written,
        }))
    }
}

struct WriteContext<'write, 'provider, Sink: SegmentSink> {
    provider: &'provider dyn SegmentProvider,
    writer: &'write mut RecordWriter<Sink>,
    changes: Vec<ContentChange>,
    nodes_written: usize,
}

impl<Sink: SegmentSink> WriteContext<'_, '_, Sink> {
    /// Writes `node` (at `path`) and its changed descendants. `replaced`
    /// is the stored record an added node takes the place of, when the
    /// batch removed and re-added the name.
    fn write_node(
        &mut self,
        path: &ContentPath,
        node: &EditedNode,
        replaced: Option<RecordIdentifier>,
    ) -> Result<RecordIdentifier> {
        if let (true, Some(base)) = (node.is_unchanged(), node.base) {
            return Ok(base);
        }
        let mut edits = NodeEdits::default();
        for (name, child) in &node.children {
            let child_path = path
                .child(name)
                .unwrap_or_else(|_| unreachable!("overlay names were validated"));
            match child {
                EditedChild::Removed => {
                    let before = self.stored_child(node, name)?;
                    self.changes.push(ContentChange {
                        path: child_path,
                        before,
                        after: None,
                    });
                    edits.child_edits.insert(name.clone(), None);
                }
                EditedChild::Present(child) if child.is_unchanged() => {}
                EditedChild::Present(child) => {
                    let replaced = match child.base {
                        None => self.stored_child(node, name)?,
                        Some(_) => None,
                    };
                    let written = self.write_node(&child_path, child, replaced)?;
                    edits.child_edits.insert(name.clone(), Some(written));
                }
            }
        }
        for (name, change) in &node.properties {
            match change {
                Some(property) => edits
                    .property_replacements
                    .push(self.write_property(name, property)?),
                None => edits.property_removals.push(name.clone()),
            }
        }
        let type_edits = TypeEdits {
            primary_type: node
                .base
                .is_none()
                .then_some(node.added_primary_type.as_deref())
                .flatten(),
            mixin_types: node.mixins.as_deref(),
        };
        let written = rewrite_node_with_type_and_edits(
            self.provider,
            self.writer,
            node.base,
            &type_edits,
            &edits,
        )?;
        self.nodes_written += 1;
        if node.own_state_changed() {
            self.changes.push(ContentChange {
                path: path.clone(),
                before: node.base.or(replaced),
                after: Some(written),
            });
        }
        Ok(written)
    }

    /// The stored child `name` of `node`'s base, if any.
    fn stored_child(&self, node: &EditedNode, name: &str) -> Result<Option<RecordIdentifier>> {
        match node.base {
            Some(base) => Ok(NodeState::new(self.provider, base)
                .child_node(name)?
                .map(|child| child.record_identifier())),
            None => Ok(None),
        }
    }

    fn write_property(&mut self, name: &str, property: &TypedProperty) -> Result<PropertyToWrite> {
        let mut records = Vec::with_capacity(property.values().len());
        for value in property.values() {
            records.push(self.write_value(value)?);
        }
        let values = if property.is_multiple() {
            PropertyValuesToWrite::Multiple(records)
        } else {
            PropertyValuesToWrite::Single(
                records
                    .pop()
                    .unwrap_or_else(|| unreachable!("a single-valued property has one value")),
            )
        };
        Ok(PropertyToWrite {
            name: name.to_owned(),
            property_type: property.property_type(),
            values,
        })
    }

    /// One value record, in the form Oak's `SegmentWriter` writes it:
    /// every non-binary value as the string `getValue(STRING)` returns,
    /// a binary as an inline value record or an external identifier.
    fn write_value(&mut self, value: &TypedValue) -> Result<RecordIdentifier> {
        match value {
            TypedValue::String(text)
            | TypedValue::Date(text)
            | TypedValue::Name(text)
            | TypedValue::Path(text)
            | TypedValue::Reference(text)
            | TypedValue::WeakReference(text)
            | TypedValue::Uri(text)
            | TypedValue::Decimal(text) => self.writer.write_string(text),
            TypedValue::Long(number) => self.writer.write_string(&number.to_string()),
            TypedValue::Double(number) => self.writer.write_string(&double_to_text(*number)),
            TypedValue::Boolean(truth) => {
                self.writer
                    .write_string(if *truth { "true" } else { "false" })
            }
            TypedValue::Binary(source) => self.write_binary(source),
        }
    }

    fn write_binary(&mut self, source: &BinarySource) -> Result<RecordIdentifier> {
        match source {
            // Checked against the store when the operation resolved.
            BinarySource::Preserved { record, .. } => Ok(*record),
            BinarySource::External { identifier } => {
                self.writer.write_external_binary_identifier(identifier)
            }
            BinarySource::Inline(bytes) => self.writer.write_binary_stream(bytes.as_slice()),
            BinarySource::File(path) => {
                let file = std::fs::File::open(path)?;
                self.writer
                    .write_binary_stream(std::io::BufReader::new(file))
            }
        }
    }
}
