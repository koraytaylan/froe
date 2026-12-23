//! Node records: the content tree itself.
//!
//! A node record is a short sequence of record identifiers:
//!
//! | slot | content                                                    |
//! |------|------------------------------------------------------------|
//! | 0    | stable identifier (see [`NodeState::stable_identifier`])   |
//! | 1    | template record                                            |
//! | 2    | child map (many children) *or* child node (one child)      |
//! | 2/3  | property value list (only when the template has properties)|
//!
//! The property value list slot is 2 when the node has no children,
//! 3 otherwise. Entry *i* of that list is the value record of the
//! property at template index *i*; multi-valued properties point at a
//! counted list of value records instead of a single value.

mod external;

use std::sync::Arc;

use crate::content::list::{
    read_counted_list, uncounted_list_entries, uncounted_list_entry, visit_uncounted_list_entries,
};
use crate::content::map::{
    MapEntries, map_entries_with_limits, map_entry, map_size, map_size_with_maximum_work,
};
use crate::content::property::{PropertyType, PropertyValue, read_property_value};
use crate::content::provider::SegmentProvider;
use crate::content::template::{ChildNodeArity, PropertyTemplate, Template};
use crate::content::value::{
    BinaryValue, read_binary_stream, read_string_stored_length,
    read_string_with_stored_byte_budget, verify_binary_content, verify_string_content,
};
use crate::error::{Error, Result};
use crate::segment::record::RecordIdentifier;

/// Maximum cumulative decoded bytes materialized across the elements of a
/// single multi-valued property (64 MiB).
pub const MAX_PROPERTY_MATERIALIZED_BYTES: usize = 64 * 1024 * 1024;

/// One property of a node: its name, type, and decoded values.
#[derive(Clone, PartialEq, Debug)]
pub struct PropertyState {
    /// The property name.
    pub name: String,
    /// The property's type.
    pub property_type: PropertyType,
    /// The decoded values.
    pub values: PropertyValues,
}

/// The values of a property: one for single-valued properties, any number
/// for multi-valued ones.
#[derive(Clone, PartialEq, Debug)]
pub enum PropertyValues {
    /// The value of a single-valued property.
    Single(PropertyValue),
    /// The values of a multi-valued property (possibly empty).
    Multiple(Vec<PropertyValue>),
}

/// A node of the content tree, addressed by its node record.
#[derive(Clone, Copy)]
pub struct NodeState<'provider> {
    provider: &'provider dyn SegmentProvider,
    record_identifier: RecordIdentifier,
}

pub(crate) type ChildNodeEntry<'provider> = (String, NodeState<'provider>);

/// Resumable storage-order children. Only many-child nodes need trie state.
pub(crate) enum ChildNodeEntries<'provider> {
    Single(Option<ChildNodeEntry<'provider>>),
    Many {
        provider: &'provider dyn SegmentProvider,
        cursor: Box<MapEntries<'provider>>,
    },
}

impl<'provider> ChildNodeEntries<'provider> {
    pub(crate) fn next_entry(&mut self) -> Result<Option<ChildNodeEntry<'provider>>> {
        match self {
            Self::Single(entry) => Ok(entry.take()),
            Self::Many { provider, cursor } => Ok(cursor
                .next_entry()?
                .map(|entry| (entry.name, NodeState::new(*provider, entry.value)))),
        }
    }

    pub(crate) fn remaining_declared(&self) -> u64 {
        match self {
            Self::Single(entry) => u64::from(entry.is_some()),
            Self::Many { cursor, .. } => cursor.remaining_declared(),
        }
    }
}

impl<'provider> NodeState<'provider> {
    /// Creates a node state for the node record at `record_identifier`.
    #[must_use]
    pub fn new(
        provider: &'provider dyn SegmentProvider,
        record_identifier: RecordIdentifier,
    ) -> Self {
        Self {
            provider,
            record_identifier,
        }
    }

