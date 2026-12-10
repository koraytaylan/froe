//! `IndexDefinition.updateDefinition` on the synchronous Lucene path: the
//! `indexRules` node `createIndexRules` synthesizes for a definition in
//! the old format, written as Oak persists it (`write-index-lifecycle.md`
//! §6.6), and the rewritten definition the editor then reads its rules
//! from.
//!
//! `oak-search` 1.90.0, `FulltextIndexEditorContext`'s constructor: once
//! the definition is built, `isOfOldFormat()` — no `indexRules` — calls
//! `updateDefinition(definition)`, which on the writable builder of a
//! definition without `async`
//!
//! ```java
//! indexDefn.setChildNode(INDEX_RULES, createIndexRules(defn).getNodeState());
//! indexDefn.setProperty(INDEX_VERSION, determineIndexFormatVersion(defn).getVersion());
//! indexDefn.removeProperty(DECLARING_NODE_TYPES);   // and includePropertyNames,
//! …                                                // excludePropertyNames, orderedProps,
//! indexDefn.child(PROP_NODE).remove();             // fulltextEnabled; and `properties`
//! ```
//!
//! Every node `createIndexRules` builds is `markAsNtUnstructured`: a
//! `jcr:primaryType` `NAME` `nt:unstructured`. A property node's settings
//! are written first and the copied properties of the definition's own
//! `properties/<name>` node over them; two names mapping to one node name
//! (a property literally named `prop0` beside a generated one) share the
//! node, later writes winning, and both stay in the `:childOrder`.

use std::collections::BTreeMap;

use crate::content::SegmentProvider;
use crate::content::node::{NodeState, PropertyState, PropertyValues};
use crate::content::property::{PropertyType, PropertyValue};
use crate::content::value::BinaryValue;
use crate::error::Result;
use crate::index::IndexError;
use crate::index::lucene::documents::definition_settings;
use crate::index::lucene::documents::old_format::{
    OldFormatRules, PROPERTIES_CHILD, REMOVED_PROPERTIES, create_index_rules,
};
use crate::index::lucene::documents::rules::DEFAULT_FORMAT_VERSION;
use crate::segment::record::RecordIdentifier;
use crate::writer::commit::{NodeEdits, rewrite_node_with_edits};
use crate::writer::content_edit::problem::EditResult;
use crate::writer::index::definition_update::INDEX_VERSION_PROPERTY;
use crate::writer::record_writer::{
    ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite, RecordWriter, SegmentSink,
};

use super::NewWriter;

/// The state an editor reads its rules from: `state` itself when it has
/// `indexRules`, else `state` with the rules `createIndexRules` builds for
/// it — what Oak's `IndexDefinition` constructor holds in memory — written
/// beside the commit. `Err` is what the constructor throws reading the
/// old format.
///
/// # Errors
///
/// Propagates the writes.
pub(super) fn rules_view<'provider, Sink: SegmentSink>(
    provider: &'provider dyn SegmentProvider,
    new_writer: &mut NewWriter<'_, Sink>,
    state: &NodeState<'provider>,
    index_path: &str,
) -> EditResult<std::result::Result<NodeState<'provider>, IndexError>> {
    if state.child_node(INDEX_RULES)?.is_some() {
        return Ok(Ok(*state));
    }
    if let Err(error) = definition_settings::check(state, index_path) {
        return Ok(Err(error));
    }
    let synthesized = match create_index_rules(state, index_path) {
        Ok(synthesized) => synthesized,
        Err(error) => return Ok(Err(error)),
    };
    let mut writer = new_writer()?;
    let index_rules = write_index_rules(&mut writer, &synthesized)?;
    let view = write_rewritten_definition(
        provider,
        &mut writer,
        state,
        index_rules,
        DEFAULT_FORMAT_VERSION,
    )?;
    writer.finish()?;
    Ok(Ok(NodeState::new(provider, view)))
}

/// `JcrConstants.NT_UNSTRUCTURED`, which `markAsNtUnstructured` writes.
const UNSTRUCTURED: &str = "nt:unstructured";

/// `JcrConstants.JCR_PRIMARYTYPE`.
const PRIMARY_TYPE: &str = "jcr:primaryType";

/// `JcrConstants.JCR_MIXINTYPES`.
const MIXIN_TYPES: &str = "jcr:mixinTypes";

/// `IndexDefinition.OAK_CHILD_ORDER`.
const CHILD_ORDER: &str = ":childOrder";

/// `FulltextIndexConstants.INDEX_RULES`.
pub(super) const INDEX_RULES: &str = "indexRules";

