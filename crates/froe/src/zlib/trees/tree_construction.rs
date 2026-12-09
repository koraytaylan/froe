//! Huffman tree construction: `build_tree`, `pqdownheap`, `gen_bitlen` and
//! `gen_codes` of zlib 1.3.1 `trees.c`.
//!
//! Tie-breaking is part of the output: the heap orders equal frequencies by
//! tree depth (`smaller`), and the overflow repair of `gen_bitlen` walks the
//! heap in its sorted order. Both are reproduced step for step.

use super::{
    BIT_LENGTH_CODES, BlockBuilder, DISTANCE_CODES, EXTRA_BIT_LENGTH_BITS, EXTRA_DISTANCE_BITS,
    EXTRA_LENGTH_BITS, HEAP_SIZE, LITERAL_LENGTH_CODES, LITERALS, MAX_BIT_LENGTH_BITS, MAX_BITS,
    STATIC, TreeKind, TreeNode,
};

/// Index of the heap's smallest element.
const SMALLEST: usize = 1;

/// `static_tree_desc`: what is fixed about each of the three trees.
struct TreeDescription {
    static_tree: Option<&'static [TreeNode]>,
    extra_bits: &'static [u8],
    extra_base: usize,
    elements: usize,
    max_length: usize,
}

fn description(kind: TreeKind) -> TreeDescription {
    match kind {
        TreeKind::Literal => TreeDescription {
            static_tree: Some(&STATIC.literal_tree),
            extra_bits: &EXTRA_LENGTH_BITS,
            extra_base: LITERALS + 1,
            elements: LITERAL_LENGTH_CODES,
            max_length: MAX_BITS,
        },
        TreeKind::Distance => TreeDescription {
            static_tree: Some(&STATIC.distance_tree),
            extra_bits: &EXTRA_DISTANCE_BITS,
            extra_base: 0,
            elements: DISTANCE_CODES,
            max_length: MAX_BITS,
        },
        TreeKind::BitLength => TreeDescription {
            static_tree: None,
            extra_bits: &EXTRA_BIT_LENGTH_BITS,
            extra_base: 0,
            elements: BIT_LENGTH_CODES,
            max_length: MAX_BIT_LENGTH_BITS,
        },
    }
}

/// `smaller`: frequency order, ties broken by depth.
fn is_smaller(tree: &[TreeNode], depth: &[u8], n: usize, m: usize) -> bool {
    tree[n].frequency_or_code < tree[m].frequency_or_code
        || (tree[n].frequency_or_code == tree[m].frequency_or_code && depth[n] <= depth[m])
}

impl BlockBuilder {
    /// `build_tree`: construct the Huffman tree of `kind`, set its code
    /// lengths and codes, and update the block's bit lengths.
    pub(super) fn build_tree(&mut self, kind: TreeKind) {
        let description = description(kind);
        let mut max_code = self.seed_heap(kind, &description);
        // The format needs at least two codes, so add zero-frequency ones.
        while self.heap_length < 2 {
            let node = if max_code < 2 {
                max_code += 1;
                max_code
            } else {
                0
            };
            self.heap_length += 1;
            self.heap[self.heap_length as usize] = node;
            self.tree_mut(kind)[node as usize].frequency_or_code = 1;
            self.depth[node as usize] = 0;
            self.optimal_length = self.optimal_length.wrapping_sub(1);
            if let Some(static_tree) = description.static_tree {
                self.static_length = self
                    .static_length
                    .wrapping_sub(u64::from(static_tree[node as usize].parent_or_length));
            }
        }
        self.set_max_code(kind, max_code);
        for n in (1..=self.heap_length as usize / 2).rev() {
            self.sift_down(kind, n);
        }
        self.combine_nodes(kind, description.elements);
        self.generate_bit_lengths(kind, &description, max_code);
        self.generate_codes(kind, max_code);
    }

    /// The initial heap of the codes in use; returns the largest used code.
    fn seed_heap(&mut self, kind: TreeKind, description: &TreeDescription) -> i32 {
        self.heap_length = 0;
        self.heap_max = HEAP_SIZE as i32;
        let mut max_code = -1;
        for n in 0..description.elements {
            if self.tree_mut(kind)[n].frequency_or_code == 0 {
                self.tree_mut(kind)[n].parent_or_length = 0;
            } else {
                self.heap_length += 1;
                self.heap[self.heap_length as usize] = n as i32;
                max_code = n as i32;
                self.depth[n] = 0;
            }
        }
        max_code
    }

    fn set_max_code(&mut self, kind: TreeKind, max_code: i32) {
        match kind {
            TreeKind::Literal => self.literal_max_code = max_code,
            TreeKind::Distance => self.distance_max_code = max_code,
            TreeKind::BitLength => self.bit_length_max_code = max_code,
        }
    }

    /// Repeatedly join the two least frequent nodes until one root is left,
    /// recording the nodes in frequency order at the top of `heap`.
    fn combine_nodes(&mut self, kind: TreeKind, elements: usize) {
        let mut node = elements;
        loop {
            let n = self.heap[SMALLEST] as usize;
            self.heap[SMALLEST] = self.heap[self.heap_length as usize];
            self.heap_length -= 1;
            self.sift_down(kind, SMALLEST);
            let m = self.heap[SMALLEST] as usize;
            self.heap_max -= 1;
            self.heap[self.heap_max as usize] = n as i32;
            self.heap_max -= 1;
            self.heap[self.heap_max as usize] = m as i32;
            let tree = self.tree_mut(kind);
            tree[node].frequency_or_code = tree[n]
                .frequency_or_code
                .wrapping_add(tree[m].frequency_or_code);
            tree[n].parent_or_length = node as u16;
            tree[m].parent_or_length = node as u16;
            self.depth[node] = self.depth[n].max(self.depth[m]).wrapping_add(1);
            self.heap[SMALLEST] = node as i32;
            node += 1;
            self.sift_down(kind, SMALLEST);
            if self.heap_length < 2 {
                break;
            }
        }
        self.heap_max -= 1;
        self.heap[self.heap_max as usize] = self.heap[SMALLEST];
    }

