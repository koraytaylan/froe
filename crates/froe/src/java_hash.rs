//! The iteration order of the image JDK's (21.0.10) hash collections, which
//! Oak, Lucene, `PDFBox` and Tika persist or print: `HashMap` / `HashSet`
//! ([`JavaHashMap`], [`JavaHashSet`]), a single-threaded
//! `ConcurrentHashMap.newKeySet()` ([`concurrent_set`]), `Set.of` /
//! `Set.copyOf` ([`immutable_set`]), the `toString` of maps and
//! collections ([`to_string`]), and the same `HashMap` model over any
//! [`JavaHashed`] key with `LinkedHashSet` and commons-collections'
//! `ArrayListValuedHashMap` ([`GenericJavaHashMap`] and its siblings).
//!
//! The Javadoc guarantees no order, but the order is a deterministic
//! function of the operation history, keyed by each key's `hashCode` and,
//! in crowded slots, its `compareTo` ([`JavaKey`]). One model serves every
//! key type froe needs: `String` (tree names, Java-only names included),
//! raw UTF-16 strings, `Long`, `Integer` and `PDFBox`'s `COSObjectKey`.
//!
//! Spec: docs/clean-room/spec-java-hash-collections.md.
//! References: Javadoc of `java.util.HashMap`, `HashSet`, `AbstractMap`,
//! `AbstractCollection`, `String#hashCode`, `String#compareTo`,
//! `Long#hashCode`, `Integer#hashCode`; CLRS ch. 13.
//! Probe corpus: tests/fixtures/clean-room/wp3-hash-collections/.
//! Written clean-room; no JDK or prior-port source consulted.

pub(crate) mod concurrent_set;
mod generic;
pub(crate) mod immutable_set;
mod keys;
mod red_black;
mod table;
pub(crate) mod to_string;
mod tree_slot;

#[cfg(test)]
mod generic_tests;
#[cfg(test)]
mod long_tests;
#[cfg(test)]
mod probe_tests;
#[cfg(test)]
mod tree_bin_equals_tests;

#[allow(
    unused_imports,
    reason = "the collection API plan 0013's query engine builds on"
)]
pub(crate) use generic::{
    GenericJavaHashMap, GenericJavaHashSet, JavaLinkedHashSet, JavaListValuedHashMap,
};
#[allow(
    unused_imports,
    reason = "the key trait plan 0013's query engine implements"
)]
pub(crate) use keys::JavaHashed;
pub(crate) use keys::{JavaKey, StoredKey};
use table::Table;
#[cfg(test)]
use table::spread;

/// `s(k)` of a string key: its `String.hashCode` with the upper half
/// folded into the lower half. A table of capacity `C` puts the key in
/// slot `spread_hash(key) & (C - 1)`.
#[cfg(test)]
pub(crate) fn spread_hash(key: &str) -> i32 {
    spread(key.hash_code())
}

/// `HashMap<K, V>` (keys `String` unless stated) in iteration order.
#[derive(Clone, Debug)]
pub(crate) struct JavaHashMap<V, K = String> {
    table: Table<K, V>,
}

impl<V, K> Default for JavaHashMap<V, K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V, K> JavaHashMap<V, K> {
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

    /// `isEmpty()`.
    pub(crate) fn is_empty(&self) -> bool {
        self.table.len() == 0
    }

    /// `clear()`: the capacity stays.
    pub(crate) fn clear(&mut self) {
        self.table.clear();
    }

    /// The values in iteration order.
    pub(crate) fn values(&self) -> impl Iterator<Item = &V> {
        self.table.iter().map(|(_, value)| value)
    }

    /// The stored keys in iteration order.
    #[cfg(test)]
    pub(crate) fn stored_keys(&self) -> impl Iterator<Item = &K> {
        self.table.iter().map(|(key, _)| key)
    }
}

