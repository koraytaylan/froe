//! `CCITTFaxFilter` and `CCITTFaxDecoderStream` (`PDFBox` 2.0.35): Modified
//! Huffman, Group 3 (1D and 2D) and Group 4 decoding into a bitmap of
//! `(Columns + 7) / 8 * rows` bytes, inverted unless `/BlackIs1`.
//!
//! The text path reaches this only when a stream that is not an image (a
//! page's content, a form, a font, a `CMap`) carries the filter; the port
//! follows the Java line by line, including the `AIOOBE` that becomes
//! "Malformed CCITT stream" and the end of input that zero-fills the rest.

use super::{DecodeParameters, MAXIMUM_DECODED, decode_parameters};
use crate::tika::pdf::cos::{Dictionary, Object, Objects, PdfError, PdfResult};

/// `TIFFExtension.COMPRESSION_CCITT_MODIFIED_HUFFMAN_RLE`, `_T4`, `_T6`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Modified Huffman (type 2).
    ModifiedHuffman,
    /// Group 3 (T.4).
    Group3,
    /// Group 4 (T.6).
    Group4,
}

/// `VALUE_EOL`.
const VALUE_EOL: i32 = -2000;
/// `VALUE_FILL`.
const VALUE_FILL: i32 = -1000;
/// `VALUE_PASSMODE`.
const VALUE_PASS_MODE: i32 = -3000;
/// `VALUE_HMODE`.
const VALUE_HORIZONTAL_MODE: i32 = -4000;

/// `BLACK_CODES` with `BLACK_RUN_LENGTHS`, by code length from 2 bits.
const BLACK: [&[(u16, i32)]; 12] = [
    &[(0x2, 3), (0x3, 2)],
    &[(0x2, 1), (0x3, 4)],
    &[(0x2, 6), (0x3, 5)],
    &[(0x3, 7)],
    &[(0x4, 9), (0x5, 8)],
    &[(0x4, 10), (0x5, 11), (0x7, 12)],
    &[(0x4, 13), (0x7, 14)],
    &[(0x18, 15)],
    &[(0x17, 16), (0x18, 17), (0x37, 0), (0x8, 18), (0xf, 64)],
    &[
        (0x17, 24),
        (0x18, 25),
        (0x28, 23),
        (0x37, 22),
        (0x67, 19),
        (0x68, 20),
        (0x6c, 21),
        (0x8, 1792),
        (0xc, 1856),
        (0xd, 1920),
    ],
    &[
        (0x12, 1984),
        (0x13, 2048),
        (0x14, 2112),
        (0x15, 2176),
        (0x16, 2240),
        (0x17, 2304),
        (0x1c, 2368),
        (0x1d, 2432),
        (0x1e, 2496),
        (0x1f, 2560),
        (0x24, 52),
        (0x27, 55),
        (0x28, 56),
        (0x2b, 59),
        (0x2c, 60),
        (0x33, 320),
        (0x34, 384),
        (0x35, 448),
        (0x37, 53),
        (0x38, 54),
        (0x52, 50),
        (0x53, 51),
        (0x54, 44),
        (0x55, 45),
        (0x56, 46),
        (0x57, 47),
        (0x58, 57),
        (0x59, 58),
        (0x5a, 61),
        (0x5b, 256),
        (0x64, 48),
        (0x65, 49),
        (0x66, 62),
        (0x67, 63),
        (0x68, 30),
        (0x69, 31),
        (0x6a, 32),
        (0x6b, 33),
        (0x6c, 40),
        (0x6d, 41),
        (0xc8, 128),
        (0xc9, 192),
        (0xca, 26),
        (0xcb, 27),
        (0xcc, 28),
        (0xcd, 29),
        (0xd2, 34),
        (0xd3, 35),
        (0xd4, 36),
        (0xd5, 37),
        (0xd6, 38),
        (0xd7, 39),
        (0xda, 42),
        (0xdb, 43),
    ],
    &[
        (0x4a, 640),
        (0x4b, 704),
        (0x4c, 768),
        (0x4d, 832),
        (0x52, 1280),
        (0x53, 1344),
        (0x54, 1408),
        (0x55, 1472),
        (0x5a, 1536),
        (0x5b, 1600),
        (0x64, 1664),
        (0x65, 1728),
        (0x6c, 512),
        (0x6d, 576),
        (0x72, 896),
        (0x73, 960),
        (0x74, 1024),
        (0x75, 1088),
        (0x76, 1152),
        (0x77, 1216),
    ],
];

