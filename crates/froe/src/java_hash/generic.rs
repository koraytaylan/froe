//! Java hash collections over keys that are not strings: `HashMap` /
//! `HashSet` ([`GenericJavaHashMap`], [`GenericJavaHashSet`]) keyed by any
//! [`JavaHashed`] type, `LinkedHashSet` ([`JavaLinkedHashSet`]) and
//! commons-collections' `ArrayListValuedHashMap`
//! ([`JavaListValuedHashMap`]).
//!
//! Oak's query engine iterates such collections over constraints (hashed by
//! their text), static operands and property values (QL §15, QE §2.2,
//! §4.3). The `HashMap` model is the one [`super::JavaHashMap`] uses, so
//! over `String` keys the two iterate alike; keys whose class is not
//! `Comparable` order by hash alone in a tree slot, and the collections
//! report when two of them tie there (spec §4.6).
//!
//! Spec: docs/clean-room/spec-java-hash-collections.md §3, §4.
//! References: Javadoc of `java.util.HashMap`, `HashSet`, `LinkedHashSet`;
//! Apache commons-collections4 `ArrayListValuedHashMap` and
//! `AbstractMultiValuedMap` (Apache-2.0): a `new HashMap<>(16)` of
//! `ArrayList`s, a key's list created on its first `put` and the key
//! removed with its list.
//! Probe corpus: tests/fixtures/clean-room/wp3-hash-collections/
//! (`hash-order-generic*.tsv.gz`, key types `C` and `N`).
//! Written clean-room; no JDK or prior-port source consulted.

// The query engine (plan 0013) builds on this API; some items have no
// reader outside the tests yet.
#![allow(
    dead_code,
    reason = "the collection API plan 0013's query engine builds on"
)]

use std::collections::HashMap;

use super::keys::{JavaHashed, TableKey};
use super::table::{self, Table};

/// A key of the generic collections, looked up by the key itself.
#[derive(Clone, Debug)]
struct Hashed<K>(K);

impl<K: JavaHashed> TableKey for Hashed<K> {
    type View = K;

    fn table_view(&self) -> &K {
        &self.0
    }
}

/// `HashMap<K, V>` in the image JDK's iteration order.
#[derive(Clone, Debug)]
pub(crate) struct GenericJavaHashMap<K, V> {
    table: Table<Hashed<K>, V>,
}

impl<K, V> Default for GenericJavaHashMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K, V> GenericJavaHashMap<K, V> {
    /// `new HashMap<>()`.
    pub(crate) fn new() -> Self {
        Self {
            table: Table::new(),
        }
    }

    /// `new HashMap<>(initial_capacity)`.
    pub(crate) fn with_initial_capacity(initial_capacity: usize) -> Self {
        Self {
            table: Table::with_initial_capacity(initial_capacity),
        }
    }

    /// `size()`.
    pub(crate) fn len(&self) -> usize {
        self.table.len()
    }

    /// `isEmpty()`.
    pub(crate) fn is_empty(&self) -> bool {
        self.table.len() == 0
    }

    /// `clear()`: the capacity stays.
    pub(crate) fn clear(&mut self) {
        self.table.clear();
    }

    /// The entries in iteration order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.table.iter().map(|(key, value)| (&key.0, value))
    }

    /// The keys in iteration order.
    pub(crate) fn keys(&self) -> impl Iterator<Item = &K> {
        self.table.iter().map(|(key, _)| &key.0)
    }

    /// The values in iteration order.
    pub(crate) fn values(&self) -> impl Iterator<Item = &V> {
        self.table.iter().map(|(_, value)| value)
    }

    /// Whether the iteration order is the image's: false once a tree slot
    /// (nine or more keys in one slot of a table of 64 or more) has held
    /// two keys of equal `hashCode` that `compareTo` does not order, an
    /// order the image takes from identity hashes (spec §4.6).
    pub(crate) fn order_is_determined(&self) -> bool {
        self.table.order_is_determined()
    }
}

impl<K: JavaHashed, V> GenericJavaHashMap<K, V> {
    /// `put(key, value)`: the previous value; a replaced key keeps its
    /// place (and the first key object, as Java does).
    pub(crate) fn insert(&mut self, key: K, value: V) -> Option<V> {
        self.table.insert(Hashed(key), value)
    }

    /// `get(key)`.
    pub(crate) fn get(&self, key: &K) -> Option<&V> {
        self.table.get(key)
    }

