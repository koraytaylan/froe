//! The tree bins of `java.util.HashMap` (`HashMap.TreeNode`, JDK 21): a
//! bucket that grew to nine entries in a table of at least 64 buckets
//! becomes a red-black tree ordered by spread hash (a signed comparison)
//! and then by the key's `compareTo` ([`JavaKey::compare`]).
//!
//! Iteration never walks the tree: it follows the entries' `next` links.
//! What the tree changes is where those links put an entry —
//! `moveRootToFront` makes the balanced root the bucket's first entry, and
//! `putTreeVal` links a new entry directly after its tree parent — so the
//! port below keeps every link Java keeps, in the same order Java sets
//! them. The red-black methods are Java's adaptations of CLR, transcribed
//! branch for branch; `tieBreakOrder` never runs, because two distinct
//! strings (or longs) never compare equal.

use std::cmp::Ordering;

use super::{JavaHashMap, JavaKey, TreeLinks, UNTREEIFY_THRESHOLD};

/// Which child of its parent a tree entry hangs from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

impl<V, K: JavaKey> JavaHashMap<V, K> {
    fn links(&self, index: usize) -> &TreeLinks {
        self.entry(index)
            .tree
            .as_ref()
            .unwrap_or_else(|| unreachable!("a tree bin's entries carry tree links"))
    }

    fn links_mut(&mut self, index: usize) -> &mut TreeLinks {
        self.entry_mut(index)
            .tree
            .as_mut()
            .unwrap_or_else(|| unreachable!("a tree bin's entries carry tree links"))
    }

    fn parent(&self, index: usize) -> Option<usize> {
        self.links(index).parent
    }

    fn left(&self, index: usize) -> Option<usize> {
        self.links(index).left
    }

    fn right(&self, index: usize) -> Option<usize> {
        self.links(index).right
    }

    fn is_red(&self, index: Option<usize>) -> bool {
        index.is_some_and(|index| self.links(index).red)
    }

    fn set_red(&mut self, index: usize, red: bool) {
        self.links_mut(index).red = red;
    }

    fn set_parent(&mut self, index: usize, parent: Option<usize>) {
        self.links_mut(index).parent = parent;
    }

    fn set_child(&mut self, parent: usize, side: Side, child: Option<usize>) {
        match side {
            Side::Left => self.links_mut(parent).left = child,
            Side::Right => self.links_mut(parent).right = child,
        }
    }

    /// `TreeNode.root()`.
    fn root_of(&self, mut index: usize) -> usize {
        while let Some(parent) = self.parent(index) {
            index = parent;
        }
        index
    }

    /// The direction `treeify` and `putTreeVal` descend for `key` with
    /// `hash` at `node`: by signed hash, then by the key's `compareTo`.
    fn direction(&self, hash: i32, key: &K::Lookup, node: usize) -> Side {
        let entry = self.entry(node);
        let order = match entry.hash.cmp(&hash) {
            Ordering::Greater => Ordering::Less,
            Ordering::Less => Ordering::Greater,
            Ordering::Equal => K::compare(key, entry.key.borrow()),
        };
        if order == Ordering::Greater {
            Side::Right
        } else {
            Side::Left
        }
    }

    /// `TreeNode.moveRootToFront`: make `root` its bucket's first entry.
    fn move_root_to_front(&mut self, root: usize) {
        let bucket = self.bucket_of(self.entry(root).hash);
        let first = self.table[bucket];
        if first == Some(root) {
            return;
        }
        self.table[bucket] = Some(root);
        let root_previous = self.links(root).previous;
        let root_next = self.entry(root).next;
        if let Some(next) = root_next {
            self.links_mut(next).previous = root_previous;
        }
        if let Some(previous) = root_previous {
            self.entry_mut(previous).next = root_next;
        }
        if let Some(first) = first {
            self.links_mut(first).previous = Some(root);
        }
        self.entry_mut(root).next = first;
        self.links_mut(root).previous = None;
    }

    /// `TreeNode.treeify`: build the tree from the list starting at
    /// `head`, in list order, then move its root to the front.
    pub(super) fn treeify(&mut self, head: usize) {
        let mut root: Option<usize> = None;
        let mut current = Some(head);
        while let Some(index) = current {
            current = self.entry(index).next;
            let links = self.links_mut(index);
            links.left = None;
            links.right = None;
            let Some(tree_root) = root else {
                links.parent = None;
                links.red = false;
                root = Some(index);
                continue;
            };
            let hash = self.entry(index).hash;
            let mut node = tree_root;
            loop {
                let side = self.direction(hash, self.entry(index).key.borrow(), node);
                let child = match side {
                    Side::Left => self.left(node),
                    Side::Right => self.right(node),
                };
                if let Some(child) = child {
                    node = child;
                    continue;
                }
                self.set_parent(index, Some(node));
                self.set_child(node, side, Some(index));
                root = Some(self.balance_insertion(tree_root, index));
                break;
            }
        }
        if let Some(root) = root {
            self.move_root_to_front(root);
        }
    }