/// `WHITE_CODES` with `WHITE_RUN_LENGTHS`, by code length from 4 bits.
const WHITE: [&[(u16, i32)]; 9] = [
    &[(0x7, 2), (0x8, 3), (0xb, 4), (0xc, 5), (0xe, 6), (0xf, 7)],
    &[
        (0x12, 128),
        (0x13, 8),
        (0x14, 9),
        (0x1b, 64),
        (0x7, 10),
        (0x8, 11),
    ],
    &[
        (0x17, 192),
        (0x18, 1664),
        (0x2a, 16),
        (0x2b, 17),
        (0x3, 13),
        (0x34, 14),
        (0x35, 15),
        (0x7, 1),
        (0x8, 12),
    ],
    &[
        (0x13, 26),
        (0x17, 21),
        (0x18, 28),
        (0x24, 27),
        (0x27, 18),
        (0x28, 24),
        (0x2b, 25),
        (0x3, 22),
        (0x37, 256),
        (0x4, 23),
        (0x8, 20),
        (0xc, 19),
    ],
    &[
        (0x12, 33),
        (0x13, 34),
        (0x14, 35),
        (0x15, 36),
        (0x16, 37),
        (0x17, 38),
        (0x1a, 31),
        (0x1b, 32),
        (0x2, 29),
        (0x24, 53),
        (0x25, 54),
        (0x28, 39),
        (0x29, 40),
        (0x2a, 41),
        (0x2b, 42),
        (0x2c, 43),
        (0x2d, 44),
        (0x3, 30),
        (0x32, 61),
        (0x33, 62),
        (0x34, 63),
        (0x35, 0),
        (0x36, 320),
        (0x37, 384),
        (0x4, 45),
        (0x4a, 59),
        (0x4b, 60),
        (0x5, 46),
        (0x52, 49),
        (0x53, 50),
        (0x54, 51),
        (0x55, 52),
        (0x58, 55),
        (0x59, 56),
        (0x5a, 57),
        (0x5b, 58),
        (0x64, 448),
        (0x65, 512),
        (0x67, 640),
        (0x68, 576),
        (0xa, 47),
        (0xb, 48),
    ],
    &[
        (0x98, 1472),
        (0x99, 1536),
        (0x9a, 1600),
        (0x9b, 1728),
        (0xcc, 704),
        (0xcd, 768),
        (0xd2, 832),
        (0xd3, 896),
        (0xd4, 960),
        (0xd5, 1024),
        (0xd6, 1088),
        (0xd7, 1152),
        (0xd8, 1216),
        (0xd9, 1280),
        (0xda, 1344),
        (0xdb, 1408),
    ],
    &[],
    &[(0x8, 1792), (0xc, 1856), (0xd, 1920)],
    &[
        (0x12, 1984),
        (0x13, 2048),
        (0x14, 2112),
        (0x15, 2176),
        (0x16, 2240),
        (0x17, 2304),
        (0x1c, 2368),
        (0x1d, 2432),
        (0x1e, 2496),
        (0x1f, 2560),
    ],
];

/// A `Node` of a code tree: children by index into the tree's arena.
#[derive(Clone, Copy, Default)]
struct Node {
    /// The `0` child.
    left: Option<usize>,
    /// The `1` child.
    right: Option<usize>,
    /// The run length, mode, or marker.
    value: i32,
    /// Whether this ends a code.
    leaf: bool,
}

