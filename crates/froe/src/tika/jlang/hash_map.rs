//! The iteration order of a `java.util.HashMap<String, V>` built with the
//! default capacity and load factor by a run of `put`s, as JDK 21 keeps it
//! — tree bins (`HashMap.TreeNode`) included: a bin iterates in its `next`
//! order, which `treeify` and `putTreeVal` arrange around the red-black
//! tree's root.

use std::cmp::Ordering;

/// `HashMap.TREEIFY_THRESHOLD`.
const TREEIFY_THRESHOLD: usize = 8;
/// `HashMap.UNTREEIFY_THRESHOLD`.
const UNTREEIFY_THRESHOLD: usize = 6;
/// `HashMap.MIN_TREEIFY_CAPACITY`.
const MIN_TREEIFY_CAPACITY: usize = 64;

/// One node: the spread hash, the key, the caller's index for it, and its
/// links in the bin's tree while the bin is one.
#[derive(Debug)]
struct Node {
    hash: i32,
    key: Vec<u16>,
    index: usize,
    parent: Option<usize>,
    left: Option<usize>,
    right: Option<usize>,
    red: bool,
}

/// A bin: its nodes in `next` order, and whether they form a tree.
#[derive(Clone, Debug, Default)]
struct Bin {
    nodes: Vec<usize>,
    tree: bool,
}

/// The buckets of a `HashMap`, each holding the caller's entry indices in
/// chain order.
#[derive(Debug, Default)]
pub(crate) struct HashMapOrder {
    nodes: Vec<Node>,
    table: Vec<Bin>,
    size: usize,
}

impl HashMapOrder {
    /// `put(key, …)` of the entry the caller keeps at `index`; answers the
    /// index of the entry with an equal key it replaces, if any.
    pub(crate) fn put(&mut self, key: &[u16], index: usize) -> Option<usize> {
        let hash = spread(string_hash(key));
        if self.table.is_empty() {
            self.table = vec![Bin::default(); 16];
        }
        let bucket = bucket_of(hash, self.table.len());
        if let Some(&found) = self.table[bucket]
            .nodes
            .iter()
            .find(|&&node| self.nodes[node].hash == hash && self.nodes[node].key.as_slice() == key)
        {
            return Some(self.nodes[found].index);
        }
        let id = self.nodes.len();
        self.nodes.push(Node {
            hash,
            key: key.to_vec(),
            index,
            parent: None,
            left: None,
            right: None,
            red: false,
        });
        if self.table[bucket].tree {
            self.put_tree_value(bucket, id);
        } else {
            let chain_before = self.table[bucket].nodes.len();
            self.table[bucket].nodes.push(id);
            if chain_before >= TREEIFY_THRESHOLD {
                // `treeifyBin`.
                if self.table.len() < MIN_TREEIFY_CAPACITY {
                    self.resize();
                } else {
                    self.treeify(bucket);
                }
            }
        }
        self.size += 1;
        if self.size > self.table.len() * 3 / 4 {
            self.resize();
        }
        None
    }

    /// The caller's entry indices in iteration order.
    pub(crate) fn order(&self) -> Vec<usize> {
        self.table
            .iter()
            .flat_map(|bin| bin.nodes.iter())
            .map(|&node| self.nodes[node].index)
            .collect()
    }

    /// `resize`: doubles the table, splitting each bin in order
    /// (`TreeNode.split` for a tree).
    fn resize(&mut self) {
        let old = self.table.len();
        let capacity = old * 2;
        let mut table = vec![Bin::default(); capacity];
        let mut rebuild = Vec::new();
        for (index, bin) in std::mem::take(&mut self.table).into_iter().enumerate() {
            let (low, high): (Vec<usize>, Vec<usize>) = bin
                .nodes
                .iter()
                .partition(|&&node| bucket_of(self.nodes[node].hash, capacity) == index);
            let both = !low.is_empty() && !high.is_empty();
            for (target, nodes) in [(index, low), (index + old, high)] {
                if bin.tree && !nodes.is_empty() {
                    // `untreeify` keeps the order and drops the links;
                    // `treeify` builds a new tree when the other half took
                    // nodes, and otherwise the tree stays as it is.
                    if nodes.len() <= UNTREEIFY_THRESHOLD {
                        for &node in &nodes {
                            self.unlink(node);
                        }
                    } else {
                        table[target].tree = true;
                        if both {
                            rebuild.push(target);
                        }
                    }
                }
                table[target].nodes = nodes;
            }
        }
        self.table = table;
        for target in rebuild {
            self.treeify(target);
        }
    }

