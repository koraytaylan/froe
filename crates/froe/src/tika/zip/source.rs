//! The bytes beneath a zip stream, and the push-back buffer in front of
//! them (`java.io.PushbackInputStream` as its Javadoc describes it, with
//! the 512-byte capacity `ZipInputStream` gives it).
//!
//! Written clean-room from `docs/clean-room/spec-java-zip.md` §3 and the
//! `wp6-zip` probes; no JDK or prior-port source consulted.

use std::cell::Cell;
use std::fmt::Write as _;
use std::rc::Rc;

use super::{IO_EXCEPTION, ZipError};

/// A byte-array stream over the container's content.
pub(super) struct Source<'a> {
    data: &'a [u8],
    position: usize,
    /// Raised once a read asks for more bytes than are left.
    past_end: Option<Rc<Cell<bool>>>,
    /// Every read, as the probes log it (`sLEN:RET;`), when recording.
    pub(super) log: Option<String>,
    /// A run of zero bytes served at an offset without being held: the
    /// probes' entries past 4 GiB (offset, length).
    #[cfg(test)]
    sparse: (usize, usize),
}

impl<'a> Source<'a> {
    pub(super) fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            position: 0,
            past_end: None,
            log: None,
            #[cfg(test)]
            sparse: (0, 0),
        }
    }

    /// `data` with `length` zero bytes inserted at `at`, never held.
    #[cfg(test)]
    pub(super) fn sparse(data: &'a [u8], at: usize, length: usize) -> Self {
        let mut source = Self::new(data);
        source.sparse = (at, length);
        source
    }

    /// How many bytes the stream holds.
    fn length(&self) -> usize {
        #[cfg(test)]
        return self.data.len() + self.sparse.1;
        #[cfg(not(test))]
        self.data.len()
    }

    /// The `buffer.len()` bytes from the current position.
    fn copy(&self, buffer: &mut [u8]) {
        #[cfg(test)]
        if self.sparse.1 > 0 {
            let (at, length) = self.sparse;
            for (index, byte) in buffer.iter_mut().enumerate() {
                let offset = self.position + index;
                *byte = if offset < at {
                    self.data[offset]
                } else if offset < at + length {
                    0
                } else {
                    self.data[offset - length]
                };
            }
            return;
        }
        buffer.copy_from_slice(&self.data[self.position..self.position + buffer.len()]);
    }

    pub(super) fn watch_end(&mut self, flag: Rc<Cell<bool>>) {
        self.past_end = Some(flag);
    }

    pub(super) fn position(&self) -> usize {
        self.position
    }

    /// `read(buffer, 0, buffer.len())`: `None` at the end.
    fn read(&mut self, buffer: &mut [u8]) -> Option<usize> {
        let left = self.length() - self.position;
        if buffer.len() > left
            && let Some(flag) = &self.past_end
        {
            flag.set(true);
        }
        let result = if buffer.is_empty() {
            Some(0)
        } else if left == 0 {
            None
        } else {
            let count = buffer.len().min(left);
            self.copy(&mut buffer[..count]);
            self.position += count;
            Some(count)
        };
        if let Some(log) = &mut self.log {
            let value = result.map_or(-1, |count| count as i64);
            let _ = write!(log, "s{}:{value};", buffer.len());
        }
        result
    }
}

/// The push-back capacity `ZipInputStream` asks for.
const CAPACITY: usize = 512;

/// A `PushbackInputStream` over a [`Source`].
pub(super) struct Pushback<'a> {
    pub(super) source: Source<'a>,
    /// Pushed-back bytes, next byte first.
    pushed: Vec<u8>,
}

impl<'a> Pushback<'a> {
    pub(super) fn new(source: Source<'a>) -> Self {
        Self {
            source,
            pushed: Vec::new(),
        }
    }

    /// `read(buffer, 0, buffer.len())`: pushed-back bytes first, then, if
    /// the buffer is not yet full, one read of the source for the rest.
    /// `None` only when neither had anything.
    pub(super) fn read(&mut self, buffer: &mut [u8]) -> Option<usize> {
        if buffer.is_empty() {
            return Some(0);
        }
        let taken = buffer.len().min(self.pushed.len());
        buffer[..taken].copy_from_slice(&self.pushed[..taken]);
        self.pushed.drain(..taken);
        if taken == buffer.len() {
            return Some(taken);
        }
        match self.source.read(&mut buffer[taken..]) {
            Some(count) => Some(taken + count),
            None if taken > 0 => Some(taken),
            None => None,
        }
    }

    /// `readFully(buffer)`: `false` if the data ended first.
    pub(super) fn read_fully(&mut self, buffer: &mut [u8]) -> bool {
        let mut filled = 0;
        while filled < buffer.len() {
            match self.read(&mut buffer[filled..]) {
                Some(count) => filled += count,
                None => return false,
            }
        }
        true
    }

    /// `unread(bytes)`.
    pub(super) fn unread(&mut self, bytes: &[u8]) -> Result<(), ZipError> {
        if bytes.len() > CAPACITY - self.pushed.len() {
            return Err(ZipError::new(IO_EXCEPTION, "Push back buffer is full"));
        }
        self.pushed.splice(0..0, bytes.iter().copied());
        Ok(())
    }
}
