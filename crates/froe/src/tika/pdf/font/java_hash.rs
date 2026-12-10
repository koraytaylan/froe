//! The iteration order of a `java.util.HashMap` (JDK 21), where `PDFBox`
//! iterates one and the order shows in a result: the sum of a CID font's
//! widths, the tables `TTFParser` reads, a TrueType built-in encoding.
//!
//! The simulation follows `putVal`, `resize`, `treeifyBin` and
//! `TreeNode`: buckets by the spread hash (`h ^ h >>> 16`) masked to the
//! capacity, appends at a bin's tail, doubling past the 0.75 load factor
//! with order-preserving splits, a resize instead of a tree while the
//! table is under 64 bins, and past that a red-black tree per bin of nine
//! or more entries. Iteration follows a bin's `next` links, which a tree
//! keeps too: `putTreeVal` links a new node after its tree parent and
//! `moveRootToFront` puts the root first after every insertion; `split`
//! keeps the order, turning a half of six or fewer back into a list and
//! rebuilding the tree of a larger one when the other half is not empty.
//! Trees order by hash, then `compareTo` (`Integer` and `String` keys are
//! `Comparable`; their equal-hash keys never compare equal, so
//! `tieBreakOrder`'s identity hashes are never consulted).

use std::cmp::Ordering;

/// `TREEIFY_THRESHOLD`.
const TREEIFY_THRESHOLD: usize = 8;
/// `UNTREEIFY_THRESHOLD`.
const UNTREEIFY_THRESHOLD: usize = 6;
/// `MIN_TREEIFY_CAPACITY`.
const MIN_TREEIFY_CAPACITY: usize = 64;
/// `DEFAULT_INITIAL_CAPACITY`.
const DEFAULT_CAPACITY: usize = 16;
/// No node.
const NIL: u32 = u32::MAX;

/// A key as a `HashMap` sees it: `hashCode` and `compareTo`.
pub(crate) trait JavaKey: PartialEq {
    /// `hashCode()`.
    fn hash_code(&self) -> i32;
    /// `compareTo(other)` (only its sign matters).
    fn compare(&self, other: &Self) -> Ordering;
}

impl JavaKey for i32 {
    fn hash_code(&self) -> i32 {
        *self
    }

    fn compare(&self, other: &Self) -> Ordering {
        self.cmp(other)
    }
}

impl JavaKey for String {
    fn hash_code(&self) -> i32 {
        string_hash(self)
    }

    fn compare(&self, other: &Self) -> Ordering {
        self.encode_utf16().cmp(other.encode_utf16())
    }
}

impl JavaKey for &str {
    fn hash_code(&self) -> i32 {
        string_hash(self)
    }

    fn compare(&self, other: &Self) -> Ordering {
        self.encode_utf16().cmp(other.encode_utf16())
    }
}

/// `String.hashCode` over UTF-16 code units.
pub(crate) fn string_hash(value: &str) -> i32 {
    value.encode_utf16().fold(0_i32, |hash, unit| {
        hash.wrapping_mul(31).wrapping_add(i32::from(unit))
    })
}

/// `HashMap.tableSizeFor`: the power of two at or above `capacity`.
fn table_size_for(capacity: usize) -> usize {
    capacity.max(1).next_power_of_two()
}

/// A `Node` or `TreeNode`.
#[derive(Clone, Debug)]
struct Node<K> {
    /// The spread hash.
    hash: i32,
    /// The key.
    key: K,
    /// `next`.
    next: u32,
    /// `prev` (tree nodes).
    prev: u32,
    /// `parent` (tree nodes).
    parent: u32,
    /// `left` (tree nodes).
    left: u32,
    /// `right` (tree nodes).
    right: u32,
    /// `red` (tree nodes).
    red: bool,
    /// Whether this is a `TreeNode`.
    tree: bool,
}

/// A `HashMap`'s keys, kept in the bins and order `HashMap` keeps them.
#[derive(Clone, Debug)]
pub(crate) struct JavaHashOrder<K> {
    /// Every node; links are indices into it.
    nodes: Vec<Node<K>>,
    /// `table`: each bin's first node.
    table: Vec<u32>,
    /// The capacity the first insertion allocates.
    initial_capacity: usize,
}

