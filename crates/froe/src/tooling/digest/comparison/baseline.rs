//! Reads the path of a canonical digest row ahead of its properties.
//! Property bytes pass through a fixed-size buffer even for unmatched rows.

use std::io::{BufRead, ErrorKind};
use std::str::Utf8Error;

use super::{Error, Result};

const CHUNK_BYTES: usize = 8192;

pub(super) struct Baseline<B> {
    reader: B,
    chunk: [u8; CHUNK_BYTES],
    position: usize,
    length: usize,
    body_open: bool,
    pending_carriage_return: bool,
    utf8: Utf8Tail,
}

impl<B: BufRead> Baseline<B> {
    pub(super) fn new(reader: B) -> Self {
        Self {
            reader,
            chunk: [0; CHUNK_BYTES],
            position: 0,
            length: 0,
            body_open: false,
            pending_carriage_return: false,
            utf8: Utf8Tail::default(),
        }
    }

    // Leave the first tab in the reader so even an empty property field
    // participates in the comparison. A path-only row has no body.
    pub(super) fn next_path(&mut self) -> Result<Option<String>> {
        let mut path = Vec::new();
        loop {
            let available = match self.reader.fill_buf() {
                Ok(available) => available,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => return Err(Error::InputOutput(error)),
            };
            if available.is_empty() {
                return if path.is_empty() {
                    Ok(None)
                } else {
                    decode_path(path).map(Some)
                };
            }
            let delimiter = available
                .iter()
                .position(|byte| matches!(byte, b'\t' | b'\n'));
            let length = delimiter.unwrap_or(available.len());
            path.extend_from_slice(&available[..length]);
            match available.get(length) {
                Some(b'\t') => {
                    self.reader.consume(length);
                    self.body_open = true;
                    return decode_path(path).map(Some);
                }
                Some(b'\n') => {
                    self.reader.consume(length + 1);
                    if path.last() == Some(&b'\r') {
                        path.pop();
                    }
                    if !path.is_empty() {
                        return decode_path(path).map(Some);
                    }
                }
                _ => self.reader.consume(length),
            }
        }
    }

    pub(super) fn match_prefix(&mut self, mut expected: &[u8]) -> Result<bool> {
        while !expected.is_empty() {
            let chunk = self.next_chunk()?;
            if chunk.is_empty() {
                return Ok(false);
            }
            let length = chunk.len().min(expected.len());
            if chunk[..length] != expected[..length] {
                return Ok(false);
            }
            self.position += length;
            expected = &expected[length..];
        }
        Ok(true)
    }

    // Drain the remainder even after a mismatch, to validate UTF-8 and
    // leave the reader positioned at the next path.
    pub(super) fn finish_row(&mut self) -> Result<bool> {
        let mut exhausted = true;
        while !self.next_chunk()?.is_empty() {
            exhausted = false;
            self.position = self.length;
        }
        Ok(exhausted)
    }

    fn next_chunk(&mut self) -> Result<&[u8]> {
        while self.position == self.length && self.body_open {
            match self.reader.fill_buf() {
                Ok([]) => self.finish_at_eof(),
                Ok(available) => {
                    // Reserve the first byte for a CR carried across
                    // chunks while waiting to see if it precedes LF.
                    let available = &available[..available.len().min(CHUNK_BYTES - 1)];
                    let newline = available.iter().position(|&byte| byte == b'\n');
                    let length = newline.unwrap_or(available.len());
                    self.position = 0;
                    self.length = usize::from(self.pending_carriage_return);
                    self.chunk[0] = b'\r';
                    self.chunk[self.length..self.length + length]
                        .copy_from_slice(&available[..length]);
                    self.length += length;
                    self.body_open = newline.is_none();
                    self.pending_carriage_return = false;
                    if self.chunk[..self.length].ends_with(b"\r") {
                        self.length -= 1;
                        self.pending_carriage_return = self.body_open;
                    }
                    self.reader.consume(length + usize::from(newline.is_some()));
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(error) => return Err(Error::InputOutput(error)),
            }
            self.utf8.validate(&self.chunk[..self.length])?;
            if !self.body_open {
                self.utf8.finish()?;
            }
        }
        Ok(&self.chunk[self.position..self.length])
    }

    fn finish_at_eof(&mut self) {
        self.position = 0;
        self.length = usize::from(self.pending_carriage_return);
        self.chunk[0] = b'\r';
        self.pending_carriage_return = false;
        self.body_open = false;
    }
}

fn decode_path(path: Vec<u8>) -> Result<String> {
    String::from_utf8(path).map_err(|error| invalid_utf8(error.utf8_error()))
}

fn invalid_utf8(error: Utf8Error) -> Error {
    Error::InvalidFormat {
        details: format!("the baseline digest is not valid UTF-8: {error}"),
    }
}

// Only an incomplete UTF-8 code point can straddle chunks. Validate
// contiguous bytes in bulk, carrying at most three bytes to the next
// chunk and rejecting an incomplete code point at the end of a row.
#[derive(Default)]
struct Utf8Tail {
    bytes: [u8; 4],
    length: usize,
}

impl Utf8Tail {
    fn validate(&mut self, mut bytes: &[u8]) -> Result<()> {
        while self.length != 0 && !bytes.is_empty() {
            self.bytes[self.length] = bytes[0];
            self.length += 1;
            bytes = &bytes[1..];
            match std::str::from_utf8(&self.bytes[..self.length]) {
                Ok(_) => self.length = 0,
                Err(error) if error.error_len().is_none() => {}
                Err(error) => return Err(invalid_utf8(error)),
            }
        }
        if let Err(error) = std::str::from_utf8(bytes) {
            if error.error_len().is_some() {
                return Err(invalid_utf8(error));
            }
            let tail = &bytes[error.valid_up_to()..];
            self.bytes[..tail.len()].copy_from_slice(tail);
            self.length = tail.len();
        }
        Ok(())
    }

    fn finish(&self) -> Result<()> {
        std::str::from_utf8(&self.bytes[..self.length])
            .map(|_| ())
            .map_err(invalid_utf8)
    }
}