    /// `get(key)`, mutably.
    pub(crate) fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        self.table.get_mut(key)
    }

    /// `containsKey(key)`.
    pub(crate) fn contains_key(&self, key: &K) -> bool {
        self.table.get(key).is_some()
    }

    /// `remove(key)`.
    pub(crate) fn remove(&mut self, key: &K) -> Option<V> {
        self.table.remove(key).map(|(_, value)| value)
    }

    /// `putAll(other)`.
    pub(crate) fn put_all(&mut self, other: &Self)
    where
        K: Clone,
        V: Clone,
    {
        let entries: Vec<(Hashed<K>, V)> = other
            .table
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        self.table.insert_all(entries.into_iter());
    }

    /// `new HashMap<>(self)`.
    #[must_use]
    pub(crate) fn copy(&self) -> Self
    where
        K: Clone,
        V: Clone,
    {
        let mut copy = Self::new();
        copy.put_all(self);
        copy
    }

    /// The entries in iteration order, consuming the map.
    pub(crate) fn into_entries(self) -> impl Iterator<Item = (K, V)> {
        self.table.into_entries().map(|(key, value)| (key.0, value))
    }
}

/// `HashSet<K>` in the image JDK's iteration order.
#[derive(Clone, Debug)]
pub(crate) struct GenericJavaHashSet<K> {
    map: GenericJavaHashMap<K, ()>,
}

impl<K> Default for GenericJavaHashSet<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K> GenericJavaHashSet<K> {
    /// `new HashSet<>()`.
    pub(crate) fn new() -> Self {
        Self {
            map: GenericJavaHashMap::new(),
        }
    }

    /// `new HashSet<>(initial_capacity)`.
    pub(crate) fn with_initial_capacity(initial_capacity: usize) -> Self {
        Self {
            map: GenericJavaHashMap::with_initial_capacity(initial_capacity),
        }
    }

    /// `size()`.
    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }

    /// `isEmpty()`.
    pub(crate) fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// `clear()`: the capacity stays.
    pub(crate) fn clear(&mut self) {
        self.map.clear();
    }

    /// The keys in iteration order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &K> {
        self.map.keys()
    }

    /// See [`GenericJavaHashMap::order_is_determined`].
    pub(crate) fn order_is_determined(&self) -> bool {
        self.map.order_is_determined()
    }
}

impl<K: JavaHashed> GenericJavaHashSet<K> {
    /// `new HashSet<>(collection)`, `elements` in the collection's order
    /// (spec §3.1).
    pub(crate) fn copy_of_collection(elements: impl ExactSizeIterator<Item = K>) -> Self {
        let mut set = Self::with_initial_capacity(table::copy_capacity(elements.len().max(12)));
        set.add_all(elements);
        set
    }

    /// `add(key)`: whether the key was new.
    pub(crate) fn insert(&mut self, key: K) -> bool {
        self.map.insert(key, ()).is_none()
    }

    /// `addAll(collection)`: one `add` per element, in order (spec §3.2);
    /// whether any was new.
    pub(crate) fn add_all(&mut self, elements: impl IntoIterator<Item = K>) -> bool {
        let mut changed = false;
        for element in elements {
            changed |= self.insert(element);
        }
        changed
    }

    /// `contains(key)`.
    pub(crate) fn contains(&self, key: &K) -> bool {
        self.map.contains_key(key)
    }

    /// `remove(key)`: whether the key was present.
    pub(crate) fn remove(&mut self, key: &K) -> bool {
        self.map.remove(key).is_some()
    }

    /// The keys in iteration order, consuming the set.
    pub(crate) fn into_keys(self) -> impl Iterator<Item = K> {
        self.map.into_entries().map(|(key, ())| key)
    }
}

/// `LinkedHashSet<K>`: insertion order, `equals` deciding membership; a
/// re-added key keeps its place.
#[derive(Clone, Debug)]
pub(crate) struct JavaLinkedHashSet<K> {
    /// Keys in insertion order; `None` for a removed one.
    entries: Vec<Option<K>>,
    /// Entry positions by `hashCode`.
    positions: HashMap<i32, Vec<usize>>,
    len: usize,
}

impl<K> Default for JavaLinkedHashSet<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K> JavaLinkedHashSet<K> {
    /// `new LinkedHashSet<>()`.
    pub(crate) fn new() -> Self {
        Self {
            entries: Vec::new(),
            positions: HashMap::new(),
            len: 0,
        }
    }

    /// `size()`.
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// `isEmpty()`.
    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The keys in insertion order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &K> {
        self.entries.iter().flatten()
    }

    /// The keys in insertion order, consuming the set.
    pub(crate) fn into_keys(self) -> impl Iterator<Item = K> {
        self.entries.into_iter().flatten()
    }
}

impl<K: JavaHashed> JavaLinkedHashSet<K> {
    fn position(&self, key: &K) -> Option<(i32, usize)> {
        let hash = key.java_hash_code();
        let positions = self.positions.get(&hash)?;
        positions.iter().enumerate().find_map(|(slot, position)| {
            self.entries[*position]
                .as_ref()
                .filter(|entry| entry.java_equals(key))
                .map(|_| (hash, slot))
        })
    }

