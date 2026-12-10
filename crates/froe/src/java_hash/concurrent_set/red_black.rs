//! `ConcurrentHashMap.TreeBin`'s red-black methods (JDK 21), over the
//! set's entry arena: `rotateLeft`, `rotateRight`, `balanceInsertion` and
//! `balanceDeletion` are `HashMap.TreeNode`'s, transcribed branch for
//! branch as `super::super::tree_bin` transcribes them; `removeTreeNode`
//! differs from `HashMap`'s in leaving a promoted root's colour alone.

use super::ConcurrentHashSet;

/// Which child of its parent a tree entry hangs from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

impl ConcurrentHashSet {
    fn parent(&self, index: usize) -> Option<usize> {
        self.entries[index].parent
    }

    fn left(&self, index: usize) -> Option<usize> {
        self.entries[index].left
    }

    fn right(&self, index: usize) -> Option<usize> {
        self.entries[index].right
    }

    fn child(&self, index: usize, side: Side) -> Option<usize> {
        match side {
            Side::Left => self.left(index),
            Side::Right => self.right(index),
        }
    }

    fn red(&self, index: usize) -> bool {
        self.entries[index].red
    }

    fn is_red(&self, index: Option<usize>) -> bool {
        index.is_some_and(|index| self.red(index))
    }

    fn set_red(&mut self, index: usize, red: bool) {
        self.entries[index].red = red;
    }

    fn set_parent(&mut self, index: usize, parent: Option<usize>) {
        self.entries[index].parent = parent;
    }

    fn set_child(&mut self, parent: usize, side: Side, child: Option<usize>) {
        match side {
            Side::Left => self.entries[parent].left = child,
            Side::Right => self.entries[parent].right = child,
        }
    }

    /// Hangs `child` where `old` hung from `parent` (`None`: `child` is
    /// the new root).
    fn replace_child(&mut self, parent: Option<usize>, old: usize, child: usize, root: &mut usize) {
        match parent {
            None => *root = child,
            Some(parent) if self.left(parent) == Some(old) => {
                self.set_child(parent, Side::Left, Some(child));
            }
            Some(parent) => self.set_child(parent, Side::Right, Some(child)),
        }
    }

    /// `TreeBin.removeTreeNode(p)` after `p` left the bin's `first` list:
    /// whether the tree is now too small and the bin becomes a list;
    /// otherwise `p` is deleted from the tree and the bin's root updated.
    pub(super) fn remove_tree_node(&mut self, index: usize, root: usize, removed: usize) -> bool {
        if self.table[index].nodes.is_empty() {
            return true;
        }
        let too_small = self.right(root).is_none()
            || self
                .left(root)
                .is_none_or(|root_left| self.left(root_left).is_none());
        if too_small {
            return true;
        }
        let mut root = root;
        let replacement = self.unlink_from_tree(removed, &mut root);
        let balanced = if self.red(removed) {
            root
        } else {
            self.balance_deletion(root, Some(replacement))
        };
        if replacement == removed
            && let Some(parent) = self.parent(removed)
        {
            if self.left(parent) == Some(removed) {
                self.set_child(parent, Side::Left, None);
            } else if self.right(parent) == Some(removed) {
                self.set_child(parent, Side::Right, None);
            }
            self.set_parent(removed, None);
        }
        self.table[index].root = Some(balanced);
        false
    }

    /// The structural half of `removeTreeNode`: swap a node with two
    /// children with its successor, then splice in its replacement.
    /// Returns the replacement (`removed` itself when it is a leaf).
    fn unlink_from_tree(&mut self, removed: usize, root: &mut usize) -> usize {
        let replacement = match (self.left(removed), self.right(removed)) {
            (Some(left), Some(right)) => self
                .swap_with_successor(removed, left, right, root)
                .unwrap_or(removed),
            (Some(left), None) => left,
            (None, Some(right)) => right,
            (None, None) => removed,
        };
        if replacement != removed {
            let parent = self.parent(removed);
            self.set_parent(replacement, parent);
            self.replace_child(parent, removed, replacement, root);
            let entry = &mut self.entries[removed];
            entry.left = None;
            entry.right = None;
            entry.parent = None;
        }
        replacement
    }