/// A `Tree`: node 0 is the root.
struct Tree {
    /// The nodes.
    nodes: Vec<Node>,
}

impl Tree {
    /// An empty tree.
    fn new() -> Self {
        Self {
            nodes: vec![Node::default()],
        }
    }

    /// `Node.walk(bit)`.
    fn walk(&self, node: usize, bit: bool) -> Option<usize> {
        let node = &self.nodes[node];
        if bit { node.right } else { node.left }
    }

    /// `Node.set(bit, child)`.
    fn set(&mut self, node: usize, bit: bool, child: usize) {
        if bit {
            self.nodes[node].right = Some(child);
        } else {
            self.nodes[node].left = Some(child);
        }
    }

    /// `fill(depth, path, value)` or, with `existing`, `fill(depth, path,
    /// node)`. The tables never hit "node is leaf".
    fn fill(&mut self, depth: u32, path: u16, value: i32, existing: Option<usize>) {
        let mut current = 0;
        for i in 0..depth {
            let bit = (path >> (depth - 1 - i)) & 1 == 1;
            if let Some(next) = self.walk(current, bit) {
                current = next;
                continue;
            }
            let last = i == depth - 1;
            let next = if let Some(node) = existing.filter(|_| last) {
                node
            } else {
                self.nodes.push(Node {
                    value: if last { value } else { 0 },
                    leaf: last,
                    ..Node::default()
                });
                self.nodes.len() - 1
            };
            self.set(current, bit, next);
            current = next;
        }
    }

    /// Adds `EOL` and `FILL` (whose `0` child is itself, `1` child `EOL`)
    /// at twelve bits, as every run tree and `eolOnlyTree` have them.
    fn with_end_of_line(mut self) -> Self {
        self.nodes.push(Node {
            value: VALUE_EOL,
            leaf: true,
            ..Node::default()
        });
        let end_of_line = self.nodes.len() - 1;
        let fill = self.nodes.len();
        self.nodes.push(Node {
            left: Some(fill),
            right: Some(end_of_line),
            value: VALUE_FILL,
            leaf: false,
        });
        self.fill(12, 0, 0, Some(fill));
        self.fill(12, 1, 0, Some(end_of_line));
        self
    }

    /// A run-length tree from a code table starting at `first_length` bits.
    fn runs(table: &[&[(u16, i32)]], first_length: u32) -> Self {
        let mut tree = Self::new();
        for (length, codes) in (first_length..).zip(table) {
            for &(code, run) in *codes {
                tree.fill(length, code, run, None);
            }
        }
        tree.with_end_of_line()
    }

    /// `codeTree`: the 2D modes.
    fn modes() -> Self {
        let mut tree = Self::new();
        for (depth, path, value) in [
            (4, 1, VALUE_PASS_MODE),
            (3, 1, VALUE_HORIZONTAL_MODE),
            (1, 1, 0),
            (3, 3, 1),
            (6, 3, 2),
            (7, 3, 3),
            (3, 2, -1),
            (6, 2, -2),
            (7, 2, -3),
        ] {
            tree.fill(depth, path, value, None);
        }
        tree
    }
}

/// The four trees.
struct Trees {
    /// `whiteRunTree`.
    white: Tree,
    /// `blackRunTree`.
    black: Tree,
    /// `eolOnlyTree`.
    end_of_line: Tree,
    /// `codeTree`.
    modes: Tree,
}

/// Why `decodeRow` stopped.
enum Failure {
    /// `EOFException` from `readBit`.
    EndOfInput,
    /// `ArrayIndexOutOfBoundsException`.
    OutOfBounds,
    /// Another `IOException`.
    Io(String),
}

