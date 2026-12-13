//! Huffman block emission: a port of upstream zlib 1.3.1 `trees.c`
//! (madler/zlib `v1.3.1`; zlib licence, see the module notice), the same
//! code the image's JDK bundles.
//!
//! The symbol buffer records the literals and matches of the current block;
//! [`BlockBuilder::flush_block`] then chooses between a stored, a static-tree
//! and a dynamic-tree block exactly as `_tr_flush_block` does, and writes the
//! bits through [`PendingOutput`].
//!
//! Two layout facts of the C code are load-bearing and kept:
//!
//! * `ct_data` is a pair of unions — frequency/code and parent/length share
//!   storage — and the tree construction relies on that sharing: a node's
//!   length overwrites its parent link while the tree is being walked, and
//!   generating the codes overwrites the frequencies. [`TreeNode`] keeps the
//!   two shared slots rather than four fields.
//! * `scan_tree` writes a guard length one past the last used code, which
//!   lands in a slot `build_tree` does not reset; the arrays keep the C sizes
//!   so the guard falls in the same place.
//!
//! zlib overlays its symbol buffer on the pending output buffer. The overlay is
//! proven never to collide (see the comment in `deflateInit2_`), so here the
//! two are separate buffers with the same capacities, which writes the same
//! bytes.

/// Number of length codes, not counting the special `END_BLOCK` code.
const LENGTH_CODES: usize = 29;
/// Number of literal bytes 0..255.
const LITERALS: usize = 256;
/// Number of literal or length codes, including the `END_BLOCK` code.
const LITERAL_LENGTH_CODES: usize = LITERALS + 1 + LENGTH_CODES;
/// Number of distance codes.
const DISTANCE_CODES: usize = 30;
/// Number of codes used to transfer the bit lengths.
const BIT_LENGTH_CODES: usize = 19;
/// Maximum heap size.
const HEAP_SIZE: usize = 2 * LITERAL_LENGTH_CODES + 1;
/// All codes must not exceed this many bits.
const MAX_BITS: usize = 15;
/// Bit length codes must not exceed this many bits.
const MAX_BIT_LENGTH_BITS: usize = 7;
/// End of block literal code.
const END_BLOCK: usize = 256;
/// Repeat previous bit length 3-6 times (2 bits of repeat count).
const REPEAT_3_6: usize = 16;
/// Repeat a zero length 3-10 times (3 bits of repeat count).
const REPEAT_ZERO_3_10: usize = 17;
/// Repeat a zero length 11-138 times (7 bits of repeat count).
const REPEAT_ZERO_11_138: usize = 18;
/// The width of the bit buffer (`Buf_size`).
const BIT_BUFFER_SIZE: i32 = 16;
/// Block type of a stored block.
const STORED_BLOCK: u32 = 0;
/// Block type of a block using the static trees.
const STATIC_TREES: u32 = 1;
/// Block type of a block using dynamic trees.
const DYNAMIC_TREES: u32 = 2;

/// Shortest match deflate emits.
pub(super) const MIN_MATCH: usize = 3;
/// Longest match deflate emits.
pub(super) const MAX_MATCH: usize = 258;

/// Extra bits for each length code.
const EXTRA_LENGTH_BITS: [u8; LENGTH_CODES] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
/// Extra bits for each distance code.
const EXTRA_DISTANCE_BITS: [u8; DISTANCE_CODES] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
/// Extra bits for each bit length code.
const EXTRA_BIT_LENGTH_BITS: [u8; BIT_LENGTH_CODES] =
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 3, 7];
/// The order in which the bit length code lengths are sent.
const BIT_LENGTH_ORDER: [usize; BIT_LENGTH_CODES] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// One tree element: C's `ct_data`, whose two members are unions.
#[derive(Clone, Copy, Default)]
struct TreeNode {
    /// `fc`: the frequency while counting, the code once generated.
    frequency_or_code: u16,
    /// `dl`: the parent node while building, the bit length afterwards.
    parent_or_length: u16,
}

/// The constant tables `tr_static_init` computes (and `trees.h` lists).
struct StaticTables {
    literal_tree: [TreeNode; LITERAL_LENGTH_CODES + 2],
    distance_tree: [TreeNode; DISTANCE_CODES],
    distance_code: [u8; 512],
    length_code: [u8; MAX_MATCH - MIN_MATCH + 1],
    base_length: [u16; LENGTH_CODES],
    base_distance: [u16; DISTANCE_CODES],
}

