//! `java.util.zip.Inflater` of JDK 21 (`Inflater.java` and the native
//! `Inflater.c`, jdk21u tag `jdk-21.0.10+7`) over the ported zlib
//! `inflate` ([`super::inflate`]): the byte-array `setInput`/`inflate`
//! pair and the state `InflaterInputStream`, `ZipInputStream` and
//! `PDFBox`'s `FlateFilter` consult, plus [`inflate`], a whole-input
//! inflate built on it.
//!
//! `inflate` calls zlib with `Z_PARTIAL_FLUSH` (`Inflater.c` `doInflate`)
//! and maps the result as `checkInflateStatus` does: `Z_STREAM_END` sets
//! `finished`, `Z_NEED_DICT` sets `needDict`, `Z_BUF_ERROR` uses nothing,
//! and `Z_DATA_ERROR` throws `DataFormatException` after counting the
//! input and output the failing call used.

use super::inflate::{Status, ZStream};
use super::java_deflater::Wrapper;

/// zlib's verdict on a damaged stream: the `DataFormatException` Java
/// throws, carrying zlib's message, plus froe's own output limit.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InflateError {
    /// "incorrect header check"
    IncorrectHeaderCheck,
    /// "unknown compression method"
    UnknownCompressionMethod,
    /// "invalid window size"
    InvalidWindowSize,
    /// "invalid block type"
    InvalidBlockType,
    /// "invalid stored block lengths"
    InvalidStoredBlockLengths,
    /// "too many length or distance symbols"
    TooManyLengthOrDistanceSymbols,
    /// "invalid code lengths set"
    InvalidCodeLengthsSet,
    /// "invalid bit length repeat"
    InvalidBitLengthRepeat,
    /// "invalid code -- missing end-of-block"
    MissingEndOfBlock,
    /// "invalid literal/lengths set"
    InvalidLiteralLengthsSet,
    /// "invalid distances set"
    InvalidDistancesSet,
    /// "invalid literal/length code"
    InvalidLiteralLengthCode,
    /// "invalid distance code"
    InvalidDistanceCode,
    /// "invalid distance too far back"
    InvalidDistanceTooFarBack,
    /// "incorrect data check"
    IncorrectDataCheck,
    /// The output would exceed the caller's limit (not a zlib verdict; only
    /// [`inflate`] reports it).
    OutputLimitExceeded {
        /// The limit the caller set.
        limit: usize,
    },
}

impl InflateError {
    /// zlib's `strm->msg`, which Java's `DataFormatException` carries.
    #[must_use]
    pub fn zlib_message(self) -> &'static str {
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

impl std::fmt::Display for InflateError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OutputLimitExceeded { limit } => {
                write!(
                    formatter,
                    "inflated data exceeds the limit of {limit} bytes"
                )
            }
            _ => formatter.write_str(self.zlib_message()),
        }
    }
}

impl std::error::Error for InflateError {}

/// `java.util.zip.Inflater`.
///
/// Usage mirrors Java: [`Inflater::set_input`] when
/// [`Inflater::needs_input`], then [`Inflater::inflate`] into an output
/// buffer until [`Inflater::finished`] (or [`Inflater::needs_dictionary`],
/// which this port reports but cannot satisfy: it has no
/// `setDictionary`). How a caller sizes its input and output decides where
/// the calls stop, and so which output a `DataFormatException` discards,
/// so a port replays its Java caller's buffer sizes.
pub struct Inflater {
    stream: ZStream,
    input: Vec<u8>,
    input_position: usize,
    finished: bool,
    pending_output: bool,
    needs_dictionary: bool,
    bytes_read: u64,
    bytes_written: u64,
}

impl Inflater {
    /// `new Inflater()` for [`Wrapper::Zlib`] (2-byte header, Adler-32
    /// trailer), `new Inflater(true)` for [`Wrapper::Raw`].
    #[must_use]
    pub fn new(wrapper: Wrapper) -> Self {
        Self {
            stream: ZStream::new(wrapper),
            input: Vec::new(),
            input_position: 0,
            finished: false,
            pending_output: false,
            needs_dictionary: false,
            bytes_read: 0,
            bytes_written: 0,
        }
    }