    /// Clears a node's tree links.
    fn unlink(&mut self, node: usize) {
        let node = &mut self.nodes[node];
        node.parent = None;
        node.left = None;
        node.right = None;
        node.red = false;
    }

    /// `TreeNode.treeify` over the bin's nodes in `next` order, then
    /// `moveRootToFront`.
    fn treeify(&mut self, bucket: usize) {
        self.table[bucket].tree = true;
        let order = self.table[bucket].nodes.clone();
        let mut root: Option<usize> = None;
        for &x in &order {
            self.unlink(x);
            let Some(mut p) = root else {
                root = Some(x);
                continue;
            };
            loop {
                let dir = self.direction(x, p);
                let next = if dir == Ordering::Greater {
                    self.nodes[p].right
                } else {
                    self.nodes[p].left
                };
                if let Some(child) = next {
                    p = child;
                    continue;
                }
                self.nodes[x].parent = Some(p);
                if dir == Ordering::Greater {
                    self.nodes[p].right = Some(x);
                } else {
                    self.nodes[p].left = Some(x);
                }
                root = Some(self.balance_insertion(root.unwrap_or(x), x));
                break;
            }
        }
        if let Some(root) = root {
            self.move_root_to_front(bucket, root);
        }
    }

    /// `putTreeVal` of the new node `x` (its key is in no node of the bin):
    /// linked after its parent, then the tree rebalanced and its root moved
    /// to the front.
    fn put_tree_value(&mut self, bucket: usize, x: usize) {
        let mut root = self.table[bucket].nodes[0];
        while let Some(parent) = self.nodes[root].parent {
            root = parent;
        }
        let mut p = root;
        loop {
            let dir = self.direction(x, p);
            let next = if dir == Ordering::Greater {
                self.nodes[p].right
            } else {
                self.nodes[p].left
            };
            if let Some(child) = next {
                p = child;
                continue;
            }
            if dir == Ordering::Greater {
                self.nodes[p].right = Some(x);
            } else {
                self.nodes[p].left = Some(x);
            }
            self.nodes[x].parent = Some(p);
            let nodes = &mut self.table[bucket].nodes;
            let at = nodes
                .iter()
                .position(|&node| node == p)
                .map_or(nodes.len(), |at| at + 1);
            nodes.insert(at, x);
            let root = self.balance_insertion(root, x);
            self.move_root_to_front(bucket, root);
            return;
        }
    }

    /// The side of `p` the node `x` goes to: by hash, then by
    /// `String.compareTo` (two keys of one map are never equal, so
    /// `tieBreakOrder` is never reached).
    fn direction(&self, x: usize, p: usize) -> Ordering {
        let (x, p) = (&self.nodes[x], &self.nodes[p]);
        x.hash.cmp(&p.hash).then_with(|| x.key.cmp(&p.key))
    }

    /// `moveRootToFront`.
    fn move_root_to_front(&mut self, bucket: usize, root: usize) {
        let nodes = &mut self.table[bucket].nodes;
        if let Some(at) = nodes.iter().position(|&node| node == root) {
            nodes.remove(at);
            nodes.insert(0, root);
        }
    }

    fn is_red(&self, node: Option<usize>) -> bool {
        node.is_some_and(|node| self.nodes[node].red)
    }

