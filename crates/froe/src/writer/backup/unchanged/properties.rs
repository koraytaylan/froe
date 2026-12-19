//! Compare stored slots in template order, retaining only verified record identities
//! and the sizes needed to charge repeated array elements.

use crate::cache::{BoundedCache, CacheWeight};
use crate::content::list::{ListEntries, read_counted_list, visit_uncounted_list_entries};
use crate::content::node::{NodeState, PropertyArrayBudget, decoded_property_value_bytes};
use crate::content::property::{PropertyType, PropertyValue, read_property_value};
use crate::content::template::{PropertyTemplate, Template};
use crate::content::value::{BinaryValue, read_binary_stream};
use crate::error::Result;
use crate::segment::RecordIdentifier;

const VERIFIED_VALUE_BUDGET_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy)]
struct VerifiedSizes {
    source: usize,
    target: usize,
}

impl CacheWeight for VerifiedSizes {
    fn cache_weight(&self) -> usize {
        size_of::<Self>() + 2 * size_of::<(RecordIdentifier, RecordIdentifier, PropertyType)>()
    }
}

pub(super) struct VerifiedValues {
    pairs: BoundedCache<(RecordIdentifier, RecordIdentifier, PropertyType), VerifiedSizes>,
}

impl VerifiedValues {
    pub(super) fn new() -> Self {
        Self {
            pairs: BoundedCache::new(VERIFIED_VALUE_BUDGET_BYTES),
        }
    }

    pub(super) fn properties_equal(
        &mut self,
        source: NodeState<'_>,
        target: NodeState<'_>,
        original: &Template,
        copy: &Template,
    ) -> Result<bool> {
        if original.properties.is_empty() && copy.properties.is_empty() {
            return Ok(true);
        }
        let same_slots = original.properties == copy.properties;
        let equal = if same_slots {
            let mut left = slots(source, original)?;
            let mut right = slots(target, copy)?;
            let mut equal = true;
            for property in &original.properties {
                let left = left.next_entry()?.expect("one record per slot");
                let right = right.next_entry()?.expect("one record per slot");
                if equal && !self.slot_equal(source, target, property, left, right)? {
                    equal = false;
                }
            }
            equal
        } else if original.properties.len() == copy.properties.len() {
            // Compaction may reorder slots. A stable sort pairs duplicate names
            // by occurrence, including ordinary stored jcr:primaryType slots.
            let left = slots_by_name(source, original)?;
            let right = slots_by_name(target, copy)?;
            let mut equal = true;
            for ((property, left), (other, right)) in left.into_iter().zip(right) {
                if property != other || !self.slot_equal(source, target, property, left, right)? {
                    equal = false;
                    break;
                }
            }
            equal
        } else {
            false
        };
        if !equal
            && (!same_slots
                || original
                    .properties
                    .iter()
                    .any(|property| property.is_multiple))
        {
            // The earlier comparison read the lists in full before deciding to
            // replace a destination. Keep unreadable slots from authorizing a copy.
            validate_slots(source, original)?;
            validate_slots(target, copy)?;
        }
        Ok(equal)
    }

    fn slot_equal(
        &mut self,
        source: NodeState<'_>,
        target: NodeState<'_>,
        property: &PropertyTemplate,
        left: RecordIdentifier,
        right: RecordIdentifier,
    ) -> Result<bool> {
        if !property.is_multiple {
            return Ok(self
                .verified_sizes(source, target, property.property_type, left, right)?
                .is_some());
        }
        let left = read_counted_list(source.provider(), left)?;
        let right = read_counted_list(target.provider(), right)?;
        if left.size != right.size {
            return Ok(false);
        }
        let (Some(left_body), Some(right_body)) = (left.body, right.body) else {
            return Ok(true);
        };
        let mut source_budget = PropertyArrayBudget::new(source, property, left.size)?;
        let mut target_budget = PropertyArrayBudget::new(target, property, right.size)?;
        let mut left = ListEntries::new(source.provider(), left_body, u64::from(left.size))?;
        let mut right = ListEntries::new(target.provider(), right_body, u64::from(right.size))?;
        while let Some(element) = left.next_entry()? {
            let other = right.next_entry()?.expect("same declared size");
            source_budget.check_stored_value(element)?;
            target_budget.check_stored_value(other)?;
            let Some(sizes) =
                self.verified_sizes(source, target, property.property_type, element, other)?
            else {
                return Ok(false);
            };
            source_budget.charge_decoded_value(sizes.source)?;
            target_budget.charge_decoded_value(sizes.target)?;
        }
        Ok(true)
    }