const fn reverse_bits(mut code: u32, mut length: u32) -> u32 {
    let mut result = 0;
    loop {
        result |= code & 1;
        code >>= 1;
        result <<= 1;
        length -= 1;
        if length == 0 {
            break;
        }
    }
    result >> 1
}

const fn build_static_tables() -> StaticTables {
    let mut tables = StaticTables {
        literal_tree: [TreeNode {
            frequency_or_code: 0,
            parent_or_length: 0,
        }; LITERAL_LENGTH_CODES + 2],
        distance_tree: [TreeNode {
            frequency_or_code: 0,
            parent_or_length: 0,
        }; DISTANCE_CODES],
        distance_code: [0; 512],
        length_code: [0; MAX_MATCH - MIN_MATCH + 1],
        base_length: [0; LENGTH_CODES],
        base_distance: [0; DISTANCE_CODES],
    };
    let mut length = 0;
    let mut code = 0;
    while code < LENGTH_CODES - 1 {
        tables.base_length[code] = length as u16;
        let mut n = 0;
        while n < (1 << EXTRA_LENGTH_BITS[code]) {
            tables.length_code[length] = code as u8;
            length += 1;
            n += 1;
        }
        code += 1;
    }
    // Length 258 has its own code, overwriting the last entry of code 27.
    tables.length_code[length - 1] = code as u8;
    let mut distance = 0;
    code = 0;
    while code < 16 {
        tables.base_distance[code] = distance as u16;
        let mut n = 0;
        while n < (1 << EXTRA_DISTANCE_BITS[code]) {
            tables.distance_code[distance] = code as u8;
            distance += 1;
            n += 1;
        }
        code += 1;
    }
    distance >>= 7;
    while code < DISTANCE_CODES {
        tables.base_distance[code] = (distance << 7) as u16;
        let mut n = 0;
        while n < (1 << (EXTRA_DISTANCE_BITS[code] - 7)) {
            tables.distance_code[256 + distance] = code as u8;
            distance += 1;
            n += 1;
        }
        code += 1;
    }
    build_static_literal_tree(&mut tables);
    let mut n = 0;
    while n < DISTANCE_CODES {
        tables.distance_tree[n].parent_or_length = 5;
        tables.distance_tree[n].frequency_or_code = reverse_bits(n as u32, 5) as u16;
        n += 1;
    }
    tables
}

const fn build_static_literal_tree(tables: &mut StaticTables) {
    let mut bit_length_count = [0u16; MAX_BITS + 1];
    let mut n = 0;
    while n < LITERAL_LENGTH_CODES + 2 {
        let length = if n <= 143 {
            8
        } else if n <= 255 {
            9
        } else if n <= 279 {
            7
        } else {
            8
        };
        tables.literal_tree[n].parent_or_length = length;
        bit_length_count[length as usize] += 1;
        n += 1;
    }
    // gen_codes over all 288 entries, including the nonexistent codes 286
    // and 287, so the code assignment is that of a complete tree.
    let mut next_code = [0u16; MAX_BITS + 1];
    let mut code: u32 = 0;
    let mut bits = 1;
    while bits <= MAX_BITS {
        code = (code + bit_length_count[bits - 1] as u32) << 1;
        next_code[bits] = code as u16;
        bits += 1;
    }
    n = 0;
    while n < LITERAL_LENGTH_CODES + 2 {
        let length = tables.literal_tree[n].parent_or_length as usize;
        tables.literal_tree[n].frequency_or_code =
            reverse_bits(next_code[length] as u32, length as u32) as u16;
        next_code[length] += 1;
        n += 1;
    }
}

static STATIC: StaticTables = build_static_tables();

/// `d_code`: the distance code of a distance minus one.
fn distance_code(distance_minus_one: usize) -> usize {
    if distance_minus_one < 256 {
        STATIC.distance_code[distance_minus_one] as usize
    } else {
        STATIC.distance_code[256 + (distance_minus_one >> 7)] as usize
    }
}

/// The pending output: `pending_buf` with its read cursor, and the bit
/// buffer that feeds it.
pub(super) struct PendingOutput {
    pub(super) buffer: Vec<u8>,
    /// `pending_out`: offset of the next byte to hand to the caller.
    pub(super) start: usize,
    /// `pending`: number of bytes waiting from `start`.
    pub(super) length: usize,
    bit_buffer: u16,
    bit_count: i32,
}

