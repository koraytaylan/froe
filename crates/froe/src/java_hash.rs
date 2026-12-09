//! `java.util.HashMap` and `java.util.HashSet` with `String` keys, iterating
//! exactly as JDK 21's do.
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
//!   `String.hashCode()` over UTF-16 code units; its bucket is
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
//! Lookups compare keys by equality, as Java's do for `String`. The load
//! factor is always Java's default, which is the only one Oak's callers use.

mod tree_bin;

#[cfg(test)]
mod tests;

use crate::hashing::utf16_string_hash;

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
#[must_use]
pub(crate) fn spread_hash(key: &str) -> i32 {
    let hash_code = utf16_string_hash(key);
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
struct Entry<V> {
    key: String,
    hash: i32,
    value: V,
    next: Option<usize>,
    tree: Option<TreeLinks>,
}

/// A `java.util.HashMap<String, V>` with the default load factor.
///
/// Entries live in an arena and the bucket table holds indexes into it, so
/// the linked lists and trees of Java's buckets are reproduced link for
/// link.
#[derive(Clone, Debug)]
pub(crate) struct JavaHashMap<V> {
    /// Java's `table`; empty while Java's is still `null`.
    table: Vec<Option<usize>>,
    entries: Vec<Option<Entry<V>>>,
    vacant: Vec<usize>,
    size: usize,
    /// Java's `threshold`: the initial capacity until the table exists.
    threshold: i32,
}

impl<V> Default for JavaHashMap<V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V> JavaHashMap<V> {
    /// `new HashMap<>()`.
    #[must_use]
    pub(crate) fn new() -> Self {
        Self {
            table: Vec::new(),
            entries: Vec::new(),
            vacant: Vec::new(),
            size: 0,
            threshold: 0,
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

    /// `HashMap.newHashMap(numMappings)`: presized so `mappings` entries
    /// fit without a resize.
    #[must_use]
    pub(crate) fn for_mappings(mappings: usize) -> Self {
        Self::with_initial_capacity(capacity_for_mappings(mappings))
    }

    /// `new HashMap<>(other)`, each value mapped by `value`: presized for
    /// `other`'s size and filled in `other`'s iteration order.
    #[must_use]
    pub(crate) fn copy_with<W>(&self, value: impl FnMut(&V) -> W) -> JavaHashMap<W> {
        let mut copy = JavaHashMap::new();
        copy.put_all_with(self, value);
        copy
    }

    /// `putAll(other)` (`putMapEntries`), each value mapped by `value`.
    pub(crate) fn put_all_with<W>(
        &mut self,
        other: &JavaHashMap<W>,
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

    /// The number of mappings.
    #[must_use]
    pub(crate) fn len(&self) -> usize {
        self.size
    }

    /// The number of buckets: 0 until the first insertion.
    #[must_use]
    pub(crate) fn capacity(&self) -> usize {
        self.table.len()
    }

    /// Whether `key` is mapped.
    #[must_use]
    pub(crate) fn contains_key(&self, key: &str) -> bool {
        self.find(key).is_some()
    }

    /// The value mapped to `key`.
    #[must_use]
    pub(crate) fn get(&self, key: &str) -> Option<&V> {
        self.find(key).map(|index| &self.entry(index).value)
    }

    /// The value mapped to `key`, mutably.
    pub(crate) fn get_mut(&mut self, key: &str) -> Option<&mut V> {
        self.find(key).map(|index| &mut self.entry_mut(index).value)
    }

    /// `put(key, value)`: replaces the value of a mapped key in place, or
    /// inserts a new entry as `putVal` does. Returns the replaced value.
    pub(crate) fn insert(&mut self, key: String, value: V) -> Option<V> {
        if let Some(index) = self.find(&key) {
            return Some(std::mem::replace(&mut self.entry_mut(index).value, value));
        }
        let hash = spread_hash(&key);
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
    fn append_to_list(&mut self, first: usize, key: String, hash: i32, value: V) {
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
    pub(crate) fn remove(&mut self, key: &str) -> Option<V> {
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
    pub(crate) fn iter(&self) -> Iter<'_, V> {
        Iter {
            map: self,
            bucket: 0,
            current: None,
        }
    }

    /// The keys in Java's iteration order.
    pub(crate) fn keys(&self) -> impl Iterator<Item = &str> {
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
    fn find(&self, key: &str) -> Option<usize> {
        if self.table.is_empty() {
            return None;
        }
        let hash = spread_hash(key);
        let mut current = self.table[self.bucket_of(hash)];
        while let Some(index) = current {
            let entry = self.entry(index);
            if entry.hash == hash && entry.key == key {
                return Some(index);
            }
            current = entry.next;
        }
        None
    }

    fn bucket_of(&self, hash: i32) -> usize {
        (hash as u32 as usize) & (self.table.len() - 1)
    }

    fn allocate(&mut self, key: String, hash: i32, value: V, next: Option<usize>) -> usize {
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

    fn entry(&self, index: usize) -> &Entry<V> {
        self.entries[index]
            .as_ref()
            .unwrap_or_else(|| unreachable!("a linked entry is live"))
    }

    fn entry_mut(&mut self, index: usize) -> &mut Entry<V> {
        self.entries[index]
            .as_mut()
            .unwrap_or_else(|| unreachable!("a linked entry is live"))
    }
}

/// `HashMap.calculateHashMapCapacity`: `ceil(mappings / 0.75)`.
fn capacity_for_mappings(mappings: usize) -> usize {
    (java_double(mappings) / f64::from(LOAD_FACTOR)).ceil() as usize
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
pub(crate) struct Iter<'map, V> {
    map: &'map JavaHashMap<V>,
    bucket: usize,
    current: Option<usize>,
}

impl<'map, V> Iterator for Iter<'map, V> {
    type Item = (&'map str, &'map V);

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
        Some((entry.key.as_str(), &entry.value))
    }
}

/// A `java.util.HashSet<String>`: a [`JavaHashMap`] whose values are
/// unused, as Java's is.
#[derive(Clone, Debug, Default)]
pub(crate) struct JavaHashSet {
    map: JavaHashMap<()>,
}

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the user tasks of plan 0012 are the first production callers of the methods access control does not use"
    )
)]
impl JavaHashSet {
    /// `new HashSet<>()`.
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// `new HashSet<>(collection)`: presized with
    /// `HashMap.newHashMap(max(size, 12))`, then filled in the
    /// collection's order.
    #[must_use]
    pub(crate) fn from_collection(items: &[&str]) -> Self {
        let mut set = Self {
            map: JavaHashMap::for_mappings(items.len().max(12)),
        };
        for item in items {
            set.insert((*item).to_owned());
        }
        set
    }

    /// `add(key)`: whether the key was absent.
    pub(crate) fn insert(&mut self, key: String) -> bool {
        self.map.insert(key, ()).is_none()
    }

    /// `remove(key)`: whether the key was present.
    pub(crate) fn remove(&mut self, key: &str) -> bool {
        self.map.remove(key).is_some()
    }

    /// `contains(key)`.
    #[must_use]
    pub(crate) fn contains(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }

    /// The number of keys.
    #[must_use]
    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }

    /// The number of buckets.
    #[must_use]
    pub(crate) fn capacity(&self) -> usize {
        self.map.capacity()
    }

    /// The keys in Java's iteration order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &str> {
        self.map.keys()
    }
}
