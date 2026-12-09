//! `java.util.zip.Deflater` of JDK 21 (`Deflater.java` and the native
//! `Deflater.c`, jdk21u tag `jdk-21.0.10+7`) over the ported zlib.
//!
//! Java adds a little state on top of zlib that changes which zlib call is
//! made: `finish()` turns every later `deflate` into `Z_FINISH` whatever
//! flush the caller asked for, and `setLevel`/`setStrategy` only mark the
//! parameters dirty — the next `deflate` then calls `deflateParams` *instead
//! of* `deflate`, and keeps the parameters dirty if that returned
//! `Z_BUF_ERROR`. `reset()` maps to `deflateReset`, which keeps the level and
//! strategy in force.

use super::deflate::{Buffers, DeflateState, Flush, ReturnCode, Strategy};

/// The flush modes `Deflater.deflate(byte[], int, int, int)` accepts.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FlushMode {
    /// `Deflater.NO_FLUSH`.
    None,
    /// `Deflater.SYNC_FLUSH`: complete the pending output and byte-align
    /// it with an empty stored block.
    Sync,
    /// `Deflater.FULL_FLUSH`: as `Sync`, and forget the history.
    Full,
}

/// Whether the stream carries the zlib wrapper (RFC 1950 header and
/// Adler-32 trailer) or is raw deflate (Java's `nowrap = true`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Wrapper {
    /// `nowrap = false`: zlib header and trailer.
    Zlib,
    /// `nowrap = true`: raw deflate data.
    Raw,
}

/// A compression level Java accepts: -1 (`DEFAULT_COMPRESSION`, meaning 6)
/// or 0 to 9.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CompressionLevel(i32);

impl CompressionLevel {
    /// `Deflater.DEFAULT_COMPRESSION`.
    pub const DEFAULT: Self = Self(-1);
    /// `Deflater.NO_COMPRESSION`.
    pub const NONE: Self = Self(0);
    /// `Deflater.BEST_SPEED`.
    pub const BEST_SPEED: Self = Self(1);
    /// `Deflater.BEST_COMPRESSION`.
    pub const BEST_COMPRESSION: Self = Self(9);

    /// The level `value`, if Java accepts it (-1 or 0 to 9).
    #[must_use]
    pub fn new(value: i32) -> Option<Self> {
        (-1..=9).contains(&value).then_some(Self(value))
    }

    /// The level as Java numbers it.
    #[must_use]
    pub fn value(self) -> i32 {
        self.0
    }
}

/// zlib refused a call: Java throws `InternalError` here. Reachable only
/// by changing the level or strategy of a stream that has finished.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DeflateStreamError;

impl std::fmt::Display for DeflateStreamError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("zlib returned Z_STREAM_ERROR (Java throws InternalError)")
    }
}

impl std::error::Error for DeflateStreamError {}

/// `java.util.zip.Deflater`, driven call for call as Java drives zlib.
///
/// The input is copied in by [`Deflater::set_input`]; Java keeps a
/// reference instead, which is the same as long as the caller does not
/// mutate the array between calls.
pub struct Deflater {
    stream: DeflateState,
    level: CompressionLevel,
    strategy: Strategy,
    parameters_changed: bool,
    finish: bool,
    finished: bool,
    input: Vec<u8>,
    input_position: usize,
    bytes_read: u64,
    bytes_written: u64,
}

impl Deflater {
    /// `new Deflater(level, nowrap)` with the default strategy.
    #[must_use]
    pub fn new(level: CompressionLevel, wrapper: Wrapper) -> Self {
        Self {
            stream: DeflateState::new(level.0, Strategy::Default, wrapper == Wrapper::Zlib),
            level,
            strategy: Strategy::Default,
            parameters_changed: false,
            finish: false,
            finished: false,
            input: Vec::new(),
            input_position: 0,
            bytes_read: 0,
            bytes_written: 0,
        }
    }

    /// `setInput(byte[])`: replace the unread input.
    pub fn set_input(&mut self, input: &[u8]) {
        self.input.clear();
        self.input.extend_from_slice(input);
        self.input_position = 0;
    }

    /// `setLevel`: takes effect at the next [`Deflater::deflate`].
    pub fn set_level(&mut self, level: CompressionLevel) {
        if self.level != level {
            self.level = level;
            self.parameters_changed = true;
        }
    }

    /// `setStrategy`: takes effect at the next [`Deflater::deflate`].
    pub fn set_strategy(&mut self, strategy: Strategy) {
        if self.strategy != strategy {
            self.strategy = strategy;
            self.parameters_changed = true;
        }
    }

    /// `needsInput()`: whether all input has been consumed.
    #[must_use]
    pub fn needs_input(&self) -> bool {
        self.input_position == self.input.len()
    }

    /// `finish()`: the input so far is all there is.
    pub fn finish(&mut self) {
        self.finish = true;
    }

    /// `finished()`: whether the end of the stream has been written.
    #[must_use]
    pub fn finished(&self) -> bool {
        self.finished
    }