    /// `add(key)`: whether the key was new.
    pub(crate) fn insert(&mut self, key: K) -> bool {
        if self.position(&key).is_some() {
            return false;
        }
        self.positions
            .entry(key.java_hash_code())
            .or_default()
            .push(self.entries.len());
        self.entries.push(Some(key));
        self.len += 1;
        true
    }

    /// `contains(key)`.
    pub(crate) fn contains(&self, key: &K) -> bool {
        self.position(key).is_some()
    }

    /// `remove(key)`: whether the key was present.
    pub(crate) fn remove(&mut self, key: &K) -> bool {
        let Some((hash, slot)) = self.position(key) else {
            return false;
        };
        let positions = self.positions.get_mut(&hash).expect("a hash present");
        let position = positions.remove(slot);
        if positions.is_empty() {
            self.positions.remove(&hash);
        }
        self.entries[position] = None;
        self.len -= 1;
        if self.entries.len() > 2 * self.len + 16 {
            self.compact();
        }
        true
    }

    /// Drops the removed entries, keeping the order.
    fn compact(&mut self) {
        let entries: Vec<K> = std::mem::take(&mut self.entries)
            .into_iter()
            .flatten()
            .collect();
        self.positions.clear();
        self.len = 0;
        for key in entries {
            self.insert(key);
        }
    }
}

impl<K: JavaHashed> FromIterator<K> for JavaLinkedHashSet<K> {
    fn from_iter<I: IntoIterator<Item = K>>(keys: I) -> Self {
        let mut set = Self::new();
        for key in keys {
            set.insert(key);
        }
        set
    }
}

/// commons-collections4 `ArrayListValuedHashMap<K, V>`: a
/// `new HashMap<>(16)` of `ArrayList`s. Keys iterate in that map's order,
/// each key's values in insertion order.
#[derive(Clone, Debug)]
pub(crate) struct JavaListValuedHashMap<K, V> {
    map: GenericJavaHashMap<K, Vec<V>>,
}

impl<K, V> Default for JavaListValuedHashMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K, V> JavaListValuedHashMap<K, V> {
    /// `new ArrayListValuedHashMap<>()`.
    pub(crate) fn new() -> Self {
        Self {
            map: GenericJavaHashMap::with_initial_capacity(16),
        }
    }

    /// `size()`: the number of key-value mappings.
    pub(crate) fn len(&self) -> usize {
        self.map.values().map(Vec::len).sum()
    }

    /// `isEmpty()`.
    pub(crate) fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// `clear()`.
    pub(crate) fn clear(&mut self) {
        self.map.clear();
    }

    /// `keySet()` in iteration order.
    pub(crate) fn keys(&self) -> impl Iterator<Item = &K> {
        self.map.keys()
    }

    /// `asMap().entrySet()`: each key with its values.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&K, &[V])> {
        self.map
            .iter()
            .map(|(key, values)| (key, values.as_slice()))
    }

    /// `entries()`: every mapping, key by key.
    pub(crate) fn entries(&self) -> impl Iterator<Item = (&K, &V)> {
        self.map
            .iter()
            .flat_map(|(key, values)| values.iter().map(move |value| (key, value)))
    }

    /// `values()`: every value, key by key.
    pub(crate) fn values(&self) -> impl Iterator<Item = &V> {
        self.map.values().flatten()
    }

    /// See [`GenericJavaHashMap::order_is_determined`].
    pub(crate) fn order_is_determined(&self) -> bool {
        self.map.order_is_determined()
    }
}

impl<K: JavaHashed, V> JavaListValuedHashMap<K, V> {
    /// `put(key, value)`: appends to the key's list, creating it (and
    /// putting the key into the map) on the key's first value.
    pub(crate) fn put(&mut self, key: K, value: V) {
        if let Some(values) = self.map.get_mut(&key) {
            values.push(value);
        } else {
            self.map.insert(key, vec![value]);
        }
    }

    /// `get(key)`: the key's values, empty when absent.
    pub(crate) fn get(&self, key: &K) -> &[V] {
        self.map.get(key).map_or(&[], Vec::as_slice)
    }

    /// `containsKey(key)`.
    pub(crate) fn contains_key(&self, key: &K) -> bool {
        self.map.contains_key(key)
    }

    /// `remove(key)`: the key's values, the key removed.
    pub(crate) fn remove(&mut self, key: &K) -> Vec<V> {
        self.map.remove(key).unwrap_or_default()
    }

    /// `removeMapping(key, value)`: removes the first value equal to
    /// `value`, and the key when its list empties; whether one was removed.
    pub(crate) fn remove_mapping(&mut self, key: &K, value: &V) -> bool
    where
        V: PartialEq,
    {
        let Some(values) = self.map.get_mut(key) else {
            return false;
        };
        let Some(position) = values.iter().position(|existing| existing == value) else {
            return false;
        };
        values.remove(position);
        if values.is_empty() {
            self.map.remove(key);
        }
        true
    }
}
