//! `java.util.zip.Inflater` over the kept zlib 1.3.1 inflate engine.
//!
//! Spec: `docs/clean-room/spec-java-zip.md` §2. Public references: the Java
//! SE 21 Javadoc of `Inflater` and `DataFormatException`, RFC 1950/1951 and
//! the zlib 1.3.1 manual. Probe corpus:
//! `tests/fixtures/clean-room/wp6-zip/` (the `inflater` cases) and the
//! black-box vectors in `tests/fixtures/zlib-deflate/` and
//! `tests/fixtures/tika/zip.zip`. Written clean-room; no JDK or prior-port
//! source consulted.
//!
//! Every [`Inflater::inflate`] is one engine call over all of the input not
//! yet consumed and the whole of the caller's buffer, so how far a call gets
//! — and which call meets damaged data — is zlib's answer for that pair of
//! buffers.

use std::fmt;

use super::Wrapper;
use super::inflate::{Status, ZStream};

/// zlib's verdict on a damaged stream, the message a Java
/// `DataFormatException` carries; and froe's own output limit for
/// [`inflate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InflateError {
    /// `incorrect header check`.
    IncorrectHeaderCheck,
    /// `unknown compression method`.
    UnknownCompressionMethod,
    /// `invalid window size`.
    InvalidWindowSize,
    /// `invalid block type`.
    InvalidBlockType,
    /// `invalid stored block lengths`.
    InvalidStoredBlockLengths,
    /// `too many length or distance symbols`.
    TooManyLengthOrDistanceSymbols,
    /// `invalid code lengths set`.
    InvalidCodeLengthsSet,
    /// `invalid bit length repeat`.
    InvalidBitLengthRepeat,
    /// `invalid code -- missing end-of-block`.
    MissingEndOfBlock,
    /// `invalid literal/lengths set`.
    InvalidLiteralLengthsSet,
    /// `invalid distances set`.
    InvalidDistancesSet,
    /// `invalid literal/length code`.
    InvalidLiteralLengthCode,
    /// `invalid distance code`.
    InvalidDistanceCode,
    /// `invalid distance too far back`.
    InvalidDistanceTooFarBack,
    /// `incorrect data check`.
    IncorrectDataCheck,
    /// froe's guard in [`inflate`]: the stream inflates past `limit`
    /// bytes. Not a zlib or Java outcome.
    OutputLimitExceeded {
        /// The limit passed to [`inflate`].
        limit: usize,
    },
}

impl InflateError {
    /// zlib's message, as `DataFormatException.getMessage()` reports it.
    #[must_use]
    pub fn zlib_message(&self) -> &'static str {
        match self {
            Self::IncorrectHeaderCheck => "incorrect header check",
            Self::UnknownCompressionMethod => "unknown compression method",
            Self::InvalidWindowSize => "invalid window size",
            Self::InvalidBlockType => "invalid block type",
            Self::InvalidStoredBlockLengths => "invalid stored block lengths",
            Self::TooManyLengthOrDistanceSymbols => "too many length or distance symbols",
            Self::InvalidCodeLengthsSet => "invalid code lengths set",
            Self::InvalidBitLengthRepeat => "invalid bit length repeat",
            Self::MissingEndOfBlock => "invalid code -- missing end-of-block",
            Self::InvalidLiteralLengthsSet => "invalid literal/lengths set",
            Self::InvalidDistancesSet => "invalid distances set",
            Self::InvalidLiteralLengthCode => "invalid literal/length code",
            Self::InvalidDistanceCode => "invalid distance code",
            Self::InvalidDistanceTooFarBack => "invalid distance too far back",
            Self::IncorrectDataCheck => "incorrect data check",
            Self::OutputLimitExceeded { .. } => "output limit exceeded",
        }
    }
}

impl fmt::Display for InflateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutputLimitExceeded { limit } => {
                write!(formatter, "the stream inflates past {limit} bytes")
            }
            _ => write!(
                formatter,
                "java.util.zip.DataFormatException: {}",
                self.zlib_message()
            ),
        }
    }
}

impl std::error::Error for InflateError {}

