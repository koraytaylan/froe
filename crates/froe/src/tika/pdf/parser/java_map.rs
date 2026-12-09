//! `java.util.HashMap` as JDK 21 implements it, for the maps whose
//! iteration order decides what `PDFBox`'s repairs produce: bins indexed by
//! the spread hash, insertion-ordered chains, resizing that splits chains
//! in order, and bins of nine or more entries turned into red-black trees
//! whose root moves to the front of the chain (`TreeNode`), with
//! `putTreeVal` linking a new node after its tree parent and
//! `removeTreeNode` rebalancing. Iteration follows the chains.

use std::cmp::Ordering;

use crate::tika::pdf::cos::ObjectKey;

/// `HashMap.DEFAULT_INITIAL_CAPACITY`.
const DEFAULT_CAPACITY: usize = 16;
/// `HashMap.TREEIFY_THRESHOLD`.
const TREEIFY_THRESHOLD: usize = 8;
/// `HashMap.UNTREEIFY_THRESHOLD`.
const UNTREEIFY_THRESHOLD: usize = 6;
/// `HashMap.MIN_TREEIFY_CAPACITY`.
const MIN_TREEIFY_CAPACITY: usize = 64;

/// A key with Java's `hashCode` and `compareTo` (both keys used here are
/// `Comparable` to their own class, so `tieBreakOrder` is never reached).
pub(crate) trait JavaKey: Copy + PartialEq {
    /// `hashCode()`.
    fn hash_code(&self) -> i32;
    /// `compareTo(other)`.
    fn compare(&self, other: &Self) -> Ordering;
}

impl JavaKey for i64 {
    /// `Long.hashCode`.
    fn hash_code(&self) -> i32 {
        (self ^ ((*self as u64) >> 32) as i64) as i32
    }

    /// `Long.compareTo`.
    fn compare(&self, other: &Self) -> Ordering {
        self.cmp(other)
    }
}

impl JavaKey for ObjectKey {
    /// `COSObjectKey.hashCode`: `Long.valueOf((number << 4) + generation)`.
    fn hash_code(&self) -> i32 {
        let number = self.number as i64;
        number
            .wrapping_shl(4)
            .wrapping_add(i64::from(self.generation as i32))
            .hash_code()
    }

    /// `COSObjectKey.compareTo`: number, then generation.
    fn compare(&self, other: &Self) -> Ordering {
        (self.number as i64, self.generation as i32)
            .cmp(&(other.number as i64, other.generation as i32))
    }
}

/// `HashMap.hash(key)`: the hash code with its high half folded in.
fn spread<K: JavaKey>(key: &K) -> i32 {
    let hash = key.hash_code();
    hash ^ ((hash as u32) >> 16) as i32
}

/// A `Node` (or `TreeNode` when `tree`).
#[derive(Clone, Debug)]
struct Node<K, V> {
    /// The spread hash.
    hash: i32,
    /// The key.
    key: K,
    /// The value.
    value: V,
    /// The chain's next node.
    next: Option<usize>,
    /// Whether this is a `TreeNode`.
    tree: bool,
    /// `TreeNode.prev`.
    previous: Option<usize>,
    /// `TreeNode.parent`.
    parent: Option<usize>,
    /// `TreeNode.left`.
    left: Option<usize>,
    /// `TreeNode.right`.
    right: Option<usize>,
    /// `TreeNode.red`.
    red: bool,
}

/// A `java.util.HashMap` (default load factor), nodes in an arena.
#[derive(Clone, Debug)]
pub(crate) struct JavaHashMap<K, V> {
    /// Every node ever made (removed ones are unreachable).
    nodes: Vec<Node<K, V>>,
    /// `table`: empty while Java's is `null`.
    table: Vec<Option<usize>>,
    /// `size`.
    size: usize,
    /// `threshold`.
    threshold: usize,
}

impl<K: JavaKey, V: Clone> Default for JavaHashMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: JavaKey, V: Clone> JavaHashMap<K, V> {
    /// `new HashMap<>()`.
    pub(crate) fn new() -> Self {
        Self {
            nodes: Vec::new(),
            table: Vec::new(),
            size: 0,
            threshold: 0,
        }
    }