    /// The provider this state reads its records from.
    #[must_use]
    pub(crate) fn provider(&self) -> &'provider dyn SegmentProvider {
        self.provider
    }

    /// The node record this state reads from.
    #[must_use]
    pub fn record_identifier(&self) -> RecordIdentifier {
        self.record_identifier
    }

    /// The node's template.
    pub fn template(&self) -> Result<Arc<Template>> {
        self.provider.template(self.template_identifier()?)
    }

    /// The node's stable identifier: `<segment UUID>:<record number>`.
    ///
    /// The stable identifier survives compaction: slot 0 either marks the
    /// node itself (a self-reference) or points at a 20-byte block holding
    /// the identifier of the original node record before compaction
    /// rewrote it.
    pub fn stable_identifier(&self) -> Result<String> {
        let view = self.provider.segment(self.record_identifier.segment)?;
        let slot = view.read_record_identifier(self.record_identifier.record_number, 0, 0)?;
        if slot == self.record_identifier {
            // The record number renders as a signed Java int.
            return Ok(format!("{}:{}", slot.segment, slot.record_number as i32));
        }
        let target = self.provider.segment(slot.segment)?;
        let bytes = target.read_bytes(slot.record_number, 0, 20)?;
        let most_significant_bits = u64::from_be_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]);
        let least_significant_bits = u64::from_be_bytes([
            bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15],
        ]);
        let record_number = i32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let segment = crate::segment::identifier::SegmentIdentifier::new(
            most_significant_bits,
            least_significant_bits,
        );
        Ok(format!("{segment}:{record_number}"))
    }

    /// The node's 20-byte stable identifier: the serialized (`msb`, `lsb`,
    /// record number) of the record its identity descends from. When slot 0
    /// is a self reference, this is the node's own record identifier
    /// serialized. Rewriters propagate these bytes so a node keeps its
    /// identity across compaction.
    pub fn stable_identifier_bytes(&self) -> Result<[u8; 20]> {
        let view = self.provider.segment(self.record_identifier.segment)?;
        let slot = view.read_record_identifier(self.record_identifier.record_number, 0, 0)?;
        if slot == self.record_identifier {
            let mut bytes = [0u8; 20];
            bytes[0..8].copy_from_slice(&slot.segment.most_significant_bits.to_be_bytes());
            bytes[8..16].copy_from_slice(&slot.segment.least_significant_bits.to_be_bytes());
            bytes[16..20].copy_from_slice(&slot.record_number.to_be_bytes());
            return Ok(bytes);
        }
        let target = self.provider.segment(slot.segment)?;
        let stored = target.read_bytes(slot.record_number, 0, 20)?;
        let mut bytes = [0u8; 20];
        bytes.copy_from_slice(stored);
        Ok(bytes)
    }

    /// The number of child nodes.
    pub fn child_node_count(&self) -> Result<u64> {
        match self.template()?.child_arity {
            ChildNodeArity::Zero => Ok(0),
            ChildNodeArity::One { .. } => Ok(1),
            ChildNodeArity::Many => map_size(self.provider, self.child_map_identifier()?),
        }
    }

    /// Reads the child count without materializing template names, bounding
    /// map records followed through a many-child diff chain.
    pub(crate) fn child_node_count_with_maximum_work(
        &self,
        maximum_work_units: u64,
    ) -> Result<(u64, u64)> {
        let template_identifier = self.template_identifier()?;
        let view = self.provider.segment(template_identifier.segment)?;
        let head = view.read_u32(template_identifier.record_number, 0)?;
        if head & (1 << 28) != 0 {
            map_size_with_maximum_work(
                self.provider,
                self.child_map_identifier()?,
                maximum_work_units,
            )
        } else if head & (1 << 29) != 0 {
            Ok((0, 0))
        } else {
            Ok((1, 0))
        }
    }

    /// Looks up a child node by name.
    pub fn child_node(&self, name: &str) -> Result<Option<NodeState<'provider>>> {
        match &self.template()?.child_arity {
            ChildNodeArity::Zero => Ok(None),
            ChildNodeArity::One { child_name } => {
                if child_name == name {
                    let child_identifier = self.child_map_identifier()?;
                    Ok(Some(NodeState::new(self.provider, child_identifier)))
                } else {
                    Ok(None)
                }
            }
            ChildNodeArity::Many => {
                let map_identifier = self.child_map_identifier()?;
                Ok(map_entry(self.provider, map_identifier, name)?
                    .map(|child_identifier| NodeState::new(self.provider, child_identifier)))
            }
        }
    }

    /// All child nodes with their names, in storage order.
    pub fn child_node_entries(&self) -> Result<Vec<(String, NodeState<'provider>)>> {
        self.children()?.collect()
    }

    /// Streams children in storage order, stopping at the first read error.
    /// Dropping the iterator skips the rest of the map without decoding it.
    pub fn children(
        &self,
    ) -> Result<impl Iterator<Item = Result<(String, NodeState<'provider>)>> + use<'provider>> {
        let mut cursor = self.child_node_cursor()?;
        let mut failed = false;
        Ok(std::iter::from_fn(move || {
            if failed {
                return None;
            }
            let entry = cursor.next_entry();
            failed = entry.is_err();
            entry.transpose()
        }))
    }

    pub(crate) fn child_node_cursor(&self) -> Result<ChildNodeEntries<'provider>> {
        match &self.template()?.child_arity {
            ChildNodeArity::Zero => Ok(ChildNodeEntries::Single(None)),
            ChildNodeArity::One { child_name } => Ok(ChildNodeEntries::Single(Some((
                child_name.clone(),
                NodeState::new(self.provider, self.child_map_identifier()?),
            )))),
            ChildNodeArity::Many => Ok(ChildNodeEntries::Many {
                provider: self.provider,
                cursor: Box::new(MapEntries::new(
                    self.provider,
                    self.child_map_identifier()?,
                )?),
            }),
        }
    }

    /// Reads child entries after bounding concrete entries, cumulative stored
    /// child-name bytes, and map enumeration work.
    pub(crate) fn child_node_entries_with_limits(
        &self,
        maximum_entries: u64,
        maximum_stored_name_bytes: u64,
        maximum_work_units: u64,
    ) -> Result<(Vec<ChildNodeEntry<'provider>>, u64, u64)> {
        let template_identifier = self.template_identifier()?;
        let view = self.provider.segment(template_identifier.segment)?;
        let head = view.read_u32(template_identifier.record_number, 0)?;
        if head & (1 << 28) != 0 {
            let map_identifier = self.child_map_identifier()?;
            let (entries, stored_name_bytes, visited_map_records) = map_entries_with_limits(
                self.provider,
                map_identifier,
                maximum_entries,
                maximum_stored_name_bytes,
                maximum_work_units,
            )?;
            return Ok((
                entries
                    .into_iter()
                    .map(|entry| (entry.name, NodeState::new(self.provider, entry.value)))
                    .collect(),
                stored_name_bytes,
                visited_map_records,
            ));
        }
        if head & (1 << 29) != 0 {
            return Ok((Vec::new(), 0, 0));
        }

        let has_primary_type = head & (1 << 31) != 0;
        let has_mixin_types = head & (1 << 30) != 0;
        let mixin_count = (head >> 18) & 0x3ff;
        let cursor = 4usize
            + usize::from(has_primary_type) * 6
            + usize::from(has_mixin_types) * mixin_count as usize * 6;
        let child_name_identifier =
            view.read_record_identifier(template_identifier.record_number, cursor, 0)?;
        let mut stored_name_bytes = 0;
        let child_name = read_string_with_stored_byte_budget(
            self.provider,
            child_name_identifier,
            maximum_stored_name_bytes.min(maximum_work_units),
            &mut stored_name_bytes,
        )?;
        let child_identifier = self.child_map_identifier()?;
        Ok((
            vec![(child_name, NodeState::new(self.provider, child_identifier))],
            stored_name_bytes,
            0,
        ))
    }

    /// All properties, in template order, with `jcr:primaryType` and
    /// `jcr:mixinTypes` synthesized from the template head first — the
    /// same view Oak's node state API presents.
    pub fn properties(&self) -> Result<Vec<PropertyState>> {
        self.properties_matching(|_, _| true)
    }

    /// Visits the same properties as [`Self::properties`] in order, decoding
    /// one property at a time. A multi-valued property still holds its entire
    /// array. A read or visitor error stops the walk immediately.
    pub fn visit_properties(&self, visit: impl FnMut(PropertyState) -> Result<()>) -> Result<()> {
        self.visit_properties_matching(|_, _| true, visit)
    }

    /// Reads only the properties whose `(name, property_type)` satisfy
    /// `include`, in the same order as [`Self::properties`] (including
    /// synthesized `jcr:primaryType` and `jcr:mixinTypes` when matched).
    pub(crate) fn properties_matching(
        &self,
        include: impl Fn(&str, PropertyType) -> bool,
    ) -> Result<Vec<PropertyState>> {
        let mut properties = Vec::new();
        self.visit_properties_matching(include, |property| {
            properties.push(property);
            Ok(())
        })?;
        Ok(properties)
    }

    fn visit_properties_matching(
        &self,
        include: impl Fn(&str, PropertyType) -> bool,
        mut visit: impl FnMut(PropertyState) -> Result<()>,
    ) -> Result<()> {
        let template = self.template()?;
        for name in ["jcr:primaryType", "jcr:mixinTypes"] {
            if include(name, PropertyType::Name)
                && let Some(property) = Self::property_from_template_head(&template, name)
            {
                visit(property)?;
            }
        }
        self.visit_matching_stored_properties(&template, include, visit)
    }

    /// The node's *stored* properties, in template order, **without** the
    /// synthesized `jcr:primaryType` and `jcr:mixinTypes`. Rewriting a node
    /// must use this together with the template's primary type and mixin
    /// types, never [`Self::properties`] filtered by name — a property
    /// literally named `jcr:primaryType` of a non-name type is a real
    /// stored property and would otherwise be lost.
    pub fn stored_properties(&self) -> Result<Vec<PropertyState>> {
        let template = self.template()?;
        let mut properties = Vec::with_capacity(template.properties.len());
        self.visit_matching_stored_properties(
            &template,
            |_, _| true,
            |property| {
                properties.push(property);
                Ok(())
            },
        )?;
        Ok(properties)
    }

    /// Walks the property-value list once, decoding only matching slots. A
    /// per-slot descent would re-walk the same bucket records for every
    /// property of the node.
    fn visit_matching_stored_properties(
        &self,
        template: &Template,
        include: impl Fn(&str, PropertyType) -> bool,
        mut visit: impl FnMut(PropertyState) -> Result<()>,
    ) -> Result<()> {
        if !template
            .properties
            .iter()
            .any(|property| include(&property.name, property.property_type))
        {
            return Ok(());
        }
        self.visit_stored_property_records(template, |property, record| {
            if include(&property.name, property.property_type) {
                visit(self.property_from_value(property, record)?)?;
            }
            Ok(())
        })
    }

    /// Visit the stored slots in template order, preserving their identity
    /// even for duplicate names. A slot names a scalar or a counted list
    /// according to its own template entry (node-layer.md §2.3).
    pub(crate) fn visit_stored_property_records(
        &self,
        template: &Template,
        mut visit: impl FnMut(&PropertyTemplate, RecordIdentifier) -> Result<()>,
    ) -> Result<()> {
        if template.properties.is_empty() {
            return Ok(());
        }
        let mut property_index = 0;
        visit_uncounted_list_entries(
            self.provider,
            self.property_list_identifier(template)?,
            template.properties.len() as u64,
            |value_identifier| {
                let property = &template.properties[property_index];
                property_index += 1;
                visit(property, value_identifier)
            },
        )
    }

    /// Looks up a property by name, including the synthesized
    /// `jcr:primaryType` and `jcr:mixinTypes`.
    ///
    /// When the template head carries no synthetic entry for those names,
    /// the lookup falls through to the ordinary property list: a property
    /// literally named `jcr:primaryType` whose type is not a single NAME
    /// is stored as an ordinary property, and Java returns it.
    pub fn property(&self, name: &str) -> Result<Option<PropertyState>> {
        if matches!(name, "jcr:primaryType" | "jcr:mixinTypes")
            && let Some(property) =
                Self::property_from_template_head(self.template()?.as_ref(), name)
        {
            return Ok(Some(property));
        }
        let (template, property_slot) = self.template_property_slot(name)?;
        match property_slot {
            None => Ok(None),
            Some(property_index) => Ok(Some(self.property_at(&template, property_index)?)),
        }
    }

    pub(crate) fn property_from_template_head(
        template: &Template,
        name: &str,
    ) -> Option<PropertyState> {
        if name == "jcr:primaryType"
            && let Some(primary_type) = &template.primary_type
        {
            return Some(PropertyState {
                name: "jcr:primaryType".to_owned(),
                property_type: PropertyType::Name,
                values: PropertyValues::Single(PropertyValue::Name(primary_type.clone())),
            });
        }
        if name == "jcr:mixinTypes" && template.has_mixin_types {
            return Some(PropertyState {
                name: "jcr:mixinTypes".to_owned(),
                property_type: PropertyType::Name,
                values: PropertyValues::Multiple(
                    template
                        .mixin_types
                        .iter()
                        .cloned()
                        .map(PropertyValue::Name)
                        .collect(),
                ),
            });
        }
        None
    }

    /// The value records of the stored property `name`, in value order:
    /// what Oak's `SegmentBlob.toString()` prints for a BINARY value (its
    /// record id). `None` when the template has no such stored property
    /// (`jcr:primaryType` and `jcr:mixinTypes` live in the template).
    pub(crate) fn property_value_records(
        &self,
        name: &str,
    ) -> Result<Option<Vec<RecordIdentifier>>> {
        let (template, property_slot) = self.template_property_slot(name)?;
        let Some(property_index) = property_slot else {
            return Ok(None);
        };
        let list_identifier = self.property_list_identifier(&template)?;
        let value_identifier = uncounted_list_entry(
            self.provider,
            list_identifier,
            template.properties.len() as u64,
            property_index as u64,
        )?;
        if !template.properties[property_index].is_multiple {
            return Ok(Some(vec![value_identifier]));
        }
        let counted = read_counted_list(self.provider, value_identifier)?;
        Ok(Some(match counted.body {
            Some(body) => uncounted_list_entries(self.provider, body, u64::from(counted.size))?,
            None => Vec::new(),
        }))
    }

    fn template_property_slot(&self, name: &str) -> Result<(Arc<Template>, Option<usize>)> {
        self.provider
            .template_property_slot(self.template_identifier()?, name)
    }

    /// Verifies every stored property of this node without materializing
    /// string contents or multi-value property vectors.
    pub fn verify_properties_shallow(&self, verify_inline_binaries: bool) -> Result<()> {
        self.verify_properties_with_external(verify_inline_binaries, None)
    }

    pub(crate) fn verify_properties_with_external(
        &self,
        verify_inline_binaries: bool,
        external: Option<&ExternalCheck<'_>>,
    ) -> Result<()> {
        let template = self.template()?;
        if template.properties.is_empty() {
            return Ok(());
        }
        let list_id = self.property_list_identifier(&template)?;
        let mut index = 0usize;
        visit_uncounted_list_entries(
            self.provider,
            list_id,
            template.properties.len() as u64,
            |value_id| {
                let prop = &template.properties[index];
                index += 1;
                if prop.is_multiple {
                    let counted = read_counted_list(self.provider, value_id)?;
                    if let Some(body) = counted.body {
                        visit_uncounted_list_entries(
                            self.provider,
                            body,
                            u64::from(counted.size),
                            |elem| {
                                verify_property_record(
                                    self.provider,
                                    elem,
                                    prop.property_type,
                                    verify_inline_binaries,
                                    external,
                                )
                            },
                        )?;
                    }
                    Ok(())
                } else {
                    verify_property_record(
                        self.provider,
                        value_id,
                        prop.property_type,
                        verify_inline_binaries,
                        external,
                    )
                }
            },
        )
    }

    /// Reads the property at `property_index` of the template's property
    /// list.
    fn property_at(&self, template: &Template, property_index: usize) -> Result<PropertyState> {
        let list_identifier = self.property_list_identifier(template)?;
        let value_identifier = uncounted_list_entry(
            self.provider,
            list_identifier,
            template.properties.len() as u64,
            property_index as u64,
        )?;
        self.property_from_value(&template.properties[property_index], value_identifier)
    }

    pub(crate) fn property_from_value(
        &self,
        property: &PropertyTemplate,
        value_identifier: RecordIdentifier,
    ) -> Result<PropertyState> {
        let decode = |record| read_property_value(self.provider, record, property.property_type);
        let values = if property.is_multiple {
            PropertyValues::Multiple(self.map_multiple_values(
                property,
                value_identifier,
                |record| {
                    let value = decode(record)?;
                    let bytes = decoded_property_value_bytes(&value);
                    Ok((value, bytes))
                },
            )?)
        } else {
            PropertyValues::Single(decode(value_identifier)?)
        };
        Ok(PropertyState {
            name: property.name.clone(),
            property_type: property.property_type,
            values,
        })
    }

    /// Map one counted list, charging each occurrence for its decoded size
    /// even if the caller already has a rewritten copy of the element.
    pub(crate) fn map_multiple_values<Value>(
        &self,
        property: &PropertyTemplate,
        list: RecordIdentifier,
        mut map: impl FnMut(RecordIdentifier) -> Result<(Value, usize)>,
    ) -> Result<Vec<Value>> {
        let counted = read_counted_list(self.provider, list)?;
        let mut budget = PropertyArrayBudget::new(*self, property, counted.size)?;
        let mut values = Vec::with_capacity((counted.size as usize).min(1 << 16));
        if let Some(body) = counted.body {
            visit_uncounted_list_entries(
                self.provider,
                body,
                u64::from(counted.size),
                |element| {
                    budget.check_stored_value(element)?;
                    let (value, bytes) = map(element)?;
                    budget.charge_decoded_value(bytes)?;
                    values.push(value);
                    Ok(())
                },
            )?;
        }
        Ok(values)
    }

    /// The record identifier in slot 2: the child map for many children,
    /// the single child's node record for one child.
    pub(crate) fn child_map_identifier(&self) -> Result<RecordIdentifier> {
        let view = self.provider.segment(self.record_identifier.segment)?;
        view.read_record_identifier(self.record_identifier.record_number, 0, 2)
    }

    pub(crate) fn template_identifier(&self) -> Result<RecordIdentifier> {
        let view = self.provider.segment(self.record_identifier.segment)?;
        view.read_record_identifier(self.record_identifier.record_number, 0, 1)
    }

    /// The record identifier of the property value list: slot 2 without
    /// children, slot 3 with children.
    pub(crate) fn property_list_identifier(&self, template: &Template) -> Result<RecordIdentifier> {
        if template.properties.is_empty() {
            return Err(Error::InvalidFormat {
                details: format!(
                    "node {} has no properties and therefore no property value list",
                    self.record_identifier
                ),
            });
        }
        let slot = if template.child_arity == ChildNodeArity::Zero {
            2
        } else {
            3
        };
        let view = self.provider.segment(self.record_identifier.segment)?;
        view.read_record_identifier(self.record_identifier.record_number, 0, slot)
    }
}