/// A decompressor with `java.util.zip.Inflater`'s call-by-call behaviour.
pub struct Inflater {
    stream: ZStream,
    /// The input last given to [`set_input`](Self::set_input).
    input: Vec<u8>,
    /// How much of `input` the engine has consumed.
    consumed: usize,
    finished: bool,
    needs_dictionary: bool,
    bytes_read: u64,
    bytes_written: u64,
    /// The last call filled the caller's buffer without ending the stream:
    /// the engine may hold decoded bytes it had no room for.
    output_pending: bool,
}

impl Inflater {
    /// `new Inflater(nowrap)`: [`Wrapper::Raw`] for `nowrap = true`.
    #[must_use]
    pub fn new(wrapper: Wrapper) -> Self {
        Self {
            stream: ZStream::new(wrapper),
            input: Vec::new(),
            consumed: 0,
            finished: false,
            needs_dictionary: false,
            bytes_read: 0,
            bytes_written: 0,
            output_pending: false,
        }
    }

    /// `setInput(bytes)`: replaces whatever input is left unconsumed.
    pub fn set_input(&mut self, bytes: &[u8]) {
        self.input.clear();
        self.input.extend_from_slice(bytes);
        self.consumed = 0;
    }

    /// `inflate(output)`: the number of bytes written to the front of
    /// `output`.
    ///
    /// # Errors
    ///
    /// zlib's verdict on a damaged stream (`DataFormatException`). The
    /// input consumed and the output written before it was met still count
    /// in [`bytes_read`](Self::bytes_read) and
    /// [`bytes_written`](Self::bytes_written), and that output is left in
    /// `output`.
    pub fn inflate(&mut self, output: &mut [u8]) -> Result<usize, InflateError> {
        let outcome = self.stream.inflate(&self.input[self.consumed..], output);
        self.consumed += outcome.consumed;
        self.bytes_read += outcome.consumed as u64;
        self.bytes_written += outcome.produced as u64;
        match outcome.status {
            Status::StreamEnd => self.finished = true,
            Status::NeedDict => self.needs_dictionary = true,
            Status::Ok | Status::BufError => {}
            Status::DataError(error) => return Err(error),
        }
        self.output_pending =
            !self.finished && !output.is_empty() && outcome.produced == output.len();
        Ok(outcome.produced)
    }

    /// `finished()`: the end of the compressed stream was reached.
    #[must_use]
    pub fn finished(&self) -> bool {
        self.finished
    }

    /// `needsInput()`: no input is left unconsumed.
    #[must_use]
    pub fn needs_input(&self) -> bool {
        self.remaining() == 0
    }

    /// `needsDictionary()`: the zlib header asked for a preset dictionary.
    #[must_use]
    pub fn needs_dictionary(&self) -> bool {
        self.needs_dictionary
    }

    /// `getRemaining()`: input given and not yet consumed (after the end of
    /// the stream, the bytes past it).
    #[must_use]
    pub fn remaining(&self) -> usize {
        self.input.len() - self.consumed
    }

    /// The unconsumed input itself.
    #[must_use]
    pub fn remaining_input(&self) -> &[u8] {
        &self.input[self.consumed..]
    }

    /// `getBytesRead()`.
    #[must_use]
    pub fn bytes_read(&self) -> u64 {
        self.bytes_read
    }

    /// `getBytesWritten()`.
    #[must_use]
    pub fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    /// `getAdler()`: the dictionary id once
    /// [`needs_dictionary`](Self::needs_dictionary), else the Adler-32 of the output so far
    /// (zlib wrapper) or 1.
    #[must_use]
    pub fn adler(&self) -> u32 {
        self.stream.adler()
    }

    /// Whether the last [`inflate`](Self::inflate) filled its buffer
    /// without ending the stream, so that decoded bytes may still be
    /// waiting inside the engine even when
    /// [`needs_input`](Self::needs_input). Not public in Java, but `InflaterInputStream`
    /// acts on it.
    #[must_use]
    pub fn output_pending(&self) -> bool {
        self.output_pending
    }

