//! The deflate stream: a port of zlib 1.3.1 `deflate.c` as bundled in the
//! image's JDK (`src/java.base/share/native/libzip/zlib/deflate.c`, jdk21u
//! tag `jdk-21.0.10+7`), restricted to what `java.util.zip.Deflater` can
//! reach.
//!
//! Java always initializes with `windowBits` 15 (negated for `nowrap`) and
//! `memLevel` 8 (`Deflater.c`, `DEF_MEM_LEVEL`), so the window, hash and
//! symbol-buffer sizes are constants here. Java exposes only the strategies
//! `DEFAULT`, `FILTERED` and `HUFFMAN_ONLY` and the flushes `NO_FLUSH`,
//! `SYNC_FLUSH`, `FULL_FLUSH` and (through `finish()`) `Z_FINISH`; zlib's
//! `Z_BLOCK` is reachable through `deflateParams`. `Z_RLE`, `Z_FIXED`,
//! `Z_PARTIAL_FLUSH`, gzip wrapping and preset dictionaries are not reachable
//! from the paths ported here and are left out.
//!
//! The port keeps zlib's memory model where it can be observed: the window is
//! one buffer that survives `deflateReset`, with the same high-water zeroing,
//! because the match finder reads a little past the input.

mod compress;
mod stored;
mod window;

use super::adler32::adler32;
use super::trees::{BlockBuilder, PendingOutput};

/// `w_bits`: Java always passes 15.
const WINDOW_BITS: usize = 15;
/// `w_size`.
const WINDOW_SIZE: usize = 1 << WINDOW_BITS;
/// `w_mask`.
const WINDOW_MASK: usize = WINDOW_SIZE - 1;
/// `hash_bits`: `memLevel` 8 plus 7.
const HASH_BITS: usize = 15;
/// `hash_size`.
const HASH_SIZE: usize = 1 << HASH_BITS;
/// `hash_mask`.
const HASH_MASK: usize = HASH_SIZE - 1;
/// `hash_shift`: `(hash_bits + MIN_MATCH - 1) / MIN_MATCH`.
const HASH_SHIFT: usize = 5;
/// `lit_bufsize`: `1 << (memLevel + 6)`.
const LITERAL_BUFFER_SIZE: usize = 1 << 14;
/// `pending_buf_size`: `lit_bufsize * 4`.
const PENDING_BUFFER_SIZE: usize = LITERAL_BUFFER_SIZE * 4;
/// The zlib header's preset-dictionary flag is never set: no dictionary.
const DEFLATED: u32 = 8;

/// A flush request as zlib numbers it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Flush {
    /// `Z_NO_FLUSH`.
    None = 0,
    /// `Z_SYNC_FLUSH`.
    Sync = 2,
    /// `Z_FULL_FLUSH`.
    Full = 3,
    /// `Z_FINISH`.
    Finish = 4,
    /// `Z_BLOCK`, issued by `deflateParams`.
    Block = 5,
}

/// `RANK`: orders flushes, with `Z_BLOCK` between none and partial.
fn rank(flush: i32) -> i32 {
    flush * 2 - if flush > 4 { 9 } else { 0 }
}

/// The deflate strategies `java.util.zip.Deflater` accepts.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Strategy {
    /// `Deflater.DEFAULT_STRATEGY` (`Z_DEFAULT_STRATEGY`).
    Default,
    /// `Deflater.FILTERED` (`Z_FILTERED`): short matches are discarded.
    Filtered,
    /// `Deflater.HUFFMAN_ONLY` (`Z_HUFFMAN_ONLY`): literals only.
    HuffmanOnly,
}

/// zlib return codes the ported paths can produce.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ReturnCode {
    /// `Z_OK`.
    Ok,
    /// `Z_STREAM_END`.
    StreamEnd,
    /// `Z_BUF_ERROR`: no progress was possible.
    BufferError,
    /// `Z_STREAM_ERROR`: the call was not valid in the stream's state.
    StreamError,
}

/// `INIT_STATE`, `BUSY_STATE` and `FINISH_STATE`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Init,
    Busy,
    Finish,
}

/// `block_state`: how far a compression function got.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockState {
    NeedMore,
    BlockDone,
    FinishStarted,
    FinishDone,
}

