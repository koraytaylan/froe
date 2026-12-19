//! Match property occurrences before decoding their values. Only the old
//! slots need an index. The new slots stream in template order.

use std::collections::HashMap;
use std::ops::ControlFlow;

use crate::content::list::ListEntries;
use crate::content::{NodeState, PropertyState, PropertyTemplate, PropertyValues, Template};
use crate::error::Result;
use crate::segment::RecordIdentifier;

use super::{
    DiffVisitor, ExportDifference, InlineComparison, NodeDifference, PropertyChange, display_path,
};

#[derive(Clone, Copy)]
enum Slot<'template> {
    Head(&'static str, &'template Template),
    Stored(&'template PropertyTemplate, RecordIdentifier),
}

impl<'template> Slot<'template> {
    fn name(self) -> &'template str {
        match self {
            Self::Head(name, _) => name,
            Self::Stored(property, _) => &property.name,
        }
    }

    fn decode(self, node: &NodeState<'_>) -> Result<PropertyState> {
        match self {
            Self::Head(name, template) => {
                Ok(NodeState::property_from_template_head(template, name)
                    .expect("only populated head fields are scheduled"))
            }
            Self::Stored(property, record) => node.property_from_value(property, record),
        }
    }
}

/// Synthesized names participate in occurrence matching too. A stored slot
/// may have exactly the same name as a field in the template head.
fn slots<'a>(
    node: &NodeState<'a>,
    template: &'a Template,
) -> Result<impl Iterator<Item = Result<Slot<'a>>> + 'a> {
    let mut records = if template.properties.is_empty() {
        None
    } else {
        Some(ListEntries::new(
            node.provider(),
            node.property_list_identifier(template)?,
            template.properties.len() as u64,
        )?)
    };
    let head = [
        template
            .primary_type
            .is_some()
            .then_some(Slot::Head("jcr:primaryType", template)),
        template
            .has_mixin_types
            .then_some(Slot::Head("jcr:mixinTypes", template)),
    ];
    let stored = template.properties.iter().map(move |property| {
        let record = records
            .as_mut()
            .expect("nonempty property list")
            .next_entry()?
            .expect("one record per template slot");
        Ok(Slot::Stored(property, record))
    });
    Ok(head.into_iter().flatten().map(Ok).chain(stored))
}

pub(super) fn diff_properties(
    binaries: InlineComparison<'_>,
    before: &NodeState<'_>,
    after: &NodeState<'_>,
    path: &str,
    visitor: &mut DiffVisitor<'_>,
) -> Result<()> {
    let old = before.template()?;
    let new = after.template()?;
    let dirty_only = matches!(visitor, DiffVisitor::Dirty(_));
    let mut compare = |pair: Pair<'_>| -> Result<ControlFlow<()>> {
        let change = match pair {
            Pair::Matched(earlier, current) => {
                if let (Slot::Stored(left, old_record), Slot::Stored(right, new_record)) =
                    (earlier, current)
                {
                    // The same record can be interpreted as another type or
                    // even as a counted list. Compare both template flags.
                    if left == right && old_record == new_record {
                        return Ok(ControlFlow::Continue(()));
                    }
                    if dirty_only && left != right {
                        return Ok(mark_dirty(visitor, path));
                    }
                }
                let before = earlier.decode(before)?;
                let after = current.decode(after)?;
                if before.property_type == after.property_type
                    && property_values_equal(binaries, &before.values, &after.values)?
                {
                    return Ok(ControlFlow::Continue(()));
                }
                PropertyChange::Changed { before, after }
            }
            _ if dirty_only => return Ok(mark_dirty(visitor, path)),
            Pair::Added(slot) => PropertyChange::Added(slot.decode(after)?),
            Pair::Removed(slot) => PropertyChange::Removed(slot.decode(before)?),
        };
        visitor.emit_node(NodeDifference::PropertyChanged {
            path: display_path(path),
            change,
        });
        Ok(if dirty_only || matches!(visitor, DiffVisitor::Stopped) {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        })
    };

    let previous = slots(before, &old)?;
    let current = slots(after, &new)?;
    // With aligned templates no index is necessary, even for duplicates.
    if old.primary_type.is_some() == new.primary_type.is_some()
        && old.has_mixin_types == new.has_mixin_types
        && old.properties == new.properties
    {
        for (left, right) in previous.zip(current) {
            if compare(Pair::Matched(left?, right?))?.is_break() {
                break;
            }
        }
        Ok(())
    } else {
        pair_by_name(previous, current, compare)
    }
}

