//! `java.io.InputStreamReader` (`sun.nio.cs.StreamDecoder`) and
//! `java.io.BufferedReader` over an in-memory stream, as JDK 21.0.10 runs
//! them.
//!
//! Where a decoder's output depends on how the input was cut, the cuts
//! here are Java's: `StreamDecoder` reads into an 8192-byte buffer, decodes
//! into whatever room its caller's array has left, stops early when the
//! stream says nothing more is ready, and at end of input hands the decoder
//! its leftovers with `endOfInput` and then resets it without a flush.
//! `BufferedReader` refills its 8192-char buffer, grows it to a mark's
//! read-ahead limit, and keeps reading while `ready()`.

use super::{ByteBuf, CharBuf, CharsetDecoder, CoderResult};
use std::cell::Cell;
use std::rc::Rc;

/// What the blob stream answers to `available()`.
///
/// The answer decides where Java's readers stop between reads, which
/// decides where a decoder sees its input cut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Availability {
    /// Everything not yet read: `ByteArrayInputStream`, an inline segment
    /// value (`SegmentStream` over a value up to 16 512 bytes), a
    /// `FileInputStream`.
    Remaining,
    /// Always `0`: `SegmentStream` over a long value (a list of blocks).
    Zero,
}

/// How a [`ByteStream`] meets the end of its data.
#[derive(Clone, Debug)]
enum Tail {
    /// `-1`, with `available()` as it says.
    Ends(Availability),
    /// A zip entry's `TikaInputStream` (a `BufferedInputStream` that reads
    /// on while the zip stream's `available()` answers 1): `available()`
    /// is positive until a read asks past the data, which then gets what
    /// remains and `-1` — or, where the entry's next read throws, throws.
    Entry {
        /// Whether a read asked past the data (raised for the caller too).
        past_end: Rc<Cell<bool>>,
        /// Whether that read throws.
        throws: bool,
    },
}

/// A mark-supporting stream over a byte array that reads as much as asked
/// (`ByteArrayInputStream`, `SegmentStream`, a zip entry's
/// `TikaInputStream`).
#[derive(Clone, Debug)]
pub(crate) struct ByteStream<'a> {
    data: &'a [u8],
    position: usize,
    tail: Tail,
    threw: bool,
}

impl<'a> ByteStream<'a> {
    /// A stream at the start of `data`.
    pub(crate) fn new(data: &'a [u8], availability: Availability) -> Self {
        Self {
            data,
            position: 0,
            tail: Tail::Ends(availability),
            threw: false,
        }
    }

    /// A zip entry's `TikaInputStream` over the `data` it delivered, whose
    /// next read of the zip stream `throws` or returns `-1`; `past_end`
    /// is raised (and, already raised, says the `-1` was read).
    pub(crate) fn entry(data: &'a [u8], throws: bool, past_end: Rc<Cell<bool>>) -> Self {
        Self {
            data,
            position: 0,
            tail: Tail::Entry { past_end, throws },
            threw: false,
        }
    }

    /// The bytes read so far.
    pub(crate) fn position(&self) -> usize {
        self.position
    }

    /// Whether a read of a zip entry's stream asked past its data.
    pub(crate) fn past_end(&self) -> bool {
        matches!(&self.tail, Tail::Entry { past_end, .. } if past_end.get())
    }

    /// Whether a read threw: everything since is lost to the caller.
    pub(crate) fn threw(&self) -> bool {
        self.threw
    }

    /// `read(b, off, len)`: `None` at end of stream (or where it threw).
    fn read(&mut self, target: &mut [u8]) -> Option<usize> {
        if self.threw {
            return None;
        }
        if target.is_empty() {
            return Some(0);
        }
        if let Tail::Entry { past_end, throws } = &self.tail
            && target.len() > self.data.len() - self.position
        {
            past_end.set(true);
            if *throws {
                self.threw = true;
                return None;
            }
        }
        let rest = &self.data[self.position..];
        if rest.is_empty() {
            return None;
        }
        let count = rest.len().min(target.len());
        target[..count].copy_from_slice(&rest[..count]);
        self.position += count;
        Some(count)
    }

    /// `available()`.
    fn available(&self) -> usize {
        let rest = self.data.len() - self.position;
        match &self.tail {
            Tail::Ends(Availability::Remaining) => rest,
            Tail::Ends(Availability::Zero) => 0,
            Tail::Entry { past_end, throws } => rest + usize::from(*throws || !past_end.get()),
        }
    }
}