/// The index of a node, which the arena keeps below `u32::MAX`.
fn id(index: usize) -> u32 {
    u32::try_from(index).expect("fewer than 2^32 HashMap entries")
}

impl<K: JavaKey> JavaHashOrder<K> {
    /// `new HashMap()`.
    pub(crate) fn new() -> Self {
        Self::with_capacity(DEFAULT_CAPACITY)
    }

    /// `new HashMap(initialCapacity)`.
    pub(crate) fn with_capacity(initial_capacity: usize) -> Self {
        Self {
            nodes: Vec::new(),
            table: Vec::new(),
            initial_capacity: table_size_for(initial_capacity),
        }
    }

    /// The node at `index`.
    fn node(&self, index: u32) -> &Node<K> {
        &self.nodes[index as usize]
    }

    /// The node at `index`, to change.
    fn node_mut(&mut self, index: u32) -> &mut Node<K> {
        &mut self.nodes[index as usize]
    }

    /// The bin of a spread hash.
    fn bin(&self, hash: i32) -> usize {
        hash.cast_unsigned() as usize & (self.table.len() - 1)
    }

    /// `put`: a new key goes where `putVal` puts it; an existing key keeps
    /// its place (the value is the caller's to replace).
    pub(crate) fn put(&mut self, key: K) {
        let raw = key.hash_code();
        let hash = raw ^ (raw.cast_unsigned() >> 16).cast_signed();
        if self.table.is_empty() {
            self.table = vec![NIL; self.initial_capacity];
        }
        let index = self.bin(hash);
        let first = self.table[index];
        let added = id(self.nodes.len());
        let node = Node {
            hash,
            key,
            next: NIL,
            prev: NIL,
            parent: NIL,
            left: NIL,
            right: NIL,
            red: false,
            tree: false,
        };
        if first == NIL {
            self.nodes.push(node);
            self.table[index] = added;
        } else if self.node(first).tree {
            if !self.put_tree(first, node) {
                return;
            }
        } else {
            let mut last = first;
            let mut count = 0;
            loop {
                if self.node(last).key == node.key {
                    return;
                }
                let next = self.node(last).next;
                if next == NIL {
                    break;
                }
                last = next;
                count += 1;
            }
            self.nodes.push(node);
            self.node_mut(last).next = added;
            if count >= TREEIFY_THRESHOLD - 1 {
                self.treeify_bin(index);
            }
        }
        if self.nodes.len() > self.table.len() * 3 / 4 {
            self.resize();
        }
    }

    /// `treeifyBin`: a resize while the table is small, else the bin's
    /// nodes become tree nodes in order and `treeify` builds the tree.
    fn treeify_bin(&mut self, index: usize) {
        if self.table.len() < MIN_TREEIFY_CAPACITY {
            self.resize();
            return;
        }
        let mut previous = NIL;
        let mut current = self.table[index];
        while current != NIL {
            let node = self.node_mut(current);
            node.tree = true;
            node.prev = previous;
            previous = current;
            current = node.next;
        }
        self.treeify(self.table[index]);
    }

    /// `TreeNode.treeify`: inserts the list's nodes in order into a new
    /// tree, then moves the root to the bin's front.
    fn treeify(&mut self, head: u32) {
        let mut root = NIL;
        let mut current = head;
        while current != NIL {
            let next = self.node(current).next;
            {
                let node = self.node_mut(current);
                node.left = NIL;
                node.right = NIL;
            }
            if root == NIL {
                let node = self.node_mut(current);
                node.parent = NIL;
                node.red = false;
                root = current;
            } else {
                let mut parent = root;
                loop {
                    let left = self.direction(current, parent) != Ordering::Greater;
                    let child = if left {
                        self.node(parent).left
                    } else {
                        self.node(parent).right
                    };
                    if child == NIL {
                        self.node_mut(current).parent = parent;
                        if left {
                            self.node_mut(parent).left = current;
                        } else {
                            self.node_mut(parent).right = current;
                        }
                        root = self.balance_insertion(root, current);
                        break;
                    }
                    parent = child;
                }
            }
            current = next;
        }
        self.move_root_to_front(root);
    }

