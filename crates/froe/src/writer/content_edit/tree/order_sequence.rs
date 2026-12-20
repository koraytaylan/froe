//! Splice distinct child names in constant expected time. Slot zero joins
//! the tail to the head. Stored names occupy slots 1 through `base_len` in
//! stored order, so a link i -> i+1 reproduces one step of that order.
//! Counting those links makes undo exact without comparing two long lists
//! on each move. A repeated stored name precludes equality with a distinct
//! list, as does a missing or non-NAMES base.

use std::collections::HashMap;
use std::sync::Arc;

use crate::content::property::PropertyType;
use crate::writer::content_edit::model::TypedProperty;

use super::child_order::listed_names;

#[derive(Clone, Debug)]
struct Slot {
    name: Arc<str>,
    previous: usize,
    next: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct OrderSequence {
    positions: HashMap<Arc<str>, usize>,
    slots: Vec<Slot>,
    length: usize,
    base_len: Option<usize>,
    matching_links: usize,
}

impl OrderSequence {
    /// Build from a list of distinct names. A detached slot points to
    /// itself and can be reused when a removed name is added again.
    pub(super) fn new(order: &TypedProperty, base: Option<&TypedProperty>) -> Option<Self> {
        let mut sequence = Self {
            positions: HashMap::with_capacity(order.values().len()),
            slots: vec![Slot {
                name: Arc::default(),
                previous: 0,
                next: 0,
            }],
            length: 0,
            base_len: None,
            matching_links: 0,
        };
        if let Some(base) = base.filter(|property| {
            property.is_multiple() && property.property_type() == PropertyType::Name
        }) {
            for name in listed_names(base) {
                sequence.slot(name);
            }
            if sequence.positions.len() == base.values().len() {
                sequence.base_len = Some(base.values().len());
            }
        }
        for name in listed_names(order) {
            let position = sequence.slot(name);
            if sequence.slots[position].next != position {
                return None;
            }
            sequence.insert_before(position, 0);
        }
        Some(sequence)
    }

    fn slot(&mut self, name: &str) -> usize {
        if let Some(&position) = self.positions.get(name) {
            return position;
        }
        let position = self.slots.len();
        let name = Arc::<str>::from(name);
        self.positions.insert(name.clone(), position);
        self.slots.push(Slot {
            name,
            previous: position,
            next: position,
        });
        position
    }

    fn link(&mut self, from: usize, to: usize) {
        if self.base_len.is_some_and(|length| from < length) {
            self.matching_links -= usize::from(self.slots[from].next == from + 1);
            self.matching_links += usize::from(to == from + 1);
        }
        self.slots[from].next = to;
        self.slots[to].previous = from;
    }

    pub(super) fn remove(&mut self, name: &str) {
        if let Some(&position) = self.positions.get(name) {
            self.detach(position);
        }
    }

    fn detach(&mut self, position: usize) {
        let slot = &self.slots[position];
        if slot.next != position {
            self.link(slot.previous, slot.next);
            self.link(position, position);
            self.length -= 1;
        }
    }

    fn insert_before(&mut self, position: usize, destination: usize) {
        self.link(self.slots[destination].previous, position);
        self.link(position, destination);
        self.length += 1;
    }

    /// The next sibling returned by `parent.getNodes()` in a complete order.
    pub(super) fn next_visible(&self, name: &str) -> Option<&str> {
        let &position = self.positions.get(name)?;
        let mut next = self.slots[position].next;
        while next != 0 && next != position {
            let slot = &self.slots[next];
            if !slot.name.starts_with(':') {
                return Some(&slot.name);
            }
            next = slot.next;
        }
        None
    }

    /// An unlisted destination requires the session builder's full order.
    /// An unlisted source is simply inserted.
    pub(super) fn move_before(&mut self, name: &str, before: Option<&str>) -> bool {
        let destination = match before {
            None => 0,
            Some(target) => match self.positions.get(target) {
                Some(&position) if self.slots[position].next != position => position,
                _ => return false,
            },
        };
        let position = self.slot(name);
        if position != destination {
            self.detach(position);
            self.insert_before(position, destination);
        }
        true
    }

    pub(super) fn matches_base(&self) -> bool {
        self.base_len == Some(self.length) && self.matching_links == self.length
    }

    pub(super) fn names(&self) -> Vec<String> {
        let mut names = Vec::with_capacity(self.length);
        let mut position = self.slots[0].next;
        while position != 0 {
            names.push(self.slots[position].name.to_string());
            position = self.slots[position].next;
        }
        names
    }
}