    /// `isEmpty()`.
    pub(crate) fn is_empty(&self) -> bool {
        self.size == 0
    }

    /// The node holding `key`.
    fn find(&self, key: &K) -> Option<usize> {
        if self.table.is_empty() {
            return None;
        }
        let hash = spread(key);
        let mut current = self.table[self.index(hash)];
        while let Some(node) = current {
            if self.nodes[node].hash == hash && self.nodes[node].key == *key {
                return Some(node);
            }
            current = self.nodes[node].next;
        }
        None
    }

    /// The bin of a hash.
    fn index(&self, hash: i32) -> usize {
        hash as u32 as usize & (self.table.len() - 1)
    }

    /// `get(key)`.
    pub(crate) fn get(&self, key: &K) -> Option<&V> {
        self.find(key).map(|node| &self.nodes[node].value)
    }

    /// `containsKey(key)`.
    pub(crate) fn contains_key(&self, key: &K) -> bool {
        self.find(key).is_some()
    }

    /// The entries in iteration order.
    pub(crate) fn entries(&self) -> Vec<(K, V)> {
        let mut entries = Vec::with_capacity(self.size);
        for &first in &self.table {
            let mut current = first;
            while let Some(node) = current {
                entries.push((self.nodes[node].key, self.nodes[node].value.clone()));
                current = self.nodes[node].next;
            }
        }
        entries
    }

    /// The keys in iteration order.
    pub(crate) fn keys(&self) -> Vec<K> {
        self.entries().into_iter().map(|(key, _)| key).collect()
    }

    /// `clear()`: the table keeps its capacity.
    pub(crate) fn clear(&mut self) {
        if !self.table.is_empty() && self.size > 0 {
            self.size = 0;
            self.table.iter_mut().for_each(|bin| *bin = None);
        }
    }

    /// `putAll(other)` (`putMapEntries`): pre-sizing, then `put` of each
    /// entry in the other map's order.
    pub(crate) fn put_all(&mut self, other: &Self) {
        let count = other.size;
        if count == 0 {
            return;
        }
        if self.table.is_empty() {
            // `Math.ceil(s / (double) loadFactor)`: `4s / 3` is never within
            // rounding of an integer it is not, so this is exact.
            let wanted = (count * 4).div_ceil(3);
            if wanted > self.threshold {
                self.threshold = table_size_for(wanted);
            }
        } else {
            while count > self.threshold {
                self.resize();
            }
        }
        for (key, value) in other.entries() {
            self.put(key, value);
        }
    }

    /// `put(key, value)`: the previous value.
    pub(crate) fn put(&mut self, key: K, value: V) -> Option<V> {
        if self.table.is_empty() {
            self.resize();
        }
        let hash = spread(&key);
        let index = self.index(hash);
        let Some(first) = self.table[index] else {
            self.table[index] = Some(self.new_node(hash, key, value, false));
            return self.grown(None);
        };
        let existing = if self.nodes[first].hash == hash && self.nodes[first].key == key {
            Some(first)
        } else if self.nodes[first].tree {
            self.put_tree_value(index, hash, key, value.clone())
        } else {
            self.put_chain_value(first, hash, key, value.clone())
        };
        match existing {
            Some(node) => Some(std::mem::replace(&mut self.nodes[node].value, value)),
            None => self.grown(None),
        }
    }

    /// `++size > threshold` then `resize()`.
    fn grown(&mut self, previous: Option<V>) -> Option<V> {
        self.size += 1;
        if self.size > self.threshold {
            self.resize();
        }
        previous
    }

    /// A new node in the arena.
    fn new_node(&mut self, hash: i32, key: K, value: V, tree: bool) -> usize {
        self.nodes.push(Node {
            hash,
            key,
            value,
            next: None,
            tree,
            previous: None,
            parent: None,
            left: None,
            right: None,
            red: false,
        });
        self.nodes.len() - 1
    }