    /// `deflate(output, 0, output.len(), flush)`: compress into `output`,
    /// returning the number of bytes written.
    pub fn deflate(
        &mut self,
        output: &mut [u8],
        flush: FlushMode,
    ) -> Result<usize, DeflateStreamError> {
        let flush = if self.finish {
            Flush::Finish
        } else {
            match flush {
                FlushMode::None => Flush::None,
                FlushMode::Sync => Flush::Sync,
                FlushMode::Full => Flush::Full,
            }
        };
        let mut buffers = Buffers::new(&self.input[self.input_position..], output);
        let changing_parameters = self.parameters_changed;
        let code = if changing_parameters {
            self.stream
                .params(&mut buffers, self.level.0, self.strategy)
        } else {
            self.stream.deflate(&mut buffers, flush)
        };
        match code {
            ReturnCode::StreamError => return Err(DeflateStreamError),
            ReturnCode::StreamEnd if !changing_parameters => self.finished = true,
            ReturnCode::Ok if changing_parameters => self.parameters_changed = false,
            _ => {}
        }
        let (read, written) = (buffers.read, buffers.written);
        self.input_position += read;
        self.bytes_read += read as u64;
        self.bytes_written += written as u64;
        Ok(written)
    }

    /// `getAdler()`: the Adler-32 of the input so far (zlib wrapper), or 1.
    #[must_use]
    pub fn adler(&self) -> u32 {
        self.stream.adler()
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

    /// `reset()`: start a new stream with the current parameters. Like zlib,
    /// the window's memory carries over.
    pub fn reset(&mut self) {
        self.stream.reset();
        self.finish = false;
        self.finished = false;
        self.input.clear();
        self.input_position = 0;
        self.bytes_read = 0;
        self.bytes_written = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::{CompressionLevel, DeflateStreamError, Deflater, FlushMode, Strategy, Wrapper};

    fn compress_all(level: CompressionLevel, wrapper: Wrapper, input: &[u8]) -> Vec<u8> {
        let mut deflater = Deflater::new(level, wrapper);
        deflater.set_input(input);
        deflater.finish();
        let mut output = Vec::new();
        let mut buffer = [0; 16];
        while !deflater.finished() {
            let count = deflater
                .deflate(&mut buffer, FlushMode::None)
                .expect("deflate");
            output.extend_from_slice(&buffer[..count]);
        }
        output
    }

    #[test]
    fn empty_input_is_a_final_empty_static_block() {
        assert_eq!(
            compress_all(CompressionLevel::BEST_COMPRESSION, Wrapper::Zlib, &[]),
            [0x78, 0xda, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01]
        );
        assert_eq!(
            compress_all(CompressionLevel::DEFAULT, Wrapper::Raw, &[]),
            [0x03, 0x00]
        );
    }

    #[test]
    fn zlib_header_carries_the_level_hint() {
        let header = |value| {
            compress_all(
                CompressionLevel::new(value).expect("level"),
                Wrapper::Zlib,
                b"x",
            )[..2]
                .to_vec()
        };
        assert_eq!(header(0), [0x78, 0x01]);
        assert_eq!(header(1), [0x78, 0x01]);
        assert_eq!(header(5), [0x78, 0x5e]);
        assert_eq!(header(-1), [0x78, 0x9c]);
        assert_eq!(header(9), [0x78, 0xda]);
    }

    #[test]
    fn level_zero_stores_the_input() {
        assert_eq!(
            compress_all(CompressionLevel::NONE, Wrapper::Raw, b"abc"),
            [0x01, 0x03, 0x00, 0xfc, 0xff, b'a', b'b', b'c']
        );
    }

    #[test]
    fn an_empty_output_buffer_writes_nothing() {
        let mut deflater = Deflater::new(CompressionLevel::DEFAULT, Wrapper::Zlib);
        deflater.set_input(b"data");
        assert_eq!(deflater.deflate(&mut [], FlushMode::None), Ok(0));
        assert_eq!(deflater.bytes_read(), 0);
        assert!(!deflater.needs_input());
    }

    #[test]
    fn changing_parameters_after_the_end_is_refused() {
        let mut deflater = Deflater::new(CompressionLevel::DEFAULT, Wrapper::Zlib);
        deflater.set_input(b"data");
        deflater.finish();
        let mut buffer = [0; 64];
        deflater
            .deflate(&mut buffer, FlushMode::None)
            .expect("deflate");
        assert!(deflater.finished());
        deflater.set_strategy(Strategy::HuffmanOnly);
        assert_eq!(
            deflater.deflate(&mut buffer, FlushMode::None),
            Err(DeflateStreamError)
        );
    }

    #[test]
    fn rejects_levels_java_rejects() {
        assert!(CompressionLevel::new(10).is_none());
        assert!(CompressionLevel::new(-2).is_none());
        assert_eq!(CompressionLevel::new(-1), Some(CompressionLevel::DEFAULT));
    }

    #[test]
    fn reset_restarts_the_stream_and_counters() {
        let mut deflater = Deflater::new(CompressionLevel::BEST_SPEED, Wrapper::Zlib);
        deflater.set_input(b"first stream");
        deflater.finish();
        let mut buffer = [0; 64];
        deflater
            .deflate(&mut buffer, FlushMode::None)
            .expect("deflate");
        deflater.reset();
        assert!(!deflater.finished());
        assert_eq!(
            (
                deflater.bytes_read(),
                deflater.bytes_written(),
                deflater.adler()
            ),
            (0, 0, 1)
        );
    }
}
