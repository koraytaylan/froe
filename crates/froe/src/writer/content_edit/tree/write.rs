//! Writing a resolved edit tree: bottom-up, each overlay node once, every
//! untouched property slot, child map and subtree preserved by identity.

use std::collections::BTreeMap;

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

use super::data_store::DataStore;
use super::oak_map::Children;
use super::{EditTree, EditedChild, EditedNode};

/// How much of the content a [`ContentChange`] covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeScope {
    /// The node's own state — properties, mixins — changed in place; its
    /// changed descendants are listed on their own.
    Node,
    /// The whole subtree at this path was replaced: every node below
    /// `before` left and every node below `after` arrived, as Oak's diff
    /// reports an added, removed, moved or copied subtree. Descendants are
    /// not listed; a consumer walks the two subtrees.
    Subtree,
}

/// One change the batch made, at one path.
///
/// A node that is only on the spine — its record is new because a
/// descendant changed — is not listed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentChange {
    /// The node's path.
    pub path: ContentPath,
    /// The stored node at this path before the batch; `None` when there
    /// was none.
    pub before: Option<RecordIdentifier>,
    /// The written node at this path after the batch; `None` when there is
    /// none.
    pub after: Option<RecordIdentifier>,
    /// Whether only the node or its whole subtree changed.
    pub scope: ChangeScope,
}

/// What writing a changed edit tree produced.
#[derive(Clone, Debug)]
pub struct WrittenContent {
    /// The new content root.
    pub root: RecordIdentifier,
    /// The new super-root: the old one with `root` replaced.
    pub head: RecordIdentifier,
    /// Every change, in path order (parents before children).
    pub changes: Vec<ContentChange>,
    /// How many node records the write produced, super-root included.
    pub nodes_written: usize,
    /// Every binary written from a file or inline content.
    pub binaries: Vec<WrittenBinary>,
}

/// A binary value written from a file or inline content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WrittenBinary {
    /// The node the property is on.
    pub path: ContentPath,
    /// The property.
    pub property: String,
    /// The number of bytes written.
    pub length: u64,
    /// The CRC32 (IEEE, as `java.util.zip.CRC32`) of those bytes.
    pub crc32: u32,
    /// The external blob id the segment stores, when the binary went to a
    /// data store: a record's `<sha-256>#<length>` or an in-memory `0x…`
    /// id (`write-registration-and-blobs.md` §6.5). `None` for a binary
    /// kept in segments.
    pub blob_identifier: Option<String>,
}

impl EditTree<'_> {
    /// Writes the changed nodes bottom-up and the super-root above them.
    /// `None` when the batch changed nothing: the caller moves no head.
    pub fn write<Sink: SegmentSink>(
        &self,
        writer: &mut RecordWriter<Sink>,
    ) -> Result<Option<WrittenContent>> {
        self.write_with_data_store(writer, None)
    }

    /// [`Self::write`], new binaries of at least 16 512 bytes going to
    /// `data_store` when one is given.
    pub(crate) fn write_with_data_store<Sink: SegmentSink>(
        &self,
        writer: &mut RecordWriter<Sink>,
        data_store: Option<&DataStore>,
    ) -> Result<Option<WrittenContent>> {
        if self.is_unchanged() {
            return Ok(None);
        }
        // Entries of one hash and key in an authorizable root's map
        // (`oak_map`): their values' record identifiers must order as
        // decided, so segments are drawn after the stored values' and in
        // order, and the root's children written in storage order.
        let orders = match self.segment_order() {
            Some(order) => {
                writer.order_segments_after(order.floor)?;
                order.write_orders
            }
            None => Vec::new(),
        };
        let mut context = WriteContext {
            provider: self.provider(),
            writer,
            changes: Vec::new(),
            nodes_written: 0,
            binaries: Vec::new(),
            current: None,
            data_store,
            orders,
            maps: self.committed_maps(),
        };
        let root = context.write_node(&ContentPath::root(), self.root(), None, false)?;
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
        let binaries = context.binaries;
        Ok(Some(WrittenContent {
            root,
            head,
            changes,
            nodes_written: context.nodes_written,
            binaries,
        }))
    }
}

impl EditTree<'_> {
    /// The overlay node at `segments` written as it stands now, without
    /// recording any change: the state Oak's `NodeBuilder.getNodeState()`
    /// returns in the middle of a commit. `None` when there is no such
    /// node.
    pub(crate) fn write_overlay_node<Sink: SegmentSink>(
        &mut self,
        segments: &[&str],
        writer: &mut RecordWriter<Sink>,
    ) -> Result<Option<RecordIdentifier>> {
        let provider = self.provider();
        let path = ContentPath::parse(&format!("/{}", segments.join("/")))
            .unwrap_or_else(|_| ContentPath::root());
        let Some(node) = self.node_at_segments(segments, false)? else {
            return Ok(None);
        };
        let mut context = WriteContext {
            provider,
            writer,
            changes: Vec::new(),
            nodes_written: 0,
            binaries: Vec::new(),
            current: None,
            data_store: None,
            orders: Vec::new(),
            maps: Vec::new(),
        };
        context.write_node(&path, node, None, true).map(Some)
    }
}