    /// The tree's comparison of `node` with `other`: by spread hash (as
    /// `int`s), then `compareTo`.
    fn direction(&self, node: u32, other: u32) -> Ordering {
        let (node, other) = (self.node(node), self.node(other));
        node.hash
            .cmp(&other.hash)
            .then_with(|| node.key.compare(&other.key))
    }

    /// `putTreeVal`: `false` when the key is there already; else the node
    /// is linked after its tree parent and the tree rebalanced.
    fn put_tree(&mut self, root: u32, node: Node<K>) -> bool {
        let added = id(self.nodes.len());
        self.nodes.push(node);
        let mut parent = root;
        loop {
            let order = self.direction(added, parent);
            if order == Ordering::Equal {
                self.nodes.pop();
                return false;
            }
            let left = order == Ordering::Less;
            let child = if left {
                self.node(parent).left
            } else {
                self.node(parent).right
            };
            if child == NIL {
                let after = self.node(parent).next;
                {
                    let node = self.node_mut(added);
                    node.tree = true;
                    node.next = after;
                    node.parent = parent;
                    node.prev = parent;
                }
                if left {
                    self.node_mut(parent).left = added;
                } else {
                    self.node_mut(parent).right = added;
                }
                self.node_mut(parent).next = added;
                if after != NIL {
                    self.node_mut(after).prev = added;
                }
                let root = self.balance_insertion(root, added);
                self.move_root_to_front(root);
                return true;
            }
            parent = child;
        }
    }

    /// `moveRootToFront`: unlinks the root and makes it the bin's first
    /// node.
    fn move_root_to_front(&mut self, root: u32) {
        let index = self.bin(self.node(root).hash);
        let first = self.table[index];
        if root == first {
            return;
        }
        self.table[index] = root;
        let (previous, next) = (self.node(root).prev, self.node(root).next);
        if next != NIL {
            self.node_mut(next).prev = previous;
        }
        if previous != NIL {
            self.node_mut(previous).next = next;
        }
        if first != NIL {
            self.node_mut(first).prev = root;
        }
        let node = self.node_mut(root);
        node.next = first;
        node.prev = NIL;
    }

    /// `rotateLeft(root, p)`.
    fn rotate_left(&mut self, mut root: u32, pivot: u32) -> u32 {
        if pivot == NIL || self.node(pivot).right == NIL {
            return root;
        }
        let right = self.node(pivot).right;
        let inner = self.node(right).left;
        self.node_mut(pivot).right = inner;
        if inner != NIL {
            self.node_mut(inner).parent = pivot;
        }
        let grand = self.node(pivot).parent;
        self.node_mut(right).parent = grand;
        if grand == NIL {
            root = right;
            self.node_mut(right).red = false;
        } else if self.node(grand).left == pivot {
            self.node_mut(grand).left = right;
        } else {
            self.node_mut(grand).right = right;
        }
        self.node_mut(right).left = pivot;
        self.node_mut(pivot).parent = right;
        root
    }

    /// `rotateRight(root, p)`.
    fn rotate_right(&mut self, mut root: u32, pivot: u32) -> u32 {
        if pivot == NIL || self.node(pivot).left == NIL {
            return root;
        }
        let left = self.node(pivot).left;
        let inner = self.node(left).right;
        self.node_mut(pivot).left = inner;
        if inner != NIL {
            self.node_mut(inner).parent = pivot;
        }
        let grand = self.node(pivot).parent;
        self.node_mut(left).parent = grand;
        if grand == NIL {
            root = left;
            self.node_mut(left).red = false;
        } else if self.node(grand).right == pivot {
            self.node_mut(grand).right = left;
        } else {
            self.node_mut(grand).left = left;
        }
        self.node_mut(left).right = pivot;
        self.node_mut(pivot).parent = left;
        root
    }

    /// The parent of `node`, `NIL` for `NIL`.
    fn parent_of(&self, node: u32) -> u32 {
        if node == NIL {
            NIL
        } else {
            self.node(node).parent
        }
    }