/// `CCITTFaxDecoderStream`.
struct Decoder<'a> {
    /// The encoded bytes.
    input: &'a [u8],
    /// The next byte to read.
    input_position: usize,
    /// `columns`.
    columns: i32,
    /// `type`.
    kind: Kind,
    /// `optionG32D`.
    two_dimensional: bool,
    /// `optionByteAligned`.
    byte_aligned: bool,
    /// `decodedRow`.
    decoded_row: Vec<u8>,
    /// `decodedLength`.
    decoded_length: i32,
    /// `decodedPos`.
    decoded_position: i32,
    /// `changesReferenceRow`.
    reference_row: Vec<i32>,
    /// `changesCurrentRow`.
    current_row: Vec<i32>,
    /// `changesReferenceRowCount`.
    reference_count: i32,
    /// `changesCurrentRowCount`.
    current_count: i32,
    /// `lastChangingElement`.
    last_changing_element: i32,
    /// `buffer`.
    buffer: i32,
    /// `bufferPos`.
    buffer_position: i32,
    /// The code trees.
    trees: &'a Trees,
}

/// `new byte[length]` / `new int[length]`.
fn allocate<T: Clone + Default>(length: i32) -> PdfResult<Vec<T>> {
    let Ok(size) = usize::try_from(length) else {
        return Err(PdfError::Runtime(format!(
            "java.lang.NegativeArraySizeException: {length}"
        )));
    };
    if size
        .checked_mul(std::mem::size_of::<T>())
        .is_none_or(|bytes| bytes > MAXIMUM_DECODED)
    {
        return Err(super::heap(&format!("a CCITT buffer of {size} entries")));
    }
    Ok(vec![T::default(); size])
}

/// `array[index]` with Java's bounds check.
fn get(array: &[i32], index: i32) -> Result<i32, Failure> {
    usize::try_from(index)
        .ok()
        .and_then(|slot| array.get(slot).copied())
        .ok_or(Failure::OutOfBounds)
}

/// `array[index] = value` with Java's bounds check.
fn put(array: &mut [i32], index: i32, value: i32) -> Result<(), Failure> {
    let slot = usize::try_from(index).map_err(|_| Failure::OutOfBounds)?;
    *array.get_mut(slot).ok_or(Failure::OutOfBounds)? = value;
    Ok(())
}

impl<'a> Decoder<'a> {
    /// The constructor.
    fn new(
        input: &'a [u8],
        columns: i32,
        kind: Kind,
        two_dimensional: bool,
        byte_aligned: bool,
        trees: &'a Trees,
    ) -> PdfResult<Self> {
        let decoded_row = allocate(columns.wrapping_add(7) / 8)?;
        let reference_row = allocate(columns.wrapping_add(2))?;
        let current_row = allocate(columns.wrapping_add(2))?;
        Ok(Self {
            input,
            input_position: 0,
            columns,
            kind,
            two_dimensional,
            byte_aligned,
            decoded_row,
            decoded_length: 0,
            decoded_position: 0,
            reference_row,
            current_row,
            reference_count: 0,
            current_count: 0,
            last_changing_element: 0,
            buffer: -1,
            buffer_position: -1,
            trees,
        })
    }

    /// `readBit()`.
    fn read_bit(&mut self) -> Result<bool, Failure> {
        if self.buffer_position < 0 || self.buffer_position > 7 {
            let byte = *self
                .input
                .get(self.input_position)
                .ok_or(Failure::EndOfInput)?;
            self.input_position += 1;
            self.buffer = i32::from(byte);
            self.buffer_position = 0;
        }
        let set = self.buffer & 0x80 != 0;
        self.buffer <<= 1;
        self.buffer_position += 1;
        Ok(set)
    }

    /// `decodeRun(tree)`.
    fn decode_run(&mut self, white: bool) -> Result<i32, Failure> {
        let trees = self.trees;
        let tree = if white { &trees.white } else { &trees.black };
        let mut total = 0_i32;
        let mut node = 0;
        loop {
            let bit = self.read_bit()?;
            node = tree
                .walk(node, bit)
                .ok_or_else(|| Failure::Io("Unknown code in Huffman RLE stream".to_owned()))?;
            let found = tree.nodes[node];
            if found.leaf {
                total = total.wrapping_add(found.value);
                if found.value >= 64 {
                    node = 0;
                } else if found.value >= 0 {
                    return Ok(total);
                } else {
                    return Ok(self.columns);
                }
            }
        }
    }