    /// `TreeNode.untreeify`: the list from `head` becomes plain entries,
    /// in the same order.
    fn untreeify(&mut self, head: usize) -> usize {
        let mut current = Some(head);
        while let Some(index) = current {
            self.entry_mut(index).tree = None;
            current = self.entry(index).next;
        }
        head
    }

    /// `TreeNode.putTreeVal` for a key the bin does not hold: descend to a
    /// free slot, link the new entry after its tree parent, rebalance, and
    /// move the root to the front.
    pub(super) fn put_tree_value(&mut self, first: usize, key: K, hash: i32, value: V) {
        let root = if self.parent(first).is_some() {
            self.root_of(first)
        } else {
            first
        };
        let mut node = root;
        loop {
            let side = self.direction(hash, key.borrow(), node);
            let child = match side {
                Side::Left => self.left(node),
                Side::Right => self.right(node),
            };
            if let Some(child) = child {
                node = child;
                continue;
            }
            let parent_next = self.entry(node).next;
            let inserted = self.allocate(key, hash, value, parent_next);
            self.entry_mut(inserted).tree = Some(TreeLinks {
                parent: Some(node),
                previous: Some(node),
                ..TreeLinks::default()
            });
            self.set_child(node, side, Some(inserted));
            self.entry_mut(node).next = Some(inserted);
            if let Some(next) = parent_next {
                self.links_mut(next).previous = Some(inserted);
            }
            let balanced = self.balance_insertion(root, inserted);
            self.move_root_to_front(balanced);
            return;
        }
    }

    /// `TreeNode.split`: the resize of a tree bin. Each half keeps its
    /// relative order; a half of at most `UNTREEIFY_THRESHOLD` entries
    /// becomes a list, a larger one is re-treeified unless it is the whole
    /// bin (then the existing tree is kept).
    pub(super) fn split(&mut self, head: usize, bucket: usize, bit: usize) {
        let (mut low_head, mut low_tail, mut low_count) = (None, None::<usize>, 0);
        let (mut high_head, mut high_tail, mut high_count) = (None, None::<usize>, 0);
        let mut current = Some(head);
        while let Some(index) = current {
            current = self.entry(index).next;
            self.entry_mut(index).next = None;
            let (list_head, list_tail, count) =
                if (self.entry(index).hash as u32 as usize) & bit == 0 {
                    (&mut low_head, &mut low_tail, &mut low_count)
                } else {
                    (&mut high_head, &mut high_tail, &mut high_count)
                };
            let tail = *list_tail;
            self.links_mut(index).previous = tail;
            match tail {
                None => *list_head = Some(index),
                Some(last) => self.entry_mut(last).next = Some(index),
            }
            *list_tail = Some(index);
            *count += 1;
        }
        if let Some(low) = low_head {
            if low_count <= UNTREEIFY_THRESHOLD {
                self.table[bucket] = Some(self.untreeify(low));
            } else {
                self.table[bucket] = Some(low);
                if high_head.is_some() {
                    self.treeify(low);
                }
            }
        }
        if let Some(high) = high_head {
            if high_count <= UNTREEIFY_THRESHOLD {
                self.table[bucket + bit] = Some(self.untreeify(high));
            } else {
                self.table[bucket + bit] = Some(high);
                if low_head.is_some() {
                    self.treeify(high);
                }
            }
        }
    }

