//! The textbook red-black search tree (Cormen, Leiserson, Rivest & Stein,
//! *Introduction to Algorithms*, chapter 13) over node numbers, deciding
//! where the keys of a crowded slot sit.
//!
//! The tree holds only links and colours. The keys live in the caller's
//! arena under the same node numbers, and every search is handed a
//! comparison against a node number, so one tree serves both the
//! `HashMap` slots and the `ConcurrentHashMap` slots.
//!
//! Spec: docs/clean-room/spec-java-hash-collections.md §4 (insertion with
//! RB-INSERT-FIXUP, deletion with the in-order successor taking the deleted
//! node's place and colour, then RB-DELETE-FIXUP).
//! Written clean-room; no JDK or prior-port source consulted.

use std::cmp::Ordering;

/// The absent node: a leaf, coloured black.
pub(super) const NIL: u32 = u32::MAX;

/// One node's links and colour.
#[derive(Clone, Copy, Debug)]
struct Links {
    left: u32,
    right: u32,
    parent: u32,
    red: bool,
}

const UNLINKED: Links = Links {
    left: NIL,
    right: NIL,
    parent: NIL,
    red: false,
};

/// Which child of its parent a node is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

impl Side {
    fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

/// A red-black tree whose nodes are numbered by the caller.
#[derive(Clone, Debug, Default)]
pub(super) struct RedBlackTree {
    links: Vec<Links>,
    root: u32,
}

impl RedBlackTree {
    /// An empty tree.
    pub(super) fn new() -> Self {
        Self {
            links: Vec::new(),
            root: NIL,
        }
    }

    /// The root's node number, [`NIL`] when empty.
    pub(super) fn root(&self) -> u32 {
        self.root
    }

    /// The node `compare` finds equal, descending from the root;
    /// `compare(node)` orders the sought key against `node`.
    pub(super) fn find(&self, mut compare: impl FnMut(u32) -> Ordering) -> Option<u32> {
        let mut node = self.root;
        while node != NIL {
            node = match compare(node) {
                Ordering::Less => self.links[node as usize].left,
                Ordering::Greater => self.links[node as usize].right,
                Ordering::Equal => return Some(node),
            };
        }
        None
    }

    /// Whether the tree is too small to stay a tree when one of its keys is
    /// removed: the root lacks a child, or its left child lacks a left
    /// child (spec §4.3).
    pub(super) fn is_small(&self) -> bool {
        if self.root == NIL {
            return true;
        }
        let root = self.links[self.root as usize];
        root.right == NIL || root.left == NIL || self.left(root.left) == NIL
    }

    /// Attaches `node` as a leaf, descending right past every node
    /// `compare(existing)` says the new key orders after and left
    /// otherwise, then restores the colouring. Returns the parent the node
    /// was attached under ([`NIL`] for the first node).
    pub(super) fn insert(&mut self, node: u32, mut compare: impl FnMut(u32) -> Ordering) -> u32 {
        let index = node as usize;
        if self.links.len() <= index {
            self.links.resize(index + 1, UNLINKED);
        }
        let mut parent = NIL;
        let mut side = Side::Left;
        let mut cursor = self.root;
        while cursor != NIL {
            parent = cursor;
            side = if compare(cursor) == Ordering::Greater {
                Side::Right
            } else {
                Side::Left
            };
            cursor = self.child(cursor, side);
        }
        self.links[index] = Links {
            left: NIL,
            right: NIL,
            parent,
            red: true,
        };
        if parent == NIL {
            self.root = node;
        } else {
            self.set_child(parent, side, node);
        }
        self.insert_fixup(node);
        parent
    }

    /// Removes `node`. A node with two children is replaced by its in-order
    /// successor, which takes its place and colour.
    pub(super) fn delete(&mut self, node: u32) {
        let links = self.links[node as usize];
        let removed_red;
        let replacement;
        let replacement_parent;
        if links.left == NIL {
            removed_red = links.red;
            replacement = links.right;
            replacement_parent = links.parent;
            self.transplant(node, links.right);
        } else if links.right == NIL {
            removed_red = links.red;
            replacement = links.left;
            replacement_parent = links.parent;
            self.transplant(node, links.left);
        } else {
            let successor = self.minimum(links.right);
            let successor_links = self.links[successor as usize];
            removed_red = successor_links.red;
            replacement = successor_links.right;
            if successor_links.parent == node {
                replacement_parent = successor;
            } else {
                replacement_parent = successor_links.parent;
                self.transplant(successor, successor_links.right);
                self.links[successor as usize].right = links.right;
                self.links[links.right as usize].parent = successor;
            }
            self.transplant(node, successor);
            self.links[successor as usize].left = links.left;
            self.links[links.left as usize].parent = successor;
            self.links[successor as usize].red = links.red;
        }
        self.links[node as usize] = UNLINKED;
        if !removed_red {
            self.delete_fixup(replacement, replacement_parent);
        }
    }

    fn insert_fixup(&mut self, mut node: u32) {
        loop {
            let parent = self.parent(node);
            if !self.is_red(parent) {
                break;
            }
            let grandparent = self.parent(parent);
            let side = self.side_of(parent, grandparent);
            let uncle = self.child(grandparent, side.opposite());
            if self.is_red(uncle) {
                self.set_red(parent, false);
                self.set_red(uncle, false);
                self.set_red(grandparent, true);
                node = grandparent;
                continue;
            }
            let mut parent = parent;
            if self.child(parent, side.opposite()) == node {
                node = parent;
                self.rotate(node, side);
                parent = self.parent(node);
            }
            self.set_red(parent, false);
            self.set_red(grandparent, true);
            self.rotate(grandparent, side.opposite());
        }
        let root = self.root;
        self.set_red(root, false);
    }

