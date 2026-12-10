//! `java.util.HashMap` and `java.util.HashSet` with `String` or `Long` keys,
//! iterating exactly as JDK 21's do.
//!
//! Oak writes several things in the iteration order of a Java hash
//! collection: the session builder's touched children (and so the
//! `:childOrder` a reorder rebuilds), the privilege names of an access
//! control entry, registry maps. That order is a function of the keys'
//! hashes, the table's capacity history and, within one bucket, the
//! insertion order — so reproducing it means replaying the collection, not
//! sorting its keys. This module replays it: [`JavaHashMap`] keeps Java's
//! bucket table, its resizes and its treeified bins, and iterates the way
//! `HashMap.HashIterator` does.
//!
//! The rules, from `java/util/HashMap.java` (JDK 21):
//!
//! * a key's hash is `spread(h) = h ^ (h >>> 16)` with `h` its
//!   `hashCode()` — `String`'s over UTF-16 code units, or `Long`'s
//!   `(int) (v ^ (v >>> 32))` ([`JavaKey`]); its bucket is
//!   `spread & (capacity − 1)`;
//! * the table is allocated on the first insertion (16 buckets for
//!   `new HashMap<>()`, `tableSizeFor(initialCapacity)` for a presized one)
//!   and doubles whenever an insertion makes the size exceed the threshold
//!   (`0.75 × capacity`, computed in `float`); a resize splits each bucket
//!   into a low and a high one, keeping relative order;
//! * a new key is appended to its bucket's list; when that makes the list
//!   hold nine or more entries, the table is resized if it has fewer than
//!   64 buckets, and otherwise the bucket becomes a red-black tree
//!   (`treeifyBin`) — whose iteration still follows the entries' `next`
//!   links, but with the tree's root moved to the front and every later
//!   insertion linked directly after its tree parent ([`tree_bin`]);
//! * iteration visits buckets in ascending index, each from its first
//!   entry along `next`.
//!
//! Lookups compare keys by equality, as Java's do for `String` and `Long`;
//! tree bins order a bucket by spread hash, then by the key's `compareTo`
//! (both key classes are `Comparable`, so `tieBreakOrder` never runs). The load
//! factor is always Java's default, which is the only one Oak's callers use.

pub(crate) mod concurrent_set;
pub(crate) mod immutable_set;
mod tree_bin;

#[cfg(test)]
mod long_tests;
#[cfg(test)]
mod tests;

use std::borrow::Borrow;
use std::cmp::Ordering;

use crate::hashing::{compare_utf16_strings, java_name_hash};

/// A Java key class whose `hashCode`, `equals` and `compareTo` a
/// [`JavaHashMap`] replays: `String` (the default) or `Long` (`i64`).
pub(crate) trait JavaKey: Borrow<Self::Lookup> {
    /// The borrowed form lookups take and iteration yields (`str` for
    /// `String`).
    type Lookup: ?Sized + PartialEq + ToOwned<Owned = Self>;

    /// The key's `hashCode()`.
    fn hash_code(key: &Self::Lookup) -> i32;

    /// `compareTo`, the order a tree bin keeps among equal spread hashes.
    fn compare(left: &Self::Lookup, right: &Self::Lookup) -> Ordering;
}

impl JavaKey for String {
    type Lookup = str;

    /// `String.hashCode`, over UTF-16 code units — of the Java string a
    /// Java-only name stands for.
    fn hash_code(key: &str) -> i32 {
        java_name_hash(key)
    }

    /// `String.compareTo`, by UTF-16 code unit.
    fn compare(left: &str, right: &str) -> Ordering {
        compare_utf16_strings(left, right)
    }
}

impl JavaKey for i64 {
    type Lookup = i64;

    /// `Long.hashCode`: `(int) (value ^ (value >>> 32))`.
    fn hash_code(key: &i64) -> i32 {
        (*key ^ ((*key as u64) >> 32) as i64) as i32
    }

    /// `Long.compareTo`: numeric.
    fn compare(left: &i64, right: &i64) -> Ordering {
        left.cmp(right)
    }
}

/// `HashMap.DEFAULT_INITIAL_CAPACITY`.
const DEFAULT_INITIAL_CAPACITY: usize = 16;

/// `HashMap.MAXIMUM_CAPACITY`.
const MAXIMUM_CAPACITY: usize = 1 << 30;