    /// `TreeNode.removeTreeNode` with `movable`: unlink `removed` from the
    /// list, turn a bin too small for a tree back into a list, or delete it
    /// from the tree and move the new root to the front.
    pub(super) fn remove_tree_node(&mut self, removed: usize) {
        let bucket = self.bucket_of(self.entry(removed).hash);
        let first = self.table[bucket].unwrap_or_else(|| unreachable!("the entry is in a bin"));
        // Java takes `root = first` before unlinking, so the root may be
        // the entry being removed.
        let original_first = first;
        let successor = self.entry(removed).next;
        let predecessor = self.links(removed).previous;
        let first = match predecessor {
            None => {
                self.table[bucket] = successor;
                successor
            }
            Some(predecessor) => {
                self.entry_mut(predecessor).next = successor;
                Some(first)
            }
        };
        if let Some(successor) = successor {
            self.links_mut(successor).previous = predecessor;
        }
        let Some(first) = first else {
            return;
        };
        let mut root = if self.parent(original_first).is_some() {
            self.root_of(original_first)
        } else {
            original_first
        };
        let too_small = self.right(root).is_none()
            || self
                .left(root)
                .is_none_or(|root_left| self.left(root_left).is_none());
        if too_small {
            self.table[bucket] = Some(self.untreeify(first));
            return;
        }
        let replacement = self.unlink_from_tree(removed, &mut root);
        let balanced = if self.links(removed).red {
            root
        } else {
            self.balance_deletion(root, Some(replacement))
        };
        if replacement == removed {
            let parent = self.parent(removed);
            self.set_parent(removed, None);
            if let Some(parent) = parent {
                if self.left(parent) == Some(removed) {
                    self.set_child(parent, Side::Left, None);
                } else if self.right(parent) == Some(removed) {
                    self.set_child(parent, Side::Right, None);
                }
            }
        }
        self.move_root_to_front(balanced);
    }

    /// The structural half of `removeTreeNode`: swap a node with two
    /// children with its successor, then splice in its replacement.
    /// Returns the replacement (`removed` itself when it is a leaf, which
    /// the caller detaches after rebalancing).
    fn unlink_from_tree(&mut self, removed: usize, root: &mut usize) -> usize {
        let removed_left = self.left(removed);
        let removed_right = self.right(removed);
        let replacement = match (removed_left, removed_right) {
            (Some(left), Some(right)) => {
                let successor_right = self.swap_with_successor(removed, left, right, root);
                successor_right.unwrap_or(removed)
            }
            (Some(left), None) => left,
            (None, Some(right)) => right,
            (None, None) => removed,
        };
        if replacement != removed {
            let parent = self.parent(removed);
            self.set_parent(replacement, parent);
            match parent {
                None => {
                    *root = replacement;
                    self.set_red(replacement, false);
                }
                Some(parent) if self.left(parent) == Some(removed) => {
                    self.set_child(parent, Side::Left, Some(replacement));
                }
                Some(parent) => self.set_child(parent, Side::Right, Some(replacement)),
            }
            let links = self.links_mut(removed);
            links.left = None;
            links.right = None;
            links.parent = None;
        }
        replacement
    }

    /// The two-children branch of `removeTreeNode`: exchange `removed`
    /// with its in-order successor (colours too), leaving `removed` where
    /// the successor was. Returns the successor's former right child.
    fn swap_with_successor(
        &mut self,
        removed: usize,
        removed_left: usize,
        removed_right: usize,
        root: &mut usize,
    ) -> Option<usize> {
        let mut successor = removed_right;
        while let Some(left) = self.left(successor) {
            successor = left;
        }
        let successor_red = self.links(successor).red;
        let removed_red = self.links(removed).red;
        self.set_red(successor, removed_red);
        self.set_red(removed, successor_red);
        let successor_right = self.right(successor);
        let removed_parent = self.parent(removed);
        if successor == removed_right {
            self.set_parent(removed, Some(successor));
            self.set_child(successor, Side::Right, Some(removed));
        } else {
            let successor_parent = self.parent(successor);
            self.set_parent(removed, successor_parent);
            if let Some(successor_parent) = successor_parent {
                let side = if self.left(successor_parent) == Some(successor) {
                    Side::Left
                } else {
                    Side::Right
                };
                self.set_child(successor_parent, side, Some(removed));
            }
            self.set_child(successor, Side::Right, Some(removed_right));
            self.set_parent(removed_right, Some(successor));
        }
        self.set_child(removed, Side::Left, None);
        self.set_child(removed, Side::Right, successor_right);
        if let Some(successor_right) = successor_right {
            self.set_parent(successor_right, Some(removed));
        }
        self.set_child(successor, Side::Left, Some(removed_left));
        self.set_parent(removed_left, Some(successor));
        self.set_parent(successor, removed_parent);
        match removed_parent {
            None => *root = successor,
            Some(parent) if self.left(parent) == Some(removed) => {
                self.set_child(parent, Side::Left, Some(successor));
            }
            Some(parent) => self.set_child(parent, Side::Right, Some(successor)),
        }
        successor_right
    }