struct WriteContext<'write, 'provider, Sink: SegmentSink> {
    provider: &'provider dyn SegmentProvider,
    writer: &'write mut RecordWriter<Sink>,
    changes: Vec<ContentChange>,
    nodes_written: usize,
    binaries: Vec<WrittenBinary>,
    /// The property being written, for naming its binaries.
    current: Option<(ContentPath, String)>,
    /// Where binaries of at least 16 512 bytes go, if not to segments.
    data_store: Option<&'write DataStore>,
    /// Paths whose children are written in the order given, the rest
    /// after them in name order.
    orders: Vec<(ContentPath, Vec<String>)>,
    /// Paths whose child map is written as given (`committed_maps`).
    maps: Vec<(ContentPath, Children)>,
}

impl<Sink: SegmentSink> WriteContext<'_, '_, Sink> {
    /// Writes `node` (at `path`) and its changed descendants. `stored` is
    /// the node stored at this path before the batch, when `node` was
    /// placed here; `inside` is whether an ancestor's change already
    /// covers this path.
    fn write_node(
        &mut self,
        path: &ContentPath,
        node: &EditedNode,
        stored: Option<RecordIdentifier>,
        inside: bool,
    ) -> Result<RecordIdentifier> {
        let written = match node.base {
            Some(base) if node.is_unchanged() => base,
            _ => self.rewrite(path, node, inside || node.placed)?,
        };
        if !inside {
            if node.placed {
                self.changes.push(ContentChange {
                    path: path.clone(),
                    before: stored,
                    after: Some(written),
                    scope: ChangeScope::Subtree,
                });
            } else if node.own_state_changed() {
                self.changes.push(ContentChange {
                    path: path.clone(),
                    before: node.base,
                    after: Some(written),
                    scope: ChangeScope::Node,
                });
            }
        }
        Ok(written)
    }

    fn rewrite(
        &mut self,
        path: &ContentPath,
        node: &EditedNode,
        inside: bool,
    ) -> Result<RecordIdentifier> {
        let mut edits = NodeEdits::default();
        let ordered: Vec<(&String, &EditedChild)> =
            match self.orders.iter().find(|(ordered, _)| ordered == path) {
                Some((_, order)) => {
                    let mut children: Vec<(&String, &EditedChild)> = order
                        .iter()
                        .filter_map(|name| node.children.get_key_value(name))
                        .collect();
                    children.extend(
                        node.children
                            .iter()
                            .filter(|(name, _)| !order.contains(name)),
                    );
                    children
                }
                None => node.children.iter().collect(),
            };
        for (name, child) in ordered {
            let child_path = path.stored_child(name);
            let stored = if node.placed || inside {
                None
            } else {
                self.stored_child(node, name)?
            };
            match child {
                EditedChild::Removed => {
                    if !inside && let Some(before) = stored {
                        self.changes.push(ContentChange {
                            path: child_path,
                            before: Some(before),
                            after: None,
                            scope: ChangeScope::Subtree,
                        });
                    }
                    edits.child_edits.insert(name.clone(), None);
                }
                EditedChild::Present(child) if !child.placed && child.is_unchanged() => {}
                EditedChild::Present(child) => {
                    let written = self.write_node(&child_path, child, stored, inside)?;
                    edits.child_edits.insert(name.clone(), Some(written));
                }
            }
        }
        if let Some(map) = self
            .maps
            .iter()
            .find(|(mapped, _)| mapped == path)
            .and_then(|(_, children)| children.map())
        {
            let mut written = BTreeMap::new();
            for name in map.written_children() {
                let value = match edits.child_edits.get(&name) {
                    Some(Some(value)) => Some(*value),
                    _ => self.stored_child(node, &name)?,
                };
                if let Some(value) = value {
                    written.insert(name, value);
                }
            }
            edits.child_map = Some(map.write_records(self.writer, &written)?);
        }
        for (name, change) in &node.properties {
            self.current = Some((path.clone(), name.clone()));
            match change {
                Some(property) => edits
                    .property_replacements
                    .push(self.write_property(name, property)?),
                None => edits.property_removals.push(name.clone()),
            }
        }
        let type_edits = TypeEdits {
            primary_type: node.primary_type.as_deref(),
            mixin_types: node.mixins.as_ref().map(Option::as_deref),
        };
        let written = rewrite_node_with_type_and_edits(
            self.provider,
            self.writer,
            node.base,
            &type_edits,
            &edits,
        )
        .map_err(|error| match error {
            // Oak's own failure while writing this node: where it failed.
            crate::Error::IndexingStopped {
                rule: None,
                exception,
                details,
            } if details.is_empty() => crate::Error::IndexingStopped {
                rule: None,
                exception,
                details: path.as_str().to_owned(),
            },
            other => other,
        })?;
        self.nodes_written += 1;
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
        let stored = match source {
            // Checked against the store when the operation resolved.
            BinarySource::Preserved { record, .. } => return Ok(*record),
            BinarySource::External { identifier } => {
                return self.writer.write_external_binary_identifier(identifier);
            }
            BinarySource::Inline(bytes) => {
                super::binary::write_binary_value(self.writer, bytes.as_slice(), self.data_store)?
            }
            BinarySource::File(path) => {
                let file = std::fs::File::open(path).map_err(|error| {
                    crate::error::Error::InputOutput(std::io::Error::new(
                        error.kind(),
                        format!("{}: {error}", path.display()),
                    ))
                })?;
                super::binary::write_binary_value(
                    self.writer,
                    std::io::BufReader::new(file),
                    self.data_store,
                )?
            }
        };
        let (path, property) = self
            .current
            .clone()
            .unwrap_or_else(|| (ContentPath::root(), String::new()));
        self.binaries.push(WrittenBinary {
            path,
            property,
            length: stored.length,
            crc32: stored.crc32,
            blob_identifier: stored.blob_identifier,
        });
        Ok(stored.record)
    }
}