    /// `setInput(byte[], int, int)`: replaces the unconsumed input.
    pub fn set_input(&mut self, input: &[u8]) {
        self.input.clear();
        self.input.extend_from_slice(input);
        self.input_position = 0;
    }

    /// `getRemaining()`: input bytes not yet consumed.
    #[must_use]
    pub fn remaining(&self) -> usize {
        self.input.len() - self.input_position
    }

    /// `needsInput()`.
    #[must_use]
    pub fn needs_input(&self) -> bool {
        self.remaining() == 0
    }

    /// `needsDictionary()`.
    #[must_use]
    pub fn needs_dictionary(&self) -> bool {
        self.needs_dictionary
    }

    /// `finished()`.
    #[must_use]
    pub fn finished(&self) -> bool {
        self.finished
    }

    /// `hasPendingOutput()`: the last call filled its output buffer before
    /// the end of the stream.
    #[must_use]
    pub fn has_pending_output(&self) -> bool {
        self.pending_output
    }

    /// `getBytesRead()`: input consumed, including by a call that threw.
    #[must_use]
    pub fn bytes_read(&self) -> u64 {
        self.bytes_read
    }

    /// `getBytesWritten()`: output produced, including the output a call
    /// that threw discarded.
    #[must_use]
    pub fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    /// `getAdler()`: the dictionary's Adler-32 while
    /// [`Inflater::needs_dictionary`], else the check of a zlib stream's
    /// output so far (1 for a raw stream).
    #[must_use]
    pub fn adler(&self) -> u32 {
        self.stream.adler()
    }

    /// `inflate(byte[], int, int)`: decompresses into `output`, answering
    /// the bytes written (0 when more input or a dictionary is needed or
    /// the stream ended).
    ///
    /// # Errors
    ///
    /// zlib's verdict on a damaged stream (`DataFormatException`). The
    /// output that call had decoded is lost to the caller, but counts in
    /// [`Inflater::bytes_written`], as in Java.
    pub fn inflate(&mut self, output: &mut [u8]) -> Result<usize, InflateError> {
        let outcome = self
            .stream
            .inflate(&self.input[self.input_position..], output);
        let (read, written) = match outcome.status {
            Status::StreamEnd => {
                self.finished = true;
                (outcome.consumed, outcome.produced)
            }
            Status::Ok => (outcome.consumed, outcome.produced),
            Status::NeedDict => {
                self.needs_dictionary = true;
                (outcome.consumed, outcome.produced)
            }
            Status::BufError => (0, 0),
            Status::DataError(error) => {
                self.input_position += outcome.consumed;
                self.bytes_read += outcome.consumed as u64;
                self.bytes_written += outcome.produced as u64;
                return Err(error);
            }
        };
        self.pending_output = written == output.len() && !self.finished;
        self.input_position += read;
        self.bytes_written += written as u64;
        self.bytes_read += read as u64;
        Ok(written)
    }

    /// `reset()`, which keeps `pendingOutput` as Java's does.
    pub fn reset(&mut self) {
        self.stream.reset();
        self.input.clear();
        self.input_position = 0;
        self.finished = false;
        self.needs_dictionary = false;
        self.bytes_read = 0;
        self.bytes_written = 0;
    }
}

/// How far a whole-input [`inflate`] got.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum InflateOutcome {
    /// The stream ended (`finished()`); `consumed` input bytes belong to it
    /// and the rest is `getRemaining()`.
    Finished {
        /// The inflated data.
        output: Vec<u8>,
        /// Input bytes the stream occupied.
        consumed: usize,
    },
    /// The input ended inside the stream (`needsInput()`); `output` is
    /// everything decodable before the cut.
    NeedsInput {
        /// The data inflated before the input ran out.
        output: Vec<u8>,
    },
    /// The zlib header asks for a preset dictionary (`needsDictionary()`).
    NeedsDictionary {
        /// The dictionary's Adler-32 from the header.
        dictionary_identifier: u32,
    },
}