    /// `balanceInsertion(root, x)`: the new root.
    fn balance_insertion(&mut self, mut root: u32, mut node: u32) -> u32 {
        self.node_mut(node).red = true;
        loop {
            let mut parent = self.node(node).parent;
            if parent == NIL {
                self.node_mut(node).red = false;
                return node;
            }
            let mut grand = self.node(parent).parent;
            if !self.node(parent).red || grand == NIL {
                return root;
            }
            let grand_left = self.node(grand).left;
            if parent == grand_left {
                let uncle = self.node(grand).right;
                if uncle != NIL && self.node(uncle).red {
                    self.node_mut(uncle).red = false;
                    self.node_mut(parent).red = false;
                    self.node_mut(grand).red = true;
                    node = grand;
                } else {
                    if node == self.node(parent).right {
                        node = parent;
                        root = self.rotate_left(root, node);
                        parent = self.node(node).parent;
                        grand = self.parent_of(parent);
                    }
                    if parent != NIL {
                        self.node_mut(parent).red = false;
                        if grand != NIL {
                            self.node_mut(grand).red = true;
                            root = self.rotate_right(root, grand);
                        }
                    }
                }
            } else if grand_left != NIL && self.node(grand_left).red {
                self.node_mut(grand_left).red = false;
                self.node_mut(parent).red = false;
                self.node_mut(grand).red = true;
                node = grand;
            } else {
                if node == self.node(parent).left {
                    node = parent;
                    root = self.rotate_right(root, node);
                    parent = self.node(node).parent;
                    grand = self.parent_of(parent);
                }
                if parent != NIL {
                    self.node_mut(parent).red = false;
                    if grand != NIL {
                        self.node_mut(grand).red = true;
                        root = self.rotate_left(root, grand);
                    }
                }
            }
        }
    }

    /// `resize`: doubles the table, splitting each bin in order (`split`
    /// for a tree).
    fn resize(&mut self) {
        let old = std::mem::take(&mut self.table);
        let capacity = old.len() * 2;
        self.table = vec![NIL; capacity];
        for (index, &first) in old.iter().enumerate() {
            if first == NIL {
                continue;
            }
            if self.node(first).next == NIL {
                let bin = self.bin(self.node(first).hash);
                self.table[bin] = first;
                continue;
            }
            let tree = self.node(first).tree;
            let (low, high) = self.relink(first, old.len());
            self.place(index, low, high.0 != NIL, tree);
            self.place(index + old.len(), high, low.0 != NIL, tree);
        }
    }

    /// Splits a bin's list by the `bit` of each hash, keeping the order:
    /// the low and high lists' heads and lengths.
    fn relink(&mut self, first: u32, bit: usize) -> ((u32, usize), (u32, usize)) {
        let mut heads = [(NIL, 0), (NIL, 0)];
        let mut tails = [NIL, NIL];
        let mut current = first;
        while current != NIL {
            let next = self.node(current).next;
            let half = usize::from(self.node(current).hash.cast_unsigned() as usize & bit != 0);
            self.node_mut(current).next = NIL;
            self.node_mut(current).prev = tails[half];
            if tails[half] == NIL {
                heads[half].0 = current;
            } else {
                self.node_mut(tails[half]).next = current;
            }
            tails[half] = current;
            heads[half].1 += 1;
            current = next;
        }
        (heads[0], heads[1])
    }

    /// Puts one half of a split bin in place: a list stays one; a tree
    /// half of six or fewer becomes a list (`untreeify`), a larger one is
    /// rebuilt when the other half took nodes from it.
    fn place(&mut self, index: usize, (head, count): (u32, usize), split: bool, tree: bool) {
        if head == NIL {
            return;
        }
        self.table[index] = head;
        if !tree {
            return;
        }
        if count <= UNTREEIFY_THRESHOLD {
            let mut current = head;
            while current != NIL {
                let node = self.node_mut(current);
                node.tree = false;
                current = node.next;
            }
        } else if split {
            self.treeify(head);
        }
    }