    /// `pqdownheap`: restore the heap property below position `k`.
    fn sift_down(&mut self, kind: TreeKind, mut k: usize) {
        let heap_length = self.heap_length as usize;
        let value = self.heap[k] as usize;
        let mut j = k << 1;
        while j <= heap_length {
            let tree = match kind {
                TreeKind::Literal => &self.literal_tree[..],
                TreeKind::Distance => &self.distance_tree[..],
                TreeKind::BitLength => &self.bit_length_tree[..],
            };
            if j < heap_length
                && is_smaller(
                    tree,
                    &self.depth,
                    self.heap[j + 1] as usize,
                    self.heap[j] as usize,
                )
            {
                j += 1;
            }
            if is_smaller(tree, &self.depth, value, self.heap[j] as usize) {
                break;
            }
            self.heap[k] = self.heap[j];
            k = j;
            j <<= 1;
        }
        self.heap[k] = value as i32;
    }

    /// `gen_bitlen`: assign code lengths from the tree, limiting them to
    /// the description's maximum, and add the block's bit cost.
    fn generate_bit_lengths(
        &mut self,
        kind: TreeKind,
        description: &TreeDescription,
        max_code: i32,
    ) {
        self.bit_length_count = [0; MAX_BITS + 1];
        let max_length = description.max_length;
        let root = self.heap[self.heap_max as usize] as usize;
        self.tree_mut(kind)[root].parent_or_length = 0;
        let mut overflow = 0;
        for h in self.heap_max as usize + 1..HEAP_SIZE {
            let n = self.heap[h] as usize;
            let tree = self.tree_mut(kind);
            let mut bits = tree[tree[n].parent_or_length as usize].parent_or_length as usize + 1;
            if bits > max_length {
                bits = max_length;
                overflow += 1;
            }
            tree[n].parent_or_length = bits as u16;
            if n as i32 > max_code {
                continue;
            }
            let frequency = u64::from(tree[n].frequency_or_code);
            self.bit_length_count[bits] += 1;
            let extra = if n >= description.extra_base {
                usize::from(description.extra_bits[n - description.extra_base])
            } else {
                0
            };
            self.optimal_length = self
                .optimal_length
                .wrapping_add(frequency * (bits + extra) as u64);
            if let Some(static_tree) = description.static_tree {
                let static_bits = usize::from(static_tree[n].parent_or_length) + extra;
                self.static_length = self
                    .static_length
                    .wrapping_add(frequency * static_bits as u64);
            }
        }
        if overflow == 0 {
            return;
        }
        self.repair_overflow(max_length, overflow);
        self.reassign_lengths(kind, max_length, max_code);
    }

    /// Move leaves down the tree until no length exceeds `max_length`.
    fn repair_overflow(&mut self, max_length: usize, mut overflow: i32) {
        loop {
            let mut bits = max_length - 1;
            while self.bit_length_count[bits] == 0 {
                bits -= 1;
            }
            self.bit_length_count[bits] -= 1;
            self.bit_length_count[bits + 1] += 2;
            self.bit_length_count[max_length] -= 1;
            overflow -= 2;
            if overflow <= 0 {
                break;
            }
        }
    }

    /// Recompute the leaves' lengths from the repaired counts, scanning the
    /// heap in increasing frequency.
    fn reassign_lengths(&mut self, kind: TreeKind, max_length: usize, max_code: i32) {
        let mut h = HEAP_SIZE;
        for bits in (1..=max_length).rev() {
            let mut n = self.bit_length_count[bits];
            while n != 0 {
                h -= 1;
                let m = self.heap[h] as usize;
                if m as i32 > max_code {
                    continue;
                }
                let tree = self.tree_mut(kind);
                if usize::from(tree[m].parent_or_length) != bits {
                    let old = u64::from(tree[m].parent_or_length);
                    let frequency = u64::from(tree[m].frequency_or_code);
                    self.optimal_length = self
                        .optimal_length
                        .wrapping_add((bits as u64).wrapping_sub(old).wrapping_mul(frequency));
                    self.tree_mut(kind)[m].parent_or_length = bits as u16;
                }
                n -= 1;
            }
        }
    }

    /// `gen_codes`: canonical codes from the lengths, bit-reversed.
    fn generate_codes(&mut self, kind: TreeKind, max_code: i32) {
        let mut next_code = [0u16; MAX_BITS + 1];
        let mut code: u32 = 0;
        for (bits, next) in next_code.iter_mut().enumerate().skip(1) {
            code = (code + u32::from(self.bit_length_count[bits - 1])) << 1;
            *next = code as u16;
        }
        let tree = self.tree_mut(kind);
        for node in &mut tree[..=max_code as usize] {
            let length = usize::from(node.parent_or_length);
            if length == 0 {
                continue;
            }
            node.frequency_or_code =
                super::reverse_bits(u32::from(next_code[length]), length as u32) as u16;
            next_code[length] = next_code[length].wrapping_add(1);
        }
    }
}