    fn delete_fixup(&mut self, mut node: u32, mut parent: u32) {
        while node != self.root && !self.is_red(node) {
            let side = if self.child(parent, Side::Left) == node {
                Side::Left
            } else {
                Side::Right
            };
            let far = side.opposite();
            let mut sibling = self.child(parent, far);
            if self.is_red(sibling) {
                self.set_red(sibling, false);
                self.set_red(parent, true);
                self.rotate(parent, side);
                sibling = self.child(parent, far);
            }
            if !self.is_red(self.child(sibling, side)) && !self.is_red(self.child(sibling, far)) {
                self.set_red(sibling, true);
                node = parent;
                parent = self.parent(node);
                continue;
            }
            if !self.is_red(self.child(sibling, far)) {
                let near = self.child(sibling, side);
                self.set_red(near, false);
                self.set_red(sibling, true);
                self.rotate(sibling, far);
                sibling = self.child(parent, far);
            }
            let parent_red = self.is_red(parent);
            self.set_red(sibling, parent_red);
            self.set_red(parent, false);
            let far_nephew = self.child(sibling, far);
            self.set_red(far_nephew, false);
            self.rotate(parent, side);
            node = self.root;
            parent = NIL;
        }
        self.set_red(node, false);
    }

    /// Rotates `node` down towards `side`: its child on the other side
    /// takes its place.
    fn rotate(&mut self, node: u32, side: Side) {
        let other = side.opposite();
        let pivot = self.child(node, other);
        let inner = self.child(pivot, side);
        self.set_child(node, other, inner);
        if inner != NIL {
            self.links[inner as usize].parent = node;
        }
        let parent = self.parent(node);
        self.links[pivot as usize].parent = parent;
        if parent == NIL {
            self.root = pivot;
        } else {
            let node_side = self.side_of(node, parent);
            self.set_child(parent, node_side, pivot);
        }
        self.set_child(pivot, side, node);
        self.links[node as usize].parent = pivot;
    }

    /// Puts `replacement` (possibly [`NIL`]) where `node` hangs.
    fn transplant(&mut self, node: u32, replacement: u32) {
        let parent = self.parent(node);
        if parent == NIL {
            self.root = replacement;
        } else {
            let side = self.side_of(node, parent);
            self.set_child(parent, side, replacement);
        }
        if replacement != NIL {
            self.links[replacement as usize].parent = parent;
        }
    }

    fn minimum(&self, mut node: u32) -> u32 {
        while self.left(node) != NIL {
            node = self.left(node);
        }
        node
    }

    fn side_of(&self, node: u32, parent: u32) -> Side {
        if self.left(parent) == node {
            Side::Left
        } else {
            Side::Right
        }
    }

    fn left(&self, node: u32) -> u32 {
        self.links[node as usize].left
    }

    fn parent(&self, node: u32) -> u32 {
        if node == NIL {
            NIL
        } else {
            self.links[node as usize].parent
        }
    }

    fn child(&self, node: u32, side: Side) -> u32 {
        if node == NIL {
            return NIL;
        }
        let links = &self.links[node as usize];
        match side {
            Side::Left => links.left,
            Side::Right => links.right,
        }
    }

    fn set_child(&mut self, node: u32, side: Side, child: u32) {
        let links = &mut self.links[node as usize];
        match side {
            Side::Left => links.left = child,
            Side::Right => links.right = child,
        }
    }

    fn is_red(&self, node: u32) -> bool {
        node != NIL && self.links[node as usize].red
    }

    fn set_red(&mut self, node: u32, red: bool) {
        if node != NIL {
            self.links[node as usize].red = red;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{NIL, RedBlackTree};

    /// Checks the red-black invariants and returns the black height.
    fn black_height(tree: &RedBlackTree, node: u32) -> usize {
        if node == NIL {
            return 1;
        }
        let links = tree.links[node as usize];
        if links.red {
            assert!(!tree.is_red(links.left) && !tree.is_red(links.right));
        }
        for child in [links.left, links.right] {
            if child != NIL {
                assert_eq!(tree.links[child as usize].parent, node);
            }
        }
        let left = black_height(tree, links.left);
        assert_eq!(left, black_height(tree, links.right));
        left + usize::from(!links.red)
    }

    fn in_order(tree: &RedBlackTree, node: u32, out: &mut Vec<u32>) {
        if node != NIL {
            in_order(tree, tree.links[node as usize].left, out);
            out.push(node);
            in_order(tree, tree.links[node as usize].right, out);
        }
    }

    #[test]
    fn ascending_inserts_put_the_fourth_of_nine_at_the_root() {
        let mut tree = RedBlackTree::new();
        for node in 0..9u32 {
            tree.insert(node, |existing| node.cmp(&existing));
        }
        assert_eq!(tree.root(), 3);
        black_height(&tree, tree.root());
    }

    #[test]
    fn deletions_keep_the_invariants_and_the_order() {
        let mut tree = RedBlackTree::new();
        let keys: Vec<u32> = (0..200).map(|value| (value * 7919) % 211).collect();
        for &key in &keys {
            tree.insert(key, |existing| key.cmp(&existing));
        }
        for &key in keys.iter().step_by(3) {
            assert_eq!(tree.find(|existing| key.cmp(&existing)), Some(key));
            tree.delete(key);
            assert!(!tree.is_red(tree.root()));
            black_height(&tree, tree.root());
        }
        let mut order = Vec::new();
        in_order(&tree, tree.root(), &mut order);
        let mut expected: Vec<u32> = keys
            .iter()
            .enumerate()
            .filter(|(position, _)| position % 3 != 0)
            .map(|(_, key)| *key)
            .collect();
        expected.sort_unstable();
        assert_eq!(order, expected);
    }
}