/// `StreamDecoder.DEFAULT_BYTE_BUFFER_SIZE`.
const BYTE_BUFFER_SIZE: usize = 8192;

/// `sun.nio.cs.StreamDecoder` over a [`ByteStream`].
pub(crate) struct StreamDecoder<'a> {
    input: ByteStream<'a>,
    decoder: CharsetDecoder,
    buffer: Vec<u8>,
    position: usize,
    limit: usize,
    leftover: Option<u16>,
    failure: Option<CoderResult>,
}

impl<'a> StreamDecoder<'a> {
    /// `new InputStreamReader(input, charset)`.
    pub(crate) fn new(input: ByteStream<'a>, decoder: CharsetDecoder) -> Self {
        Self {
            input,
            decoder,
            buffer: vec![0; BYTE_BUFFER_SIZE],
            position: 0,
            limit: 0,
            leftover: None,
            failure: None,
        }
    }

    /// The error a read threw (`cr.throwException()`) when a reporting
    /// decoder met malformed or unmappable input; the reader reads nothing
    /// more.
    pub(crate) fn failure(&self) -> Option<CoderResult> {
        self.failure
    }

    /// `read(cbuf, off, len)`: `None` at end of input.
    pub(crate) fn read(
        &mut self,
        target: &mut [u16],
        offset: usize,
        length: usize,
    ) -> Option<usize> {
        if self.failure.is_some() {
            return None;
        }
        if length == 0 {
            return Some(0);
        }
        let (mut offset, mut length) = (offset, length);
        let mut count = 0;
        if let Some(unit) = self.leftover.take() {
            target[offset] = unit;
            offset += 1;
            length -= 1;
            count = 1;
            if length == 0 || !self.implementation_ready() {
                return Some(count);
            }
        }
        if length == 1 {
            return match self.read_single() {
                None if count == 0 => None,
                None => Some(count),
                Some(unit) => {
                    target[offset] = unit;
                    Some(count + 1)
                }
            };
        }
        match self.implementation_read(target, offset, offset + length) {
            None if count == 1 => Some(1),
            None => None,
            Some(read) => Some(count + read),
        }
    }

    /// `read0()`.
    fn read_single(&mut self) -> Option<u16> {
        if let Some(unit) = self.leftover.take() {
            return Some(unit);
        }
        let mut pair = [0_u16; 2];
        match self.read(&mut pair, 0, 2)? {
            2 => {
                self.leftover = Some(pair[1]);
                Some(pair[0])
            }
            _ => Some(pair[0]),
        }
    }

    /// The stream beneath.
    pub(crate) fn input(&self) -> &ByteStream<'a> {
        &self.input
    }

    /// `ready()`.
    pub(crate) fn ready(&self) -> bool {
        self.leftover.is_some() || self.implementation_ready()
    }

    fn implementation_ready(&self) -> bool {
        self.position < self.limit || self.input_ready()
    }

    fn input_ready(&self) -> bool {
        self.input.available() > 0
    }

    /// `readBytes()`: compact, fill from the stream, flip.
    fn read_bytes(&mut self) -> Option<usize> {
        self.buffer.copy_within(self.position..self.limit, 0);
        let start = self.limit - self.position;
        let read = self.input.read(&mut self.buffer[start..]);
        let end = start + read.unwrap_or(0);
        self.position = 0;
        self.limit = end;
        read?;
        Some(self.limit)
    }

    /// `implRead(cbuf, off, end)`.
    fn implementation_read(
        &mut self,
        target: &mut [u16],
        offset: usize,
        end: usize,
    ) -> Option<usize> {
        let mut output = CharBuf {
            array: &mut target[offset..end],
            position: 0,
            limit: end - offset,
        };
        let mut eof = false;
        loop {
            let mut input = ByteBuf {
                array: &self.buffer,
                position: self.position,
                limit: self.limit,
            };
            let result = self.decoder.decode(&mut input, &mut output, eof);
            self.position = input.position;
            match result {
                CoderResult::Underflow => {
                    if eof || output.remaining() == 0 {
                        break;
                    }
                    if output.position > 0 && !self.input_ready() {
                        break;
                    }
                    if self.read_bytes().is_none() {
                        eof = true;
                        if output.position == 0 && self.position >= self.limit {
                            break;
                        }
                    }
                }
                CoderResult::Overflow => break,
                CoderResult::Malformed(_) | CoderResult::Unmappable(_) => {
                    // `cr.throwException()`: only a reporting decoder
                    // returns an error.
                    self.failure = Some(result);
                    return None;
                }
            }
        }
        if eof {
            self.decoder.reset();
        }
        if output.position == 0 && eof {
            return None;
        }
        Some(output.position)
    }
}

