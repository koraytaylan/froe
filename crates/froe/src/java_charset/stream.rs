//! The byte streams froe's readers read (spec §2.4.8) — what the streams
//! do, not what the JDK does — and [`TextReader`], a `BufferedReader` over
//! an `InputStreamReader` over one of them, as Tika's text and MIF parsers
//! read.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use std::cell::Cell;
use std::rc::Rc;

use super::buffered::{BufferedReader, ResetError, UnitSource};
use super::reader::{ByteSource, InputStreamReader, ReadError};
use super::{CharsetDecoder, CoderResult};

/// What a stream's `available()` answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Availability {
    /// Every byte left (`ByteArrayInputStream`, an inline segment value, a
    /// file).
    Remaining,
    /// Always 0 (a block-list segment value's stream).
    Zero,
}

#[derive(Clone, Debug)]
enum End {
    /// The stream ends at the data; `available()` as the availability says.
    Data(Availability),
    /// A zip entry's stream: a read asking past the data raises `past_end`,
    /// and then throws when `throws`; `available()` counts one byte more
    /// than is left until then (always, when `throws`).
    Entry {
        throws: bool,
        past_end: Rc<Cell<bool>>,
    },
}

/// A stream over bytes held in memory.
#[derive(Clone, Debug)]
pub(crate) struct ByteStream<'a> {
    bytes: &'a [u8],
    position: usize,
    end: End,
    asked_past_end: bool,
    threw: bool,
}

/// The `IOException` of a zip entry's read past its data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Threw;

impl<'a> ByteStream<'a> {
    /// A stream over `bytes` answering `available()` as `availability`
    /// says.
    pub(crate) fn new(bytes: &'a [u8], availability: Availability) -> Self {
        Self::with_end(bytes, End::Data(availability))
    }

    /// A zip entry's stream over `bytes`: a read asking for more than is
    /// left raises `past_end`, then throws when `throws`.
    pub(crate) fn entry(bytes: &'a [u8], throws: bool, past_end: Rc<Cell<bool>>) -> Self {
        Self::with_end(bytes, End::Entry { throws, past_end })
    }

    fn with_end(bytes: &'a [u8], end: End) -> Self {
        Self {
            bytes,
            position: 0,
            end,
            asked_past_end: false,
            threw: false,
        }
    }

    /// The bytes handed out so far.
    pub(crate) fn position(&self) -> usize {
        self.position
    }

    /// Whether a read asked for more than the data held.
    pub(crate) fn past_end(&self) -> bool {
        match &self.end {
            End::Entry { past_end, .. } => past_end.get(),
            End::Data(_) => self.asked_past_end,
        }
    }

    /// Whether a read threw.
    pub(crate) fn threw(&self) -> bool {
        self.threw
    }
}

impl ByteSource for ByteStream<'_> {
    type Error = Threw;

    fn read(&mut self, buffer: &mut [u8]) -> Result<Option<usize>, Threw> {
        let left = self.bytes.len() - self.position;
        if buffer.len() > left {
            self.asked_past_end = true;
            if let End::Entry { throws, past_end } = &self.end {
                past_end.set(true);
                if *throws {
                    self.threw = true;
                    return Err(Threw);
                }
            }
        }
        if left == 0 {
            return Ok(None);
        }
        let count = buffer.len().min(left);
        buffer[..count].copy_from_slice(&self.bytes[self.position..self.position + count]);
        self.position += count;
        Ok(Some(count))
    }

    fn available(&mut self) -> usize {
        let left = self.bytes.len() - self.position;
        match &self.end {
            End::Data(Availability::Remaining) => left,
            End::Data(Availability::Zero) => 0,
            End::Entry { throws: true, .. } => left + 1,
            End::Entry { past_end, .. } => left + usize::from(!past_end.get()),
        }
    }
}

/// An `InputStreamReader` bound to its stream, as the reader a
/// `BufferedReader` reads.
pub(crate) struct Bound<'r, S> {
    /// The reader.
    pub(crate) reader: &'r mut InputStreamReader,
    /// Its stream.
    pub(crate) stream: &'r mut S,
}

impl<S: ByteSource> UnitSource for Bound<'_, S> {
    type Error = ReadError<S::Error>;

    fn read(&mut self, out: &mut [u16]) -> Result<Option<usize>, Self::Error> {
        self.reader.read(self.stream, out)
    }

    fn ready(&mut self) -> Result<bool, Self::Error> {
        Ok(self.reader.ready(self.stream))
    }
}

/// `new BufferedReader(new InputStreamReader(stream, decoder))` over a
/// [`ByteStream`]; a read the stream threw in returns `None`, and
/// [`ByteStream::threw`] says so.
pub(crate) struct TextReader<'a> {
    stream: ByteStream<'a>,
    reader: InputStreamReader,
    buffered: BufferedReader,
}

impl<'a> TextReader<'a> {
    /// The reader over `stream`, decoding with `decoder` (a replacing one:
    /// a reporting decoder's error also ends the text).
    pub(crate) fn new(stream: ByteStream<'a>, decoder: CharsetDecoder) -> Self {
        Self {
            stream,
            reader: InputStreamReader::new(decoder),
            buffered: BufferedReader::new(),
        }
    }

    fn bound(&mut self) -> (&mut BufferedReader, Bound<'_, ByteStream<'a>>) {
        (
            &mut self.buffered,
            Bound {
                reader: &mut self.reader,
                stream: &mut self.stream,
            },
        )
    }

    /// `read()`: the next unit; `None` at the end or once the stream threw.
    pub(crate) fn read(&mut self) -> Option<u16> {
        let (buffered, mut inner) = self.bound();
        buffered.read(&mut inner).ok().flatten()
    }

    /// `read(cbuf, off, len)` into `buffer[offset..offset + length]`: how
    /// many units; `None` at the end or once the stream threw.
    pub(crate) fn read_into(
        &mut self,
        buffer: &mut [u16],
        offset: usize,
        length: usize,
    ) -> Option<usize> {
        let (buffered, mut inner) = self.bound();
        buffered
            .read_into(&mut inner, &mut buffer[offset..offset + length])
            .ok()
            .flatten()
    }

    /// `mark(limit)`.
    pub(crate) fn mark(&mut self, limit: usize) {
        self.buffered.mark(limit);
    }

    /// `reset()`.
    pub(crate) fn reset(&mut self) -> Result<(), ResetError> {
        self.buffered.reset()
    }

    /// The stream under the readers.
    pub(crate) fn input(&self) -> &ByteStream<'a> {
        &self.stream
    }
}

/// An `InputStreamReader` with `decoder` over a stream of `bytes` read to
/// its end in `char[8192]` reads: the units the reads returned, and the
/// error the first failing read threw (a reporting decoder's).
pub(super) fn read_to_end(
    decoder: CharsetDecoder,
    bytes: &[u8],
    availability: Availability,
) -> (Vec<u16>, Option<CoderResult>) {
    let mut stream = ByteStream::new(bytes, availability);
    let mut reader = InputStreamReader::new(decoder);
    let mut text = Vec::with_capacity(bytes.len());
    let mut chunk = vec![0; 8192];
    loop {
        match reader.read(&mut stream, &mut chunk) {
            Ok(Some(count)) => text.extend_from_slice(&chunk[..count]),
            Ok(None) => return (text, None),
            Err(ReadError::Coding(error)) => return (text, Some(error)),
            Err(ReadError::Stream(Threw)) => unreachable!("an in-memory stream does not throw"),
        }
    }
}