/// One row of `configuration_table`.
struct Configuration {
    good_length: usize,
    max_lazy: usize,
    nice_length: usize,
    max_chain: usize,
    function: CompressFunction,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CompressFunction {
    Stored,
    Fast,
    Slow,
}

const fn configuration(
    good_length: usize,
    max_lazy: usize,
    nice_length: usize,
    max_chain: usize,
    function: CompressFunction,
) -> Configuration {
    Configuration {
        good_length,
        max_lazy,
        nice_length,
        max_chain,
        function,
    }
}

/// `configuration_table` of zlib 1.3.1, indexed by level.
const CONFIGURATIONS: [Configuration; 10] = [
    configuration(0, 0, 0, 0, CompressFunction::Stored),
    configuration(4, 4, 8, 4, CompressFunction::Fast),
    configuration(4, 5, 16, 8, CompressFunction::Fast),
    configuration(4, 6, 32, 32, CompressFunction::Fast),
    configuration(4, 4, 16, 16, CompressFunction::Slow),
    configuration(8, 16, 32, 32, CompressFunction::Slow),
    configuration(8, 16, 128, 128, CompressFunction::Slow),
    configuration(8, 32, 128, 256, CompressFunction::Slow),
    configuration(32, 128, 258, 1024, CompressFunction::Slow),
    configuration(32, 258, 258, 4096, CompressFunction::Slow),
];

/// The caller's buffers for one call: `next_in`/`avail_in` and
/// `next_out`/`avail_out` of a `z_stream`.
pub(crate) struct Buffers<'a> {
    pub(crate) input: &'a [u8],
    pub(crate) read: usize,
    pub(crate) output: &'a mut [u8],
    pub(crate) written: usize,
}

impl<'a> Buffers<'a> {
    pub(crate) fn new(input: &'a [u8], output: &'a mut [u8]) -> Self {
        Self {
            input,
            read: 0,
            output,
            written: 0,
        }
    }

    fn available_input(&self) -> usize {
        self.input.len() - self.read
    }

    fn available_output(&self) -> usize {
        self.output.len() - self.written
    }
}

/// `deflate_state` together with the stream fields deflate keeps across
/// calls (`adler`, `total_in`, `total_out`).
pub(crate) struct DeflateState {
    adler: u32,
    total_in: u64,
    total_out: u64,
    status: Status,
    /// 1 for the zlib wrapper, 0 for raw deflate, -1 once the zlib trailer
    /// has been written.
    wrap: i32,
    last_flush: i32,
    pending: PendingOutput,
    window: Vec<u8>,
    prev: Vec<u16>,
    head: Vec<u16>,
    insert_hash: usize,
    block_start: i64,
    match_length: usize,
    previous_match: usize,
    match_available: bool,
    string_start: usize,
    match_start: usize,
    lookahead: usize,
    previous_length: usize,
    max_chain_length: usize,
    max_lazy_match: usize,
    good_match: usize,
    nice_match: usize,
    level: i32,
    strategy: Strategy,
    blocks: BlockBuilder,
    /// In stored mode, the number of hash slides owed (0, 1, or 2 = clear).
    matches: u32,
    insert: usize,
    high_water: usize,
}

impl DeflateState {
    /// `deflateInit2(level, Z_DEFLATED, ±15, 8, strategy)`; `level` must be
    /// -1 to 9.
    pub(crate) fn new(level: i32, strategy: Strategy, zlib_wrapper: bool) -> Self {
        let level = if level == -1 { 6 } else { level };
        let mut state = Self {
            adler: 1,
            total_in: 0,
            total_out: 0,
            status: Status::Init,
            wrap: i32::from(zlib_wrapper),
            last_flush: -2,
            pending: PendingOutput::new(PENDING_BUFFER_SIZE),
            window: vec![0; 2 * WINDOW_SIZE],
            prev: vec![0; WINDOW_SIZE],
            head: vec![0; HASH_SIZE],
            insert_hash: 0,
            block_start: 0,
            match_length: 0,
            previous_match: 0,
            match_available: false,
            string_start: 0,
            match_start: 0,
            lookahead: 0,
            previous_length: 0,
            max_chain_length: 0,
            max_lazy_match: 0,
            good_match: 0,
            nice_match: 0,
            level,
            strategy,
            blocks: BlockBuilder::new(LITERAL_BUFFER_SIZE),
            matches: 0,
            insert: 0,
            high_water: 0,
        };
        state.reset();
        state
    }

    /// `deflateReset`: `deflateResetKeep` then `lm_init`. The window and
    /// its high-water mark survive, as in zlib.
    pub(crate) fn reset(&mut self) {
        self.total_in = 0;
        self.total_out = 0;
        self.pending.reset();
        if self.wrap < 0 {
            self.wrap = -self.wrap;
        }
        self.status = Status::Init;
        self.adler = 1;
        self.last_flush = -2;
        self.blocks.init_block();
        self.matches = 0;
        self.clear_hash();
        self.apply_configuration();
        self.string_start = 0;
        self.block_start = 0;
        self.lookahead = 0;
        self.insert = 0;
        self.match_length = 2;
        self.previous_length = 2;
        self.match_available = false;
        self.insert_hash = 0;
    }