    /// `TreeNode.rotateLeft`.
    fn rotate_left(&mut self, mut root: usize, pivot: usize) -> usize {
        let Some(right) = self.right(pivot) else {
            return root;
        };
        let right_left = self.left(right);
        self.set_child(pivot, Side::Right, right_left);
        if let Some(right_left) = right_left {
            self.set_parent(right_left, Some(pivot));
        }
        let parent = self.parent(pivot);
        self.set_parent(right, parent);
        match parent {
            None => {
                root = right;
                self.set_red(right, false);
            }
            Some(parent) if self.left(parent) == Some(pivot) => {
                self.set_child(parent, Side::Left, Some(right));
            }
            Some(parent) => self.set_child(parent, Side::Right, Some(right)),
        }
        self.set_child(right, Side::Left, Some(pivot));
        self.set_parent(pivot, Some(right));
        root
    }

    /// `TreeNode.rotateRight`.
    fn rotate_right(&mut self, mut root: usize, pivot: usize) -> usize {
        let Some(left) = self.left(pivot) else {
            return root;
        };
        let left_right = self.right(left);
        self.set_child(pivot, Side::Left, left_right);
        if let Some(left_right) = left_right {
            self.set_parent(left_right, Some(pivot));
        }
        let parent = self.parent(pivot);
        self.set_parent(left, parent);
        match parent {
            None => {
                root = left;
                self.set_red(left, false);
            }
            Some(parent) if self.right(parent) == Some(pivot) => {
                self.set_child(parent, Side::Right, Some(left));
            }
            Some(parent) => self.set_child(parent, Side::Left, Some(left)),
        }
        self.set_child(left, Side::Right, Some(pivot));
        self.set_parent(pivot, Some(left));
        root
    }

    /// `TreeNode.balanceInsertion`.
    fn balance_insertion(&mut self, mut root: usize, inserted: usize) -> usize {
        let mut node = inserted;
        self.set_red(node, true);
        loop {
            let Some(mut parent) = self.parent(node) else {
                self.set_red(node, false);
                return node;
            };
            if !self.links(parent).red {
                return root;
            }
            let Some(mut grandparent) = self.parent(parent) else {
                return root;
            };
            let grandparent_left = self.left(grandparent);
            if grandparent_left == Some(parent) {
                let uncle = self.right(grandparent);
                if let Some(uncle) = uncle.filter(|&uncle| self.links(uncle).red) {
                    self.set_red(uncle, false);
                    self.set_red(parent, false);
                    self.set_red(grandparent, true);
                    node = grandparent;
                    continue;
                }
                if self.right(parent) == Some(node) {
                    node = parent;
                    root = self.rotate_left(root, node);
                    let Some(new_parent) = self.parent(node) else {
                        continue;
                    };
                    parent = new_parent;
                    let Some(new_grandparent) = self.parent(parent) else {
                        self.set_red(parent, false);
                        continue;
                    };
                    grandparent = new_grandparent;
                }
                self.set_red(parent, false);
                self.set_red(grandparent, true);
                root = self.rotate_right(root, grandparent);
            } else {
                if let Some(uncle) = grandparent_left.filter(|&uncle| self.links(uncle).red) {
                    self.set_red(uncle, false);
                    self.set_red(parent, false);
                    self.set_red(grandparent, true);
                    node = grandparent;
                    continue;
                }
                if self.left(parent) == Some(node) {
                    node = parent;
                    root = self.rotate_right(root, node);
                    let Some(new_parent) = self.parent(node) else {
                        continue;
                    };
                    parent = new_parent;
                    let Some(new_grandparent) = self.parent(parent) else {
                        self.set_red(parent, false);
                        continue;
                    };
                    grandparent = new_grandparent;
                }
                self.set_red(parent, false);
                self.set_red(grandparent, true);
                root = self.rotate_left(root, grandparent);
            }
        }
    }

    /// `TreeNode.balanceDeletion`.
    fn balance_deletion(&mut self, mut root: usize, start: Option<usize>) -> usize {
        let mut current = start;
        loop {
            let Some(node) = current.filter(|&node| node != root) else {
                return root;
            };
            let Some(parent) = self.parent(node) else {
                self.set_red(node, false);
                return node;
            };
            if self.links(node).red {
                self.set_red(node, false);
                return root;
            }
            current = if self.left(parent) == Some(node) {
                self.rebalance_after_deletion(&mut root, node, parent, Side::Left)
            } else {
                self.rebalance_after_deletion(&mut root, node, parent, Side::Right)
            };
        }
    }

