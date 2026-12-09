//! `NodeCounterEditor`, incrementally, at one owner
//! (`write-index-lifecycle.md` §6.3, IPS §9.2–§9.4).
//!
//! Every visible node the diff adds or removes below the owner is hashed
//! along its owner-relative path from `SipHash(seed)`, one `for_child`
//! step per element; a hit — `hashCode() & bitMask == 0` — credits
//! `±(bitMask + 1)` to every strict ancestor. On `leave`, each credited
//! path's `:index/<path>` node is created through `child()` and its `:cnt`
//! moved by the offset, removed when the result is not positive; the node
//! itself is never removed. A node changed in place is not counted.

use std::collections::BTreeMap;

use crate::index::counter::sip_hash::SipHash;
use crate::writer::content_edit::changes::NodeChange;
use crate::writer::content_edit::model::{TypedProperty, TypedValue};
use crate::writer::content_edit::problem::EditResult;
use crate::writer::content_edit::tree::{edited_property, set_property};
use crate::writer::index::counter_builder::CounterBuilder;

use super::Cycle;
use super::lifecycle::Judgement;

/// `NodeCounter.COUNT_PROPERTY_NAME`.
const COUNT_PROPERTY: &str = ":cnt";

/// One counter definition's incremental maintenance at its owner.
pub(super) struct CounterMaintenance<'judged, 'provider> {
    judgement: &'judged Judgement<'provider>,
    seed: i64,
    bit_mask: i32,
    /// The offset per credited owner-relative path, `/` for the owner.
    offsets: BTreeMap<String, i64>,
}

impl<'judged, 'provider> CounterMaintenance<'judged, 'provider> {
    pub(super) fn new(
        judgement: &'judged Judgement<'provider>,
        seed: i64,
        resolution: i64,
    ) -> Self {
        Self {
            judgement,
            seed,
            bit_mask: CounterBuilder::bit_mask_of(resolution),
            offsets: BTreeMap::new(),
        }
    }

    /// `childNodeAdded` / `childNodeDeleted` for an added or removed node;
    /// nothing for one changed in place, or for the owner itself.
    pub(super) fn node_changed(&mut self, change: &NodeChange<'_>, relative: &str) {
        let sign = match (&change.before, &change.after) {
            (None, Some(_)) => 1,
            (Some(_), None) => -1,
            _ => return,
        };
        if relative == "/" {
            return;
        }
        let mut hash = SipHash::seeded(self.seed);
        for element in relative.split('/').filter(|element| !element.is_empty()) {
            hash = hash.for_child(element);
        }
        if hash.hash_code() & self.bit_mask != 0 {
            return;
        }
        let increment = sign * (i64::from(self.bit_mask) + 1);
        let mut ancestor = relative;
        while let Some((parent, _)) = ancestor.rsplit_once('/') {
            let parent = if parent.is_empty() { "/" } else { parent };
            *self.offsets.entry(parent.to_owned()).or_insert(0) += increment;
            if parent == "/" {
                break;
            }
            ancestor = parent;
        }
    }

    /// Every editor's `leave` with a non-empty offset map.
    pub(super) fn leave(self, cycle: &mut Cycle<'_, '_>) -> EditResult<()> {
        let provider = cycle.tree.provider();
        for (path, offset) in &self.offsets {
            let mut segments: Vec<&str> =
                self.judgement.segments.iter().map(String::as_str).collect();
            segments.push(":index");
            segments.extend(path.split('/').filter(|element| !element.is_empty()));
            let Some(node) = cycle.tree.node_at_segments(&segments, true)? else {
                continue;
            };
            let current = match edited_property(provider, node, COUNT_PROPERTY)? {
                Some(property) => match property.values() {
                    [TypedValue::Long(count)] => *count,
                    _ => 0,
                },
                None => 0,
            };
            let count = current.wrapping_add(*offset);
            let value = (count > 0).then(|| TypedProperty::single(TypedValue::Long(count)));
            set_property(provider, node, COUNT_PROPERTY, value)?;
        }
        Ok(())
    }
}