/// `HashMap.DEFAULT_LOAD_FACTOR`, a Java `float`.
const LOAD_FACTOR: f32 = 0.75;

/// `HashMap.TREEIFY_THRESHOLD`: a bucket list reaching this many entries
/// before an append is treeified (or the table resized).
const TREEIFY_THRESHOLD: usize = 8;

/// `HashMap.UNTREEIFY_THRESHOLD`: a tree bin split down to this many
/// entries becomes a list again.
const UNTREEIFY_THRESHOLD: usize = 6;

/// `HashMap.MIN_TREEIFY_CAPACITY`: below this many buckets a long list
/// resizes the table instead of becoming a tree.
const MIN_TREEIFY_CAPACITY: usize = 64;

/// `HashMap.hash(key)` for a `String` key: its `hashCode()` with the high
/// half folded into the low half.
#[cfg(test)]
#[must_use]
pub(crate) fn spread_hash(key: &str) -> i32 {
    spread::<String>(key)
}

/// `HashMap.hash(key)` for any [`JavaKey`].
fn spread<K: JavaKey>(key: &K::Lookup) -> i32 {
    let hash_code = K::hash_code(key);
    hash_code ^ ((hash_code as u32) >> 16) as i32
}

/// `HashMap.tableSizeFor`: the smallest power of two at least `capacity`,
/// within `1..=MAXIMUM_CAPACITY`. Java's shift distance is masked to five
/// bits, which is what makes a capacity of 0 or 1 give 1.
fn table_size_for(capacity: i32) -> i32 {
    let shift = (capacity.wrapping_sub(1) as u32).leading_zeros() & 31;
    let mask = (u32::MAX >> shift) as i32;
    if mask < 0 {
        1
    } else if mask as usize >= MAXIMUM_CAPACITY {
        MAXIMUM_CAPACITY as i32
    } else {
        mask + 1
    }
}

/// The red-black links a `HashMap.TreeNode` adds to a plain entry.
#[derive(Clone, Copy, Debug, Default)]
struct TreeLinks {
    parent: Option<usize>,
    left: Option<usize>,
    right: Option<usize>,
    previous: Option<usize>,
    red: bool,
}

/// One mapping: `HashMap.Node`, or a `TreeNode` when `tree` is set.
#[derive(Clone, Debug)]
struct Entry<K, V> {
    key: K,
    hash: i32,
    value: V,
    next: Option<usize>,
    tree: Option<TreeLinks>,
}

/// A `java.util.HashMap<K, V>` (`K` a [`JavaKey`], `String` by default)
/// with the default load factor.
///
/// Entries live in an arena and the bucket table holds indexes into it, so
/// the linked lists and trees of Java's buckets are reproduced link for
/// link.
#[derive(Clone, Debug)]
pub(crate) struct JavaHashMap<V, K = String> {
    /// Java's `table`; empty while Java's is still `null`.
    table: Vec<Option<usize>>,
    entries: Vec<Option<Entry<K, V>>>,
    vacant: Vec<usize>,
    size: usize,
    /// Java's `threshold`: the initial capacity until the table exists.
    threshold: i32,
    /// Whether a bucket ever became a tree bin.
    treeified: bool,
}

impl<V, K: JavaKey> Default for JavaHashMap<V, K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V, K: JavaKey> JavaHashMap<V, K> {
    /// `new HashMap<>()`.
    #[must_use]
    pub(crate) fn new() -> Self {
        Self {
            table: Vec::new(),
            entries: Vec::new(),
            vacant: Vec::new(),
            size: 0,
            threshold: 0,
            treeified: false,
        }
    }

    /// `new HashMap<>(initialCapacity)`.
    #[must_use]
    pub(crate) fn with_initial_capacity(initial_capacity: usize) -> Self {
        let capacity = initial_capacity.min(MAXIMUM_CAPACITY) as i32;
        Self {
            threshold: table_size_for(capacity),
            ..Self::new()
        }
    }

    /// `new HashMap<>(other)`, each value mapped by `value`: presized for
    /// `other`'s size and filled in `other`'s iteration order.
    #[must_use]
    pub(crate) fn copy_with<W>(&self, value: impl FnMut(&V) -> W) -> JavaHashMap<W, K> {
        let mut copy = JavaHashMap::new();
        copy.put_all_with(self, value);
        copy
    }

