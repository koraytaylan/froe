//! `new PushbackInputStream(in, 2)` over the binary, as `TextExtractor`
//! reads it.

use std::cell::Cell;
use std::rc::Rc;

/// A byte reader with a two-byte pushback buffer.
pub(super) struct Reader<'c> {
    content: &'c [u8],
    position: usize,
    pushed_back: Vec<u8>,
    past_end: Rc<Cell<bool>>,
}

impl<'c> Reader<'c> {
    /// A reader at the start of `content`, raising `past_end` once a read
    /// asks past it.
    pub(super) fn new(content: &'c [u8], past_end: Rc<Cell<bool>>) -> Self {
        Self {
            content,
            position: 0,
            pushed_back: Vec::new(),
            past_end,
        }
    }

    /// `read()`: the next byte, or -1 at the end.
    pub(super) fn read(&mut self) -> i32 {
        if let Some(byte) = self.pushed_back.pop() {
            return i32::from(byte);
        }
        if let Some(&byte) = self.content.get(self.position) {
            self.position += 1;
            i32::from(byte)
        } else {
            self.past_end.set(true);
            -1
        }
    }

    /// `unread(int)`, which keeps the low byte: an unread -1 reads back as
    /// `0xFF`. `TextExtractor` never has more than two bytes pushed back.
    pub(super) fn unread(&mut self, byte: i32) {
        self.pushed_back.push(byte.to_le_bytes()[0]);
    }

    /// `IOUtils.skipFully`: consumes `count` bytes, or answers that the
    /// stream ended first.
    pub(super) fn skip(&mut self, count: usize) -> bool {
        self.read_fully(count).is_some()
    }

    /// `IOUtils.readFully`: the next `count` bytes, if there are that many;
    /// otherwise everything is consumed.
    pub(super) fn read_fully(&mut self, count: usize) -> Option<Vec<u8>> {
        let available = self.pushed_back.len() + (self.content.len() - self.position);
        if count > available {
            self.past_end.set(true);
            self.pushed_back.clear();
            self.position = self.content.len();
            return None;
        }
        let mut bytes = Vec::with_capacity(count);
        while bytes.len() < count
            && let Some(byte) = self.pushed_back.pop()
        {
            bytes.push(byte);
        }
        let rest = count - bytes.len();
        bytes.extend_from_slice(&self.content[self.position..self.position + rest]);
        self.position += rest;
        Some(bytes)
    }

    /// The bytes taken from the underlying stream so far.
    pub(super) fn consumed(&self) -> u64 {
        self.position as u64
    }
}