    /// The two-children branch of `removeTreeNode`: exchange `removed`
    /// with its in-order successor (colours too). Returns the successor's
    /// former right child.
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
        let successor_red = self.red(successor);
        self.set_red(successor, self.red(removed));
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
        self.replace_child(removed_parent, removed, successor, root);
        successor_right
    }

    /// `rotateLeft` when `toward` is left, `rotateRight` when it is right.
    fn rotate(&mut self, mut root: usize, pivot: usize, toward: Side) -> usize {
        let away = match toward {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        };
        let Some(lifted) = self.child(pivot, away) else {
            return root;
        };
        let inner = self.child(lifted, toward);
        self.set_child(pivot, away, inner);
        if let Some(inner) = inner {
            self.set_parent(inner, Some(pivot));
        }
        let parent = self.parent(pivot);
        self.set_parent(lifted, parent);
        match parent {
            None => {
                root = lifted;
                self.set_red(lifted, false);
            }
            Some(parent) if self.child(parent, toward) == Some(pivot) => {
                self.set_child(parent, toward, Some(lifted));
            }
            Some(parent) => self.set_child(parent, away, Some(lifted)),
        }
        self.set_child(lifted, toward, Some(pivot));
        self.set_parent(pivot, Some(lifted));
        root
    }

    /// `balanceInsertion`.
    pub(super) fn balance_insertion(&mut self, mut root: usize, inserted: usize) -> usize {
        let mut node = inserted;
        self.set_red(node, true);
        loop {
            let Some(parent) = self.parent(node) else {
                self.set_red(node, false);
                return node;
            };
            if !self.red(parent) {
                return root;
            }
            let Some(grandparent) = self.parent(parent) else {
                return root;
            };
            // The side of the grandparent the parent hangs on.
            let side = if self.left(grandparent) == Some(parent) {
                Side::Left
            } else {
                Side::Right
            };
            node = self.insertion_step(&mut root, node, parent, grandparent, side);
        }
    }

    /// One iteration of `balanceInsertion`'s loop for `node` under
    /// `parent`, the `side` child of `grandparent`: the next `x`.
    fn insertion_step(
        &mut self,
        root: &mut usize,
        mut node: usize,
        mut parent: usize,
        mut grandparent: usize,
        side: Side,
    ) -> usize {
        let away = match side {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        };
        if let Some(uncle) = self
            .child(grandparent, away)
            .filter(|&uncle| self.red(uncle))
        {
            self.set_red(uncle, false);
            self.set_red(parent, false);
            self.set_red(grandparent, true);
            return grandparent;
        }
        if self.child(parent, away) == Some(node) {
            node = parent;
            *root = self.rotate(*root, node, side);
            let Some(new_parent) = self.parent(node) else {
                return node;
            };
            parent = new_parent;
            let Some(new_grandparent) = self.parent(parent) else {
                self.set_red(parent, false);
                return node;
            };
            grandparent = new_grandparent;
        }
        self.set_red(parent, false);
        self.set_red(grandparent, true);
        *root = self.rotate(*root, grandparent, away);
        node
    }

    /// `balanceDeletion`.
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
            if self.red(node) {
                self.set_red(node, false);
                return root;
            }
            let side = if self.left(parent) == Some(node) {
                Side::Left
            } else {
                Side::Right
            };
            current = self.deletion_step(&mut root, node, parent, side);
        }
    }

    /// One iteration of `balanceDeletion` for `node`, the `side` child of
    /// `parent`. Returns the next `x`.
    fn deletion_step(
        &mut self,
        root: &mut usize,
        node: usize,
        mut parent: usize,
        toward: Side,
    ) -> Option<usize> {
        let away = match toward {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        };
        let mut sibling = self.child(parent, away);
        if let Some(red_sibling) = sibling.filter(|&sibling| self.red(sibling)) {
            self.set_red(red_sibling, false);
            self.set_red(parent, true);
            *root = self.rotate(*root, parent, toward);
            // Java: `xp` and its child become null, and `x = xp` ends the
            // loop.
            parent = self.parent(node)?;
            sibling = self.child(parent, away);
        }
        let Some(sibling) = sibling else {
            return Some(parent);
        };
        let near = self.child(sibling, toward);
        let far = self.child(sibling, away);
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
            sibling = parent.and_then(|parent| self.child(parent, away));
        }
        if let Some(sibling) = sibling {
            let parent_red = self.is_red(parent);
            self.set_red(sibling, parent_red);
            if let Some(far) = self.child(sibling, away) {
                self.set_red(far, false);
            }
        }
        if let Some(parent) = parent {
            self.set_red(parent, false);
            *root = self.rotate(*root, parent, toward);
        }
        Some(*root)
    }
}