/// The output buffer each [`inflate`] call into the [`Inflater`] gets.
const WHOLE_INPUT_CHUNK: usize = 1 << 16;

/// Inflate all of `input` as one stream, as an [`Inflater`] given the
/// whole input and asked for output until it stops; refuses to produce
/// more than `output_limit` bytes.
///
/// # Errors
///
/// zlib's verdict on a damaged stream, or
/// [`InflateError::OutputLimitExceeded`].
pub fn inflate(
    input: &[u8],
    wrapper: Wrapper,
    output_limit: usize,
) -> Result<InflateOutcome, InflateError> {
    let mut inflater = Inflater::new(wrapper);
    inflater.set_input(input);
    let mut output = Vec::new();
    let mut chunk = vec![0u8; WHOLE_INPUT_CHUNK];
    loop {
        // One byte past the limit, so that exceeding it is seen.
        let room = WHOLE_INPUT_CHUNK.min(output_limit.saturating_add(1) - output.len());
        let count = inflater.inflate(&mut chunk[..room])?;
        output.extend_from_slice(&chunk[..count]);
        if output.len() > output_limit {
            return Err(InflateError::OutputLimitExceeded {
                limit: output_limit,
            });
        }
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
        // zlib returns short of a full output buffer only once the input
        // is used up; an empty call means it is.
        if count == 0 {
            return Ok(InflateOutcome::NeedsInput { output });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{InflateError, Inflater, Wrapper};

    /// A raw stream: a non-final stored block of `data`, then a final
    /// block of the reserved type 3.
    fn stored_then_invalid_block(data: &[u8]) -> Vec<u8> {
        let length = u16::try_from(data.len()).expect("a stored block length");
        let mut stream = vec![0x00];
        stream.extend_from_slice(&length.to_le_bytes());
        stream.extend_from_slice(&(!length).to_le_bytes());
        stream.extend_from_slice(data);
        stream.push(0x07);
        stream
    }

    #[test]
    fn a_throwing_call_counts_the_output_it_discards() {
        let mut inflater = Inflater::new(Wrapper::Raw);
        let stream = stored_then_invalid_block(b"0123456789");
        inflater.set_input(&stream);
        let mut output = [0u8; 64];
        assert_eq!(
            inflater.inflate(&mut output),
            Err(InflateError::InvalidBlockType)
        );
        assert_eq!(inflater.bytes_written(), 10);
        assert_eq!(inflater.bytes_read(), stream.len() as u64);
        assert!(!inflater.finished());
    }

    #[test]
    fn the_input_after_the_stream_end_remains() {
        // A final fixed block holding only the end-of-block code, then two
        // bytes that are not part of the stream.
        let mut inflater = Inflater::new(Wrapper::Raw);
        inflater.set_input(&[0x03, 0x00, 0xab, 0xcd]);
        let mut output = [0u8; 8];
        assert_eq!(inflater.inflate(&mut output), Ok(0));
        assert!(inflater.finished());
        assert_eq!(inflater.remaining(), 2);
        assert_eq!(inflater.bytes_read(), 2);
    }

    #[test]
    fn a_full_output_buffer_leaves_output_pending() {
        let mut inflater = Inflater::new(Wrapper::Raw);
        let mut stream = stored_then_invalid_block(b"0123456789");
        // Make the stored block the last one.
        stream[0] = 0x01;
        stream.pop();
        inflater.set_input(&stream);
        let mut output = [0u8; 4];
        assert_eq!(inflater.inflate(&mut output), Ok(4));
        assert!(inflater.has_pending_output());
        assert!(!inflater.needs_input());
    }

    #[test]
    fn a_dictionary_request_reports_the_identifier() {
        // CMF 0x78, FLG 0xbb (FDICT set, header % 31 == 0), DICTID.
        let mut inflater = Inflater::new(Wrapper::Zlib);
        inflater.set_input(&[0x78, 0xbb, 0x12, 0x34, 0x56, 0x78]);
        let mut output = [0u8; 8];
        assert_eq!(inflater.inflate(&mut output), Ok(0));
        assert!(inflater.needs_dictionary());
        assert_eq!(inflater.adler(), 0x1234_5678);
    }
}