    /// One iteration of `balanceDeletion` for `node`, the `side` child of
    /// `parent`; the two symmetric branches of Java's loop, with `side`
    /// naming the mirror. Returns the next `x`.
    fn rebalance_after_deletion(
        &mut self,
        root: &mut usize,
        node: usize,
        mut parent: usize,
        side: Side,
    ) -> Option<usize> {
        let (toward, away) = match side {
            Side::Left => (Side::Left, Side::Right),
            Side::Right => (Side::Right, Side::Left),
        };
        let child_of = |map: &Self, index: usize, which: Side| match which {
            Side::Left => map.left(index),
            Side::Right => map.right(index),
        };
        let mut sibling = child_of(self, parent, away);
        if let Some(red_sibling) = sibling.filter(|&sibling| self.links(sibling).red) {
            self.set_red(red_sibling, false);
            self.set_red(parent, true);
            *root = self.rotate(*root, parent, toward);
            match self.parent(node) {
                Some(new_parent) => {
                    parent = new_parent;
                    sibling = child_of(self, parent, away);
                }
                // Java: `xp` and its child become null, and `x = xp` ends
                // the loop.
                None => return None,
            }
        }
        let Some(sibling) = sibling else {
            return Some(parent);
        };
        let near = child_of(self, sibling, toward);
        let far = child_of(self, sibling, away);
        if !self.is_red(far) && !self.is_red(near) {
            self.set_red(sibling, true);
            return Some(parent);
        }
        let mut sibling = Some(sibling);
        let mut parent = Some(parent);
        if !self.is_red(far) {
            if let Some(near) = near {
                self.set_red(near, false);
            }
            let old_sibling = sibling.unwrap_or_else(|| unreachable!("checked above"));
            self.set_red(old_sibling, true);
            *root = self.rotate(*root, old_sibling, away);
            parent = self.parent(node);
            sibling = parent.and_then(|parent| child_of(self, parent, away));
        }
        if let Some(sibling) = sibling {
            let parent_red = parent.is_some_and(|parent| self.links(parent).red);
            self.set_red(sibling, parent_red);
            if let Some(far) = child_of(self, sibling, away) {
                self.set_red(far, false);
            }
        }
        if let Some(parent) = parent {
            self.set_red(parent, false);
            *root = self.rotate(*root, parent, toward);
        }
        Some(*root)
    }

    /// `rotateLeft` when `toward` is left, `rotateRight` when it is right.
    fn rotate(&mut self, root: usize, pivot: usize, toward: Side) -> usize {
        match toward {
            Side::Left => self.rotate_left(root, pivot),
            Side::Right => self.rotate_right(root, pivot),
        }
    }

    /// `TreeNode.checkInvariants` over the tree bin of `key`: every link
    /// pair consistent, children ordered by hash, no red node with two red
    /// children. `None` when `key` is absent or not in a tree bin.
    #[cfg(test)]
    pub(super) fn tree_invariants_hold(&self, key: &K::Lookup) -> Option<bool> {
        let index = self.find(key)?;
        self.entry(index).tree?;
        Some(self.check_invariants(self.root_of(index)))
    }

    #[cfg(test)]
    fn check_invariants(&self, node: usize) -> bool {
        let links = *self.links(node);
        let next = self.entry(node).next;
        let hash = self.entry(node).hash;
        if links
            .previous
            .is_some_and(|previous| self.entry(previous).next != Some(node))
        {
            return false;
        }
        if next.is_some_and(|next| self.links(next).previous != Some(node)) {
            return false;
        }
        if links.parent.is_some_and(|parent| {
            self.left(parent) != Some(node) && self.right(parent) != Some(node)
        }) {
            return false;
        }
        if links
            .left
            .is_some_and(|left| self.parent(left) != Some(node) || self.entry(left).hash > hash)
        {
            return false;
        }
        if links
            .right
            .is_some_and(|right| self.parent(right) != Some(node) || self.entry(right).hash < hash)
        {
            return false;
        }
        if links.red && self.is_red(links.left) && self.is_red(links.right) {
            return false;
        }
        links.left.is_none_or(|left| self.check_invariants(left))
            && links.right.is_none_or(|right| self.check_invariants(right))
    }

    /// Whether `key` sits in a tree bin.
    #[cfg(test)]
    pub(super) fn is_in_tree_bin(&self, key: &K::Lookup) -> bool {
        self.find(key)
            .is_some_and(|index| self.entry(index).tree.is_some())
    }

    /// The root of the tree bin holding `key`.
    #[cfg(test)]
    pub(super) fn tree_root_key(&self, key: &K::Lookup) -> Option<&K::Lookup> {
        let index = self.find(key)?;
        self.entry(index).tree?;
        Some(self.entry(self.root_of(index)).key.borrow())
    }
}
