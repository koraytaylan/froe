//! A crowded slot: its keys in iteration order, plus the red-black search
//! tree that decides where a key lands in that order (spec §4, §5).
//!
//! The two collections differ only in how the order follows the tree, so
//! this type offers the primitive moves and each model composes them.
//!
//! Spec: docs/clean-room/spec-java-hash-collections.md §4, §5.
//! Written clean-room; no JDK or prior-port source consulted.

use std::cmp::Ordering;

use super::keys::{JavaHashed, TableKey};
use super::red_black::{NIL, RedBlackTree};

/// One key of a slot with its mixed hash and its value.
#[derive(Clone, Debug)]
pub(super) struct Entry<K, V> {
    pub(super) hash: i32,
    pub(super) key: K,
    pub(super) value: V,
}

/// Orders a key against a stored entry: by mixed hash as a signed integer,
/// then by the key type's `compareTo`. Keys of equal hash that `compareTo`
/// cannot tell apart order `Equal` (spec §4.6: the image's order between
/// them is not specified).
fn order<K: TableKey, V>(hash: i32, key: &K::View, entry: &Entry<K, V>) -> Ordering {
    hash.cmp(&entry.hash).then_with(|| {
        key.java_compare_to(entry.key.table_view())
            .unwrap_or(Ordering::Equal)
    })
}

/// A tree slot.
#[derive(Clone, Debug)]
pub(super) struct TreeSlot<K, V> {
    /// Entries by node number; `None` for a free number.
    entries: Vec<Option<Entry<K, V>>>,
    free: Vec<u32>,
    tree: RedBlackTree,
    /// Node numbers in iteration order.
    sequence: Vec<u32>,
    /// Whether two keys of the slot have ever ordered `Equal` (spec §4.6).
    tied: bool,
}

impl<K, V> TreeSlot<K, V> {
    /// The number of keys.
    pub(super) fn len(&self) -> usize {
        self.sequence.len()
    }

    /// The entries in iteration order.
    pub(super) fn iter(&self) -> impl Iterator<Item = &Entry<K, V>> {
        self.sequence
            .iter()
            .map(|node| self.entries[*node as usize].as_ref().expect("a live node"))
    }
}

impl<K: TableKey, V> TreeSlot<K, V> {
    /// A tree over `entries`, inserted into the search tree in their order,
    /// which becomes the slot's iteration order.
    pub(super) fn build(entries: Vec<Entry<K, V>>) -> Self {
        let mut slot = Self {
            entries: Vec::with_capacity(entries.len()),
            free: Vec::new(),
            tree: RedBlackTree::new(),
            sequence: Vec::with_capacity(entries.len()),
            tied: false,
        };
        for entry in entries {
            let node = slot.attach(entry);
            slot.sequence.push(node);
        }
        slot
    }

    /// The node holding `key`. Between keys that order `Equal` the search
    /// tree cannot steer, so a node it finds that is not `key` sends the
    /// search through the slot's keys.
    pub(super) fn find(&self, hash: i32, key: &K::View) -> Option<u32> {
        let node = self.tree.find(|node| order(hash, key, self.entry(node)))?;
        let matches = |node: u32| {
            let entry = self.entry(node);
            entry.hash == hash && entry.key.table_view().java_equals(key)
        };
        if matches(node) {
            return Some(node);
        }
        self.sequence.iter().copied().find(|node| matches(*node))
    }

    /// Whether two keys of the slot have ever ordered `Equal`: its order
    /// is then not the image's (spec §4.6).
    pub(super) fn tied(&self) -> bool {
        self.tied
    }

    pub(super) fn entry(&self, node: u32) -> &Entry<K, V> {
        self.entries[node as usize].as_ref().expect("a live node")
    }

    pub(super) fn entry_mut(&mut self, node: u32) -> &mut Entry<K, V> {
        self.entries[node as usize].as_mut().expect("a live node")
    }

    /// Adds a new key to the search tree and returns its node and the node
    /// it was attached under ([`NIL`] for none); the iteration order is
    /// the caller's to update.
    fn attach_with_parent(&mut self, entry: Entry<K, V>) -> (u32, u32) {
        let node = if let Some(node) = self.free.pop() {
            self.entries[node as usize] = Some(entry);
            node
        } else {
            self.entries.push(Some(entry));
            (self.entries.len() - 1) as u32
        };
        let (hash, entries) = (self.entry(node).hash, &self.entries);
        let key = entries[node as usize]
            .as_ref()
            .expect("a live node")
            .key
            .table_view();
        let mut tied = false;
        let parent = self.tree.insert(node, |existing| {
            let ordering = order(
                hash,
                key,
                entries[existing as usize].as_ref().expect("a live node"),
            );
            tied |= ordering == Ordering::Equal;
            ordering
        });
        self.tied |= tied;
        (node, parent)
    }

    fn attach(&mut self, entry: Entry<K, V>) -> u32 {
        self.attach_with_parent(entry).0
    }

    /// `HashMap` insertion (§4.2): the new key follows its tree parent in
    /// the order, then the root moves to the front.
    pub(super) fn insert_after_parent(&mut self, entry: Entry<K, V>) {
        let (node, parent) = self.attach_with_parent(entry);
        let position = self
            .sequence
            .iter()
            .position(|existing| *existing == parent)
            .map_or(self.sequence.len(), |position| position + 1);
        self.sequence.insert(position, node);
        self.move_root_to_front();
    }

    /// `ConcurrentHashMap` insertion (§5): the new key goes to the front.
    pub(super) fn insert_at_front(&mut self, entry: Entry<K, V>) {
        let node = self.attach(entry);
        self.sequence.insert(0, node);
    }

    /// Moves the search tree's root to the front of the order.
    pub(super) fn move_root_to_front(&mut self) {
        let root = self.tree.root();
        if root == NIL {
            return;
        }
        if let Some(position) = self.sequence.iter().position(|node| *node == root) {
            self.sequence[..=position].rotate_right(1);
        }
    }

    /// Whether the tree is too small to survive a removal (§4.3).
    pub(super) fn is_small(&self) -> bool {
        self.tree.is_small()
    }

    /// Takes `node` out of the order and, unless `tree` says the slot
    /// stops being a tree, out of the search tree too.
    pub(super) fn detach(&mut self, node: u32, tree: TreeUpdate) -> Entry<K, V> {
        self.sequence.retain(|existing| *existing != node);
        if tree == TreeUpdate::Delete {
            self.tree.delete(node);
        }
        self.free.push(node);
        self.entries[node as usize].take().expect("a live node")
    }

    /// The entries in iteration order, consuming the slot.
    pub(super) fn into_entries(mut self) -> Vec<Entry<K, V>> {
        self.sequence
            .iter()
            .map(|node| self.entries[*node as usize].take().expect("a live node"))
            .collect()
    }
}

/// Whether removing a key also deletes it from the search tree.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TreeUpdate {
    /// The slot stays a tree.
    Delete,
    /// The slot is about to become a plain slot; the tree is discarded.
    Discard,
}