    /// `putVal`'s chain walk: the existing node, or a new one appended
    /// (and the bin treeified when it reaches nine nodes).
    fn put_chain_value(&mut self, first: usize, hash: i32, key: K, value: V) -> Option<usize> {
        let mut previous = first;
        let mut count = 0;
        loop {
            let Some(next) = self.nodes[previous].next else {
                let node = self.new_node(hash, key, value, false);
                self.nodes[previous].next = Some(node);
                if count >= TREEIFY_THRESHOLD - 1 {
                    self.treeify_bin(hash);
                }
                return None;
            };
            if self.nodes[next].hash == hash && self.nodes[next].key == key {
                return Some(next);
            }
            previous = next;
            count += 1;
        }
    }

    /// `resize()`: the first table, or twice the bins, chains split in
    /// order (tree bins through `split`).
    fn resize(&mut self) {
        let old_capacity = self.table.len();
        let old_threshold = self.threshold;
        let mut new_threshold = 0;
        let new_capacity = if old_capacity > 0 {
            if old_capacity >= DEFAULT_CAPACITY {
                new_threshold = old_threshold << 1;
            }
            old_capacity << 1
        } else if old_threshold > 0 {
            old_threshold
        } else {
            new_threshold = DEFAULT_CAPACITY * 3 / 4;
            DEFAULT_CAPACITY
        };
        if new_threshold == 0 {
            // `(float) newCap * loadFactor`, exact for a power of two.
            new_threshold = new_capacity / 4 * 3;
        }
        self.threshold = new_threshold;
        let old_table = std::mem::replace(&mut self.table, vec![None; new_capacity]);
        for (index, first) in old_table.into_iter().enumerate() {
            let Some(first) = first else { continue };
            if self.nodes[first].next.is_none() {
                let target = self.index(self.nodes[first].hash);
                self.table[target] = Some(first);
            } else if self.nodes[first].tree {
                self.split(first, index, old_capacity);
            } else {
                self.split_chain(first, index, old_capacity);
            }
        }
    }

    /// `resize`'s split of a plain chain into its low and high bins.
    fn split_chain(&mut self, first: usize, index: usize, bit: usize) {
        let (low, high) = self.partition(first, bit, false);
        if let Some((head, _)) = low {
            self.table[index] = Some(head);
        }
        if let Some((head, _)) = high {
            self.table[index + bit] = Some(head);
        }
    }