impl PendingOutput {
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            buffer: vec![0; capacity],
            start: 0,
            length: 0,
            bit_buffer: 0,
            bit_count: 0,
        }
    }

    /// `_tr_init`'s bit-buffer reset together with `deflateResetKeep`'s
    /// pending reset.
    pub(super) fn reset(&mut self) {
        self.start = 0;
        self.length = 0;
        self.bit_buffer = 0;
        self.bit_count = 0;
    }

    /// Number of bits waiting in the bit buffer (`bi_valid`).
    pub(super) fn bit_count(&self) -> i32 {
        self.bit_count
    }

    pub(super) fn put_byte(&mut self, byte: u8) {
        self.buffer[self.start + self.length] = byte;
        self.length += 1;
    }

    /// `putShortMSB`.
    pub(super) fn put_short_msb(&mut self, value: u32) {
        self.put_byte((value >> 8) as u8);
        self.put_byte(value as u8);
    }

    fn put_short(&mut self, value: u16) {
        self.put_byte(value as u8);
        self.put_byte((value >> 8) as u8);
    }

    fn send_bits(&mut self, value: u32, length: i32) {
        if self.bit_count > BIT_BUFFER_SIZE - length {
            self.bit_buffer |= ((value & 0xffff) << self.bit_count) as u16;
            self.put_short(self.bit_buffer);
            self.bit_buffer = ((value & 0xffff) >> (BIT_BUFFER_SIZE - self.bit_count)) as u16;
            self.bit_count += length - BIT_BUFFER_SIZE;
        } else {
            self.bit_buffer |= ((value & 0xffff) << self.bit_count) as u16;
            self.bit_count += length;
        }
    }

    fn send_code(&mut self, code: usize, tree: &[TreeNode]) {
        let node = tree[code];
        self.send_bits(
            u32::from(node.frequency_or_code),
            i32::from(node.parent_or_length),
        );
    }

    /// `bi_flush` (`_tr_flush_bits`): move whole bytes out of the bit buffer.
    pub(super) fn flush_bits(&mut self) {
        if self.bit_count == 16 {
            self.put_short(self.bit_buffer);
            self.bit_buffer = 0;
            self.bit_count = 0;
        } else if self.bit_count >= 8 {
            self.put_byte(self.bit_buffer as u8);
            self.bit_buffer >>= 8;
            self.bit_count -= 8;
        }
    }

    /// `bi_windup`: flush the bit buffer and align on a byte boundary.
    fn windup(&mut self) {
        if self.bit_count > 8 {
            self.put_short(self.bit_buffer);
        } else if self.bit_count > 0 {
            self.put_byte(self.bit_buffer as u8);
        }
        self.bit_buffer = 0;
        self.bit_count = 0;
    }

    /// `_tr_stored_block`: a stored block of `data`.
    pub(super) fn stored_block(&mut self, data: &[u8], last: bool) {
        self.send_bits((STORED_BLOCK << 1) + u32::from(last), 3);
        self.windup();
        let length = data.len() as u16;
        self.put_short(length);
        self.put_short(!length);
        let at = self.start + self.length;
        self.buffer[at..at + data.len()].copy_from_slice(data);
        self.length += data.len();
    }

    /// Overwrites the length fields of the stored-block header just written,
    /// as `deflate_stored` does after writing a dummy empty block.
    pub(super) fn patch_stored_length(&mut self, length: u32) {
        let end = self.start + self.length;
        self.buffer[end - 4] = length as u8;
        self.buffer[end - 3] = (length >> 8) as u8;
        self.buffer[end - 2] = !length as u8;
        self.buffer[end - 1] = (!length >> 8) as u8;
    }
}

/// Which of the three dynamic trees a tree operation works on.
#[derive(Clone, Copy)]
enum TreeKind {
    Literal,
    Distance,
    BitLength,
}

/// The per-block Huffman state: symbol buffer, frequency trees, and the
/// scratch space of tree construction.
pub(super) struct BlockBuilder {
    literal_tree: [TreeNode; HEAP_SIZE],
    distance_tree: [TreeNode; 2 * DISTANCE_CODES + 1],
    bit_length_tree: [TreeNode; 2 * BIT_LENGTH_CODES + 1],
    literal_max_code: i32,
    distance_max_code: i32,
    bit_length_max_code: i32,
    heap: [i32; 2 * LITERAL_LENGTH_CODES + 1],
    heap_length: i32,
    heap_max: i32,
    depth: [u8; 2 * LITERAL_LENGTH_CODES + 1],
    bit_length_count: [u16; MAX_BITS + 1],
    optimal_length: u64,
    static_length: u64,
    symbols: Vec<u8>,
    symbol_next: usize,
    symbol_end: usize,
}