impl<V, K: StoredKey> JavaHashMap<V, K> {
    /// The entries in iteration order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&K::View, &V)> {
        self.table.iter().map(|(key, value)| (key.view(), value))
    }

    /// The keys in iteration order.
    pub(crate) fn keys(&self) -> impl Iterator<Item = &K::View> {
        self.table.iter().map(|(key, _)| key.view())
    }

    /// `put(key, value)`: the previous value; a replaced key keeps its
    /// place.
    pub(crate) fn insert(&mut self, key: K, value: V) -> Option<V> {
        self.table.insert(key, value)
    }

    /// `get(key)`.
    pub(crate) fn get(&self, key: &K::View) -> Option<&V> {
        self.table.get(key)
    }

    /// `get(key)`, mutably.
    pub(crate) fn get_mut(&mut self, key: &K::View) -> Option<&mut V> {
        self.table.get_mut(key)
    }

    /// `containsKey(key)`.
    pub(crate) fn contains_key(&self, key: &K::View) -> bool {
        self.table.get(key).is_some()
    }

    /// `remove(key)`.
    pub(crate) fn remove(&mut self, key: &K::View) -> Option<V> {
        self.table.remove(key).map(|(_, value)| value)
    }

    /// `putAll(other)`.
    pub(crate) fn put_all(&mut self, other: &Self)
    where
        K: Clone,
        V: Clone,
    {
        self.put_all_with(other, V::clone);
    }

    /// `putAll(other)`, each value mapped by `value`.
    pub(crate) fn put_all_with<W>(
        &mut self,
        other: &JavaHashMap<W, K>,
        mut value: impl FnMut(&W) -> V,
    ) where
        K: Clone,
    {
        let entries: Vec<(K, V)> = other
            .table
            .iter()
            .map(|(key, other_value)| (key.clone(), value(other_value)))
            .collect();
        self.table.insert_all(entries.into_iter());
    }

    /// `new HashMap<>(self)`: a copy sized for this map's size, each value
    /// mapped by `value`.
    #[must_use]
    pub(crate) fn copy_with<W>(&self, value: impl FnMut(&V) -> W) -> JavaHashMap<W, K>
    where
        K: Clone,
    {
        let mut copy = JavaHashMap::new();
        copy.put_all_with(self, value);
        copy
    }

    /// The entries in iteration order, copied.
    pub(crate) fn entries(&self) -> Vec<(K, V)>
    where
        K: Clone,
        V: Clone,
    {
        self.table
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    }

    /// The values in iteration order, consuming the map.
    pub(crate) fn into_values(self) -> impl Iterator<Item = V> {
        self.table.into_entries().map(|(_, value)| value)
    }
}

/// `HashSet<K>` (keys `String` unless stated) in iteration order.
#[derive(Clone, Debug)]
pub(crate) struct JavaHashSet<K = String> {
    table: Table<K, ()>,
}

impl<K> Default for JavaHashSet<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K> JavaHashSet<K> {
    /// `new HashSet<>()`.
    pub(crate) fn new() -> Self {
        Self {
            table: Table::new(),
        }
    }

    /// `new HashSet<>(initial_capacity)`.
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
    #[cfg(test)]
    pub(crate) fn clear(&mut self) {
        self.table.clear();
    }

    /// The stored keys in iteration order.
    pub(crate) fn stored_keys(&self) -> impl ExactSizeIterator<Item = &K> {
        let keys: Vec<&K> = self.table.iter().map(|(key, ())| key).collect();
        keys.into_iter()
    }
}

impl<K: StoredKey> JavaHashSet<K> {
    /// `new HashSet<>(collection)`, `elements` in the collection's order.
    pub(crate) fn copy_of_collection(elements: impl ExactSizeIterator<Item = K>) -> Self {
        let mut set = Self::with_initial_capacity(table::copy_capacity(elements.len().max(12)));
        for element in elements {
            set.insert(element);
        }
        set
    }

    /// The keys in iteration order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &K::View> {
        self.table.iter().map(|(key, ())| key.view())
    }

    /// `add(key)`: whether the key was new.
    pub(crate) fn insert(&mut self, key: K) -> bool {
        self.table.insert(key, ()).is_none()
    }

    /// `contains(key)`.
    pub(crate) fn contains(&self, key: &K::View) -> bool {
        self.table.get(key).is_some()
    }

    /// `remove(key)`: whether the key was present.
    pub(crate) fn remove(&mut self, key: &K::View) -> bool {
        self.table.remove(key).is_some()
    }

    /// The keys in iteration order, consuming the set.
    pub(crate) fn into_keys(self) -> impl Iterator<Item = K> {
        self.table.into_entries().map(|(key, ())| key)
    }

    /// Whether any slot has ever been a tree slot.
    #[cfg(test)]
    pub(crate) fn was_treeified(&self) -> bool {
        self.table.was_treeified()
    }
}

#[cfg(test)]
mod tests {
    use super::JavaHashMap;

    #[test]
    fn into_values_yields_values_in_iteration_order() {
        let mut map = JavaHashMap::new();
        assert_eq!(
            map.clone().into_values().collect::<Vec<_>>(),
            Vec::<i32>::new()
        );
        map.insert("b".to_owned(), 1);
        map.insert("d".to_owned(), 2);
        map.insert("a".to_owned(), 3);
        let expected: Vec<i32> = map.values().copied().collect();
        assert_eq!(map.into_values().collect::<Vec<_>>(), expected);
    }
}