    /// A chain cut into nodes whose hash has `bit` clear and set, each in
    /// order (with `prev` links when `tree`): heads and counts.
    #[expect(
        clippy::type_complexity,
        reason = "two optional (head, count) pairs, named at the call sites"
    )]
    fn partition(
        &mut self,
        first: usize,
        bit: usize,
        tree: bool,
    ) -> (Option<(usize, usize)>, Option<(usize, usize)>) {
        let mut heads: [Option<usize>; 2] = [None, None];
        let mut tails: [Option<usize>; 2] = [None, None];
        let mut counts = [0_usize; 2];
        let mut current = Some(first);
        while let Some(node) = current {
            current = self.nodes[node].next;
            self.nodes[node].next = None;
            let side = usize::from(self.nodes[node].hash as u32 as usize & bit != 0);
            if tree {
                self.nodes[node].previous = tails[side];
            }
            match tails[side] {
                None => heads[side] = Some(node),
                Some(tail) => self.nodes[tail].next = Some(node),
            }
            tails[side] = Some(node);
            counts[side] += 1;
        }
        (
            heads[0].map(|head| (head, counts[0])),
            heads[1].map(|head| (head, counts[1])),
        )
    }

    /// `TreeNode.split`: a tree bin split on resize, each half untreeified
    /// when small or re-treeified when the other half moved away.
    fn split(&mut self, first: usize, index: usize, bit: usize) {
        let (low, high) = self.partition(first, bit, true);
        if let Some((head, count)) = low {
            self.table[index] = Some(head);
            if count <= UNTREEIFY_THRESHOLD {
                self.untreeify(head);
            } else if high.is_some() {
                self.treeify(head);
            }
        }
        if let Some((head, count)) = high {
            self.table[index + bit] = Some(head);
            if count <= UNTREEIFY_THRESHOLD {
                self.untreeify(head);
            } else if low.is_some() {
                self.treeify(head);
            }
        }
    }

    /// `untreeify`: the chain's nodes become plain nodes, in order.
    fn untreeify(&mut self, head: usize) {
        let mut current = Some(head);
        while let Some(node) = current {
            let entry = &mut self.nodes[node];
            entry.tree = false;
            entry.previous = None;
            entry.parent = None;
            entry.left = None;
            entry.right = None;
            entry.red = false;
            current = entry.next;
        }
    }

    /// `treeifyBin(tab, hash)`: a resize while the table is small, else the
    /// bin's chain made a tree.
    fn treeify_bin(&mut self, hash: i32) {
        if self.table.len() < MIN_TREEIFY_CAPACITY {
            self.resize();
            return;
        }
        let index = self.index(hash);
        let Some(head) = self.table[index] else {
            return;
        };
        let mut previous = None;
        let mut current = Some(head);
        while let Some(node) = current {
            let entry = &mut self.nodes[node];
            entry.tree = true;
            entry.previous = previous;
            entry.parent = None;
            entry.left = None;
            entry.right = None;
            entry.red = false;
            previous = Some(node);
            current = entry.next;
        }
        self.treeify(head);
    }

    /// The direction of `key` (with `hash`) from `node`: `hash` order,
    /// then `compareTo`.
    fn direction(&self, node: usize, hash: i32, key: &K) -> Ordering {
        let other = &self.nodes[node];
        other
            .hash
            .cmp(&hash)
            .reverse()
            .then_with(|| key.compare(&other.key))
    }

    /// `TreeNode.treeify(tab)`: each chain node inserted in order, then the
    /// root moved to the front.
    fn treeify(&mut self, head: usize) {
        let mut root: Option<usize> = None;
        let mut current = Some(head);
        while let Some(node) = current {
            current = self.nodes[node].next;
            self.nodes[node].left = None;
            self.nodes[node].right = None;
            let Some(tree_root) = root else {
                self.nodes[node].parent = None;
                self.nodes[node].red = false;
                root = Some(node);
                continue;
            };
            let (hash, key) = (self.nodes[node].hash, self.nodes[node].key);
            let mut parent = tree_root;
            loop {
                let left = self.direction(parent, hash, &key) != Ordering::Greater;
                let child = if left {
                    self.nodes[parent].left
                } else {
                    self.nodes[parent].right
                };
                if let Some(child) = child {
                    parent = child;
                    continue;
                }
                self.nodes[node].parent = Some(parent);
                if left {
                    self.nodes[parent].left = Some(node);
                } else {
                    self.nodes[parent].right = Some(node);
                }
                root = Some(self.balance_insertion(tree_root, node));
                break;
            }
        }
        if let Some(root) = root {
            self.move_root_to_front(root);
        }
    }

    /// `TreeNode.root()`.
    fn root_of(&self, mut node: usize) -> usize {
        while let Some(parent) = self.nodes[node].parent {
            node = parent;
        }
        node
    }

    /// `putTreeVal`: the existing node, or a new one linked after its tree
    /// parent, the tree rebalanced and its root moved to the front.
    fn put_tree_value(&mut self, index: usize, hash: i32, key: K, value: V) -> Option<usize> {
        let first = self.table[index]?;
        let root = self.root_of(first);
        let mut parent = root;
        loop {
            if self.nodes[parent].hash == hash && self.nodes[parent].key == key {
                return Some(parent);
            }
            let left = self.direction(parent, hash, &key) != Ordering::Greater;
            let child = if left {
                self.nodes[parent].left
            } else {
                self.nodes[parent].right
            };
            if let Some(child) = child {
                parent = child;
                continue;
            }
            let parent_next = self.nodes[parent].next;
            let node = self.new_node(hash, key, value, true);
            self.nodes[node].next = parent_next;
            if left {
                self.nodes[parent].left = Some(node);
            } else {
                self.nodes[parent].right = Some(node);
            }
            self.nodes[parent].next = Some(node);
            self.nodes[node].parent = Some(parent);
            self.nodes[node].previous = Some(parent);
            if let Some(after) = parent_next {
                self.nodes[after].previous = Some(node);
            }
            let root = self.balance_insertion(root, node);
            self.move_root_to_front(root);
            return None;
        }
    }

    /// `moveRootToFront(tab, root)`.
    fn move_root_to_front(&mut self, root: usize) {
        let index = self.index(self.nodes[root].hash);
        let first = self.table[index];
        if first == Some(root) {
            return;
        }
        self.table[index] = Some(root);
        let root_previous = self.nodes[root].previous;
        if let Some(root_next) = self.nodes[root].next {
            self.nodes[root_next].previous = root_previous;
        }
        if let Some(root_previous) = root_previous {
            self.nodes[root_previous].next = self.nodes[root].next;
        }
        if let Some(first) = first {
            self.nodes[first].previous = Some(root);
        }
        self.nodes[root].next = first;
        self.nodes[root].previous = None;
    }

    /// `remove(key)`: the removed value.
    pub(crate) fn remove(&mut self, key: &K) -> Option<V> {
        let node = self.find(key)?;
        let index = self.index(self.nodes[node].hash);
        if self.nodes[node].tree {
            self.remove_tree_node(node, index);
        } else {
            let first = self.table[index]?;
            if first == node {
                self.table[index] = self.nodes[node].next;
            } else {
                let mut previous = first;
                while self.nodes[previous].next != Some(node) {
                    previous = self.nodes[previous].next?;
                }
                self.nodes[previous].next = self.nodes[node].next;
            }
        }
        self.size -= 1;
        Some(self.nodes[node].value.clone())
    }

    /// `TreeNode.removeTreeNode(map, tab, true)`: unlinked from the chain,
    /// the bin untreeified when its tree is too small, else removed from
    /// the tree, rebalanced, and the root moved to the front.
    fn remove_tree_node(&mut self, node: usize, index: usize) {
        let successor = self.nodes[node].next;
        let predecessor = self.nodes[node].previous;
        let mut first = self.table[index];
        match predecessor {
            None => {
                self.table[index] = successor;
                first = successor;
            }
            Some(predecessor) => self.nodes[predecessor].next = successor,
        }
        if let Some(successor) = successor {
            self.nodes[successor].previous = predecessor;
        }
        let Some(first) = first else { return };
        let root = self.root_of(first);
        let too_small = self.nodes[root].right.is_none()
            || self.nodes[root]
                .left
                .is_none_or(|left| self.nodes[left].left.is_none());
        if too_small {
            self.untreeify(first);
            return;
        }
        let root = self.unlink_from_tree(node, root);
        self.move_root_to_front(root);
    }

    /// The tree part of `removeTreeNode`: the node swapped with its
    /// successor when it has two children, replaced, rebalanced and
    /// detached. The new root.
    fn unlink_from_tree(&mut self, node: usize, mut root: usize) -> usize {
        let (left, right) = (self.nodes[node].left, self.nodes[node].right);
        let replacement = match (left, right) {
            (Some(left), Some(right)) => {
                let (new_root, replacement) = self.swap_with_successor(node, left, right, root);
                root = new_root;
                replacement
            }
            (Some(left), None) => left,
            (None, Some(right)) => right,
            (None, None) => node,
        };
        if replacement != node {
            let parent = self.nodes[node].parent;
            self.nodes[replacement].parent = parent;
            match parent {
                None => {
                    root = replacement;
                    self.nodes[replacement].red = false;
                }
                Some(parent) => {
                    if self.nodes[parent].left == Some(node) {
                        self.nodes[parent].left = Some(replacement);
                    } else {
                        self.nodes[parent].right = Some(replacement);
                    }
                }
            }
            self.nodes[node].left = None;
            self.nodes[node].right = None;
            self.nodes[node].parent = None;
        }
        let new_root = if self.nodes[node].red {
            root
        } else {
            self.balance_deletion(root, Some(replacement))
        };
        if replacement == node
            && let Some(parent) = self.nodes[node].parent.take()
        {
            if self.nodes[parent].left == Some(node) {
                self.nodes[parent].left = None;
            } else if self.nodes[parent].right == Some(node) {
                self.nodes[parent].right = None;
            }
        }
        new_root
    }

    /// `removeTreeNode`'s swap of a two-child node with its successor
    /// (colours swapped): the root and the replacement.
    fn swap_with_successor(
        &mut self,
        node: usize,
        left: usize,
        right: usize,
        mut root: usize,
    ) -> (usize, usize) {
        let mut successor = right;
        while let Some(next) = self.nodes[successor].left {
            successor = next;
        }
        let colour = self.nodes[successor].red;
        self.nodes[successor].red = self.nodes[node].red;
        self.nodes[node].red = colour;
        let successor_right = self.nodes[successor].right;
        let parent = self.nodes[node].parent;
        if successor == right {
            self.nodes[node].parent = Some(successor);
            self.nodes[successor].right = Some(node);
        } else {
            let successor_parent = self.nodes[successor].parent;
            self.nodes[node].parent = successor_parent;
            if let Some(successor_parent) = successor_parent {
                if self.nodes[successor_parent].left == Some(successor) {
                    self.nodes[successor_parent].left = Some(node);
                } else {
                    self.nodes[successor_parent].right = Some(node);
                }
            }
            self.nodes[successor].right = Some(right);
            self.nodes[right].parent = Some(successor);
        }
        self.nodes[node].left = None;
        self.nodes[node].right = successor_right;
        if let Some(successor_right) = successor_right {
            self.nodes[successor_right].parent = Some(node);
        }
        self.nodes[successor].left = Some(left);
        self.nodes[left].parent = Some(successor);
        self.nodes[successor].parent = parent;
        match parent {
            None => root = successor,
            Some(parent) => {
                if self.nodes[parent].left == Some(node) {
                    self.nodes[parent].left = Some(successor);
                } else {
                    self.nodes[parent].right = Some(successor);
                }
            }
        }
        (root, successor_right.unwrap_or(node))
    }

    /// Whether a node is red (`null` is black).
    fn is_red(&self, node: Option<usize>) -> bool {
        node.is_some_and(|node| self.nodes[node].red)
    }

    /// `rotateLeft(root, p)`.
    fn rotate_left(&mut self, mut root: usize, node: usize) -> usize {
        let Some(right) = self.nodes[node].right else {
            return root;
        };
        let right_left = self.nodes[right].left;
        self.nodes[node].right = right_left;
        if let Some(right_left) = right_left {
            self.nodes[right_left].parent = Some(node);
        }
        let parent = self.nodes[node].parent;
        self.nodes[right].parent = parent;
        match parent {
            None => {
                root = right;
                self.nodes[right].red = false;
            }
            Some(parent) if self.nodes[parent].left == Some(node) => {
                self.nodes[parent].left = Some(right);
            }
            Some(parent) => self.nodes[parent].right = Some(right),
        }
        self.nodes[right].left = Some(node);
        self.nodes[node].parent = Some(right);
        root
    }

    /// `rotateRight(root, p)`.
    fn rotate_right(&mut self, mut root: usize, node: usize) -> usize {
        let Some(left) = self.nodes[node].left else {
            return root;
        };
        let left_right = self.nodes[left].right;
        self.nodes[node].left = left_right;
        if let Some(left_right) = left_right {
            self.nodes[left_right].parent = Some(node);
        }
        let parent = self.nodes[node].parent;
        self.nodes[left].parent = parent;
        match parent {
            None => {
                root = left;
                self.nodes[left].red = false;
            }
            Some(parent) if self.nodes[parent].right == Some(node) => {
                self.nodes[parent].right = Some(left);
            }
            Some(parent) => self.nodes[parent].left = Some(left),
        }
        self.nodes[left].right = Some(node);
        self.nodes[node].parent = Some(left);
        root
    }

    /// `balanceInsertion(root, x)`.
    fn balance_insertion(&mut self, mut root: usize, mut node: usize) -> usize {
        self.nodes[node].red = true;
        loop {
            let Some(mut parent) = self.nodes[node].parent else {
                self.nodes[node].red = false;
                return node;
            };
            if !self.nodes[parent].red {
                return root;
            }
            let Some(mut grandparent) = self.nodes[parent].parent else {
                return root;
            };
            let parent_is_left = self.nodes[grandparent].left == Some(parent);
            let uncle = if parent_is_left {
                self.nodes[grandparent].right
            } else {
                self.nodes[grandparent].left
            };
            if let Some(uncle) = uncle.filter(|&uncle| self.nodes[uncle].red) {
                self.nodes[uncle].red = false;
                self.nodes[parent].red = false;
                self.nodes[grandparent].red = true;
                node = grandparent;
                continue;
            }
            let inner = if parent_is_left {
                self.nodes[parent].right == Some(node)
            } else {
                self.nodes[parent].left == Some(node)
            };
            if inner {
                node = parent;
                root = if parent_is_left {
                    self.rotate_left(root, node)
                } else {
                    self.rotate_right(root, node)
                };
                let Some(new_parent) = self.nodes[node].parent else {
                    continue;
                };
                parent = new_parent;
                let Some(new_grandparent) = self.nodes[parent].parent else {
                    self.nodes[parent].red = false;
                    continue;
                };
                grandparent = new_grandparent;
            }
            self.nodes[parent].red = false;
            self.nodes[grandparent].red = true;
            root = if parent_is_left {
                self.rotate_right(root, grandparent)
            } else {
                self.rotate_left(root, grandparent)
            };
        }
    }

    /// `balanceDeletion(root, x)`.
    fn balance_deletion(&mut self, mut root: usize, mut node: Option<usize>) -> usize {
        loop {
            let Some(current) = node.filter(|&current| current != root) else {
                return root;
            };
            let Some(parent) = self.nodes[current].parent else {
                self.nodes[current].red = false;
                return current;
            };
            if self.nodes[current].red {
                self.nodes[current].red = false;
                return root;
            }
            let is_left = self.nodes[parent].left == Some(current);
            (root, node) = self.deletion_step(root, current, parent, is_left);
        }
    }

    /// One pass of `balanceDeletion`'s loop for `x` (`current`) on the
    /// left (or, mirrored, the right) of its parent: the root and the next
    /// `x`.
    fn deletion_step(
        &mut self,
        mut root: usize,
        current: usize,
        mut parent: usize,
        is_left: bool,
    ) -> (usize, Option<usize>) {
        let sibling_of = |map: &Self, parent: usize| {
            if is_left {
                map.nodes[parent].right
            } else {
                map.nodes[parent].left
            }
        };
        let mut sibling = sibling_of(self, parent);
        if let Some(red_sibling) = sibling.filter(|&sibling| self.nodes[sibling].red) {
            self.nodes[red_sibling].red = false;
            self.nodes[parent].red = true;
            root = self.rotate_toward(root, parent, is_left);
            match self.nodes[current].parent {
                Some(new_parent) => {
                    parent = new_parent;
                    sibling = sibling_of(self, parent);
                }
                None => return (root, None),
            }
        }
        let Some(mut sibling) = sibling else {
            return (root, Some(parent));
        };
        let (near, far) = if is_left {
            (self.nodes[sibling].left, self.nodes[sibling].right)
        } else {
            (self.nodes[sibling].right, self.nodes[sibling].left)
        };
        if !self.is_red(far) && !self.is_red(near) {
            self.nodes[sibling].red = true;
            return (root, Some(parent));
        }
        let mut parent = Some(parent);
        let mut sibling_option = Some(sibling);
        if !self.is_red(far) {
            if let Some(near) = near {
                self.nodes[near].red = false;
            }
            self.nodes[sibling].red = true;
            root = self.rotate_toward(root, sibling, !is_left);
            parent = self.nodes[current].parent;
            sibling_option = parent.and_then(|parent| sibling_of(self, parent));
        }
        if let Some(found) = sibling_option {
            sibling = found;
            self.nodes[sibling].red = parent.is_some_and(|parent| self.nodes[parent].red);
            let far = if is_left {
                self.nodes[sibling].right
            } else {
                self.nodes[sibling].left
            };
            if let Some(far) = far {
                self.nodes[far].red = false;
            }
        }
        if let Some(parent) = parent {
            self.nodes[parent].red = false;
            root = self.rotate_toward(root, parent, is_left);
        }
        (root, Some(root))
    }

    /// `rotateLeft` when `left`, else `rotateRight`.
    fn rotate_toward(&mut self, root: usize, node: usize, left: bool) -> usize {
        if left {
            self.rotate_left(root, node)
        } else {
            self.rotate_right(root, node)
        }
    }
}

/// `HashMap.tableSizeFor(cap)`: the power of two at least `capacity`.
fn table_size_for(capacity: usize) -> usize {
    capacity.max(1).next_power_of_two().min(1 << 30)
}

#[cfg(test)]
mod tests;