    /// `decode1D()`.
    fn decode_one_dimensional(&mut self) -> Result<(), Failure> {
        let mut index = 0_i32;
        let mut white = true;
        self.current_count = 0;
        loop {
            let run = self.decode_run(white)?;
            index = index.wrapping_add(run);
            put(&mut self.current_row, self.current_count, index)?;
            self.current_count += 1;
            white = !white;
            if index >= self.columns {
                return Ok(());
            }
        }
    }

    /// `getNextChangingElement(a0, white)`.
    fn next_changing_element(&mut self, a0: i32, white: bool) -> Result<i32, Failure> {
        let mut start = (self.last_changing_element & !1) + i32::from(!white);
        if start > 2 {
            start -= 2;
        }
        if a0 == 0 {
            return Ok(start);
        }
        let mut i = start;
        while i < self.reference_count {
            if a0 < get(&self.reference_row, i)? {
                self.last_changing_element = i;
                return Ok(i);
            }
            i += 2;
        }
        Ok(-1)
    }

    /// `decode2D()`.
    fn decode_two_dimensional(&mut self) -> Result<(), Failure> {
        self.reference_count = self.current_count;
        std::mem::swap(&mut self.current_row, &mut self.reference_row);
        let mut white = true;
        let mut index = 0_i32;
        self.current_count = 0;
        let trees = self.trees;
        'mode: while index < self.columns {
            let mut node = 0;
            loop {
                let Some(next) = trees.modes.walk(node, self.read_bit()?) else {
                    continue 'mode;
                };
                node = next;
                let found = trees.modes.nodes[node];
                if !found.leaf {
                    continue;
                }
                match found.value {
                    VALUE_HORIZONTAL_MODE => {
                        for colour in [white, !white] {
                            let run = self.decode_run(colour)?;
                            index = index.wrapping_add(run);
                            put(&mut self.current_row, self.current_count, index)?;
                            self.current_count += 1;
                        }
                    }
                    VALUE_PASS_MODE => {
                        let changing = self.next_changing_element(index, white)? + 1;
                        index = if changing >= self.reference_count {
                            self.columns
                        } else {
                            get(&self.reference_row, changing)?
                        };
                    }
                    offset => {
                        let changing = self.next_changing_element(index, white)?;
                        index = if changing >= self.reference_count || changing == -1 {
                            self.columns.wrapping_add(offset)
                        } else {
                            get(&self.reference_row, changing)?.wrapping_add(offset)
                        };
                        put(&mut self.current_row, self.current_count, index)?;
                        self.current_count += 1;
                        white = !white;
                    }
                }
                continue 'mode;
            }
        }
        Ok(())
    }

    /// `decodeRowType4()`'s search for an `EOL`.
    fn skip_to_end_of_line(&mut self) -> Result<(), Failure> {
        let tree = &self.trees.end_of_line;
        let mut node = 0;
        loop {
            node = match tree.walk(node, self.read_bit()?) {
                None => 0,
                Some(next) if tree.nodes[next].leaf => return Ok(()),
                Some(next) => next,
            };
        }
    }

    /// `decodeRow()`: one row's changes, then the bitmap row.
    fn decode_row(&mut self) -> Result<(), Failure> {
        if self.byte_aligned {
            self.buffer_position = -1;
        }
        match self.kind {
            Kind::ModifiedHuffman => self.decode_one_dimensional()?,
            Kind::Group3 => {
                self.skip_to_end_of_line()?;
                if !self.two_dimensional || self.read_bit()? {
                    self.decode_one_dimensional()?;
                } else {
                    self.decode_two_dimensional()?;
                }
            }
            Kind::Group4 => self.decode_two_dimensional()?,
        }
        let index = self.fill_row()?;
        if index != self.columns {
            return Err(Failure::Io(format!(
                "Sum of run-lengths does not equal scan line width: {index} > {}",
                self.columns
            )));
        }
        self.decoded_length = index.wrapping_add(7) / 8;
        Ok(())
    }

    /// `decodedRow[index / 8] |= bit` for a black pixel.
    fn mark(&mut self, index: i32, white: bool) -> Result<(), Failure> {
        let slot = usize::try_from(index / 8).map_err(|_| Failure::OutOfBounds)?;
        let byte = self.decoded_row.get_mut(slot).ok_or(Failure::OutOfBounds)?;
        if !white {
            *byte |= 1 << (7 - index % 8);
        }
        Ok(())
    }

    /// `decodedRow[slot] = value`.
    fn assign(&mut self, slot: i32, value: u8) -> Result<(), Failure> {
        let slot = usize::try_from(slot).map_err(|_| Failure::OutOfBounds)?;
        *self.decoded_row.get_mut(slot).ok_or(Failure::OutOfBounds)? = value;
        Ok(())
    }

    /// The bitmap half of `decodeRow`: the row's pixels from its changes.
    fn fill_row(&mut self) -> Result<i32, Failure> {
        let mut index = 0_i32;
        let mut white = true;
        self.last_changing_element = 0;
        for i in 0..=self.current_count {
            let mut next_change = if i == self.current_count {
                self.columns
            } else {
                get(&self.current_row, i)?
            };
            next_change = next_change.min(self.columns);
            while index % 8 != 0 && next_change.wrapping_sub(index) > 0 {
                self.mark(index, white)?;
                index += 1;
            }
            if index % 8 == 0 {
                let mut slot = index / 8;
                let value = if white { 0x00 } else { 0xff };
                while next_change.wrapping_sub(index) > 7 {
                    self.assign(slot, value)?;
                    index += 8;
                    slot += 1;
                }
            }
            while next_change.wrapping_sub(index) > 0 {
                if index % 8 == 0 {
                    self.assign(index / 8, 0)?;
                }
                self.mark(index, white)?;
                index += 1;
            }
            white = !white;
        }
        Ok(index)
    }

    /// `fetch()`.
    fn fetch(&mut self) -> PdfResult<()> {
        if self.decoded_position >= self.decoded_length {
            self.decoded_length = 0;
            match self.decode_row() {
                Ok(()) => {}
                Err(Failure::OutOfBounds) => {
                    return Err(PdfError::Io("Malformed CCITT stream".to_owned()));
                }
                Err(Failure::EndOfInput) => {
                    if self.decoded_length != 0 {
                        return Err(PdfError::Io(
                            "Unexpected end of Huffman RLE stream".to_owned(),
                        ));
                    }
                    self.decoded_length = -1;
                }
                Err(Failure::Io(message)) => return Err(PdfError::Io(message)),
            }
            self.decoded_position = 0;
        }
        Ok(())
    }

    /// `read(b, off, len)` into `target`.
    fn read(&mut self, target: &mut [u8]) -> PdfResult<usize> {
        if self.decoded_length < 0 {
            target.fill(0);
            return Ok(target.len());
        }
        if self.decoded_position >= self.decoded_length {
            self.fetch()?;
            if self.decoded_length < 0 {
                target.fill(0);
                return Ok(target.len());
            }
        }
        let available = usize::try_from(self.decoded_length - self.decoded_position).unwrap_or(0);
        let count = available.min(target.len());
        let start = usize::try_from(self.decoded_position).unwrap_or(0);
        target[..count].copy_from_slice(&self.decoded_row[start..start + count]);
        self.decoded_position += i32::try_from(count).unwrap_or(i32::MAX);
        Ok(count)
    }
}