    fn apply_configuration(&mut self) {
        let configuration = &CONFIGURATIONS[self.level as usize];
        self.max_lazy_match = configuration.max_lazy;
        self.good_match = configuration.good_length;
        self.nice_match = configuration.nice_length;
        self.max_chain_length = configuration.max_chain;
    }

    /// `strm->adler`: the Adler-32 of the input so far (zlib wrapper) or 1.
    pub(crate) fn adler(&self) -> u32 {
        self.adler
    }

    /// `deflateParams`: change level and strategy, flushing with `Z_BLOCK`
    /// first when the compression function or strategy changes.
    pub(crate) fn params(
        &mut self,
        buffers: &mut Buffers,
        level: i32,
        strategy: Strategy,
    ) -> ReturnCode {
        let level = if level == -1 { 6 } else { level };
        let function = CONFIGURATIONS[self.level as usize].function;
        if (strategy != self.strategy || function != CONFIGURATIONS[level as usize].function)
            && self.last_flush != -2
        {
            if self.deflate(buffers, Flush::Block) == ReturnCode::StreamError {
                return ReturnCode::StreamError;
            }
            let unflushed =
                (self.string_start as i64 - self.block_start) as u64 + self.lookahead as u64;
            if buffers.available_input() != 0 || unflushed != 0 {
                return ReturnCode::BufferError;
            }
        }
        if self.level != level {
            if self.level == 0 && self.matches != 0 {
                if self.matches == 1 {
                    self.slide_hash();
                } else {
                    self.clear_hash();
                }
                self.matches = 0;
            }
            self.level = level;
            self.apply_configuration();
        }
        self.strategy = strategy;
        ReturnCode::Ok
    }

    /// `deflate(strm, flush)`.
    pub(crate) fn deflate(&mut self, buffers: &mut Buffers, flush: Flush) -> ReturnCode {
        if self.status == Status::Finish && flush != Flush::Finish {
            return ReturnCode::StreamError;
        }
        if buffers.available_output() == 0 {
            return ReturnCode::BufferError;
        }
        let old_flush = self.last_flush;
        self.last_flush = flush as i32;
        if self.pending.length != 0 {
            self.flush_pending(buffers);
            if buffers.available_output() == 0 {
                self.last_flush = -1;
                return ReturnCode::Ok;
            }
        } else if buffers.available_input() == 0
            && rank(flush as i32) <= rank(old_flush)
            && flush != Flush::Finish
        {
            return ReturnCode::BufferError;
        }
        if self.status == Status::Finish && buffers.available_input() != 0 {
            return ReturnCode::BufferError;
        }
        if self.status == Status::Init && self.wrap == 0 {
            self.status = Status::Busy;
        }
        if self.status == Status::Init {
            self.write_zlib_header();
            self.flush_pending(buffers);
            if self.pending.length != 0 {
                self.last_flush = -1;
                return ReturnCode::Ok;
            }
        }
        if (buffers.available_input() != 0
            || self.lookahead != 0
            || (flush != Flush::None && self.status != Status::Finish))
            && let Some(code) = self.compress_and_flush(buffers, flush)
        {
            return code;
        }
        if flush != Flush::Finish {
            return ReturnCode::Ok;
        }
        if self.wrap <= 0 {
            return ReturnCode::StreamEnd;
        }
        self.pending.put_short_msb(self.adler >> 16);
        self.pending.put_short_msb(self.adler & 0xffff);
        self.flush_pending(buffers);
        self.wrap = -self.wrap;
        if self.pending.length == 0 {
            ReturnCode::StreamEnd
        } else {
            ReturnCode::Ok
        }
    }

    /// The zlib header (RFC 1950) with the level hint zlib derives.
    fn write_zlib_header(&mut self) {
        let mut header = (DEFLATED + ((WINDOW_BITS as u32 - 8) << 4)) << 8;
        let level_flags = if self.strategy == Strategy::HuffmanOnly || self.level < 2 {
            0
        } else if self.level < 6 {
            1
        } else if self.level == 6 {
            2
        } else {
            3
        };
        header |= level_flags << 6;
        header += 31 - (header % 31);
        self.pending.put_short_msb(header);
        self.adler = 1;
        self.status = Status::Busy;
    }

