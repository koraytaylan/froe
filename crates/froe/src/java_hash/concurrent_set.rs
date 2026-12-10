//! The key set of a `ConcurrentHashMap` (`ConcurrentHashMap.newKeySet()`)
//! driven by one thread: its iteration order after a history of adds and
//! removes (spec §5). Oak keeps a Lucene directory's file names in such a
//! set and persists its order as `dirListing`.
//!
//! Spec: docs/clean-room/spec-java-hash-collections.md §5.
//! References: Javadoc of `java.util.concurrent.ConcurrentHashMap` and
//! `ConcurrentHashMap.newKeySet()`; CLRS ch. 13.
//! Probe corpus: tests/fixtures/clean-room/wp3-hash-collections/
//! (`ConcurrentSetProbe.java`) and tests/fixtures/java-concurrent-hash-set/.
//! Written clean-room; no JDK or prior-port source consulted.

use super::table::{limit, power_of_two_at_least, spread};
use super::tree_slot::{Entry, TreeSlot, TreeUpdate};
use super::{JavaKey, StoredKey};

/// A key found at this 1-based position of a plain slot, or a key added
/// behind this many, makes the slot crowded.
const CROWDED: usize = 8;
/// Below this capacity a crowded slot grows the table instead.
const TREE_CAPACITY: usize = 64;
/// A split half this small is a plain slot.
const PLAIN_AFTER_SPLIT: usize = 6;
/// The capacity of the first table.
const FIRST_CAPACITY: usize = 16;

/// One slot of the table.
#[derive(Clone, Debug)]
enum Slot<K> {
    Plain(Vec<Entry<K, ()>>),
    Tree(TreeSlot<K, ()>),
}

impl<K> Default for Slot<K> {
    fn default() -> Self {
        Self::Plain(Vec::new())
    }
}

/// `ConcurrentHashMap.newKeySet()` of `String`s in the image JDK's
/// iteration order.
#[derive(Clone, Debug, Default)]
pub(crate) struct ConcurrentHashSet {
    keys: KeySet<String>,
}

impl ConcurrentHashSet {
    /// `ConcurrentHashMap.newKeySet()`.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// `add(name)`: whether the name was new.
    pub(crate) fn add(&mut self, name: &str) -> bool {
        self.keys.insert(name.to_owned())
    }

    /// `remove(name)`: whether the name was present.
    pub(crate) fn remove(&mut self, name: &str) -> bool {
        self.keys.remove(name)
    }

    /// The names in iteration order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &str> {
        self.keys.iter().map(String::as_str)
    }
}

/// The model, generic over the stored key.
#[derive(Clone, Debug)]
struct KeySet<K> {
    slots: Vec<Slot<K>>,
    len: usize,
}

impl<K> Default for KeySet<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K> KeySet<K> {
    fn new() -> Self {
        Self {
            slots: Vec::new(),
            len: 0,
        }
    }

    fn iter(&self) -> impl Iterator<Item = &K> {
        self.slots.iter().flat_map(|slot| {
            let (plain, tree) = match slot {
                Slot::Plain(entries) => (Some(entries.iter()), None),
                Slot::Tree(tree) => (None, Some(tree.iter())),
            };
            plain
                .into_iter()
                .flatten()
                .chain(tree.into_iter().flatten())
                .map(|entry| &entry.key)
        })
    }
}

/// The non-negative mixed hash of this set (§5).
fn mixed<Q: JavaKey + ?Sized>(key: &Q) -> i32 {
    spread(key.hash_code()) & 0x7FFF_FFFF
}

impl<K: StoredKey> KeySet<K> {
    /// `add(key)`: whether the key was new.
    fn insert(&mut self, key: K) -> bool {
        if self.slots.is_empty() {
            self.slots.resize_with(FIRST_CAPACITY, Slot::default);
        }
        let hash = mixed(key.view());
        let index = self.index(hash);
        let (added, crowding) = match &mut self.slots[index] {
            Slot::Plain(entries) => {
                let found = entries
                    .iter()
                    .position(|entry| entry.hash == hash && entry.key.view() == key.view());
                if let Some(position) = found {
                    (false, position + 1)
                } else {
                    entries.push(Entry {
                        hash,
                        key,
                        value: (),
                    });
                    (true, entries.len() - 1)
                }
            }
            Slot::Tree(tree) => {
                if tree.find(hash, key.view()).is_some() {
                    return false;
                }
                tree.insert_at_front(Entry {
                    hash,
                    key,
                    value: (),
                });
                (true, 0)
            }
        };
        if crowding >= CROWDED {
            self.relieve_crowding(index);
        }
        if added {
            self.len += 1;
            while self.len >= limit(self.capacity()) {
                self.double();
            }
        }
        added
    }

