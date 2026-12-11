//! `java.util.zip.Deflater` over the kept zlib 1.3.1 deflate engine.
//!
//! Spec: `docs/clean-room/spec-java-zip.md` §5. Public references: the Java
//! SE 21 Javadoc of `Deflater` (and its constant field values), RFC 1950/1951
//! and the zlib 1.3.1 manual (`deflate`, `deflateParams`, `deflateReset`).
//! Probe corpus: `tests/fixtures/clean-room/wp6-zip/` (the `deflater`
//! cases) and the black-box vectors in `tests/fixtures/zlib-deflate/`.
//! Written clean-room; no JDK or prior-port source consulted.
//!
//! Deflate output depends on the call sequence — level 0's blocks follow the
//! output space and flushes end blocks — so a caller must replay the Java
//! caller's buffers to get the same bytes.

use std::fmt;

use super::Wrapper;
use super::deflate::{Buffers, DeflateState, Flush, ReturnCode, Strategy};

/// A compression level, `Deflater.DEFAULT_COMPRESSION` (-1) to
/// `Deflater.BEST_COMPRESSION` (9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompressionLevel(i32);

impl CompressionLevel {
    /// `Deflater.DEFAULT_COMPRESSION`: zlib's level 6.
    pub const DEFAULT: Self = Self(-1);
    /// `Deflater.NO_COMPRESSION`.
    pub const NO_COMPRESSION: Self = Self(0);
    /// `Deflater.BEST_SPEED`.
    pub const BEST_SPEED: Self = Self(1);
    /// `Deflater.BEST_COMPRESSION`.
    pub const BEST_COMPRESSION: Self = Self(9);

    /// The level `value`, if Java accepts it (-1 to 9; anything else is an
    /// `IllegalArgumentException`).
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

/// The flush argument of `deflate(b, off, len, flush)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlushMode {
    /// `Deflater.NO_FLUSH`.
    None,
    /// `Deflater.SYNC_FLUSH`.
    Sync,
    /// `Deflater.FULL_FLUSH`.
    Full,
}

/// The engine refused the call in the stream's state: Java throws
/// `java.lang.InternalError: stream error` (a change of compression
/// function or strategy after `finish()` took effect).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeflateStreamError;

impl fmt::Display for DeflateStreamError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("java.lang.InternalError: stream error")
    }
}

impl std::error::Error for DeflateStreamError {}

/// A compressor with `java.util.zip.Deflater`'s call-by-call behaviour.
pub struct Deflater {
    state: DeflateState,
    level: CompressionLevel,
    strategy: Strategy,
    /// A level or strategy set since the last call, applied by the next.
    params_pending: bool,
    input: Vec<u8>,
    consumed: usize,
    finish: bool,
    finished: bool,
    bytes_read: u64,
    bytes_written: u64,
}

impl Deflater {
    /// `new Deflater(level, nowrap)`: [`Wrapper::Raw`] for `nowrap = true`.
    /// The strategy starts as [`Strategy::Default`].
    #[must_use]
    pub fn new(level: CompressionLevel, wrapper: Wrapper) -> Self {
        Self {
            state: DeflateState::new(level.0, Strategy::Default, wrapper == Wrapper::Zlib),
            level,
            strategy: Strategy::Default,
            params_pending: false,
            input: Vec::new(),
            consumed: 0,
            finish: false,
            finished: false,
            bytes_read: 0,
            bytes_written: 0,
        }
    }

    /// `setInput(bytes)`: replaces whatever input is left unconsumed.
    pub fn set_input(&mut self, bytes: &[u8]) {
        self.input.clear();
        self.input.extend_from_slice(bytes);
        self.consumed = 0;
    }

    /// `setLevel(level)`, applied by the next [`deflate`](Self::deflate).
    pub fn set_level(&mut self, level: CompressionLevel) {
        if level != self.level {
            self.level = level;
            self.params_pending = true;
        }
    }

    /// `setStrategy(strategy)`, applied by the next
    /// [`deflate`](Self::deflate).
    pub fn set_strategy(&mut self, strategy: Strategy) {
        if strategy != self.strategy {
            self.strategy = strategy;
            self.params_pending = true;
        }
    }

    /// `finish()`: every later call ends the stream.
    pub fn finish(&mut self) {
        self.finish = true;
    }