pub(crate) type ExternalCheck<'a> = dyn Fn(&str) -> Result<()> + 'a;

fn verify_property_record(
    provider: &dyn SegmentProvider,
    value_identifier: RecordIdentifier,
    property_type: PropertyType,
    verify_inline_binaries: bool,
    external: Option<&ExternalCheck<'_>>,
) -> Result<()> {
    match property_type {
        PropertyType::Long | PropertyType::Double | PropertyType::Boolean => {
            read_property_value(provider, value_identifier, property_type).map(|_| ())
        }
        PropertyType::String
        | PropertyType::Date
        | PropertyType::Name
        | PropertyType::Path
        | PropertyType::Reference
        | PropertyType::WeakReference
        | PropertyType::Uri
        | PropertyType::Decimal => verify_string_content(provider, value_identifier),
        PropertyType::Binary => {
            if verify_inline_binaries && external.is_none() {
                return verify_binary_content(provider, value_identifier);
            }
            match read_binary_stream(provider, value_identifier) {
                Ok(mut stream) if verify_inline_binaries => {
                    let mut buffer = [0; 8192];
                    while stream.read_chunk(&mut buffer)? != 0 {}
                    Ok(())
                }
                Ok(_) => Ok(()),
                Err(Error::ExternalBinaryContentUnavailable { blob_identifier }) => {
                    external.map_or(Ok(()), |verify| verify(&blob_identifier))
                }
                Err(Error::ExternalBinaryContentUnavailableByRecord {
                    blob_identifier_record,
                    ..
                }) => match external {
                    Some(verify) => {
                        external::verify_identifier(provider, blob_identifier_record, verify)
                    }
                    None => verify_string_content(provider, blob_identifier_record),
                },
                Err(error) => Err(error),
            }
        }
    }
}