impl BlockBuilder {
    /// A builder whose symbol buffer holds `literal_buffer_size - 1` symbols.
    pub(super) fn new(literal_buffer_size: usize) -> Self {
        let mut builder = Self {
            literal_tree: [TreeNode::default(); HEAP_SIZE],
            distance_tree: [TreeNode::default(); 2 * DISTANCE_CODES + 1],
            bit_length_tree: [TreeNode::default(); 2 * BIT_LENGTH_CODES + 1],
            literal_max_code: 0,
            distance_max_code: 0,
            bit_length_max_code: 0,
            heap: [0; 2 * LITERAL_LENGTH_CODES + 1],
            heap_length: 0,
            heap_max: 0,
            depth: [0; 2 * LITERAL_LENGTH_CODES + 1],
            bit_length_count: [0; MAX_BITS + 1],
            optimal_length: 0,
            static_length: 0,
            symbols: vec![0; literal_buffer_size * 3],
            symbol_next: 0,
            symbol_end: (literal_buffer_size - 1) * 3,
        };
        builder.init_block();
        builder
    }

    /// `init_block`: start a new block's statistics.
    pub(super) fn init_block(&mut self) {
        for node in &mut self.literal_tree[..LITERAL_LENGTH_CODES] {
            node.frequency_or_code = 0;
        }
        for node in &mut self.distance_tree[..DISTANCE_CODES] {
            node.frequency_or_code = 0;
        }
        for node in &mut self.bit_length_tree[..BIT_LENGTH_CODES] {
            node.frequency_or_code = 0;
        }
        self.literal_tree[END_BLOCK].frequency_or_code = 1;
        self.optimal_length = 0;
        self.static_length = 0;
        self.symbol_next = 0;
    }

    /// Whether the block holds any symbol (`s->sym_next != 0`).
    pub(super) fn has_symbols(&self) -> bool {
        self.symbol_next != 0
    }

    /// `_tr_tally_lit`; returns whether the block must now be flushed.
    pub(super) fn tally_literal(&mut self, byte: u8) -> bool {
        self.symbols[self.symbol_next] = 0;
        self.symbols[self.symbol_next + 1] = 0;
        self.symbols[self.symbol_next + 2] = byte;
        self.symbol_next += 3;
        self.literal_tree[byte as usize].frequency_or_code += 1;
        self.symbol_next == self.symbol_end
    }

    /// `_tr_tally_dist` (the macro form, which leaves `matches` alone);
    /// returns whether the block must now be flushed.
    pub(super) fn tally_match(&mut self, distance: usize, length_minus_min: usize) -> bool {
        let distance = distance as u16;
        self.symbols[self.symbol_next] = distance as u8;
        self.symbols[self.symbol_next + 1] = (distance >> 8) as u8;
        self.symbols[self.symbol_next + 2] = length_minus_min as u8;
        self.symbol_next += 3;
        let length_code = STATIC.length_code[length_minus_min] as usize;
        self.literal_tree[length_code + LITERALS + 1].frequency_or_code += 1;
        self.distance_tree[distance_code(distance as usize - 1)].frequency_or_code += 1;
        self.symbol_next == self.symbol_end
    }

    fn tree_mut(&mut self, kind: TreeKind) -> &mut [TreeNode] {
        match kind {
            TreeKind::Literal => &mut self.literal_tree,
            TreeKind::Distance => &mut self.distance_tree,
            TreeKind::BitLength => &mut self.bit_length_tree,
        }
    }