/// One node as `createIndexRules` builds it: its properties by name, in
/// the order they were first set — the template sorts them anyway. A
/// `NAME` `jcr:primaryType` and a `NAMES` `jcr:mixinTypes` are the
/// template's, as Oak's writer stores them.
#[derive(Default)]
struct BuiltNode {
    primary_type: Option<String>,
    mixin_types: Vec<String>,
    properties: Vec<PropertyToWrite>,
}

impl BuiltNode {
    /// `setProperty`: replaces a property of the same name.
    fn set(&mut self, property: PropertyToWrite) {
        self.remove(&property.name);
        self.properties.push(property);
    }

    fn remove(&mut self, name: &str) {
        self.properties.retain(|existing| existing.name != name);
        match name {
            PRIMARY_TYPE => self.primary_type = None,
            MIXIN_TYPES => self.mixin_types.clear(),
            _ => {}
        }
    }

    /// `markAsNtUnstructured`.
    fn mark_as_unstructured(&mut self) {
        self.remove(PRIMARY_TYPE);
        self.primary_type = Some(UNSTRUCTURED.to_owned());
    }

    /// `setProperty(ps)` of a stored property: same name, type, arity and
    /// values — a binary by its own value record.
    fn copy<Sink: SegmentSink>(
        &mut self,
        writer: &mut RecordWriter<Sink>,
        property: &PropertyState,
    ) -> Result<()> {
        match (
            property.name.as_str(),
            &property.values,
            property.property_type,
        ) {
            (
                PRIMARY_TYPE,
                PropertyValues::Single(PropertyValue::Name(name)),
                PropertyType::Name,
            ) => {
                self.remove(PRIMARY_TYPE);
                self.primary_type = Some(name.clone());
            }
            (MIXIN_TYPES, PropertyValues::Multiple(values), PropertyType::Name) => {
                self.remove(MIXIN_TYPES);
                self.mixin_types = values.iter().filter_map(PropertyValue::as_text).collect();
            }
            _ => self.set(copied(writer, property)?),
        }
        Ok(())
    }

    fn write<Sink: SegmentSink>(
        self,
        writer: &mut RecordWriter<Sink>,
        children: Vec<(String, RecordIdentifier)>,
    ) -> Result<RecordIdentifier> {
        let children = match children.len() {
            0 => ChildNodesToWrite::Zero,
            1 => {
                let (name, node) = children
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| unreachable!("one child"));
                ChildNodesToWrite::One { name, node }
            }
            _ => ChildNodesToWrite::Many(children),
        };
        writer.write_node(
            self.primary_type.as_deref(),
            &self.mixin_types,
            &children,
            &self.properties,
        )
    }
}

/// Writes `indexRules`, as `createIndexRules` builds it.
///
/// # Errors
///
/// Propagates the reads of the copied property nodes and the writes.
pub(super) fn write_index_rules<Sink: SegmentSink>(
    writer: &mut RecordWriter<Sink>,
    rules: &OldFormatRules<'_>,
) -> Result<RecordIdentifier> {
    let properties_node = write_properties_node(writer, rules)?;
    let mut rule_records = Vec::with_capacity(rules.node_types.len());
    for node_type in &rules.node_types {
        let mut rule = BuiltNode::default();
        rule.mark_as_unstructured();
        match &rules.include_property_types {
            Some(stored) => rule.copy(writer, stored)?,
            None => rule.set(string_value(writer, "includePropertyTypes", "all")?),
        }
        if OldFormatRules::is_not_inherited(node_type) {
            rule.set(boolean_value(writer, "inherited", false)?);
        }
        let record = rule.write(writer, vec![(PROPERTIES_CHILD.to_owned(), properties_node)])?;
        if !rule_records.iter().any(|(name, _)| name == node_type) {
            rule_records.push((node_type.clone(), record));
        }
    }
    let mut root = BuiltNode::default();
    root.mark_as_unstructured();
    root.set(names_value(writer, CHILD_ORDER, &rules.node_types)?);
    root.write(writer, rule_records)
}

