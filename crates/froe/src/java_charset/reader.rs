//! `java.io.InputStreamReader` (spec §2.4): how its reads decode a byte
//! stream, and how they call the stream — which decides how many
//! characters each read returns, and where `x-JISAutoDetect` decides.
//!
//! The reader keeps an 8,192-byte window of the stream. A read decodes the
//! window into the caller's space; when the decoder wants more bytes, the
//! reader asks the stream for as many as the window has room for (the
//! undecoded rest moved to its front), but only while nothing was decoded
//! in this read yet or the stream says bytes are `available()`. At the
//! stream's end the rest of the window is decoded with end-of-input set
//! and the decoder is reset (not flushed). A one-character read decodes up
//! to two units and keeps the second for the next read. The model was
//! fitted to `ReaderProbe.java`'s logs of the stream calls.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::{CharsetDecoder, CoderResult};

/// The byte window's size.
const WINDOW: usize = 8192;

/// A `java.io.InputStream`, as the reader calls it.
pub(crate) trait ByteSource {
    /// The stream's `IOException`.
    type Error;

    /// `read(b, off, len)` into all of `buffer` (never empty): how many
    /// bytes were read, `None` at the end of the stream.
    fn read(&mut self, buffer: &mut [u8]) -> Result<Option<usize>, Self::Error>;

    /// `available()`; a stream whose `available()` throws answers 0.
    fn available(&mut self) -> usize;
}

/// Why a read threw.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReadError<E> {
    /// The stream threw.
    Stream(E),
    /// A reporting decoder met malformed or unmappable input
    /// (`MalformedInputException`, `UnmappableCharacterException`).
    Coding(CoderResult),
}

/// An `InputStreamReader`'s state; the stream is passed to each call.
pub(crate) struct InputStreamReader {
    decoder: CharsetDecoder,
    window: Box<[u8]>,
    /// The undecoded bytes are `window[start..end]`.
    start: usize,
    end: usize,
    /// The second unit of a one-character read.
    held: Option<u16>,
}

impl InputStreamReader {
    /// A reader decoding with `decoder`.
    pub(crate) fn new(decoder: CharsetDecoder) -> Self {
        Self {
            decoder,
            window: vec![0; WINDOW].into_boxed_slice(),
            start: 0,
            end: 0,
            held: None,
        }
    }

    /// `read(cbuf, off, len)` into all of `out`: how many units, `None` at
    /// the end of the stream.
    pub(crate) fn read<S: ByteSource>(
        &mut self,
        stream: &mut S,
        out: &mut [u16],
    ) -> Result<Option<usize>, ReadError<S::Error>> {
        if out.is_empty() {
            return Ok(Some(0));
        }
        let mut count = 0;
        if let Some(unit) = self.held.take() {
            out[0] = unit;
            count = 1;
            if out.len() == 1 || !self.ready(stream) {
                return Ok(Some(1));
            }
        } else if out.len() == 1 {
            return Ok(self.read_unit(stream)?.map(|unit| {
                out[0] = unit;
                1
            }));
        }
        match self.decode_into(stream, &mut out[count..])? {
            Some(decoded) => Ok(Some(count + decoded)),
            None if count > 0 => Ok(Some(count)),
            None => Ok(None),
        }
    }

    /// `read()`: the next unit, `None` at the end of the stream.
    pub(crate) fn read_unit<S: ByteSource>(
        &mut self,
        stream: &mut S,
    ) -> Result<Option<u16>, ReadError<S::Error>> {
        if let Some(unit) = self.held.take() {
            return Ok(Some(unit));
        }
        let mut pair = [0; 2];
        Ok(match self.decode_into(stream, &mut pair)? {
            None | Some(0) => None,
            Some(count) => {
                if count == 2 {
                    self.held = Some(pair[1]);
                }
                Some(pair[0])
            }
        })
    }

    /// `ready()`: a held unit, undecoded bytes, or bytes `available()`.
    pub(crate) fn ready<S: ByteSource>(&mut self, stream: &mut S) -> bool {
        self.held.is_some() || self.start < self.end || stream.available() > 0
    }

    /// Decodes into `out` (not empty), reading the stream as it needs:
    /// how many units, `None` once the stream ended with nothing left. A
    /// reporting decoder's error throws, losing what this call decoded.
    fn decode_into<S: ByteSource>(
        &mut self,
        stream: &mut S,
        out: &mut [u16],
    ) -> Result<Option<usize>, ReadError<S::Error>> {
        let mut written = 0;
        loop {
            let mut read = self.start;
            let result = self.decoder.decode(
                &self.window[..self.end],
                &mut read,
                out,
                &mut written,
                false,
            );
            self.start = read;
            match result {
                CoderResult::Overflow => return Ok(Some(written)),
                CoderResult::Malformed(_) | CoderResult::Unmappable(_) => {
                    return Err(ReadError::Coding(result));
                }
                CoderResult::Underflow => {}
            }
            if written == out.len() || (written > 0 && stream.available() == 0) {
                return Ok(Some(written));
            }
            self.window.copy_within(self.start..self.end, 0);
            self.end -= self.start;
            self.start = 0;
            match stream
                .read(&mut self.window[self.end..])
                .map_err(ReadError::Stream)?
            {
                Some(count) => self.end += count,
                None => return self.finish(out, written),
            }
        }
    }

    /// The stream ended: the rest of the window decoded with end-of-input
    /// set, then the decoder reset.
    fn finish<E>(
        &mut self,
        out: &mut [u16],
        mut written: usize,
    ) -> Result<Option<usize>, ReadError<E>> {
        let mut read = self.start;
        let result =
            self.decoder
                .decode(&self.window[..self.end], &mut read, out, &mut written, true);
        self.start = read;
        match result {
            CoderResult::Malformed(_) | CoderResult::Unmappable(_) => {
                return Err(ReadError::Coding(result));
            }
            CoderResult::Underflow => {
                self.decoder.reset();
                self.start = 0;
                self.end = 0;
            }
            CoderResult::Overflow => {}
        }
        Ok((written > 0).then_some(written))
    }
}