    /// `remove(key)`: whether the key was present.
    fn remove(&mut self, key: &K::View) -> bool {
        let hash = mixed(key);
        let index = self.index(hash);
        let Some(slot) = self.slots.get_mut(index) else {
            return false;
        };
        match slot {
            Slot::Plain(entries) => {
                let Some(position) = entries
                    .iter()
                    .position(|entry| entry.hash == hash && entry.key.view() == key)
                else {
                    return false;
                };
                entries.remove(position);
            }
            Slot::Tree(tree) => {
                let Some(node) = tree.find(hash, key) else {
                    return false;
                };
                if tree.is_small() {
                    tree.detach(node, TreeUpdate::Discard);
                    let Slot::Tree(tree) = std::mem::take(slot) else {
                        unreachable!("matched a tree slot")
                    };
                    *slot = Slot::Plain(tree.into_entries());
                } else {
                    tree.detach(node, TreeUpdate::Delete);
                }
            }
        }
        self.len -= 1;
        true
    }

    fn capacity(&self) -> usize {
        self.slots.len()
    }

    fn index(&self, hash: i32) -> usize {
        (hash as usize) & self.capacity().wrapping_sub(1)
    }

    /// A crowded plain slot: a small table grows to the capacity whose
    /// limit covers the next power of two of three times the capacity
    /// plus one; a large one makes the slot a tree, in its order.
    fn relieve_crowding(&mut self, index: usize) {
        let capacity = self.capacity();
        if capacity < TREE_CAPACITY {
            let wanted = power_of_two_at_least(3 * capacity + 1);
            while limit(self.capacity()) < wanted {
                self.double();
            }
        } else if let Slot::Plain(entries) = std::mem::take(&mut self.slots[index]) {
            self.slots[index] = Slot::Tree(TreeSlot::build(entries));
        }
    }

    /// Doubles the capacity (§5): a plain slot keeps the longest tail
    /// bound for one half in order and puts every key before it at the
    /// front of its half in turn; a tree slot splits in order, a tree
    /// whose keys all go to one half moving there whole.
    fn double(&mut self) {
        let old_capacity = self.capacity();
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

fn split<K: StoredKey>(slot: Slot<K>, old_capacity: usize) -> (Slot<K>, Slot<K>) {
    let goes_high = |entry: &Entry<K, ()>| (entry.hash as usize) & old_capacity != 0;
    match slot {
        Slot::Plain(entries) => {
            let Some(last) = entries.last() else {
                return (Slot::default(), Slot::default());
            };
            let tail_high = goes_high(last);
            let tail_start = entries
                .iter()
                .rposition(|entry| goes_high(entry) != tail_high)
                .map_or(0, |position| position + 1);
            let mut entries = entries;
            let tail = entries.split_off(tail_start);
            let mut low = Vec::new();
            let mut high = Vec::new();
            for entry in entries.into_iter().rev() {
                if goes_high(&entry) {
                    high.push(entry);
                } else {
                    low.push(entry);
                }
            }
            if tail_high {
                high.extend(tail);
            } else {
                low.extend(tail);
            }
            (Slot::Plain(low), Slot::Plain(high))
        }
        Slot::Tree(tree) => {
            let all_low = tree.iter().all(|entry| !goes_high(entry));
            let all_high = tree.iter().all(goes_high);
            if (all_low || all_high) && tree.len() > PLAIN_AFTER_SPLIT {
                // Every key goes to one half: the same tree, its shape
                // included, moves there (seed 2001 case 8613 of the full
                // corpus tells this apart from a rebuilt tree).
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

fn half<K: StoredKey>(entries: Vec<Entry<K, ()>>) -> Slot<K> {
    if entries.len() <= PLAIN_AFTER_SPLIT {
        Slot::Plain(entries)
    } else {
        Slot::Tree(TreeSlot::build(entries))
    }
}