/// The `properties` node every rule shares.
fn write_properties_node<Sink: SegmentSink>(
    writer: &mut RecordWriter<Sink>,
    rules: &OldFormatRules<'_>,
) -> Result<RecordIdentifier> {
    let mut nodes: Vec<(String, BuiltNode)> = Vec::new();
    for property in &rules.properties {
        let existing = nodes
            .iter()
            .position(|(name, _)| *name == property.node_name);
        let index = existing.unwrap_or_else(|| {
            let mut node = BuiltNode::default();
            node.mark_as_unstructured();
            nodes.push((property.node_name.clone(), node));
            nodes.len() - 1
        });
        let node = &mut nodes[index].1;
        node.set(string_value(writer, "name", &property.name)?);
        for (setting, value) in &property.settings {
            node.set(boolean_value(writer, setting, *value)?);
        }
        if let Some(source) = &property.copied_from {
            for stored in source.properties()? {
                node.copy(writer, &stored)?;
            }
        }
    }
    let order: Vec<String> = rules
        .properties
        .iter()
        .map(|property| property.node_name.clone())
        .collect();
    let mut children = Vec::with_capacity(nodes.len());
    for (name, node) in nodes {
        children.push((name, node.write(writer, Vec::new())?));
    }
    let mut properties = BuiltNode::default();
    properties.mark_as_unstructured();
    properties.set(names_value(writer, CHILD_ORDER, &order)?);
    properties.write(writer, children)
}

/// The definition as `updateDefinition` leaves it, written beside the
/// commit so the editor can read its rules: `indexRules` added,
/// `properties` and the five flat settings removed, `:version` set.
///
/// # Errors
///
/// Propagates the writes.
pub(super) fn write_rewritten_definition<Sink: SegmentSink>(
    provider: &dyn SegmentProvider,
    writer: &mut RecordWriter<Sink>,
    definition: &NodeState<'_>,
    index_rules: RecordIdentifier,
    version: i64,
) -> Result<RecordIdentifier> {
    let mut edits = NodeEdits {
        property_replacements: vec![PropertyToWrite {
            name: INDEX_VERSION_PROPERTY.to_owned(),
            property_type: PropertyType::Long,
            values: PropertyValuesToWrite::Single(writer.write_string(&version.to_string())?),
        }],
        property_removals: REMOVED_PROPERTIES
            .iter()
            .map(|name| (*name).to_owned())
            .collect(),
        child_edits: BTreeMap::new(),
        child_map: None,
    };
    edits.child_edits.insert(PROPERTIES_CHILD.to_owned(), None);
    edits
        .child_edits
        .insert(INDEX_RULES.to_owned(), Some(index_rules));
    rewrite_node_with_edits(
        provider,
        writer,
        Some(definition.record_identifier()),
        &edits,
    )
}

fn names_value<Sink: SegmentSink>(
    writer: &mut RecordWriter<Sink>,
    name: &str,
    values: &[String],
) -> Result<PropertyToWrite> {
    let mut records = Vec::with_capacity(values.len());
    for value in values {
        records.push(writer.write_string(value)?);
    }
    Ok(PropertyToWrite {
        name: name.to_owned(),
        property_type: PropertyType::Name,
        values: PropertyValuesToWrite::Multiple(records),
    })
}

fn string_value<Sink: SegmentSink>(
    writer: &mut RecordWriter<Sink>,
    name: &str,
    value: &str,
) -> Result<PropertyToWrite> {
    Ok(PropertyToWrite {
        name: name.to_owned(),
        property_type: PropertyType::String,
        values: PropertyValuesToWrite::Single(writer.write_string(value)?),
    })
}

fn boolean_value<Sink: SegmentSink>(
    writer: &mut RecordWriter<Sink>,
    name: &str,
    value: bool,
) -> Result<PropertyToWrite> {
    Ok(PropertyToWrite {
        name: name.to_owned(),
        property_type: PropertyType::Boolean,
        values: PropertyValuesToWrite::Single(writer.write_string(if value {
            "true"
        } else {
            "false"
        })?),
    })
}

/// A stored property's values, rewritten as they are stored.
fn copied<Sink: SegmentSink>(
    writer: &mut RecordWriter<Sink>,
    property: &PropertyState,
) -> Result<PropertyToWrite> {
    let mut write = |value: &PropertyValue| -> Result<RecordIdentifier> {
        match value {
            PropertyValue::Binary(BinaryValue::Inline {
                record_identifier, ..
            }) => Ok(*record_identifier),
            PropertyValue::Binary(BinaryValue::External { blob_identifier }) => {
                writer.write_external_binary_identifier(blob_identifier)
            }
            other => writer.write_string(&other.as_text().unwrap_or_default()),
        }
    };
    let values = match &property.values {
        PropertyValues::Single(value) => PropertyValuesToWrite::Single(write(value)?),
        PropertyValues::Multiple(values) => {
            let mut records = Vec::with_capacity(values.len());
            for value in values {
                records.push(write(value)?);
            }
            PropertyValuesToWrite::Multiple(records)
        }
    };
    Ok(PropertyToWrite {
        name: property.name.clone(),
        property_type: property.property_type,
        values,
    })
}
