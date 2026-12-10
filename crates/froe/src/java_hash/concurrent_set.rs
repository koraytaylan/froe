//! `ConcurrentHashMap.newKeySet()` with `String` keys, iterating exactly as
//! JDK 21's does when one thread drives it.
//!
//! Oak's `OakDirectory` keeps its file names in such a set
//! (`SetUtils.newConcurrentHashSet()`) and stores `dirListing` in its
//! iteration order. The rules, from `java/util/concurrent/ConcurrentHashMap.java`
//! (JDK 21), and how they differ from `HashMap`'s ([`super::JavaHashMap`]):
//!
//! * the hash is `spread(h) = (h ^ (h >>> 16)) & 0x7fffffff`; the bin is
//!   `hash & (n − 1)`; the table is allocated on the first insertion with
//!   16 bins and `sizeCtl` 12;
//! * `putVal` appends a new key to its bin's list; `binCount` — the
//!   position of the key found, or the list's length before the append —
//!   of eight or more calls `treeifyBin` even when the key was already
//!   there; `treeifyBin` on a table under 64 bins calls
//!   `tryPresize(n << 1)`, which doubles the table until
//!   `tableSizeFor(1.5·size + 1)` no longer exceeds `sizeCtl` — so 16 bins
//!   become 128 — and otherwise turns the bin into a `TreeBin`;
//! * `addCount` after a new key resizes once the count reaches `sizeCtl`
//!   (`0.75·n`), doubling; a removal never shrinks the table;
//! * `transfer` splits each list bin at its last run of nodes bound for
//!   the same half: that run keeps its order, every node before it is
//!   *prepended* to its half — the order a resize leaves is not the
//!   insertion order;
//! * a `TreeBin` iterates along `first`, to which `putTreeVal` *prepends*
//!   each new node; its red-black tree (by hash, then `compareTo`) decides
//!   only when a removal finds it too small (`removeTreeNode`) and turns
//!   the bin back into a list; a resize splits it in order, keeping a tree
//!   only above six nodes.
//!
//! Iteration (`Traverser`) visits the bins in ascending index.

mod red_black;

use std::cmp::Ordering;

use crate::hashing::{compare_utf16_strings, utf16_string_hash};

/// `DEFAULT_CAPACITY`.
const DEFAULT_CAPACITY: usize = 16;
/// `TREEIFY_THRESHOLD`.
const TREEIFY_THRESHOLD: usize = 8;
/// `UNTREEIFY_THRESHOLD`.
const UNTREEIFY_THRESHOLD: usize = 6;
/// `MIN_TREEIFY_CAPACITY`.
const MIN_TREEIFY_CAPACITY: usize = 64;
/// `MAXIMUM_CAPACITY`.
const MAXIMUM_CAPACITY: usize = 1 << 30;

/// One key with its red-black links (used while its bin is a tree).
#[derive(Clone, Debug)]
struct Entry {
    hash: i32,
    key: String,
    parent: Option<usize>,
    left: Option<usize>,
    right: Option<usize>,
    red: bool,
}

/// A bin: its nodes in iteration order, and the tree's root when it is a
/// `TreeBin`.
#[derive(Clone, Debug, Default)]
struct Bin {
    nodes: Vec<usize>,
    root: Option<usize>,
}

/// A `ConcurrentHashMap.KeySetView` of `String`s.
#[derive(Clone, Debug, Default)]
pub(crate) struct ConcurrentHashSet {
    table: Vec<Bin>,
    size_ctl: usize,
    count: usize,
    entries: Vec<Entry>,
}

/// `spread(key.hashCode())`.
fn spread(key: &str) -> i32 {
    let hash = utf16_string_hash(key);
    (hash ^ ((hash >> 16) & 0xffff)) & 0x7fff_ffff
}

/// `tableSizeFor(c)`.
fn table_size_for(c: usize) -> usize {
    c.max(1).next_power_of_two().min(MAXIMUM_CAPACITY)
}