pub(crate) fn decoded_property_value_bytes(value: &PropertyValue) -> usize {
    size_of::<PropertyValue>().saturating_add(match value {
        PropertyValue::String(text)
        | PropertyValue::Date(text)
        | PropertyValue::Name(text)
        | PropertyValue::Path(text)
        | PropertyValue::Reference(text)
        | PropertyValue::WeakReference(text)
        | PropertyValue::Uri(text)
        | PropertyValue::Decimal(text) => text.len(),
        PropertyValue::Binary(BinaryValue::External { blob_identifier }) => blob_identifier.len(),
        PropertyValue::Binary(BinaryValue::Inline { .. }) => size_of::<BinaryValue>(),
        PropertyValue::Long(_) => size_of::<i64>(),
        PropertyValue::Double(_) => size_of::<f64>(),
        PropertyValue::Boolean(_) => size_of::<bool>(),
    })
}

/// Mirrors property materialization limits during streaming copy and comparison.
/// Every occurrence is charged, including references to an already decoded record.
pub(crate) struct PropertyArrayBudget<'node, 'template> {
    node: NodeState<'node>,
    property: &'template PropertyTemplate,
    decoded_bytes: usize,
}

impl<'node, 'template> PropertyArrayBudget<'node, 'template> {
    pub(crate) fn new(
        node: NodeState<'node>,
        property: &'template PropertyTemplate,
        size: u32,
    ) -> Result<Self> {
        let budget = Self {
            node,
            property,
            decoded_bytes: 0,
        };
        budget.check((size as usize).saturating_mul(size_of::<PropertyValue>()))?;
        Ok(budget)
    }

    pub(crate) fn check_stored_value(&self, element: RecordIdentifier) -> Result<()> {
        let stored = if self.property.property_type == PropertyType::Binary {
            0
        } else {
            usize::try_from(read_string_stored_length(self.node.provider, element)?)
                .unwrap_or(usize::MAX)
        };
        self.check(
            self.decoded_bytes
                .saturating_add(size_of::<PropertyValue>())
                .saturating_add(stored),
        )
    }

    pub(crate) fn charge_decoded_value(&mut self, bytes: usize) -> Result<()> {
        self.decoded_bytes = self.decoded_bytes.saturating_add(bytes);
        self.check(self.decoded_bytes)
    }

    fn check(&self, projected: usize) -> Result<()> {
        if projected > MAX_PROPERTY_MATERIALIZED_BYTES {
            return Err(Error::InvalidFormat {
                details: format!(
                    "multi-valued property {:?} on node {} exceeds maximum \
                     materialized size of {MAX_PROPERTY_MATERIALIZED_BYTES} bytes",
                    self.property.name, self.node.record_identifier,
                ),
            });
        }
        Ok(())
    }
}

impl std::fmt::Debug for NodeState<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "NodeState({})", self.record_identifier)
    }
}

#[cfg(test)]
mod tests;
