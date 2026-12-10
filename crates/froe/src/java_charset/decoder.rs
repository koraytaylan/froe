//! The decoding driver (spec §2.2): the `CharsetDecoder.decode(in, out,
//! endOfInput)` contract of the Javadoc over a family's decode loop, with
//! the `REPLACE` and `REPORT` error actions.
//!
//! A family implements [`DecodeLoop`]: it converts as much as it can and
//! stops at the end of the input (or an incomplete sequence), at a full
//! output, or at the start of malformed or unmappable input. The driver
//! adds the rest: the end-of-input rule (what is left once the input has
//! ended is one malformed sequence) and the error action (`REPLACE` writes
//! U+FFFD and skips the sequence; `REPORT` stops there).
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::CoderResult;
use super::legacy::LegacyDecoder;
use super::names::Entry;
use super::table::Table;
use super::utf8::Utf8;
use super::utf16::{Bom16, Utf16};
use super::utf32::{Bom32, Utf32};

/// A family's conversion loop.
pub(crate) trait DecodeLoop {
    /// Converts `input[*read..]` into `output[*written..]`, advancing both
    /// cursors, until the input is used up or holds only the start of a
    /// longer sequence ([`CoderResult::Underflow`]), the next character
    /// does not fit ([`CoderResult::Overflow`]), or an error starts at
    /// `*read` (its kind and length).
    fn decode(
        &mut self,
        input: &[u8],
        read: &mut usize,
        output: &mut [u16],
        written: &mut usize,
    ) -> CoderResult;

    /// Back to the state a new decoder starts in.
    fn reset(&mut self) {}
}

/// How an entry decodes: its family and parameters.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Kind {
    /// A per-byte table (`data/single-byte.tsv`), by its index.
    Table(usize),
    /// UTF-8, or CESU-8 when `true`.
    Utf8 { cesu: bool },
    /// The UTF-16 variants.
    Utf16(Bom16),
    /// The UTF-32 variants.
    Utf32(Bom32),
    /// A family still decoded by the earlier port.
    Legacy,
}

impl Kind {
    /// The family of the charset whose canonical name is `name`.
    pub(crate) fn of(name: &str) -> Self {
        if let Some(index) = super::table::index_of(name) {
            return Self::Table(index);
        }
        match name {
            "UTF-8" => Self::Utf8 { cesu: false },
            "CESU-8" => Self::Utf8 { cesu: true },
            "UTF-16" => Self::Utf16(Bom16::Detect { little: false }),
            "x-UTF-16LE-BOM" => Self::Utf16(Bom16::Detect { little: true }),
            "UTF-16BE" => Self::Utf16(Bom16::Fixed { little: false }),
            "UTF-16LE" => Self::Utf16(Bom16::Fixed { little: true }),
            "UTF-32" => Self::Utf32(Bom32::Detect),
            "UTF-32BE" | "X-UTF-32BE-BOM" => Self::Utf32(Bom32::Own { little: false }),
            "UTF-32LE" | "X-UTF-32LE-BOM" => Self::Utf32(Bom32::Own { little: true }),
            _ => Self::Legacy,
        }
    }
}

enum Engine {
    Native(Box<dyn DecodeLoop>),
    Legacy(LegacyDecoder),
}

/// A charset's decoder with its error action.
pub(crate) struct CharsetDecoder {
    engine: Engine,
    report: bool,
}

/// U+FFFD, every charset's replacement (probed: `names.tsv`).
const REPLACEMENT: u16 = 0xFFFD;

impl CharsetDecoder {
    /// A fresh decoder for `entry`, reporting errors when `report`, else
    /// replacing them.
    pub(super) fn new(entry: &'static Entry, report: bool) -> Self {
        let engine = match entry.kind {
            Kind::Table(index) => Engine::Native(Box::new(Table::get(index))),
            Kind::Utf8 { cesu } => Engine::Native(Box::new(Utf8::new(cesu))),
            Kind::Utf16(bom) => Engine::Native(Box::new(Utf16::new(bom))),
            Kind::Utf32(bom) => Engine::Native(Box::new(Utf32::new(bom))),
            Kind::Legacy => Engine::Legacy(LegacyDecoder::new(entry.name, report)),
        };
        Self { engine, report }
    }

    /// `decode(in, out, endOfInput)` over `input[*read..]` and
    /// `output[*written..]`: underflow once the input is used up (or, short
    /// of its end, holds only an incomplete sequence), overflow once the
    /// output is full, or — reporting — the first error, with `*read` at its
    /// start.
    pub(crate) fn decode(
        &mut self,
        input: &[u8],
        read: &mut usize,
        output: &mut [u16],
        written: &mut usize,
        end_of_input: bool,
    ) -> CoderResult {
        let inner = match &mut self.engine {
            Engine::Legacy(legacy) => {
                return legacy.decode(input, read, output, written, end_of_input);
            }
            Engine::Native(inner) => inner,
        };
        loop {
            let mut result = inner.decode(input, read, output, written);
            if result == CoderResult::Underflow && end_of_input && *read < input.len() {
                result = CoderResult::Malformed(input.len() - *read);
            }
            let length = match result {
                CoderResult::Underflow | CoderResult::Overflow => return result,
                CoderResult::Malformed(length) | CoderResult::Unmappable(length) => length,
            };
            if self.report {
                return result;
            }
            let Some(slot) = output.get_mut(*written) else {
                return CoderResult::Overflow;
            };
            *slot = REPLACEMENT;
            *written += 1;
            *read += length;
        }
    }

    /// `flush(out)`: only a decoder that holds a character back writes
    /// anything.
    pub(crate) fn flush(&mut self, output: &mut [u16], written: &mut usize) -> CoderResult {
        match &mut self.engine {
            Engine::Legacy(legacy) => legacy.flush(output, written),
            Engine::Native(_) => CoderResult::Underflow,
        }
    }

    /// `reset()`: back to the initial state.
    pub(crate) fn reset(&mut self) {
        match &mut self.engine {
            Engine::Legacy(legacy) => legacy.reset(),
            Engine::Native(inner) => inner.reset(),
        }
    }

    /// `CharsetDecoder.decode(ByteBuffer)` (and `new String`) over all of
    /// `bytes`: reset, decode with end-of-input set, flush. The text, or the
    /// first error when reporting.
    pub(crate) fn decode_all(&mut self, bytes: &[u8]) -> Result<Vec<u16>, CoderResult> {
        self.reset();
        let mut output = vec![0; bytes.len() + 16];
        let (mut read, mut written) = (0, 0);
        loop {
            match self.decode(bytes, &mut read, &mut output, &mut written, true) {
                CoderResult::Underflow => break,
                CoderResult::Overflow => output.resize(output.len() * 2, 0),
                error => return Err(error),
            }
        }
        while let CoderResult::Overflow = self.flush(&mut output, &mut written) {
            output.resize(output.len() * 2, 0);
        }
        output.truncate(written);
        Ok(output)
    }
}
