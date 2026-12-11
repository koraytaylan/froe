//! The `HashMap` order model: capacity, growth, plain and tree slots
//! (spec §3, §4). `JavaHashMap` and `JavaHashSet` are views of this.
//!
//! Spec: docs/clean-room/spec-java-hash-collections.md §3, §4.
//! References: Javadoc of `java.util.HashMap` (load factor 0.75, initial
//! capacity 16), `HashMap(int)`, `HashMap(Map)`; CLRS ch. 13.
//! Probe corpus: tests/fixtures/clean-room/wp3-hash-collections/.
//! Written clean-room; no JDK or prior-port source consulted.

use super::keys::{JavaHashed, TableKey};
use super::tree_slot::{Entry, TreeSlot, TreeUpdate};

/// A slot holding this many keys or more turns a new key into a reason to
/// grow or to build a tree (§3.4).
const CROWDED: usize = 8;
/// Below this capacity a crowded slot doubles the table instead (§3.4).
const TREE_CAPACITY: usize = 64;
/// A split half this small stops being a tree (§4.5).
const PLAIN_AFTER_SPLIT: usize = 6;
/// The largest capacity.
const MAXIMUM_CAPACITY: usize = 1 << 30;

/// `s(k)`: the hash with its upper half folded into its lower half.
pub(crate) fn spread(hash: i32) -> i32 {
    hash ^ ((hash as u32) >> 16) as i32
}

/// The smallest power of two at least `wanted` (1 for 0), capped.
pub(super) fn power_of_two_at_least(wanted: usize) -> usize {
    wanted.max(1).next_power_of_two().min(MAXIMUM_CAPACITY)
}

/// The size limit of a capacity: three quarters of it, rounded down.
pub(super) fn limit(capacity: usize) -> usize {
    capacity / 4 * 3 + capacity % 4 * 3 / 4
}

/// `ceil(size / 0.75)` (§3.1), exactly: `ceil(4 * size / 3)`.
pub(super) fn copy_capacity(size: usize) -> usize {
    (size * 4).div_ceil(3)
}

/// One slot of the table.
#[derive(Clone, Debug)]
enum Slot<K, V> {
    Plain(Vec<Entry<K, V>>),
    Tree(TreeSlot<K, V>),
}

impl<K, V> Default for Slot<K, V> {
    fn default() -> Self {
        Self::Plain(Vec::new())
    }
}

/// The capacity the first insertion creates.
#[derive(Clone, Copy, Debug)]
enum FirstCapacity {
    /// `new HashMap()`: 16, unless a `putAll` asks for its own.
    Default,
    /// `new HashMap(n)`.
    Presized(usize),
}

/// A `HashMap`'s keys and values in the image JDK's iteration order.
#[derive(Clone, Debug)]
pub(crate) struct Table<K, V> {
    slots: Vec<Slot<K, V>>,
    len: usize,
    first_capacity: FirstCapacity,
    /// Whether a tree slot has ever held keys its search tree could not
    /// order (spec §4.6).
    tied: bool,
    /// Whether a slot has ever become a tree slot.
    #[cfg(test)]
    treeified: bool,
}

impl<K, V> Default for Table<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K, V> Table<K, V> {
    /// `new HashMap()`.
    pub(crate) fn new() -> Self {
        Self {
            slots: Vec::new(),
            len: 0,
            first_capacity: FirstCapacity::Default,
            tied: false,
            #[cfg(test)]
            treeified: false,
        }
    }

    /// `new HashMap(initial_capacity)`.
    pub(crate) fn with_initial_capacity(initial_capacity: usize) -> Self {
        Self {
            slots: Vec::new(),
            len: 0,
            first_capacity: FirstCapacity::Presized(power_of_two_at_least(initial_capacity)),
            tied: false,
            #[cfg(test)]
            treeified: false,
        }
    }

    /// The number of keys.
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// Whether a slot has ever become a tree slot.
    #[cfg(test)]
    pub(crate) fn was_treeified(&self) -> bool {
        self.treeified
    }

    /// Whether the iteration order is the image's: false once a tree slot
    /// has held two keys of equal hash that `compareTo` cannot order, whose
    /// order the image takes from identity hashes (spec §4.6). It stays
    /// false: every later order descends from that one.
    pub(crate) fn order_is_determined(&self) -> bool {
        !self.tied
    }

    /// The table's capacity; 0 before the first insertion.
    pub(crate) fn capacity(&self) -> usize {
        self.slots.len()
    }

    /// `clear()`: no keys, same capacity.
    pub(crate) fn clear(&mut self) {
        for slot in &mut self.slots {
            *slot = Slot::default();
        }
        self.len = 0;
    }