    /// `_tr_flush_block`: emit the block as stored, static or dynamic.
    /// `stored` is the block's input when it is still in the window.
    pub(super) fn flush_block(
        &mut self,
        output: &mut PendingOutput,
        stored: Option<&[u8]>,
        stored_length: u64,
        level: i32,
        last: bool,
    ) {
        let mut max_bit_length_index = 0;
        let optimal_bytes;
        let static_bytes;
        if level > 0 {
            self.build_tree(TreeKind::Literal);
            self.build_tree(TreeKind::Distance);
            max_bit_length_index = self.build_bit_length_tree();
            let dynamic_bytes = (self.optimal_length + 3 + 7) >> 3;
            static_bytes = (self.static_length + 3 + 7) >> 3;
            optimal_bytes = if static_bytes <= dynamic_bytes {
                static_bytes
            } else {
                dynamic_bytes
            };
        } else {
            optimal_bytes = stored_length + 5;
            static_bytes = optimal_bytes;
        }
        match stored {
            Some(data) if stored_length + 4 <= optimal_bytes => output.stored_block(data, last),
            _ if static_bytes == optimal_bytes => {
                output.send_bits((STATIC_TREES << 1) + u32::from(last), 3);
                self.compress_block(output, &STATIC.literal_tree, &STATIC.distance_tree);
            }
            _ => {
                output.send_bits((DYNAMIC_TREES << 1) + u32::from(last), 3);
                self.send_all_trees(output, max_bit_length_index + 1);
                let literal_tree = self.literal_tree;
                let distance_tree = self.distance_tree;
                self.compress_block(output, &literal_tree, &distance_tree);
            }
        }
        self.init_block();
        if last {
            output.windup();
        }
    }

    /// `compress_block`: send the buffered symbols with the given trees.
    fn compress_block(
        &self,
        output: &mut PendingOutput,
        literal_tree: &[TreeNode],
        distance_tree: &[TreeNode],
    ) {
        for symbol in self.symbols[..self.symbol_next].as_chunks::<3>().0 {
            let distance = usize::from(symbol[0]) | usize::from(symbol[1]) << 8;
            let literal_or_length = usize::from(symbol[2]);
            if distance == 0 {
                output.send_code(literal_or_length, literal_tree);
                continue;
            }
            let code = STATIC.length_code[literal_or_length] as usize;
            output.send_code(code + LITERALS + 1, literal_tree);
            let extra = EXTRA_LENGTH_BITS[code];
            if extra != 0 {
                let length_extra = literal_or_length - STATIC.base_length[code] as usize;
                output.send_bits(length_extra as u32, i32::from(extra));
            }
            let distance = distance - 1;
            let code = distance_code(distance);
            output.send_code(code, distance_tree);
            let extra = EXTRA_DISTANCE_BITS[code];
            if extra != 0 {
                let distance_extra = distance - STATIC.base_distance[code] as usize;
                output.send_bits(distance_extra as u32, i32::from(extra));
            }
        }
        output.send_code(END_BLOCK, literal_tree);
    }

    /// `build_bl_tree`: the bit-length tree for the two dynamic trees;
    /// returns the index in [`BIT_LENGTH_ORDER`] of the last code sent.
    fn build_bit_length_tree(&mut self) -> usize {
        self.scan_tree(TreeKind::Literal, self.literal_max_code);
        self.scan_tree(TreeKind::Distance, self.distance_max_code);
        self.build_tree(TreeKind::BitLength);
        let mut max_index = BIT_LENGTH_CODES - 1;
        while max_index >= 3 {
            if self.bit_length_tree[BIT_LENGTH_ORDER[max_index]].parent_or_length != 0 {
                break;
            }
            max_index -= 1;
        }
        self.optimal_length += 3 * (max_index as u64 + 1) + 5 + 5 + 4;
        max_index
    }

    /// `send_all_trees`: the dynamic block header.
    fn send_all_trees(&mut self, output: &mut PendingOutput, bit_length_codes: usize) {
        let literal_codes = self.literal_max_code + 1;
        let distance_codes = self.distance_max_code + 1;
        output.send_bits((literal_codes - 257) as u32, 5);
        output.send_bits((distance_codes - 1) as u32, 5);
        output.send_bits((bit_length_codes - 4) as u32, 4);
        for &code in &BIT_LENGTH_ORDER[..bit_length_codes] {
            output.send_bits(u32::from(self.bit_length_tree[code].parent_or_length), 3);
        }
        self.send_tree(output, TreeKind::Literal, literal_codes - 1);
        self.send_tree(output, TreeKind::Distance, distance_codes - 1);
    }
}

/// The run-length state machine `scan_tree` and `send_tree` share.
struct LengthRuns {
    previous_length: i32,
    next_length: i32,
    count: i32,
    max_count: i32,
    min_count: i32,
}