/// A spread hash as a table offset: spread hashes are never negative.
fn offset(hash: i32) -> usize {
    usize::try_from(hash).unwrap_or_default()
}

impl ConcurrentHashSet {
    /// `ConcurrentHashMap.newKeySet()`.
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// The keys, in `Traverser` order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &str> {
        self.table
            .iter()
            .flat_map(|bin| bin.nodes.iter())
            .map(|at| self.entries[*at].key.as_str())
    }

    fn index(&self, hash: i32) -> usize {
        offset(hash) & (self.table.len() - 1)
    }

    fn position(&self, index: usize, key: &str) -> Option<usize> {
        self.table[index]
            .nodes
            .iter()
            .position(|at| self.entries[*at].key == key)
    }

    /// `add(key)`: `putVal(key, TRUE, true)`; whether the key was new.
    pub(crate) fn add(&mut self, key: &str) -> bool {
        let hash = spread(key);
        if self.table.is_empty() {
            // `initTable`.
            self.table = vec![Bin::default(); DEFAULT_CAPACITY];
            self.size_ctl = DEFAULT_CAPACITY - (DEFAULT_CAPACITY >> 2);
        }
        let index = self.index(hash);
        let added = if self.table[index].nodes.is_empty() {
            let at = self.new_entry(hash, key);
            self.table[index].nodes.push(at);
            true
        } else if self.table[index].root.is_some() {
            self.put_tree_value(index, hash, key)
        } else {
            self.put_list_value(index, hash, key)
        };
        if !added {
            return false;
        }
        // `addCount(1L, binCount)`.
        self.count += 1;
        while self.count >= self.size_ctl && self.table.len() < MAXIMUM_CAPACITY {
            self.transfer();
        }
        true
    }

    /// `putVal` on a list bin: whether the key was new. `binCount` — the
    /// found key's position from one, or the length the new key is
    /// appended after — of eight or more calls `treeifyBin`.
    fn put_list_value(&mut self, index: usize, hash: i32, key: &str) -> bool {
        let (bin_count, added) = if let Some(position) = self.position(index, key) {
            (position + 1, false)
        } else {
            let length = self.table[index].nodes.len();
            let at = self.new_entry(hash, key);
            self.table[index].nodes.push(at);
            (length, true)
        };
        if bin_count >= TREEIFY_THRESHOLD {
            self.treeify_bin(index);
        }
        added
    }

    /// `remove(key)`: `replaceNode(key, null, null)`; whether it was there.
    pub(crate) fn remove(&mut self, key: &str) -> bool {
        if self.table.is_empty() {
            return false;
        }
        let index = self.index(spread(key));
        let Some(position) = self.position(index, key) else {
            return false;
        };
        let removed = self.table[index].nodes.remove(position);
        if let Some(root) = self.table[index].root
            && self.remove_tree_node(index, root, removed)
        {
            // `untreeify(t.first)`.
            self.table[index].root = None;
        }
        self.count -= 1;
        true
    }

    fn new_entry(&mut self, hash: i32, key: &str) -> usize {
        self.entries.push(Entry {
            hash,
            key: key.to_owned(),
            parent: None,
            left: None,
            right: None,
            red: false,
        });
        self.entries.len() - 1
    }

    /// `treeifyBin(tab, index)`.
    fn treeify_bin(&mut self, index: usize) {
        let n = self.table.len();
        if n < MIN_TREEIFY_CAPACITY {
            self.try_presize(n << 1);
        } else if self.table[index].root.is_none() {
            let nodes = self.table[index].nodes.clone();
            self.table[index].root = Some(self.build_tree(&nodes));
        }
    }

    /// `tryPresize(size)` on an allocated table.
    fn try_presize(&mut self, size: usize) {
        let c = if size >= (MAXIMUM_CAPACITY >> 1) {
            MAXIMUM_CAPACITY
        } else {
            table_size_for(size + (size >> 1) + 1)
        };
        while c > self.size_ctl && self.table.len() < MAXIMUM_CAPACITY {
            self.transfer();
        }
    }

    /// `transfer(tab, null)`: the table doubled.
    fn transfer(&mut self) {
        let n = self.table.len();
        let old = std::mem::take(&mut self.table);
        let mut next = vec![Bin::default(); n << 1];
        for (i, bin) in old.into_iter().enumerate() {
            if bin.nodes.is_empty() {
                continue;
            }
            let (low, high) = match bin.root {
                None => self.split_list(&bin.nodes, n),
                Some(root) => self.split_tree(&bin.nodes, root, n),
            };
            next[i] = low;
            next[i + n] = high;
        }
        self.table = next;
        self.size_ctl = (n << 1) - (n >> 1);
    }

    fn goes_high(&self, at: usize, n: usize) -> bool {
        offset(self.entries[at].hash) & n != 0
    }

    /// A list bin's split: the last run of nodes bound for one half keeps
    /// its order; each node before it is prepended to its half.
    fn split_list(&self, nodes: &[usize], n: usize) -> (Bin, Bin) {
        let mut run_bit = self.goes_high(nodes[0], n);
        let mut last_run = 0;
        for (position, at) in nodes.iter().enumerate().skip(1) {
            let bit = self.goes_high(*at, n);
            if bit != run_bit {
                run_bit = bit;
                last_run = position;
            }
        }
        let tail = nodes[last_run..].to_vec();
        let (mut low, mut high) = if run_bit {
            (Vec::new(), tail)
        } else {
            (tail, Vec::new())
        };
        for at in &nodes[..last_run] {
            if self.goes_high(*at, n) {
                high.insert(0, *at);
            } else {
                low.insert(0, *at);
            }
        }
        (
            Bin {
                nodes: low,
                root: None,
            },
            Bin {
                nodes: high,
                root: None,
            },
        )
    }

    /// A `TreeBin`'s split, in order: each half a list at six nodes or
    /// fewer, the same tree when it took every node, a new tree otherwise.
    fn split_tree(&mut self, nodes: &[usize], root: usize, n: usize) -> (Bin, Bin) {
        let (low, high): (Vec<usize>, Vec<usize>) =
            nodes.iter().partition(|at| !self.goes_high(**at, n));
        let low_whole = high.is_empty();
        let high_whole = low.is_empty();
        let low_bin = self.split_side(low, low_whole.then_some(root));
        let high_bin = self.split_side(high, high_whole.then_some(root));
        (low_bin, high_bin)
    }

    fn split_side(&mut self, nodes: Vec<usize>, kept: Option<usize>) -> Bin {
        if nodes.len() <= UNTREEIFY_THRESHOLD {
            return Bin { nodes, root: None };
        }
        let root = match kept {
            Some(root) => root,
            None => self.build_tree(&nodes),
        };
        Bin {
            nodes,
            root: Some(root),
        }
    }

    /// Where `x` goes relative to `p`: by hash, then `compareTo`
    /// (`Less`/`Equal` left, `Greater` right).
    fn direction(&self, x: usize, p: usize) -> Ordering {
        let (inserted, parent) = (&self.entries[x], &self.entries[p]);
        match parent.hash.cmp(&inserted.hash) {
            Ordering::Greater => Ordering::Less,
            Ordering::Less => Ordering::Greater,
            Ordering::Equal => compare_utf16_strings(&inserted.key, &parent.key),
        }
    }

    /// Links `x` below `root` where the search order puts it; returns its
    /// parent.
    fn attach(&mut self, root: usize, x: usize) -> usize {
        let mut p = root;
        loop {
            let greater = self.direction(x, p) == Ordering::Greater;
            let child = if greater {
                self.entries[p].right
            } else {
                self.entries[p].left
            };
            if let Some(child) = child {
                p = child;
                continue;
            }
            self.entries[x].parent = Some(p);
            if greater {
                self.entries[p].right = Some(x);
            } else {
                self.entries[p].left = Some(x);
            }
            return p;
        }
    }

    /// `new TreeBin(b)`: each node of the list inserted in order.
    fn build_tree(&mut self, nodes: &[usize]) -> usize {
        let mut root = nodes[0];
        for (position, &x) in nodes.iter().enumerate() {
            let entry = &mut self.entries[x];
            entry.left = None;
            entry.right = None;
            if position == 0 {
                entry.parent = None;
                entry.red = false;
            } else {
                self.attach(root, x);
                root = self.balance_insertion(root, x);
            }
        }
        root
    }

    /// `putTreeVal`: whether the key was new. A new node is prepended to
    /// the bin's `first` list.
    fn put_tree_value(&mut self, index: usize, hash: i32, key: &str) -> bool {
        if self.position(index, key).is_some() {
            return false;
        }
        let x = self.new_entry(hash, key);
        self.table[index].nodes.insert(0, x);
        let root = self.table[index]
            .root
            .unwrap_or_else(|| unreachable!("a tree bin has a root"));
        let parent = self.attach(root, x);
        let root = if self.entries[parent].red {
            self.balance_insertion(root, x)
        } else {
            self.entries[x].red = true;
            root
        };
        self.table[index].root = Some(root);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::ConcurrentHashSet;

    /// Replays `<script>.ops` and checks each printed order against what
    /// `ConcurrentHashMap.newKeySet()` printed in the pinned image's JDK 21
    /// (`ChmProbe`, `<script>.orders`); returns whether a bin was ever a
    /// tree.
    fn replay(script: &str) -> bool {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/java-concurrent-hash-set");
        let ops = std::fs::read_to_string(root.join(format!("{script}.ops"))).unwrap();
        let orders = std::fs::read_to_string(root.join(format!("{script}.orders"))).unwrap();
        let mut expected = orders.lines();
        let mut set = ConcurrentHashSet::new();
        let mut treed = false;
        let mut checkpoints = 0;
        for line in ops.lines().filter(|line| !line.is_empty()) {
            let (op, name) = line.split_at(1);
            match op {
                "+" => {
                    set.add(name);
                }
                "-" => {
                    set.remove(name);
                }
                _ => {
                    checkpoints += 1;
                    let actual: Vec<&str> = set.iter().collect();
                    assert_eq!(
                        actual.join(","),
                        expected.next().unwrap(),
                        "{script}, checkpoint {checkpoints}"
                    );
                }
            }
            treed |= set.table.iter().any(|bin| bin.root.is_some());
        }
        assert!(expected.next().is_none());
        treed
    }

    #[test]
    fn lucene_file_names_iterate_as_jdk_21_does() {
        replay("lucene");
        replay("growing");
    }

    #[test]
    fn colliding_names_iterate_as_jdk_21_does_through_tree_bins() {
        // Every word of "Aa"/"BB" pairs has one String.hashCode: the bin
        // passes eight nodes, the 16-bin table jumps to 128
        // (`tryPresize`), and the bin becomes a TreeBin.
        assert!(replay("colliding"));
    }

    #[test]
    fn adding_twice_and_removing_what_is_absent_change_nothing() {
        let mut set = ConcurrentHashSet::new();
        for name in ["AaAa", "BBBB", "AaBB", "BBAa"] {
            assert!(set.add(name));
        }
        assert!(!set.add("BBBB"));
        assert!(set.remove("AaBB"));
        assert!(!set.remove("AaBB"));
        assert!(!set.remove("absent"));
        // One bin, in insertion order.
        assert_eq!(set.iter().collect::<Vec<_>>(), ["AaAa", "BBBB", "BBAa"]);
        assert_eq!(set.table.len(), 16);
    }
}