/// `BufferedReader.DEFAULT_CHAR_BUFFER_SIZE`.
const CHAR_BUFFER_SIZE: usize = 8192;

/// `markedChar` before any mark.
const UNMARKED: isize = -1;
/// `markedChar` once reading passed the read-ahead limit.
const INVALIDATED: isize = -2;

/// `java.io.BufferedReader` over a [`StreamDecoder`] (line-feed skipping,
/// which only `readLine` uses, left out).
pub(crate) struct BufferedReader<'a> {
    input: StreamDecoder<'a>,
    buffer: Vec<u16>,
    chars: usize,
    next: usize,
    marked: isize,
    read_ahead_limit: usize,
}

/// `IOException("Mark invalid")` or `("Stream not marked")`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MarkInvalid;

impl<'a> BufferedReader<'a> {
    /// `new BufferedReader(input)`.
    pub(crate) fn new(input: StreamDecoder<'a>) -> Self {
        Self {
            input,
            buffer: vec![0; CHAR_BUFFER_SIZE],
            chars: 0,
            next: 0,
            marked: UNMARKED,
            read_ahead_limit: 0,
        }
    }

    fn fill(&mut self) {
        let destination;
        if self.marked <= UNMARKED {
            destination = 0;
        } else {
            let marked = self.marked as usize;
            let delta = self.next - marked;
            if delta >= self.read_ahead_limit {
                self.marked = INVALIDATED;
                self.read_ahead_limit = 0;
                destination = 0;
            } else {
                if self.read_ahead_limit > self.buffer.len() {
                    let mut grown = vec![0; self.read_ahead_limit];
                    grown[..delta].copy_from_slice(&self.buffer[marked..marked + delta]);
                    self.buffer = grown;
                } else {
                    self.buffer.copy_within(marked..marked + delta, 0);
                }
                self.marked = 0;
                destination = delta;
                self.next = delta;
                self.chars = delta;
            }
        }
        let length = self.buffer.len() - destination;
        // `StreamDecoder.read` never answers 0 for a non-empty request.
        if let Some(read) = self.input.read(&mut self.buffer, destination, length) {
            self.chars = destination + read;
            self.next = destination;
        }
    }

    /// The stream beneath the decoder.
    pub(crate) fn input(&self) -> &ByteStream<'a> {
        self.input.input()
    }

    /// `read()`.
    pub(crate) fn read(&mut self) -> Option<u16> {
        if self.next >= self.chars {
            self.fill();
            if self.next >= self.chars {
                return None;
            }
        }
        let unit = self.buffer[self.next];
        self.next += 1;
        Some(unit)
    }

    fn read_once(&mut self, target: &mut [u16], offset: usize, length: usize) -> Option<usize> {
        if self.next >= self.chars {
            if length >= self.buffer.len() && self.marked <= UNMARKED {
                return self.input.read(target, offset, length);
            }
            self.fill();
        }
        if self.next >= self.chars {
            return None;
        }
        let count = length.min(self.chars - self.next);
        target[offset..offset + count].copy_from_slice(&self.buffer[self.next..self.next + count]);
        self.next += count;
        Some(count)
    }

    /// `read(cbuf, off, len)`: `None` at end of input.
    pub(crate) fn read_into(
        &mut self,
        target: &mut [u16],
        offset: usize,
        length: usize,
    ) -> Option<usize> {
        if length == 0 {
            return Some(0);
        }
        let mut count = self.read_once(target, offset, length)?;
        while count < length && self.ready() {
            match self.read_once(target, offset + count, length - count) {
                Some(read) if read > 0 => count += read,
                _ => break,
            }
        }
        Some(count)
    }

    /// `ready()` of the underlying reader, as `read(cbuf, off, len)` asks.
    fn ready(&self) -> bool {
        self.input.ready()
    }

    /// `mark(readAheadLimit)`.
    pub(crate) fn mark(&mut self, read_ahead_limit: usize) {
        self.read_ahead_limit = read_ahead_limit;
        self.marked = self.next as isize;
    }

    /// `reset()`.
    pub(crate) fn reset(&mut self) -> Result<(), MarkInvalid> {
        if self.marked < 0 {
            return Err(MarkInvalid);
        }
        self.next = self.marked as usize;
        Ok(())
    }
}