    /// `putAll(other)` (`putMapEntries`), each value mapped by `value`.
    pub(crate) fn put_all_with<W>(
        &mut self,
        other: &JavaHashMap<W, K>,
        mut value: impl FnMut(&W) -> V,
    ) {
        let size = other.len();
        if size == 0 {
            return;
        }
        if self.table.is_empty() {
            let wanted = (java_double(size) / f64::from(LOAD_FACTOR)).ceil();
            let wanted = if wanted < java_double(MAXIMUM_CAPACITY) {
                wanted as i32
            } else {
                MAXIMUM_CAPACITY as i32
            };
            if wanted > self.threshold {
                self.threshold = table_size_for(wanted);
            }
        } else {
            while size as i64 > i64::from(self.threshold) && self.table.len() < MAXIMUM_CAPACITY {
                self.resize();
            }
        }
        for (key, other_value) in other.iter() {
            self.insert(key.to_owned(), value(other_value));
        }
    }

    /// Whether a bucket ever became a tree bin: the iteration order then
    /// follows Java's red-black links, which tests pin.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn was_treeified(&self) -> bool {
        self.treeified
    }

    /// The number of mappings.
    #[must_use]
    pub(crate) fn len(&self) -> usize {
        self.size
    }

    /// The number of buckets: 0 until the first insertion.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn capacity(&self) -> usize {
        self.table.len()
    }

    /// Whether `key` is mapped.
    #[must_use]
    pub(crate) fn contains_key(&self, key: &K::Lookup) -> bool {
        self.find(key).is_some()
    }

    /// The value mapped to `key`.
    #[must_use]
    pub(crate) fn get(&self, key: &K::Lookup) -> Option<&V> {
        self.find(key).map(|index| &self.entry(index).value)
    }

    /// The value mapped to `key`, mutably.
    pub(crate) fn get_mut(&mut self, key: &K::Lookup) -> Option<&mut V> {
        self.find(key).map(|index| &mut self.entry_mut(index).value)
    }

    /// `put(key, value)`: replaces the value of a mapped key in place, or
    /// inserts a new entry as `putVal` does. Returns the replaced value.
    pub(crate) fn insert(&mut self, key: K, value: V) -> Option<V> {
        if let Some(index) = self.find(key.borrow()) {
            return Some(std::mem::replace(&mut self.entry_mut(index).value, value));
        }
        let hash = spread::<K>(key.borrow());
        if self.table.is_empty() {
            self.resize();
        }
        let bucket = self.bucket_of(hash);
        match self.table[bucket] {
            None => {
                let entry = self.allocate(key, hash, value, None);
                self.table[bucket] = Some(entry);
            }
            Some(first) if self.entry(first).tree.is_some() => {
                self.put_tree_value(first, key, hash, value);
            }
            Some(first) => self.append_to_list(first, key, hash, value),
        }
        self.size += 1;
        if self.size as i64 > i64::from(self.threshold) {
            self.resize();
        }
        None
    }

    /// The list branch of `putVal`: append, then treeify (or resize) when
    /// the bucket already held `TREEIFY_THRESHOLD` entries.
    fn append_to_list(&mut self, first: usize, key: K, hash: i32, value: V) {
        let mut last = first;
        let mut length = 1;
        while let Some(next) = self.entry(last).next {
            last = next;
            length += 1;
        }
        let entry = self.allocate(key, hash, value, None);
        self.entry_mut(last).next = Some(entry);
        if length >= TREEIFY_THRESHOLD {
            self.treeify_bin(hash);
        }
    }

    /// `remove(key)` (`removeNode` with `movable`): unlinks the entry, a
    /// tree bin rebalancing — or turning back into a list — as Java's does.
    pub(crate) fn remove(&mut self, key: &K::Lookup) -> Option<V> {
        let index = self.find(key)?;
        let bucket = self.bucket_of(self.entry(index).hash);
        if self.entry(index).tree.is_some() {
            self.remove_tree_node(index);
        } else {
            let first = self.table[bucket].unwrap_or_else(|| unreachable!("the key was found"));
            let next = self.entry(index).next;
            if first == index {
                self.table[bucket] = next;
            } else {
                let mut previous = first;
                while self.entry(previous).next != Some(index) {
                    previous = self
                        .entry(previous)
                        .next
                        .unwrap_or_else(|| unreachable!("the key is in this bucket"));
                }
                self.entry_mut(previous).next = next;
            }
        }
        self.size -= 1;
        let removed = self.entries[index]
            .take()
            .unwrap_or_else(|| unreachable!("a live entry"));
        self.vacant.push(index);
        Some(removed.value)
    }

    /// The mappings in Java's iteration order.
    pub(crate) fn iter(&self) -> Iter<'_, V, K> {
        Iter {
            map: self,
            bucket: 0,
            current: None,
        }
    }

    /// The keys in Java's iteration order.
    pub(crate) fn keys(&self) -> impl Iterator<Item = &K::Lookup> {
        self.iter().map(|(key, _)| key)
    }

    /// `HashMap.resize`: allocate or double the table, splitting every
    /// bucket into its low and high halves in order.
    fn resize(&mut self) {
        let old_capacity = self.table.len();
        let old_threshold = self.threshold;
        let mut new_threshold = 0;
        let new_capacity;
        if old_capacity > 0 {
            if old_capacity >= MAXIMUM_CAPACITY {
                self.threshold = i32::MAX;
                return;
            }
            new_capacity = old_capacity << 1;
            if new_capacity < MAXIMUM_CAPACITY && old_capacity >= DEFAULT_INITIAL_CAPACITY {
                new_threshold = old_threshold << 1;
            }
        } else if old_threshold > 0 {
            new_capacity = old_threshold as usize;
        } else {
            new_capacity = DEFAULT_INITIAL_CAPACITY;
            new_threshold = (LOAD_FACTOR * java_float(DEFAULT_INITIAL_CAPACITY)) as i32;
        }
        if new_threshold == 0 {
            let threshold = java_float(new_capacity) * LOAD_FACTOR;
            new_threshold =
                if new_capacity < MAXIMUM_CAPACITY && threshold < java_float(MAXIMUM_CAPACITY) {
                    threshold as i32
                } else {
                    i32::MAX
                };
        }
        self.threshold = new_threshold;
        let old_table = std::mem::replace(&mut self.table, vec![None; new_capacity]);
        for (bucket, first) in old_table.into_iter().enumerate() {
            let Some(first) = first else {
                continue;
            };
            if self.entry(first).next.is_none() {
                let target = self.bucket_of(self.entry(first).hash);
                self.table[target] = Some(first);
            } else if self.entry(first).tree.is_some() {
                self.split(first, bucket, old_capacity);
            } else {
                self.split_list(first, bucket, old_capacity);
            }
        }
    }

    /// The list branch of `resize`: entries whose hash has the `bit` set
    /// move up by `bit`, the rest stay, each list in its old order.
    fn split_list(&mut self, first: usize, bucket: usize, bit: usize) {
        let (mut low_head, mut low_tail) = (None, None::<usize>);
        let (mut high_head, mut high_tail) = (None, None::<usize>);
        let mut current = Some(first);
        while let Some(index) = current {
            current = self.entry(index).next;
            let (head, tail) = if (self.entry(index).hash as u32 as usize) & bit == 0 {
                (&mut low_head, &mut low_tail)
            } else {
                (&mut high_head, &mut high_tail)
            };
            match *tail {
                None => *head = Some(index),
                Some(last) => self.entry_mut(last).next = Some(index),
            }
            *tail = Some(index);
        }
        if let Some(last) = low_tail {
            self.entry_mut(last).next = None;
            self.table[bucket] = low_head;
        }
        if let Some(last) = high_tail {
            self.entry_mut(last).next = None;
            self.table[bucket + bit] = high_head;
        }
    }

    /// `treeifyBin`: resize a small table, or turn the bucket of `hash`
    /// into a tree bin.
    fn treeify_bin(&mut self, hash: i32) {
        if self.table.len() < MIN_TREEIFY_CAPACITY {
            self.resize();
            return;
        }
        let bucket = self.bucket_of(hash);
        let Some(head) = self.table[bucket] else {
            return;
        };
        self.treeified = true;
        let mut previous = None;
        let mut current = Some(head);
        while let Some(index) = current {
            self.entry_mut(index).tree = Some(TreeLinks {
                previous,
                ..TreeLinks::default()
            });
            previous = Some(index);
            current = self.entry(index).next;
        }
        self.treeify(head);
    }

    /// The entry holding `key`, found by walking its bucket's `next`
    /// links (a tree bin keeps them too).
    fn find(&self, key: &K::Lookup) -> Option<usize> {
        if self.table.is_empty() {
            return None;
        }
        let hash = spread::<K>(key);
        let mut current = self.table[self.bucket_of(hash)];
        while let Some(index) = current {
            let entry = self.entry(index);
            if entry.hash == hash && entry.key.borrow() == key {
                return Some(index);
            }
            current = entry.next;
        }
        None
    }

    fn bucket_of(&self, hash: i32) -> usize {
        (hash as u32 as usize) & (self.table.len() - 1)
    }

    fn allocate(&mut self, key: K, hash: i32, value: V, next: Option<usize>) -> usize {
        let entry = Entry {
            key,
            hash,
            value,
            next,
            tree: None,
        };
        if let Some(index) = self.vacant.pop() {
            self.entries[index] = Some(entry);
            index
        } else {
            self.entries.push(Some(entry));
            self.entries.len() - 1
        }
    }

    fn entry(&self, index: usize) -> &Entry<K, V> {
        self.entries[index]
            .as_ref()
            .unwrap_or_else(|| unreachable!("a linked entry is live"))
    }

    fn entry_mut(&mut self, index: usize) -> &mut Entry<K, V> {
        self.entries[index]
            .as_mut()
            .unwrap_or_else(|| unreachable!("a linked entry is live"))
    }
}

