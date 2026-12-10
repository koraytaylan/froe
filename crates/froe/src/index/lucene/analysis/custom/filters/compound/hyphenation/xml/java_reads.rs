//! The JDK's `InputStreamReader` (`sun.nio.cs.StreamDecoder`) as Xerces
//! reads it: over its `RewindableInputStream` (`super::reads::Stream`),
//! one `read(ch, offset, length)` per entity-buffer load.
//!
//! Its 8192-byte buffer is refilled when the decoder underflows and
//! either nothing was decoded yet or the stream says more is ready
//! (`available()`: the sniffed bytes left, then nothing until the
//! declaration is read, then the bytes left). So where the reads cut the
//! characters follows from the loads, which the name limit's
//! `checkBeforeLoad` sees, and `x-JISAutoDetect` chooses its decoder from
//! the bytes the read meeting the first non-ASCII byte holds.

use super::reads::Stream;
use crate::java_charset::{ByteBuf, CharBuf, Charset, CharsetDecoder, CoderResult};

/// `StreamDecoder.DEFAULT_BYTE_BUFFER_SIZE`.
const BYTE_BUFFER: usize = 8192;

/// One `InputStreamReader` over the entity's stream.
pub(super) struct JavaReads {
    pub(super) charset: Charset,
    decoder: CharsetDecoder,
    buffer: Vec<u8>,
    position: usize,
    limit: usize,
    leftover: Option<u16>,
}

impl JavaReads {
    /// `new InputStreamReader(stream, charset)`.
    pub(super) fn new(charset: Charset) -> Self {
        Self {
            charset,
            decoder: charset.new_decoder(),
            buffer: vec![0; BYTE_BUFFER],
            position: 0,
            limit: 0,
            leftover: None,
        }
    }

    /// `read(cbuf, 0, length)`: the characters, `None` at the end.
    pub(super) fn read(
        &mut self,
        stream: &mut Stream,
        bytes: &[u8],
        length: usize,
    ) -> Option<Vec<u16>> {
        let mut out = Vec::new();
        let mut length = length;
        if let Some(unit) = self.leftover.take() {
            out.push(unit);
            length -= 1;
            if length == 0 || !self.ready(stream) {
                return Some(out);
            }
        }
        if length == 1 {
            // `read0()`: two characters read, the second kept.
            return match self.decode_into(stream, bytes, 2) {
                None if out.is_empty() => None,
                None => Some(out),
                Some(pair) => {
                    out.push(pair[0]);
                    self.leftover = pair.get(1).copied();
                    Some(out)
                }
            };
        }
        match self.decode_into(stream, bytes, length) {
            None if out.is_empty() => None,
            None => Some(out),
            Some(units) => {
                out.extend(units);
                Some(out)
            }
        }
    }

    /// `implReady()`.
    fn ready(&self, stream: &Stream) -> bool {
        self.position < self.limit || stream.available() > 0
    }

    /// `readBytes()`: `None` at the stream's end.
    fn read_bytes(&mut self, stream: &mut Stream, bytes: &[u8]) -> Option<usize> {
        self.buffer.copy_within(self.position..self.limit, 0);
        let start = self.limit - self.position;
        let from = stream.cursor();
        let read = stream.read(BYTE_BUFFER - start);
        self.buffer[start..start + read].copy_from_slice(&bytes[from..from + read]);
        self.position = 0;
        self.limit = start + read;
        (read > 0).then_some(self.limit)
    }

    /// `implRead(cbuf, 0, length)`.
    fn decode_into(
        &mut self,
        stream: &mut Stream,
        bytes: &[u8],
        length: usize,
    ) -> Option<Vec<u16>> {
        let mut target = vec![0_u16; length];
        let mut output = CharBuf {
            array: &mut target,
            position: 0,
            limit: length,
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
                    if output.position > 0 && !Self::ready_input(stream) {
                        break;
                    }
                    if self.read_bytes(stream, bytes).is_none() {
                        eof = true;
                        if output.position == 0 && self.position >= self.limit {
                            break;
                        }
                    }
                }
                // `REPLACE` reports no error: an overflow ends the read.
                CoderResult::Overflow | CoderResult::Malformed(_) | CoderResult::Unmappable(_) => {
                    break;
                }
            }
        }
        if eof {
            self.decoder.reset();
        }
        let count = output.position;
        if count == 0 && eof {
            return None;
        }
        target.truncate(count);
        Some(target)
    }

    /// `inReady()`: what the stream says is available.
    fn ready_input(stream: &Stream) -> bool {
        stream.available() > 0
    }
}