    /// `rotateLeft`.
    fn rotate_left(&mut self, mut root: usize, p: usize) -> usize {
        let Some(r) = self.nodes[p].right else {
            return root;
        };
        let rl = self.nodes[r].left;
        self.nodes[p].right = rl;
        if let Some(rl) = rl {
            self.nodes[rl].parent = Some(p);
        }
        let pp = self.nodes[p].parent;
        self.nodes[r].parent = pp;
        match pp {
            None => {
                root = r;
                self.nodes[r].red = false;
            }
            Some(pp) if self.nodes[pp].left == Some(p) => self.nodes[pp].left = Some(r),
            Some(pp) => self.nodes[pp].right = Some(r),
        }
        self.nodes[r].left = Some(p);
        self.nodes[p].parent = Some(r);
        root
    }

    /// `rotateRight`.
    fn rotate_right(&mut self, mut root: usize, p: usize) -> usize {
        let Some(l) = self.nodes[p].left else {
            return root;
        };
        let lr = self.nodes[l].right;
        self.nodes[p].left = lr;
        if let Some(lr) = lr {
            self.nodes[lr].parent = Some(p);
        }
        let pp = self.nodes[p].parent;
        self.nodes[l].parent = pp;
        match pp {
            None => {
                root = l;
                self.nodes[l].red = false;
            }
            Some(pp) if self.nodes[pp].right == Some(p) => self.nodes[pp].right = Some(l),
            Some(pp) => self.nodes[pp].left = Some(l),
        }
        self.nodes[l].right = Some(p);
        self.nodes[p].parent = Some(l);
        root
    }

    /// `balanceInsertion`: the new root.
    fn balance_insertion(&mut self, mut root: usize, mut x: usize) -> usize {
        self.nodes[x].red = true;
        loop {
            let Some(mut xp) = self.nodes[x].parent else {
                self.nodes[x].red = false;
                return x;
            };
            if !self.nodes[xp].red {
                return root;
            }
            let Some(mut xpp) = self.nodes[xp].parent else {
                return root;
            };
            let left_uncle = self.nodes[xpp].left;
            if Some(xp) == left_uncle {
                let right_uncle = self.nodes[xpp].right;
                if let Some(uncle) = right_uncle.filter(|_| self.is_red(right_uncle)) {
                    self.nodes[uncle].red = false;
                    self.nodes[xp].red = false;
                    self.nodes[xpp].red = true;
                    x = xpp;
                    continue;
                }
                if self.nodes[xp].right == Some(x) {
                    x = xp;
                    root = self.rotate_left(root, x);
                    match self.nodes[x].parent {
                        Some(parent) => {
                            xp = parent;
                            let Some(grand) = self.nodes[xp].parent else {
                                self.nodes[xp].red = false;
                                continue;
                            };
                            xpp = grand;
                        }
                        None => continue,
                    }
                }
                self.nodes[xp].red = false;
                self.nodes[xpp].red = true;
                root = self.rotate_right(root, xpp);
            } else {
                if let Some(uncle) = left_uncle.filter(|_| self.is_red(left_uncle)) {
                    self.nodes[uncle].red = false;
                    self.nodes[xp].red = false;
                    self.nodes[xpp].red = true;
                    x = xpp;
                    continue;
                }
                if self.nodes[xp].left == Some(x) {
                    x = xp;
                    root = self.rotate_right(root, x);
                    match self.nodes[x].parent {
                        Some(parent) => {
                            xp = parent;
                            let Some(grand) = self.nodes[xp].parent else {
                                self.nodes[xp].red = false;
                                continue;
                            };
                            xpp = grand;
                        }
                        None => continue,
                    }
                }
                self.nodes[xp].red = false;
                self.nodes[xpp].red = true;
                root = self.rotate_left(root, xpp);
            }
        }
    }
}

/// `String.hashCode` over UTF-16 units.
fn string_hash(key: &[u16]) -> i32 {
    key.iter().fold(0i32, |hash, &unit| {
        hash.wrapping_mul(31).wrapping_add(i32::from(unit))
    })
}

/// `HashMap.hash`.
fn spread(hash: i32) -> i32 {
    hash ^ ((hash as u32) >> 16) as i32
}

/// The bucket of `hash` in a table of `capacity` (a power of two).
fn bucket_of(hash: i32, capacity: usize) -> usize {
    (hash as u32 as usize) & (capacity - 1)
}

#[cfg(test)]
mod tests;