/// Java's conversion of an `int` to `float`, rounding to nearest: the
/// threshold arithmetic is specified in `float`, precision loss included.
#[expect(
    clippy::cast_precision_loss,
    reason = "Java rounds the int to float the same way"
)]
fn java_float(value: usize) -> f32 {
    value as f32
}

/// Java's conversion of an `int` to `double`, exact for every table size.
#[expect(
    clippy::cast_precision_loss,
    reason = "every value is an int, which a double holds exactly"
)]
fn java_double(value: usize) -> f64 {
    value as f64
}

/// Iterates a [`JavaHashMap`] as `HashMap.HashIterator` does.
pub(crate) struct Iter<'map, V, K = String> {
    map: &'map JavaHashMap<V, K>,
    bucket: usize,
    current: Option<usize>,
}

impl<'map, V, K: JavaKey> Iterator for Iter<'map, V, K> {
    type Item = (&'map K::Lookup, &'map V);

    fn next(&mut self) -> Option<Self::Item> {
        while self.current.is_none() {
            if self.bucket >= self.map.table.len() {
                return None;
            }
            self.current = self.map.table[self.bucket];
            self.bucket += 1;
        }
        let index = self.current?;
        let entry = self.map.entry(index);
        self.current = entry.next;
        Some((entry.key.borrow(), &entry.value))
    }
}

