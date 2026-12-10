//! The stream `Mp3Parser` reads: `MpegStream`, a `PushbackInputStream`
//! with room for eight bytes, over Tika's `TailStream`, which keeps the last
//! 10 368 bytes read. Every byte of the input passes the tail exactly once;
//! pushed-back bytes are served again from the pushback buffer.

use super::Failure;

/// `MpegStream`'s pushback capacity (`2 * HEADER_SIZE`).
const CAPACITY: usize = 8;

/// The input and the pushback buffer above it.
pub(super) struct Pushback<'a> {
    data: &'a [u8],
    position: usize,
    /// Pushed-back bytes, the next one last.
    pushed: Vec<u8>,
    /// Whether a read asked past the end of the input.
    asked_past: bool,
}

impl<'a> Pushback<'a> {
    /// The stream at the start of `data`.
    pub(super) fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            position: 0,
            pushed: Vec::new(),
            asked_past: false,
        }
    }

    /// Whether a read asked past the end of the input.
    pub(super) fn asked_past(&self) -> bool {
        self.asked_past
    }

    /// How many input bytes passed the tail.
    pub(super) fn consumed(&self) -> usize {
        self.position
    }

    /// `read()`: a byte, `None` at the end.
    pub(super) fn read(&mut self) -> Option<u8> {
        if let Some(byte) = self.pushed.pop() {
            return Some(byte);
        }
        let Some(&byte) = self.data.get(self.position) else {
            self.asked_past = true;
            return None;
        };
        self.position += 1;
        Some(byte)
    }

    /// `read()` as Java's `int`: -1 at the end.
    pub(super) fn read_int(&mut self) -> i32 {
        self.read().map_or(-1, i32::from)
    }

    /// As many of the next `length` bytes as there are, as `readFully`'s
    /// loop of `read(b, off, len)` calls gathers them.
    pub(super) fn read_up_to(&mut self, length: usize) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(length.min(self.data.len() + CAPACITY));
        while bytes.len() < length {
            let Some(byte) = self.pushed.pop() else {
                break;
            };
            bytes.push(byte);
        }
        let wanted = length - bytes.len();
        let take = wanted.min(self.data.len() - self.position);
        self.asked_past |= take < wanted;
        bytes.extend_from_slice(&self.data[self.position..self.position + take]);
        self.position += take;
        bytes
    }

    /// `unread(byte[])` of Java `int`s cast to bytes (-1 becomes 0xFF).
    pub(super) fn unread(&mut self, values: &[i32]) -> Result<(), Failure> {
        if self.pushed.len() + values.len() > CAPACITY {
            return Err(Failure::Failed(
                "IOException: Push back buffer is full".to_owned(),
            ));
        }
        for &value in values.iter().rev() {
            #[expect(clippy::cast_possible_truncation, reason = "Java's (byte) cast")]
            self.pushed.push(value as u8);
        }
        Ok(())
    }

    /// The bytes the tail keeps once the whole input was read: the last
    /// `size` of them.
    pub(super) fn tail(&self, size: usize) -> &'a [u8] {
        &self.data[self.position.saturating_sub(size)..self.position]
    }
}