/// One step of the run-length encoding of a tree's code lengths.
enum LengthRun {
    /// Still accumulating a run.
    Continue,
    /// `count` copies of `length`, each sent as itself.
    Literal { length: i32, count: i32 },
    /// A run of a non-zero length; `send_first` when it differs from the
    /// previous length and must be sent once before the repeat code.
    Repeat {
        length: i32,
        count: i32,
        send_first: bool,
    },
    /// A run of 3 to 10 zero lengths.
    ShortZeros { count: i32 },
    /// A run of 11 to 138 zero lengths.
    LongZeros { count: i32 },
}

impl LengthRuns {
    fn new(first_length: i32) -> Self {
        let (max_count, min_count) = if first_length == 0 { (138, 3) } else { (7, 4) };
        Self {
            previous_length: -1,
            next_length: first_length,
            count: 0,
            max_count,
            min_count,
        }
    }

    /// Advance over one code whose successor has length `following`.
    fn step(&mut self, following: i32) -> LengthRun {
        let current = self.next_length;
        self.next_length = following;
        self.count += 1;
        if self.count < self.max_count && current == following {
            return LengthRun::Continue;
        }
        let count = self.count;
        let run = if count < self.min_count {
            LengthRun::Literal {
                length: current,
                count,
            }
        } else if current != 0 {
            LengthRun::Repeat {
                length: current,
                count,
                send_first: current != self.previous_length,
            }
        } else if count <= 10 {
            LengthRun::ShortZeros { count }
        } else {
            LengthRun::LongZeros { count }
        };
        self.count = 0;
        self.previous_length = current;
        (self.max_count, self.min_count) = if following == 0 {
            (138, 3)
        } else if current == following {
            (6, 3)
        } else {
            (7, 4)
        };
        run
    }
}

impl BlockBuilder {
    /// `scan_tree`: count the bit-length codes the tree's lengths need.
    fn scan_tree(&mut self, kind: TreeKind, max_code: i32) {
        let tree = self.tree_mut(kind);
        let mut runs = LengthRuns::new(i32::from(tree[0].parent_or_length));
        // The guard: a length no real code has, one past the last code.
        tree[(max_code + 1) as usize].parent_or_length = 0xffff;
        for n in 0..=max_code as usize {
            let following = i32::from(self.tree_mut(kind)[n + 1].parent_or_length);
            let counts = &mut self.bit_length_tree;
            match runs.step(following) {
                LengthRun::Continue => {}
                LengthRun::Literal { length, count } => {
                    counts[length as usize].frequency_or_code += count as u16;
                }
                LengthRun::Repeat {
                    length, send_first, ..
                } => {
                    if send_first {
                        counts[length as usize].frequency_or_code += 1;
                    }
                    counts[REPEAT_3_6].frequency_or_code += 1;
                }
                LengthRun::ShortZeros { .. } => counts[REPEAT_ZERO_3_10].frequency_or_code += 1,
                LengthRun::LongZeros { .. } => counts[REPEAT_ZERO_11_138].frequency_or_code += 1,
            }
        }
    }

    /// `send_tree`: send the tree's lengths with the bit-length codes.
    fn send_tree(&mut self, output: &mut PendingOutput, kind: TreeKind, max_code: i32) {
        let bit_length_tree = self.bit_length_tree;
        let tree = self.tree_mut(kind);
        let mut runs = LengthRuns::new(i32::from(tree[0].parent_or_length));
        for n in 0..=max_code as usize {
            match runs.step(i32::from(tree[n + 1].parent_or_length)) {
                LengthRun::Continue => {}
                LengthRun::Literal { length, count } => {
                    for _ in 0..count {
                        output.send_code(length as usize, &bit_length_tree);
                    }
                }
                LengthRun::Repeat {
                    length,
                    mut count,
                    send_first,
                } => {
                    if send_first {
                        output.send_code(length as usize, &bit_length_tree);
                        count -= 1;
                    }
                    output.send_code(REPEAT_3_6, &bit_length_tree);
                    output.send_bits((count - 3) as u32, 2);
                }
                LengthRun::ShortZeros { count } => {
                    output.send_code(REPEAT_ZERO_3_10, &bit_length_tree);
                    output.send_bits((count - 3) as u32, 3);
                }
                LengthRun::LongZeros { count } => {
                    output.send_code(REPEAT_ZERO_11_138, &bit_length_tree);
                    output.send_bits((count - 11) as u32, 7);
                }
            }
        }
    }
}

mod tree_construction;