/// A `java.util.HashSet<K>` (`String` by default): a [`JavaHashMap`] whose
/// values are unused, as Java's is.
#[derive(Clone, Debug)]
pub(crate) struct JavaHashSet<K = String> {
    map: JavaHashMap<(), K>,
}

impl<K: JavaKey> Default for JavaHashSet<K> {
    fn default() -> Self {
        Self {
            map: JavaHashMap::new(),
        }
    }
}

impl<K: JavaKey> JavaHashSet<K> {
    /// `new HashSet<>()`.
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// `new HashSet<>(initialCapacity)`.
    #[must_use]
    pub(crate) fn with_initial_capacity(initial_capacity: usize) -> Self {
        Self {
            map: JavaHashMap::with_initial_capacity(initial_capacity),
        }
    }

    /// `contains(key)`.
    #[must_use]
    pub(crate) fn contains(&self, key: &K::Lookup) -> bool {
        self.map.contains_key(key)
    }

    /// `add(key)`: whether the key was absent.
    pub(crate) fn insert(&mut self, key: K) -> bool {
        self.map.insert(key, ()).is_none()
    }

    /// `remove(key)`: whether the key was present.
    pub(crate) fn remove(&mut self, key: &K::Lookup) -> bool {
        self.map.remove(key).is_some()
    }

    /// The number of keys.
    #[must_use]
    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }

    /// The keys in Java's iteration order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &K::Lookup> {
        self.map.keys()
    }

    /// Whether a bucket ever became a tree bin.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn was_treeified(&self) -> bool {
        self.map.was_treeified()
    }
}