    /// The entries in iteration order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.slots.iter().flat_map(|slot| {
            let (plain, tree) = match slot {
                Slot::Plain(entries) => (Some(entries.iter()), None),
                Slot::Tree(tree) => (None, Some(tree.iter())),
            };
            plain
                .into_iter()
                .flatten()
                .chain(tree.into_iter().flatten())
                .map(|entry| (&entry.key, &entry.value))
        })
    }

    /// The entries in iteration order, consuming the table.
    pub(crate) fn into_entries(self) -> impl Iterator<Item = (K, V)>
    where
        K: TableKey,
    {
        self.slots.into_iter().flat_map(|slot| {
            match slot {
                Slot::Plain(entries) => entries,
                Slot::Tree(tree) => tree.into_entries(),
            }
            .into_iter()
            .map(|entry| (entry.key, entry.value))
        })
    }
}

impl<K: TableKey, V> Table<K, V> {
    /// The value of `key`.
    pub(crate) fn get(&self, key: &K::View) -> Option<&V> {
        let hash = spread(key.java_hash_code());
        match self.slots.get(self.index(hash))? {
            Slot::Plain(entries) => entries
                .iter()
                .find(|entry| entry.hash == hash && entry.key.table_view().java_equals(key))
                .map(|entry| &entry.value),
            Slot::Tree(tree) => tree.find(hash, key).map(|node| &tree.entry(node).value),
        }
    }

    /// The value of `key`, mutably.
    pub(crate) fn get_mut(&mut self, key: &K::View) -> Option<&mut V> {
        let hash = spread(key.java_hash_code());
        let index = self.index(hash);
        match self.slots.get_mut(index)? {
            Slot::Plain(entries) => entries
                .iter_mut()
                .find(|entry| entry.hash == hash && entry.key.table_view().java_equals(key))
                .map(|entry| &mut entry.value),
            Slot::Tree(tree) => {
                let node = tree.find(hash, key)?;
                Some(&mut tree.entry_mut(node).value)
            }
        }
    }

    /// `put(key, value)`: the previous value, the key keeping its place.
    pub(crate) fn insert(&mut self, key: K, value: V) -> Option<V> {
        if self.slots.is_empty() {
            let capacity = match self.first_capacity {
                FirstCapacity::Default => 16,
                FirstCapacity::Presized(capacity) => capacity,
            };
            self.slots.resize_with(capacity, Slot::default);
        }
        let hash = spread(key.table_view().java_hash_code());
        let index = self.index(hash);
        let crowded = match &mut self.slots[index] {
            Slot::Plain(entries) => {
                if let Some(entry) = entries.iter_mut().find(|entry| {
                    entry.hash == hash && entry.key.table_view().java_equals(key.table_view())
                }) {
                    return Some(std::mem::replace(&mut entry.value, value));
                }
                entries.push(Entry { hash, key, value });
                entries.len() > CROWDED
            }
            Slot::Tree(tree) => {
                if let Some(node) = tree.find(hash, key.table_view()) {
                    return Some(std::mem::replace(&mut tree.entry_mut(node).value, value));
                }
                tree.insert_after_parent(Entry { hash, key, value });
                self.tied |= tree.tied();
                false
            }
        };
        if crowded {
            if self.capacity() < TREE_CAPACITY {
                self.double();
            } else {
                self.treeify(index);
            }
        }
        self.len += 1;
        if self.len > limit(self.capacity()) {
            self.double();
        }
        None
    }

    /// `remove(key)`: the removed key and value.
    pub(crate) fn remove(&mut self, key: &K::View) -> Option<(K, V)> {
        let hash = spread(key.java_hash_code());
        let index = self.index(hash);
        let slot = self.slots.get_mut(index)?;
        let removed = match slot {
            Slot::Plain(entries) => {
                let position = entries.iter().position(|entry| {
                    entry.hash == hash && entry.key.table_view().java_equals(key)
                })?;
                entries.remove(position)
            }
            Slot::Tree(tree) => {
                let node = tree.find(hash, key)?;
                if tree.is_small() {
                    let removed = tree.detach(node, TreeUpdate::Discard);
                    let Slot::Tree(tree) = std::mem::take(slot) else {
                        unreachable!("matched a tree slot")
                    };
                    *slot = Slot::Plain(tree.into_entries());
                    removed
                } else {
                    let removed = tree.detach(node, TreeUpdate::Delete);
                    tree.move_root_to_front();
                    removed
                }
            }
        };
        self.len -= 1;
        Some((removed.key, removed.value))
    }