fn mark_dirty(visitor: &mut DiffVisitor<'_>, path: &str) -> ControlFlow<()> {
    visitor.emit_dirty(ExportDifference::PropertiesChanged {
        path: display_path(path),
    });
    ControlFlow::Break(())
}

enum Pair<'template> {
    Added(Slot<'template>),
    Removed(Slot<'template>),
    Matched(Slot<'template>, Slot<'template>),
}

fn pair_by_name<'a>(
    previous: impl Iterator<Item = Result<Slot<'a>>>,
    current: impl Iterator<Item = Result<Slot<'a>>>,
    mut compare: impl FnMut(Pair<'a>) -> Result<ControlFlow<()>>,
) -> Result<()> {
    let previous = previous.collect::<Result<Vec<_>>>()?;
    // Link equal names by index. Each match consumes the oldest remaining
    // occurrence, even if a later one points at the same record.
    let mut first = HashMap::with_capacity(previous.len());
    let mut next = vec![None; previous.len()];
    for (index, slot) in previous.iter().enumerate().rev() {
        next[index] = first.insert(slot.name(), index);
    }

    let mut matched = vec![false; previous.len()];
    for slot in current {
        let slot = slot?;
        let pair = if let Some(index) = first.remove(slot.name()) {
            matched[index] = true;
            if let Some(following) = next[index] {
                first.insert(previous[following].name(), following);
            }
            Pair::Matched(previous[index], slot)
        } else {
            Pair::Added(slot)
        };
        if compare(pair)?.is_break() {
            return Ok(());
        }
    }
    for (slot, paired) in previous.into_iter().zip(matched) {
        if !paired && compare(Pair::Removed(slot))?.is_break() {
            break;
        }
    }
    Ok(())
}

/// Compare in storage order, applying the same binary policy to each
/// element of a multi-valued property as to a single-valued property.
fn property_values_equal(
    binaries: InlineComparison<'_>,
    before: &PropertyValues,
    after: &PropertyValues,
) -> Result<bool> {
    match (before, after) {
        (PropertyValues::Single(before_value), PropertyValues::Single(after_value)) => {
            property_value_equal(binaries, before_value, after_value)
        }
        (PropertyValues::Multiple(before_values), PropertyValues::Multiple(after_values)) => {
            if before_values.len() != after_values.len() {
                return Ok(false);
            }
            for (before_value, after_value) in before_values.iter().zip(after_values) {
                if !property_value_equal(binaries, before_value, after_value)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}

/// Whether two values are equal for this comparison.
fn property_value_equal(
    binaries: InlineComparison<'_>,
    before: &crate::content::property::PropertyValue,
    after: &crate::content::property::PropertyValue,
) -> Result<bool> {
    use crate::content::property::PropertyValue;
    use crate::content::value::BinaryValue;
    if let (
        PropertyValue::Binary(BinaryValue::Inline {
            length: before_length,
            record_identifier: before_record,
        }),
        PropertyValue::Binary(BinaryValue::Inline {
            length: after_length,
            record_identifier: after_record,
        }),
    ) = (before, after)
    {
        if before_length != after_length {
            return Ok(false);
        }
        let InlineComparison::Content(provider) = binaries else {
            return Ok(true);
        };
        return crate::content::value::inline_binary_contents_equal(
            provider,
            *before_record,
            *after_record,
            *before_length,
        );
    }
    // Doubles compare like Java's Double.equals — by bits, so NaN equals
    // NaN and -0.0 differs from 0.0 — where the derived f64 equality
    // would report a NaN property as perpetually changed and a sign flip
    // of zero as unchanged.
    if let (PropertyValue::Double(before_value), PropertyValue::Double(after_value)) =
        (before, after)
    {
        return Ok(
            double_bits_for_equality(*before_value) == double_bits_for_equality(*after_value)
        );
    }
    Ok(before == after)
}

/// The bit pattern Java's `Double.equals` compares: `doubleToLongBits`,
/// which collapses every NaN payload to the canonical quiet NaN. Stored
/// text can only ever parse to the canonical NaN, but exactness costs
/// nothing.
fn double_bits_for_equality(value: f64) -> u64 {
    if value.is_nan() {
        0x7FF8_0000_0000_0000
    } else {
        value.to_bits()
    }
}