/// The type `CCITTFaxFilter` picks for `/K 0`: Group 3 when the first
/// twenty bytes hold an `EOL`, else Modified Huffman.
fn kind_for_one_dimensional(input: &[u8]) -> Kind {
    let read = input.len().min(20);
    let mut header = [0_u8; 20];
    header[..read].copy_from_slice(&input[..read]);
    let first = i32::from(header[0].cast_signed());
    let second = i32::from(header[1].cast_signed());
    if first == 0 && (second >> 4 == 1 || second == 1) {
        return Kind::Group3;
    }
    let mut code = (((first << 8) + (second & 0xff)) >> 4) as i16;
    for i in 12..read * 8 {
        let bit = (i32::from(header[i / 8].cast_signed()) >> (7 - i % 8)) & 1;
        code = ((i32::from(code) << 1) + bit) as i16;
        if code & 0xfff == 1 {
            return Kind::Group3;
        }
    }
    Kind::ModifiedHuffman
}

/// `COSDictionary.getBoolean(key, false)`.
fn boolean(parameters: &DecodeParameters<'_>, key: &str) -> PdfResult<bool> {
    let Some(dictionary) = &parameters.dictionary else {
        return Ok(false);
    };
    Ok(matches!(
        parameters.objects.lookup(dictionary, key)?,
        Some(Object::Boolean(true))
    ))
}

