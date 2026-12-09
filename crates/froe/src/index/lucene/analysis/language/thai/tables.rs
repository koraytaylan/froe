//! The two lookup structures both JDK data files share, and the reader
//! that decodes them.
//!
//! `sun.text.CompactByteArray` maps a BMP `char` to a signed byte through
//! 512 block indices of 128 entries each; `sun.text.SupplementaryCharacterData`
//! maps a supplementary code point through a sorted run table of
//! `start << 8 | value` entries, where a value of `0xFF` reads as `-1`.
//! Both are read big-endian, as `java.nio.ByteBuffer` reads by default.

/// `CompactByteArray.BLOCKSHIFT`.
const BLOCK_SHIFT: u32 = 7;

/// `CompactByteArray.BLOCKMASK`.
const BLOCK_MASK: u32 = 0x7f;

/// `CompactByteArray.BLOCKCOUNT`.
const BLOCK_COUNT: usize = 128;

/// `CompactByteArray.INDEXCOUNT`, the length every index array must have.
pub(super) const INDEX_COUNT: usize = 512;

/// A big-endian cursor over a data file. Running past the end is the
/// `BufferUnderflowException` the JDK reports as corrupted data; the files
/// are embedded and checked by tests, so it panics.
pub(super) struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    pub(super) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    pub(super) fn position(&self) -> usize {
        self.at
    }

    pub(super) fn remaining(&self) -> usize {
        self.bytes.len() - self.at
    }

    pub(super) fn bytes(&mut self, count: usize) -> &'a [u8] {
        let taken = &self.bytes[self.at..self.at + count];
        self.at += count;
        taken
    }

    pub(super) fn byte(&mut self) -> i8 {
        i8::from_be_bytes([self.bytes(1)[0]])
    }

    pub(super) fn short(&mut self) -> i16 {
        let taken = self.bytes(2);
        i16::from_be_bytes([taken[0], taken[1]])
    }

    pub(super) fn int(&mut self) -> i32 {
        let taken = self.bytes(4);
        i32::from_be_bytes([taken[0], taken[1], taken[2], taken[3]])
    }

    pub(super) fn long(&mut self) -> i64 {
        let taken = self.bytes(8);
        let mut array = [0; 8];
        array.copy_from_slice(taken);
        i64::from_be_bytes(array)
    }

    /// A length prefix, which the JDK uses as an array size.
    pub(super) fn length(&mut self) -> usize {
        usize::try_from(self.int()).expect("a non-negative array length")
    }

    pub(super) fn shorts(&mut self, count: usize) -> Vec<i16> {
        (0..count).map(|_| self.short()).collect()
    }

    pub(super) fn ints(&mut self, count: usize) -> Vec<i32> {
        (0..count).map(|_| self.int()).collect()
    }

    pub(super) fn signed_bytes(&mut self, count: usize) -> Vec<i8> {
        (0..count).map(|_| self.byte()).collect()
    }
}

/// `sun.text.CompactByteArray` in its compact form.
#[derive(Debug)]
pub(super) struct CompactByteArray {
    indices: Vec<i16>,
    values: Vec<i8>,
}

impl CompactByteArray {
    /// `CompactByteArray(short[], byte[])`, with its bounds check.
    pub(super) fn new(indices: Vec<i16>, values: Vec<i8>) -> Self {
        assert_eq!(indices.len(), INDEX_COUNT, "Index out of bounds!");
        assert!(
            indices
                .iter()
                .all(|&index| index >= 0 && (index as usize) < values.len() + BLOCK_COUNT),
            "Index out of bounds!"
        );
        Self { indices, values }
    }

    /// `elementAt(char)`.
    pub(super) fn element_at(&self, unit: u16) -> i32 {
        let unit = u32::from(unit);
        let block = (self.indices[(unit >> BLOCK_SHIFT) as usize] as u16) as usize;
        i32::from(self.values[block + (unit & BLOCK_MASK) as usize])
    }
}

/// `sun.text.SupplementaryCharacterData`.
#[derive(Debug)]
pub(super) struct SupplementaryTable {
    entries: Vec<i32>,
}

impl SupplementaryTable {
    pub(super) fn new(entries: Vec<i32>) -> Self {
        Self { entries }
    }

    /// `getValue(int)`: the binary search exactly as written, including
    /// its `IGNORE` for a stored `0xFF`.
    pub(super) fn value(&self, point: u32) -> i32 {
        let point = point as i32;
        let (mut low, mut high) = (0, self.entries.len() - 1);
        loop {
            let middle = usize::midpoint(low, high);
            let start = self.entries[middle] >> 8;
            let end = self.entries[middle + 1] >> 8;
            if point < start {
                high = middle;
            } else if point > end - 1 {
                low = middle;
            } else {
                let value = self.entries[middle] & 0xff;
                return if value == 0xff { -1 } else { value };
            }
        }
    }
}