    /// Run the compression function and complete a flush it finished.
    /// Returns the code to return early with, if any.
    fn compress_and_flush(&mut self, buffers: &mut Buffers, flush: Flush) -> Option<ReturnCode> {
        let block_state = if self.level == 0 {
            self.deflate_stored(buffers, flush)
        } else if self.strategy == Strategy::HuffmanOnly {
            self.deflate_huffman(buffers, flush)
        } else if CONFIGURATIONS[self.level as usize].function == CompressFunction::Fast {
            self.deflate_fast(buffers, flush)
        } else {
            self.deflate_slow(buffers, flush)
        };
        if matches!(
            block_state,
            BlockState::FinishStarted | BlockState::FinishDone
        ) {
            self.status = Status::Finish;
        }
        if matches!(
            block_state,
            BlockState::NeedMore | BlockState::FinishStarted
        ) {
            if buffers.available_output() == 0 {
                self.last_flush = -1;
            }
            return Some(ReturnCode::Ok);
        }
        if block_state == BlockState::BlockDone {
            if flush != Flush::Block {
                self.pending.stored_block(&[], false);
                if flush == Flush::Full {
                    self.clear_hash();
                    if self.lookahead == 0 {
                        self.string_start = 0;
                        self.block_start = 0;
                        self.insert = 0;
                    }
                }
            }
            self.flush_pending(buffers);
            if buffers.available_output() == 0 {
                self.last_flush = -1;
                return Some(ReturnCode::Ok);
            }
        }
        None
    }

    /// `flush_pending`: hand as much pending output to the caller as fits.
    fn flush_pending(&mut self, buffers: &mut Buffers) {
        self.pending.flush_bits();
        let length = self.pending.length.min(buffers.available_output());
        if length == 0 {
            return;
        }
        let start = self.pending.start;
        buffers.output[buffers.written..buffers.written + length]
            .copy_from_slice(&self.pending.buffer[start..start + length]);
        buffers.written += length;
        self.pending.start += length;
        self.total_out += length as u64;
        self.pending.length -= length;
        if self.pending.length == 0 {
            self.pending.start = 0;
        }
    }

    /// `read_buf` into the window at `at`: up to `size` bytes, updating the
    /// Adler-32 under the zlib wrapper.
    fn read_into_window(&mut self, buffers: &mut Buffers, at: usize, size: usize) -> usize {
        let length = buffers.available_input().min(size);
        if length == 0 {
            return 0;
        }
        let source = &buffers.input[buffers.read..buffers.read + length];
        self.window[at..at + length].copy_from_slice(source);
        if self.wrap == 1 {
            self.adler = adler32(self.adler, source);
        }
        buffers.read += length;
        self.total_in += length as u64;
        length
    }

    /// `read_buf` straight into the caller's output, as `deflate_stored`
    /// does; does not advance the output cursor.
    fn read_into_output(&mut self, buffers: &mut Buffers, length: usize) {
        let source = &buffers.input[buffers.read..buffers.read + length];
        buffers.output[buffers.written..buffers.written + length].copy_from_slice(source);
        if self.wrap == 1 {
            self.adler = adler32(self.adler, source);
        }
        buffers.read += length;
        self.total_in += length as u64;
    }

    /// `FLUSH_BLOCK_ONLY`: emit the current block and hand it out.
    fn flush_block_only(&mut self, buffers: &mut Buffers, last: bool) {
        let stored_length = (self.string_start as i64 - self.block_start) as u64;
        let stored = (self.block_start >= 0)
            .then(|| &self.window[self.block_start as usize..self.string_start]);
        self.blocks
            .flush_block(&mut self.pending, stored, stored_length, self.level, last);
        // `_tr_flush_block` ends with `init_block`, which clears `matches`.
        self.matches = 0;
        self.block_start = self.string_start as i64;
        self.flush_pending(buffers);
    }

    /// `FLUSH_BLOCK`: as [`Self::flush_block_only`], then the state to
    /// return when the output is full.
    fn flush_block(&mut self, buffers: &mut Buffers, last: bool) -> Option<BlockState> {
        self.flush_block_only(buffers, last);
        (buffers.available_output() == 0).then_some(if last {
            BlockState::FinishStarted
        } else {
            BlockState::NeedMore
        })
    }

    /// The end of every compression function once the input is exhausted
    /// and a flush was requested.
    fn finish_compression(&mut self, buffers: &mut Buffers, flush: Flush) -> BlockState {
        if flush == Flush::Finish {
            return self
                .flush_block(buffers, true)
                .unwrap_or(BlockState::FinishDone);
        }
        if self.blocks.has_symbols()
            && let Some(state) = self.flush_block(buffers, false)
        {
            return state;
        }
        BlockState::BlockDone
    }
}