/// `CCITTFaxFilter.decode(encoded, decoded, parameters, index)`.
pub(super) fn decode(
    encoded: &[u8],
    dictionary: &Dictionary,
    index: usize,
    objects: &Objects,
) -> PdfResult<Vec<u8>> {
    let parameters = decode_parameters(dictionary, index, objects)?;
    let columns = parameters.int("Columns", 1728)?;
    let mut rows = parameters.int("Rows", 0)?;
    let height = match super::lookup_either(dictionary, "Height", "H", objects)? {
        Some(value) => value.as_i32().unwrap_or(0),
        None => 0,
    };
    rows = if rows > 0 && height > 0 {
        height
    } else {
        rows.max(height)
    };
    let k = parameters.int("K", 0)?;
    let byte_aligned = boolean(&parameters, "EncodedByteAlign")?;
    let size = (columns.wrapping_add(7) / 8).wrapping_mul(rows);
    let mut decompressed: Vec<u8> = allocate(size)?;
    let (kind, two_dimensional) = match k {
        0 => {
            if encoded.is_empty() {
                return Err(PdfError::Io("EOF while reading CCITT header".to_owned()));
            }
            (kind_for_one_dimensional(encoded), false)
        }
        1.. => (Kind::Group3, true),
        _ => (Kind::Group4, false),
    };
    let trees = Trees {
        white: Tree::runs(&WHITE, 4),
        black: Tree::runs(&BLACK, 2),
        end_of_line: Tree::new().with_end_of_line(),
        modes: Tree::modes(),
    };
    let mut decoder = Decoder::new(
        encoded,
        columns,
        kind,
        two_dimensional,
        byte_aligned,
        &trees,
    )?;
    // readFromDecoderStream: read never answers -1 here.
    let mut position = 0;
    loop {
        position += decoder.read(&mut decompressed[position..])?;
        if position >= decompressed.len() {
            break;
        }
    }
    if !boolean(&parameters, "BlackIs1")? {
        for byte in &mut decompressed {
            *byte = !*byte;
        }
    }
    Ok(decompressed)
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;

    #[test]
    fn ccitt_large_columns_counts_bytes_against_maximum_decoded() {
        let mut parms = Dictionary::new();
        parms.set("Columns", Object::Integer(268_435_454));
        parms.set("Rows", Object::Integer(1));
        let mut dict = Dictionary::new();
        dict.set("Filter", Object::Name(Rc::from("CCITTFaxDecode")));
        dict.set("DecodeParms", Object::Dictionary(Rc::new(parms)));
        let err = decode(&[0x00], &dict, 0, &Objects::default()).unwrap_err();
        assert!(
            matches!(
                err,
                PdfError::Undecidable(crate::tika::Undecidable::Heap, _)
            ),
            "unexpected error: {err:?}"
        );
    }
}