    /// `deflate(output, 0, output.len(), flush)`: the number of bytes
    /// written to the front of `output`.
    ///
    /// A call after [`set_level`](Self::set_level) or
    /// [`set_strategy`](Self::set_strategy) changed either makes the change
    /// instead of compressing (zlib's `deflateParams`): when the
    /// compression function or the strategy changes on a stream that has
    /// started, the input given so far is first compressed with the old
    /// settings and the block ended. If that leaves input or output behind,
    /// the change stays pending for the next call.
    ///
    /// # Errors
    ///
    /// [`DeflateStreamError`] for a change after the stream finished.
    pub fn deflate(
        &mut self,
        output: &mut [u8],
        flush: FlushMode,
    ) -> Result<usize, DeflateStreamError> {
        if self.params_pending {
            let mut buffers = Buffers::new(&self.input[self.consumed..], output);
            let code = self.state.params(&mut buffers, self.level.0, self.strategy);
            let (read, written) = (buffers.read, buffers.written);
            self.consumed += read;
            self.bytes_read += read as u64;
            self.bytes_written += written as u64;
            return match code {
                ReturnCode::Ok => {
                    self.params_pending = false;
                    Ok(written)
                }
                ReturnCode::BufferError => Ok(written),
                ReturnCode::StreamEnd | ReturnCode::StreamError => Err(DeflateStreamError),
            };
        }
        let flush = if self.finish {
            Flush::Finish
        } else {
            match flush {
                FlushMode::None => Flush::None,
                FlushMode::Sync => Flush::Sync,
                FlushMode::Full => Flush::Full,
            }
        };
        let mut buffers = Buffers::new(&self.input[self.consumed..], output);
        let code = self.state.deflate(&mut buffers, flush);
        let (read, written) = (buffers.read, buffers.written);
        self.consumed += read;
        self.bytes_read += read as u64;
        self.bytes_written += written as u64;
        match code {
            ReturnCode::StreamEnd => self.finished = true,
            ReturnCode::Ok | ReturnCode::BufferError => {}
            ReturnCode::StreamError => return Err(DeflateStreamError),
        }
        Ok(written)
    }

    /// `finished()`: the end of the stream has been written.
    #[must_use]
    pub fn finished(&self) -> bool {
        self.finished
    }

    /// `needsInput()`: no input is left unconsumed.
    #[must_use]
    pub fn needs_input(&self) -> bool {
        self.input.len() == self.consumed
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

    /// `getAdler()`: the Adler-32 of the input so far (zlib wrapper) or 1.
    #[must_use]
    pub fn adler(&self) -> u32 {
        self.state.adler()
    }

    /// `reset()`: a new stream with the same level and strategy.
    pub fn reset(&mut self) {
        self.state.reset();
        self.input.clear();
        self.consumed = 0;
        self.finish = false;
        self.finished = false;
        self.bytes_read = 0;
        self.bytes_written = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::{CompressionLevel, Deflater, FlushMode};
    use crate::zlib::{Strategy, Wrapper};

    #[test]
    fn levels_outside_minus_one_to_nine_are_refused() {
        assert!(CompressionLevel::new(-2).is_none());
        assert!(CompressionLevel::new(10).is_none());
        assert_eq!(
            CompressionLevel::new(9),
            Some(CompressionLevel::BEST_COMPRESSION)
        );
    }

    #[test]
    fn a_strategy_change_on_a_fresh_stream_consumes_nothing() {
        let mut deflater = Deflater::new(CompressionLevel::DEFAULT, Wrapper::Zlib);
        deflater.set_strategy(Strategy::Filtered);
        deflater.set_input(b"abc");
        let mut output = [0u8; 64];
        assert_eq!(deflater.deflate(&mut output, FlushMode::None), Ok(0));
        assert_eq!(deflater.bytes_read(), 0);
    }

    #[test]
    fn the_zlib_header_follows_the_level() {
        let mut deflater = Deflater::new(CompressionLevel::BEST_COMPRESSION, Wrapper::Zlib);
        deflater.set_input(b"abc");
        deflater.finish();
        let mut output = [0u8; 64];
        let count = deflater.deflate(&mut output, FlushMode::None).unwrap();
        assert!(deflater.finished());
        assert_eq!(&output[..2], &[0x78, 0xda]);
        assert_eq!(deflater.bytes_written(), count as u64);
    }
}
