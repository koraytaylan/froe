//! `new InputStreamReader(stream, javaEncoding)` over the grammar reader's
//! stream model ([`Stream`]): `crate::java_charset`'s one read model,
//! whose reads decide how many units each of Xerces' buffer loads gets.
//!
//! Written clean-room (`spec-java-charsets.md`, `WP4a`); no JDK or prior-port
//! source consulted.

use super::reads::Stream;
use crate::java_charset::Charset;
use crate::java_charset::reader::{ByteSource, InputStreamReader, ReadError};

/// The stream model over the entity's bytes, as the reader calls it.
struct Source<'s> {
    stream: &'s mut Stream,
    bytes: &'s [u8],
}

impl ByteSource for Source<'_> {
    type Error = std::convert::Infallible;

    fn read(&mut self, buffer: &mut [u8]) -> Result<Option<usize>, Self::Error> {
        let at = self.stream.cursor();
        let count = self.stream.read(buffer.len());
        if count == 0 {
            return Ok(None);
        }
        assert!(
            count <= buffer.len(),
            "the stream hands out no more than the reader asks for"
        );
        buffer[..count].copy_from_slice(&self.bytes[at..at + count]);
        Ok(Some(count))
    }

    fn available(&mut self) -> usize {
        self.stream.available()
    }
}

/// An `InputStreamReader` over the entity's stream (errors replaced).
pub(super) struct JdkReader(InputStreamReader);

impl JdkReader {
    /// A reader decoding with `charset`.
    pub(super) fn new(charset: Charset) -> Self {
        Self(InputStreamReader::new(charset.new_decoder()))
    }

    /// `read(ch, offset, length)` from `stream` over `bytes`: the units
    /// read, `None` at the end.
    pub(super) fn read(
        &mut self,
        stream: &mut Stream,
        bytes: &[u8],
        length: usize,
    ) -> Option<Vec<u16>> {
        let mut out = vec![0; length];
        match self.0.read(&mut Source { stream, bytes }, &mut out) {
            Ok(Some(count)) => {
                out.truncate(count);
                Some(out)
            }
            Ok(None) => None,
            Err(ReadError::Coding(_)) => unreachable!("a replacing decoder reports nothing"),
            Err(ReadError::Stream(never)) => match never {},
        }
    }
}