    /// `putAll(entries)`, `entries` iterating in the argument map's order.
    pub(crate) fn insert_all(&mut self, entries: impl ExactSizeIterator<Item = (K, V)>) {
        let size = entries.len();
        if size == 0 {
            return;
        }
        if self.slots.is_empty() {
            let wanted = power_of_two_at_least(copy_capacity(size));
            self.first_capacity = FirstCapacity::Presized(match self.first_capacity {
                FirstCapacity::Default => wanted,
                FirstCapacity::Presized(capacity) => capacity.max(wanted),
            });
        } else {
            while size > limit(self.capacity()) && self.capacity() < MAXIMUM_CAPACITY {
                self.double();
            }
        }
        for (key, value) in entries {
            self.insert(key, value);
        }
    }

    fn index(&self, hash: i32) -> usize {
        (hash as u32 as usize) & self.capacity().wrapping_sub(1)
    }

    /// Turns the plain slot `index` into a tree slot (§4.1).
    fn treeify(&mut self, index: usize) {
        if let Slot::Plain(entries) = std::mem::take(&mut self.slots[index]) {
            let mut tree = TreeSlot::build(entries);
            tree.move_root_to_front();
            self.tied |= tree.tied();
            self.slots[index] = Slot::Tree(tree);
            #[cfg(test)]
            {
                self.treeified = true;
            }
        }
    }

    /// Doubles the capacity; each slot splits into a low and a high half
    /// that keep their relative order (§3.3, §4.5).
    fn double(&mut self) {
        let old_capacity = self.capacity();
        if old_capacity >= MAXIMUM_CAPACITY {
            return;
        }
        let mut slots = Vec::with_capacity(old_capacity * 2);
        slots.resize_with(old_capacity * 2, Slot::default);
        for (index, slot) in std::mem::take(&mut self.slots).into_iter().enumerate() {
            let (low, high) = split(slot, old_capacity);
            slots[index] = low;
            slots[index + old_capacity] = high;
        }
        self.slots = slots;
    }
}

/// Splits one slot by the bit `old_capacity` of each key's hash.
fn split<K: TableKey, V>(slot: Slot<K, V>, old_capacity: usize) -> (Slot<K, V>, Slot<K, V>) {
    let goes_high = |entry: &Entry<K, V>| (entry.hash as u32 as usize) & old_capacity != 0;
    match slot {
        Slot::Plain(entries) => {
            let (high, low): (Vec<_>, Vec<_>) = entries.into_iter().partition(goes_high);
            (Slot::Plain(low), Slot::Plain(high))
        }
        Slot::Tree(tree) => {
            let all_low = tree.iter().all(|entry| !goes_high(entry));
            let all_high = tree.iter().all(goes_high);
            if (all_low || all_high) && tree.len() > PLAIN_AFTER_SPLIT {
                let whole = Slot::Tree(tree);
                return if all_low {
                    (whole, Slot::default())
                } else {
                    (Slot::default(), whole)
                };
            }
            let (high, low): (Vec<_>, Vec<_>) =
                tree.into_entries().into_iter().partition(goes_high);
            (half(low), half(high))
        }
    }
}

/// A half of a split tree slot whose other half is not empty (§4.5).
fn half<K: TableKey, V>(entries: Vec<Entry<K, V>>) -> Slot<K, V> {
    if entries.len() <= PLAIN_AFTER_SPLIT {
        Slot::Plain(entries)
    } else {
        let mut tree = TreeSlot::build(entries);
        tree.move_root_to_front();
        Slot::Tree(tree)
    }
}

#[cfg(test)]
mod tests {
    use super::{copy_capacity, limit, power_of_two_at_least};

    #[test]
    fn limits_are_three_quarters_rounded_down() {
        let limits: Vec<usize> = [1, 2, 4, 8, 16, 64].into_iter().map(limit).collect();
        assert_eq!(limits, [0, 1, 3, 6, 12, 48]);
    }

    #[test]
    fn presized_capacities_round_up_to_powers_of_two() {
        let capacities: Vec<usize> = [0, 1, 2, 3, 16, 17, 250]
            .into_iter()
            .map(power_of_two_at_least)
            .collect();
        assert_eq!(capacities, [1, 1, 2, 4, 16, 32, 256]);
    }

    #[test]
    fn copies_are_sized_by_the_ceiling_of_size_over_three_quarters() {
        assert_eq!(copy_capacity(6), 8);
        assert_eq!(copy_capacity(12), 16);
        assert_eq!(copy_capacity(13), 18);
    }
}
