//! The `java.io` readers Xerces reads every charset it does not decode
//! itself with: `new InputStreamReader(stream, javaEncoding)`, inside a
//! `BufferedReader` for EBCDIC. Both are `crate::java_charset`'s one read
//! model; this binds them to Xerces' rewindable stream, which is passed to
//! each read.
//!
//! Written clean-room (`spec-java-charsets.md`, `WP4a`); no JDK or prior-port
//! source consulted.

use super::{Error, Result};
use crate::java_charset::reader::{self, ReadError};
use crate::java_charset::{self, Charset, CharsetDecoder, UnitSource};

/// The byte stream under the reader, as Xerces' `RewindableInputStream`.
pub(super) trait ByteSource {
    /// `read(b, 0, b.length)`: how many bytes, `None` at the end.
    fn read_bytes(&mut self, buf: &mut [u8]) -> Result<Option<usize>>;

    /// `available()`.
    fn available(&mut self) -> i64;
}

/// A [`ByteSource`] as `java_charset`'s reader calls it.
struct Source<'s, S>(&'s mut S);

impl<S: ByteSource> reader::ByteSource for Source<'_, S> {
    type Error = Error;

    fn read(&mut self, buffer: &mut [u8]) -> Result<Option<usize>> {
        self.0.read_bytes(buffer)
    }

    fn available(&mut self) -> usize {
        usize::try_from(self.0.available()).unwrap_or(0)
    }
}

/// `new InputStreamReader(stream, name)`'s decoder (errors replaced), or
/// the `UnsupportedEncodingException` it throws for a name no charset has.
pub(super) fn jdk_decoder(name: &str) -> Result<CharsetDecoder> {
    Charset::for_name(name)
        .map(Charset::new_decoder)
        .ok_or_else(|| Error::Runtime(format!("java.io.UnsupportedEncodingException: {name}")))
}

fn thrown(error: ReadError<Error>) -> Error {
    match error {
        ReadError::Stream(error) => error,
        ReadError::Coding(result) => Error::Runtime(
            result
                .exception()
                .map(|(class, message)| format!("{class}: {message}"))
                .unwrap_or_default(),
        ),
    }
}

/// What a `Reader.read(char[], int, int)` returns: the count, -1 at the end.
fn count(read: Option<usize>) -> i32 {
    read.map_or(-1, |count| count as i32)
}

/// `java.io.InputStreamReader`.
pub(super) struct InputStreamReader(reader::InputStreamReader);

impl InputStreamReader {
    /// A reader decoding with `decoder`.
    pub(super) fn new(decoder: CharsetDecoder) -> Self {
        Self(reader::InputStreamReader::new(decoder))
    }

    /// `read(ch, offset, length)` from `stream`.
    pub(super) fn read(
        &mut self,
        stream: &mut impl ByteSource,
        ch: &mut [u16],
        offset: usize,
        length: usize,
    ) -> Result<i32> {
        self.0
            .read(&mut Source(stream), &mut ch[offset..offset + length])
            .map(count)
            .map_err(thrown)
    }
}

/// An [`InputStreamReader`] bound to its stream, as a `BufferedReader`
/// reads it.
struct Bound<'r, 's, S>(&'r mut reader::InputStreamReader, Source<'s, S>);

impl<S: ByteSource> UnitSource for Bound<'_, '_, S> {
    type Error = Error;

    fn read(&mut self, out: &mut [u16]) -> Result<Option<usize>> {
        self.0.read(&mut self.1, out).map_err(thrown)
    }

    fn ready(&mut self) -> Result<bool> {
        Ok(self.0.ready(&mut self.1))
    }
}

/// `java.io.BufferedReader` around an [`InputStreamReader`].
pub(super) struct BufferedReader(java_charset::BufferedReader);

impl BufferedReader {
    /// An empty `BufferedReader`.
    pub(super) fn new() -> Self {
        Self(java_charset::BufferedReader::new())
    }

    /// `read(ch, offset, length)` through `reader` from `stream`.
    pub(super) fn read(
        &mut self,
        reader: &mut InputStreamReader,
        stream: &mut impl ByteSource,
        ch: &mut [u16],
        offset: usize,
        length: usize,
    ) -> Result<i32> {
        let mut inner = Bound(&mut reader.0, Source(stream));
        self.0
            .read_into(&mut inner, &mut ch[offset..offset + length])
            .map(count)
    }
}

#[cfg(test)]
#[path = "decoder_tests.rs"]
mod tests;
