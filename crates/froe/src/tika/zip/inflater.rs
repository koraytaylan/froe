//! JDK 21's `java.util.zip.Inflater` over the zlib port: the byte-array
//! `setInput`/`inflate` pair and the state `InflaterInputStream` and
//! `ZipInputStream` consult.
//!
//! `inflate` calls zlib with `Z_PARTIAL_FLUSH` (`Inflater.c` `doInflate`)
//! and maps the result as `checkInflateStatus` does: `Z_STREAM_END` sets
//! `finished`, `Z_NEED_DICT` sets `needDict`, `Z_BUF_ERROR` uses nothing,
//! and `Z_DATA_ERROR` throws `DataFormatException` after counting the
//! input and output the failing call used.

use super::inflate::{Status, ZStream};

/// `java.util.zip.DataFormatException`, with zlib's message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DataFormatError {
    /// `strm->msg`.
    pub(crate) message: &'static str,
    /// Output bytes the failing call wrote before zlib met the error
    /// (`outputConsumed`); the caller of `inflate` never sees them.
    pub(crate) discarded: usize,
}

/// `java.util.zip.Inflater`.
///
/// Usage mirrors Java: [`Inflater::set_input`] when
/// [`Inflater::needs_input`], then [`Inflater::inflate`] into an output
/// buffer until [`Inflater::finished`] (or [`Inflater::needs_dictionary`],
/// which this port reports but cannot satisfy: it has no
/// `setDictionary`). `Inflater::new(false)` reads a zlib stream (2-byte
/// header, Adler-32 trailer) as `new Inflater()` does, `new(true)` raw
/// deflate data as `new Inflater(true)`.
pub(crate) struct Inflater {
    stream: ZStream,
    input: Vec<u8>,
    input_pos: usize,
    finished: bool,
    pending_output: bool,
    need_dict: bool,
    bytes_read: u64,
    bytes_written: u64,
}

impl Inflater {
    /// `new Inflater(nowrap)`.
    pub(crate) fn new(nowrap: bool) -> Self {
        Self {
            stream: ZStream::new(nowrap),
            input: Vec::new(),
            input_pos: 0,
            finished: false,
            pending_output: false,
            need_dict: false,
            bytes_read: 0,
            bytes_written: 0,
        }
    }

    /// `setInput(byte[], int, int)`: replaces the unconsumed input.
    pub(crate) fn set_input(&mut self, input: &[u8]) {
        self.input.clear();
        self.input.extend_from_slice(input);
        self.input_pos = 0;
    }

    /// `getRemaining()`: input bytes not yet consumed.
    pub(crate) fn remaining(&self) -> usize {
        self.input.len() - self.input_pos
    }

    /// `needsInput()`.
    pub(crate) fn needs_input(&self) -> bool {
        self.remaining() == 0
    }

    /// `needsDictionary()`.
    pub(crate) fn needs_dictionary(&self) -> bool {
        self.need_dict
    }

    /// `finished()`.
    pub(crate) fn finished(&self) -> bool {
        self.finished
    }

    /// `hasPendingOutput()`: the last call filled its output buffer before
    /// the end of the stream.
    pub(crate) fn has_pending_output(&self) -> bool {
        self.pending_output
    }

    /// `getBytesRead()`.
    pub(crate) fn bytes_read(&self) -> u64 {
        self.bytes_read
    }

    /// `getBytesWritten()`.
    pub(crate) fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    /// `getAdler()`.
    #[allow(dead_code, reason = "Inflater API kept whole for other ports")]
    pub(crate) fn adler(&self) -> u32 {
        self.stream.adler()
    }

    /// `inflate(byte[], int, int)`: decompresses into `output`, answering
    /// the bytes written (0 when more input or a dictionary is needed or
    /// the stream ended).
    pub(crate) fn inflate(&mut self, output: &mut [u8]) -> Result<usize, DataFormatError> {
        let outcome = self.stream.inflate(&self.input[self.input_pos..], output);
        let (read, written) = match outcome.status {
            Status::StreamEnd => {
                self.finished = true;
                (outcome.consumed, outcome.produced)
            }
            Status::Ok => (outcome.consumed, outcome.produced),
            Status::NeedDict => {
                self.need_dict = true;
                (outcome.consumed, outcome.produced)
            }
            Status::BufError => (0, 0),
            Status::DataError(message) => {
                self.input_pos += outcome.consumed;
                self.bytes_read += outcome.consumed as u64;
                self.bytes_written += outcome.produced as u64;
                return Err(DataFormatError {
                    message,
                    discarded: outcome.produced,
                });
            }
        };
        self.pending_output = written == output.len() && !self.finished;
        self.input_pos += read;
        self.bytes_written += written as u64;
        self.bytes_read += read as u64;
        Ok(written)
    }

    /// `reset()`, which keeps `pendingOutput` as Java's does.
    pub(crate) fn reset(&mut self) {
        self.stream.reset();
        self.input.clear();
        self.input_pos = 0;
        self.finished = false;
        self.need_dict = false;
        self.bytes_read = 0;
        self.bytes_written = 0;
    }
}