    /// The keys in iteration order.
    pub(crate) fn keys(&self) -> impl Iterator<Item = &K> {
        self.table.iter().flat_map(move |&first| {
            std::iter::successors((first != NIL).then_some(first), move |&index| {
                let next = self.node(index).next;
                (next != NIL).then_some(next)
            })
            .map(move |index| &self.node(index).key)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{JavaHashOrder, JavaKey, string_hash};

    /// The vectors' generator (`HashOrder.java`, run in the image's JVM):
    /// a 64-bit LCG whose top 31 bits are the next value.
    struct Lcg(i64);

    impl Lcg {
        fn next(&mut self) -> i32 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0.cast_unsigned() >> 33) as i32
        }
    }

    /// `HashMap.keySet()`'s order: its size, `31 * digest + key` over it,
    /// and its first 40 keys.
    fn summary(keys: &[i32], capacity: Option<usize>) -> (usize, i32, Vec<i32>) {
        let mut order = capacity.map_or_else(JavaHashOrder::new, JavaHashOrder::with_capacity);
        for &key in keys {
            order.put(key);
        }
        let all: Vec<i32> = order.keys().copied().collect();
        let digest = all.iter().fold(1_i32, |digest, &key| {
            digest.wrapping_mul(31).wrapping_add(key)
        });
        (all.len(), digest, all.into_iter().take(40).collect())
    }

    #[test]
    fn small_integers_iterate_ascending_and_wrap_by_capacity() {
        let mut order = JavaHashOrder::new();
        for key in [20, 3, 16, 1] {
            order.put(key);
        }
        // Capacity 16: 16 → bin 0, 1, 3, 20 → bin 4.
        assert_eq!(
            order.keys().copied().collect::<Vec<_>>(),
            vec![16, 1, 3, 20]
        );
    }

    /// A bin of multiples of 64 becomes a tree once the table has 64
    /// bins, and splits as it grows (`case1`).
    #[test]
    fn a_crowded_bin_becomes_a_tree() {
        let mut keys: Vec<i32> = (0..30).map(|index| 1000 + index).collect();
        keys.extend((1..=40).rev().map(|index| index * 64));
        let (count, digest, first) = summary(&keys, None);
        assert_eq!((count, digest), (69, -1_741_386_706));
        assert_eq!(
            first,
            vec![
                1664, 1024, 896, 768, 640, 512, 384, 256, 128, 1280, 1152, 1408, 1536, 1792, 1920,
                2048, 2560, 2432, 2304, 2176, 1025, 1026, 1027, 1028, 1029, 1600, 2112, 2368, 1472,
                1344, 1216, 1088, 960, 832, 704, 576, 448, 320, 192, 64
            ]
        );
    }

    /// Thousands of keys, many colliding, through repeated resizes with
    /// trees split, rebuilt and untreeified (`case2` to `case4`).
    #[test]
    fn trees_survive_resizes_as_in_the_image() {
        let mut lcg = Lcg(42);
        let keys: Vec<i32> = (0..5000)
            .map(|_| {
                let value = lcg.next();
                if value.trailing_zeros() >= 2 {
                    (value & 0xFF) * 1024
                } else if value & 1 == 0 {
                    value
                } else {
                    value & 0xFFFF
                }
            })
            .collect();
        let expected_first = [
            24576,
            16384,
            8192,
            0,
            40960,
            32768,
            49152,
            57344,
            98304,
            65536,
            73728,
            114_688,
            122_880,
            2_036_545_890,
            106_496,
            81920,
            90112,
            139_264,
            172_032,
            131_072,
            147_456,
            188_416,
            180_224,
            155_648,
            163_840,
            212_992,
            229_376,
            204_800,
            237_568,
            245_760,
            221_184,
            196_608,
            253_952,
            799_125_410,
            8203,
            1_185_187_498,
            370_152_990,
            845_329_010,
            57367,
            40985,
        ];
        for capacity in [None, Some(250)] {
            let (count, digest, first) = summary(&keys, capacity);
            assert_eq!((count, digest), (3683, 1_489_786_503));
            assert_eq!(first, expected_first);
        }
        let mut lcg = Lcg(7);
        let keys: Vec<i32> = (0..3000)
            .map(|_| {
                let value = lcg.next();
                ((value & 0x3F) << 16) | ((value.cast_unsigned() >> 8) as i32 & 0x3F)
            })
            .collect();
        let (count, digest, first) = summary(&keys, None);
        assert_eq!((count, digest), (2142, 407_247_830));
        assert_eq!(
            first[..12],
            [
                1_179_666, 3_932_220, 3_473_461, 3_801_146, 3_407_924, 3_080_239, 3_145_776,
                3_342_387, 2_883_628, 589_833, 65537, 720_907
            ]
        );
    }

    /// Strings of one hash code order by `compareTo` in their tree
    /// (`case5`; the emoji is written `~` in the vector).
    #[test]
    fn equal_hash_strings_order_by_compare_to() {
        let mut keys: Vec<String> = (0..64)
            .map(|index: i32| {
                (0..6)
                    .rev()
                    .map(|bit| {
                        if (index * 37) >> bit & 1 == 0 {
                            "Aa"
                        } else {
                            "BB"
                        }
                    })
                    .collect()
            })
            .collect();
        keys.extend((0..60).map(|index| {
            if index % 2 == 0 {
                format!("f{index}")
            } else {
                format!("\u{e9}{index}\u{1F600}")
            }
        }));
        keys.rotate_right(17);
        let mut order = JavaHashOrder::new();
        for key in keys {
            order.put(key);
        }
        let shown: Vec<String> = order
            .keys()
            .map(|key| key.replace('\u{1F600}', "~"))
            .collect();
        let expected = "f10,f12,f14,f16,é45~,f18,é41~,é49~,f20,f22,f24,é33~,f26,f28,é37~,f30,f32,f34,f36,é5~,é25~,f38,é1~,é21~,é29~,é9~,f40,f42,f44,f46,f48,é55~,é13~,é51~,é59~,é17~,f50,f52,f54,f56,f58,é47~,f0,f2,é43~,f4,f6,f8,BBAaAaBBAaBB,AaAaBBAaBBAa,AaAaAaAaAaAa,AaAaAaAaBBAa,AaAaAaAaAaBB,BBAaBBBBBBBB,AaBBAaBBAaAa,AaAaBBBBAaBB,AaAaBBBBBBBB,AaAaBBBBBBAa,AaAaBBBBAaAa,AaAaBBAaBBBB,AaBBAaAaAaAa,AaBBAaAaBBBB,AaBBAaAaBBAa,AaBBAaAaAaBB,BBBBBBAaAaBB,BBBBBBBBAaAa,BBBBBBAaBBBB,BBBBBBAaBBAa,BBBBBBBBBBBB,BBBBBBBBBBAa,BBBBBBBBAaBB,BBBBAaAaBBAa,BBBBAaBBAaAa,BBBBAaAaBBBB,BBBBAaAaAaBB,BBBBAaAaAaAa,BBBBAaBBAaBB,BBBBBBAaAaAa,BBBBAaBBBBBB,BBBBAaBBBBAa,AaBBBBBBBBAa,BBAaAaAaAaBB,BBAaAaAaAaAa,AaBBBBBBBBBB,BBAaAaBBAaAa,BBAaAaAaBBBB,BBAaAaAaBBAa,AaBBAaBBBBBB,AaBBBBAaAaBB,AaBBBBAaAaAa,AaBBAaBBBBAa,AaBBAaBBAaBB,AaBBBBAaBBAa,AaBBBBBBAaBB,AaBBBBBBAaAa,AaBBBBAaBBBB,AaAaAaAaBBBB,AaAaAaBBBBAa,AaAaAaBBAaBB,AaAaAaBBAaAa,AaAaBBAaAaBB,AaAaBBAaAaAa,AaAaAaBBBBBB,BBAaBBAaAaAa,BBAaBBAaBBAa,BBAaBBAaAaBB,BBAaAaBBBBBB,BBAaAaBBBBAa,BBAaBBAaBBBB,BBAaBBBBBBAa,BBAaBBBBAaBB,BBAaBBBBAaAa,é35~,é31~,é39~,é3~,é23~,é7~,é27~,é57~,é11~,é53~,é19~,é15~";
        assert_eq!(shown.join(","), expected);
    }

    #[test]
    fn string_hash_matches_java() {
        assert_eq!(string_hash("head"), 3_198_432);
        assert_eq!(string_hash("cmap"), 3_057_177);
        assert_eq!("Aa".to_owned().hash_code(), "BB".to_owned().hash_code());
    }
}