    /// `reset()`: a new stream with the same wrapper. The pending-output
    /// flag is left as it was.
    pub fn reset(&mut self) {
        self.stream.reset();
        self.input.clear();
        self.consumed = 0;
        self.finished = false;
        self.needs_dictionary = false;
        self.bytes_read = 0;
        self.bytes_written = 0;
    }
}

/// How [`inflate`] ended without an error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InflateOutcome {
    /// The stream ended after `consumed` bytes of the input.
    Finished {
        /// The decompressed bytes.
        output: Vec<u8>,
        /// Input bytes up to the end of the stream (trailer included).
        consumed: usize,
    },
    /// The input ended before the stream did.
    NeedsInput {
        /// The bytes decompressed so far.
        output: Vec<u8>,
    },
    /// The zlib header asks for a preset dictionary.
    NeedsDictionary {
        /// The header's dictionary id (an Adler-32).
        dictionary_identifier: u32,
    },
}

/// The buffer each [`inflate`] call writes into.
const CHUNK: usize = 1 << 16;

/// Decompresses the whole of `input` through one [`Inflater`].
///
/// # Errors
///
/// zlib's verdict on a damaged stream, or
/// [`InflateError::OutputLimitExceeded`] once the output would pass
/// `limit` bytes.
pub fn inflate(
    input: &[u8],
    wrapper: Wrapper,
    limit: usize,
) -> Result<InflateOutcome, InflateError> {
    let mut inflater = Inflater::new(wrapper);
    inflater.set_input(input);
    let mut output = Vec::new();
    let mut chunk = vec![0u8; CHUNK];
    loop {
        let count = inflater.inflate(&mut chunk)?;
        if output.len() + count > limit {
            return Err(InflateError::OutputLimitExceeded { limit });
        }
        output.extend_from_slice(&chunk[..count]);
        if inflater.finished() {
            return Ok(InflateOutcome::Finished {
                output,
                consumed: input.len() - inflater.remaining(),
            });
        }
        if inflater.needs_dictionary() {
            return Ok(InflateOutcome::NeedsDictionary {
                dictionary_identifier: inflater.adler(),
            });
        }
        if count == 0 {
            return Ok(InflateOutcome::NeedsInput { output });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{InflateError, InflateOutcome, Inflater, inflate};
    use crate::zlib::Wrapper;

    /// A stored block holding "abc", raw, not the last block.
    const STORED_ABC: [u8; 8] = [0x00, 0x03, 0x00, 0xfc, 0xff, b'a', b'b', b'c'];

    #[test]
    fn bytes_past_the_end_stay_unconsumed() {
        let mut input = STORED_ABC.to_vec();
        input[0] = 0x01; // the last block
        input.extend_from_slice(b"tail");
        let mut inflater = Inflater::new(Wrapper::Raw);
        inflater.set_input(&input);
        let mut output = [0u8; 16];
        assert_eq!(inflater.inflate(&mut output), Ok(3));
        assert!(inflater.finished());
        assert_eq!(inflater.remaining_input(), b"tail");
        assert_eq!((inflater.bytes_read(), inflater.bytes_written()), (8, 3));
    }

    #[test]
    fn a_full_buffer_leaves_output_pending() {
        let mut inflater = Inflater::new(Wrapper::Raw);
        inflater.set_input(&STORED_ABC);
        let mut output = [0u8; 3];
        assert_eq!(inflater.inflate(&mut output), Ok(3));
        assert!(inflater.output_pending());
        assert!(!inflater.finished());
        inflater.reset();
        assert!(inflater.output_pending());
    }

    #[test]
    fn a_damaged_header_reports_zlibs_message() {
        assert_eq!(
            inflate(&[0x78, 0x00], Wrapper::Zlib, 10),
            Err(InflateError::IncorrectHeaderCheck)
        );
        assert_eq!(
            InflateError::IncorrectHeaderCheck.to_string(),
            "java.util.zip.DataFormatException: incorrect header check"
        );
    }

    #[test]
    fn truncation_needs_input() {
        assert_eq!(
            inflate(&STORED_ABC[..6], Wrapper::Raw, 10),
            Ok(InflateOutcome::NeedsInput {
                output: b"a".to_vec()
            })
        );
    }
}