    fn verified_sizes(
        &mut self,
        source: NodeState<'_>,
        target: NodeState<'_>,
        property_type: PropertyType,
        left: RecordIdentifier,
        right: RecordIdentifier,
    ) -> Result<Option<VerifiedSizes>> {
        let key = (left, right, property_type);
        if let Some(verified) = self.pairs.get(&key) {
            return Ok(Some(verified));
        }
        let value = read_property_value(source.provider(), left, property_type)?;
        let other = read_property_value(target.provider(), right, property_type)?;
        if !equal_value(source, target, &value, &other)? {
            return Ok(None);
        }
        let sizes = VerifiedSizes {
            source: decoded_property_value_bytes(&value),
            target: decoded_property_value_bytes(&other),
        };
        self.pairs.insert(key, sizes);
        Ok(Some(sizes))
    }
}

fn slots<'store>(node: NodeState<'store>, template: &Template) -> Result<ListEntries<'store>> {
    ListEntries::new(
        node.provider(),
        node.property_list_identifier(template)?,
        template.properties.len() as u64,
    )
}

fn slots_by_name<'template>(
    node: NodeState<'_>,
    template: &'template Template,
) -> Result<Vec<(&'template PropertyTemplate, RecordIdentifier)>> {
    let mut slots = slots(node, template)?;
    let mut sorted = Vec::with_capacity(template.properties.len());
    for property in &template.properties {
        sorted.push((property, slots.next_entry()?.expect("one record per slot")));
    }
    sorted.sort_by(|(left, _), (right, _)| left.name.cmp(&right.name));
    Ok(sorted)
}

fn validate_slots(node: NodeState<'_>, template: &Template) -> Result<()> {
    let mut sizes = BoundedCache::new(VERIFIED_VALUE_BUDGET_BYTES);
    node.visit_stored_property_records(template, |property, record| {
        let mut decoded_size = |element| -> Result<usize> {
            let key = (element, property.property_type);
            if let Some(size) = sizes.get(&key) {
                return Ok(size);
            }
            let value = read_property_value(node.provider(), element, property.property_type)?;
            let size = decoded_property_value_bytes(&value);
            sizes.insert(key, size);
            Ok(size)
        };
        if property.is_multiple {
            let list = read_counted_list(node.provider(), record)?;
            let mut budget = PropertyArrayBudget::new(node, property, list.size)?;
            if let Some(body) = list.body {
                visit_uncounted_list_entries(
                    node.provider(),
                    body,
                    u64::from(list.size),
                    |element| {
                        budget.check_stored_value(element)?;
                        budget.charge_decoded_value(decoded_size(element)?)
                    },
                )?;
            }
        } else {
            decoded_size(record)?;
        }
        Ok(())
    })
}

fn equal_value(
    source: NodeState<'_>,
    target: NodeState<'_>,
    value: &PropertyValue,
    other: &PropertyValue,
) -> Result<bool> {
    match (value, other) {
        // The writer preserves signed zero and canonicalizes NaNs.
        (PropertyValue::Double(left), PropertyValue::Double(right)) => {
            Ok(left.to_bits() == right.to_bits() || left.is_nan() && right.is_nan())
        }
        (
            PropertyValue::Binary(BinaryValue::Inline {
                record_identifier: left,
                ..
            }),
            PropertyValue::Binary(BinaryValue::Inline {
                record_identifier: right,
                ..
            }),
        ) => {
            // Even identical record or block identifiers in two stores
            // can have different bytes. Never use a same-store shortcut.
            let mut original = read_binary_stream(source.provider(), *left)?;
            let mut copy = read_binary_stream(target.provider(), *right)?;
            if original.len() != copy.len() {
                return Ok(false);
            }
            let mut first = [0; 4096];
            let mut second = [0; 4096];
            loop {
                let length = original.read_chunk(&mut first)?;
                if copy.read_chunk(&mut second)? != length || first[..length] != second[..length] {
                    return Ok(false);
                }
                if length == 0 {
                    return Ok(true);
                }
            }
        }
        // External binaries carry the blob identifier only.
        _ => Ok(value == other),
    }
}
