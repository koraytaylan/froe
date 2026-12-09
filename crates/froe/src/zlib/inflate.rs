//! Decompression with the verdicts of zlib 1.3.1 `inflate.c`/`inftrees.c`
//! (the JDK's bundled copy), as `java.util.zip.Inflater` reports them.
//!
//! Decoding a valid stream has only one answer, so this is a direct decoder
//! rather than a port of zlib's table machinery. What *is* reproduced is
//! every place where zlib's answer to a damaged stream is not implied by the
//! format:
//!
//! * which check fails first, with zlib's message for it;
//! * `inflate_table`'s leniency: a code with no symbols at all is accepted
//!   (and every use of it consumes one bit and is then invalid — for the
//!   code-length code, it decodes as length 0), and an incomplete code is
//!   accepted only when its longest length is 1;
//! * how many bits a decision needs before it is made, which decides
//!   between "needs more input" and an error on truncated input;
//! * that a truncated stream still yields every complete symbol before the
//!   cut, and partial stored blocks.

use super::adler32::adler32;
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
    /// The output would exceed the caller's limit (not a zlib verdict).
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

/// How far a whole-input inflate got.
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

/// Why decoding stopped early.
enum Stop {
    Truncated,
    Failed(InflateError),
}

impl From<InflateError> for Stop {
    fn from(error: InflateError) -> Self {
        Self::Failed(error)
    }
}

/// Inflate all of `input` as one stream, as `Inflater(nowrap)` does when
/// given the whole input and unlimited output space; refuses to produce more
/// than `output_limit` bytes.
pub fn inflate(
    input: &[u8],
    wrapper: Wrapper,
    output_limit: usize,
) -> Result<InflateOutcome, InflateError> {
    let mut decoder = Decoder {
        bits: BitReader::new(input),
        output: Vec::new(),
        output_limit,
    };
    let result = match wrapper {
        Wrapper::Zlib => decoder.zlib_stream(),
        Wrapper::Raw => decoder.blocks().map(|()| None),
    };
    match result {
        Ok(Some(dictionary_identifier)) => Ok(InflateOutcome::NeedsDictionary {
            dictionary_identifier,
        }),
        Ok(None) => Ok(InflateOutcome::Finished {
            consumed: decoder.bits.consumed_bytes(),
            output: decoder.output,
        }),
        Err(Stop::Truncated) => Ok(InflateOutcome::NeedsInput {
            output: decoder.output,
        }),
        Err(Stop::Failed(error)) => Err(error),
    }
}

/// Least-significant-bit-first reading, pulling whole bytes only as needed.
struct BitReader<'a> {
    input: &'a [u8],
    position: usize,
}

impl<'a> BitReader<'a> {
    fn new(input: &'a [u8]) -> Self {
        Self { input, position: 0 }
    }

    /// `NEEDBITS(count)`: fail unless `count` more bits are available.
    fn need(&self, count: usize) -> Result<(), Stop> {
        if self.position + count > self.input.len() * 8 {
            Err(Stop::Truncated)
        } else {
            Ok(())
        }
    }

    /// Read `count` (at most 32) bits; checks availability first.
    fn read(&mut self, count: usize) -> Result<u32, Stop> {
        self.need(count)?;
        let mut value = 0u32;
        for shift in 0..count {
            let bit = self.input[(self.position) / 8] >> (self.position % 8) & 1;
            value |= u32::from(bit) << shift;
            self.position += 1;
        }
        Ok(value)
    }

    /// `BYTEBITS`: drop to the next byte boundary.
    fn align_to_byte(&mut self) {
        self.position = self.position.div_ceil(8) * 8;
    }

    fn consumed_bytes(&self) -> usize {
        self.position.div_ceil(8)
    }
}

/// A canonical Huffman code as `inflate_table` accepts it.
struct HuffmanCode {
    /// Number of codes of each length 0..=15.
    counts: [u16; 16],
    /// Symbols ordered by code.
    symbols: Vec<u16>,
    /// The longest length; 0 for a code without symbols.
    max_length: usize,
}

/// Which `inflate_table` call a code comes from: only the code-length code
/// must be complete.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CodeKind {
    CodeLengths,
    LiteralLengths,
    Distances,
}

impl HuffmanCode {
    /// `inflate_table`'s acceptance; `None` where it returns an error.
    fn new(lengths: &[u16], kind: CodeKind) -> Option<Self> {
        let mut counts = [0u16; 16];
        for &length in lengths {
            counts[usize::from(length)] += 1;
        }
        let max_length = (1..16)
            .rev()
            .find(|&length| counts[length] != 0)
            .unwrap_or(0);
        if max_length != 0 {
            let mut left: i32 = 1;
            for &count in &counts[1..] {
                left = (left << 1) - i32::from(count);
                if left < 0 {
                    return None;
                }
            }
            if left > 0 && (kind == CodeKind::CodeLengths || max_length != 1) {
                return None;
            }
        }
        Some(Self::from_lengths(lengths))
    }

    /// The canonical code of `lengths`, which must be acceptable.
    fn from_lengths(lengths: &[u16]) -> Self {
        let mut counts = [0u16; 16];
        for &length in lengths {
            counts[usize::from(length)] += 1;
        }
        counts[0] = 0;
        let max_length = (1..16)
            .rev()
            .find(|&length| counts[length] != 0)
            .unwrap_or(0);
        let mut symbols = Vec::with_capacity(lengths.len());
        for length in 1..16u16 {
            for (symbol, &symbol_length) in lengths.iter().enumerate() {
                if symbol_length == length {
                    symbols.push(symbol as u16);
                }
            }
        }
        Self {
            counts,
            symbols,
            max_length,
        }
    }

    /// Decode one symbol; `None` for an invalid code. A code without
    /// symbols consumes one bit, like zlib's invalid-marker table.
    fn decode(&self, bits: &mut BitReader) -> Result<Option<u16>, Stop> {
        if self.max_length == 0 {
            bits.read(1)?;
            return Ok(None);
        }
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for length in 1..=self.max_length {
            code |= bits.read(1)? as i32;
            let count = i32::from(self.counts[length]);
            if code - first < count {
                return Ok(Some(self.symbols[(index + code - first) as usize]));
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Ok(None)
    }
}

/// Base lengths for length symbols 257..285.
const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
/// Extra bits for length symbols 257..285.
const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
/// Base distances for distance symbols 0..29.
const DISTANCE_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
/// Extra bits for distance symbols 0..29.
const DISTANCE_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
/// The order of the code-length code lengths in a dynamic header.
const CODE_LENGTH_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

struct Decoder<'a> {
    bits: BitReader<'a>,
    output: Vec<u8>,
    output_limit: usize,
}

impl Decoder<'_> {
    /// Header, blocks and trailer of a zlib stream; `Some` with the
    /// dictionary identifier when the header asks for a dictionary.
    fn zlib_stream(&mut self) -> Result<Option<u32>, Stop> {
        let header = self.bits.read(16)?;
        let (method_and_info, flags) = (header & 0xff, header >> 8);
        if ((method_and_info << 8) + flags) % 31 != 0 {
            return Err(InflateError::IncorrectHeaderCheck.into());
        }
        if method_and_info & 0x0f != 8 {
            return Err(InflateError::UnknownCompressionMethod.into());
        }
        if (method_and_info >> 4) + 8 > 15 {
            return Err(InflateError::InvalidWindowSize.into());
        }
        if flags & 0x20 != 0 {
            let identifier = self.bits.read(32)?;
            return Ok(Some(identifier.swap_bytes()));
        }
        self.blocks()?;
        self.bits.align_to_byte();
        let check = self.bits.read(32)?.swap_bytes();
        if check != adler32(1, &self.output) {
            return Err(InflateError::IncorrectDataCheck.into());
        }
        Ok(None)
    }

    /// Deflate blocks up to and including the last; ends byte-aligned.
    fn blocks(&mut self) -> Result<(), Stop> {
        loop {
            let header = self.bits.read(3)?;
            let last = header & 1 == 1;
            match header >> 1 {
                0 => self.stored_block()?,
                1 => self.fixed_block()?,
                2 => self.dynamic_block()?,
                _ => return Err(InflateError::InvalidBlockType.into()),
            }
            if last {
                self.bits.align_to_byte();
                return Ok(());
            }
        }
    }

    fn stored_block(&mut self) -> Result<(), Stop> {
        self.bits.align_to_byte();
        let lengths = self.bits.read(32)?;
        if lengths & 0xffff != (lengths >> 16) ^ 0xffff {
            return Err(InflateError::InvalidStoredBlockLengths.into());
        }
        let length = (lengths & 0xffff) as usize;
        let start = self.bits.position / 8;
        let available = (self.bits.input.len() - start).min(length);
        self.reserve(available)?;
        self.output
            .extend_from_slice(&self.bits.input[start..start + available]);
        self.bits.position += available * 8;
        if available < length {
            return Err(Stop::Truncated);
        }
        Ok(())
    }

    fn fixed_block(&mut self) -> Result<(), Stop> {
        let mut lengths = [0u16; 288 + 32];
        for (symbol, length) in lengths[..288].iter_mut().enumerate() {
            *length = match symbol {
                144..=255 => 9,
                256..=279 => 7,
                _ => 8,
            };
        }
        lengths[288..].fill(5);
        let literal = HuffmanCode::from_lengths(&lengths[..288]);
        let distance = HuffmanCode::from_lengths(&lengths[288..]);
        self.codes(&literal, &distance)
    }

    fn dynamic_block(&mut self) -> Result<(), Stop> {
        let literal_count = self.bits.read(5)? as usize + 257;
        let distance_count = self.bits.read(5)? as usize + 1;
        let code_length_count = self.bits.read(4)? as usize + 4;
        if literal_count > 286 || distance_count > 30 {
            return Err(InflateError::TooManyLengthOrDistanceSymbols.into());
        }
        let mut code_lengths = [0u16; 19];
        for &symbol in &CODE_LENGTH_ORDER[..code_length_count] {
            code_lengths[symbol] = self.bits.read(3)? as u16;
        }
        let code_length_code = HuffmanCode::new(&code_lengths, CodeKind::CodeLengths)
            .ok_or(InflateError::InvalidCodeLengthsSet)?;
        let lengths = self.code_lengths(&code_length_code, literal_count + distance_count)?;
        if lengths[256] == 0 {
            return Err(InflateError::MissingEndOfBlock.into());
        }
        let literal = HuffmanCode::new(&lengths[..literal_count], CodeKind::LiteralLengths)
            .ok_or(InflateError::InvalidLiteralLengthsSet)?;
        let distance = HuffmanCode::new(&lengths[literal_count..], CodeKind::Distances)
            .ok_or(InflateError::InvalidDistancesSet)?;
        self.codes(&literal, &distance)
    }

    /// The run-length coded literal/length and distance code lengths.
    fn code_lengths(&mut self, code: &HuffmanCode, total: usize) -> Result<Vec<u16>, Stop> {
        let mut lengths = Vec::with_capacity(total);
        while lengths.len() < total {
            // A code-length code without symbols decodes every symbol as 0.
            let symbol = code.decode(&mut self.bits)?.unwrap_or(0);
            let (length, repeat) = match symbol {
                0..=15 => {
                    lengths.push(symbol);
                    continue;
                }
                16 => {
                    let repeat = 3 + self.bits.read(2)? as usize;
                    let previous = *lengths.last().ok_or(InflateError::InvalidBitLengthRepeat)?;
                    (previous, repeat)
                }
                17 => (0, 3 + self.bits.read(3)? as usize),
                _ => (0, 11 + self.bits.read(7)? as usize),
            };
            if lengths.len() + repeat > total {
                return Err(InflateError::InvalidBitLengthRepeat.into());
            }
            lengths.resize(lengths.len() + repeat, length);
        }
        Ok(lengths)
    }

    /// Literals and matches up to the end-of-block code.
    fn codes(&mut self, literal: &HuffmanCode, distance: &HuffmanCode) -> Result<(), Stop> {
        loop {
            let symbol = literal
                .decode(&mut self.bits)?
                .ok_or(InflateError::InvalidLiteralLengthCode)?;
            match symbol {
                0..=255 => {
                    self.reserve(1)?;
                    self.output.push(symbol as u8);
                }
                256 => return Ok(()),
                257..=285 => self.copy_match(symbol as usize - 257, distance)?,
                _ => return Err(InflateError::InvalidLiteralLengthCode.into()),
            }
        }
    }

    fn copy_match(&mut self, length_index: usize, distance: &HuffmanCode) -> Result<(), Stop> {
        let length = usize::from(LENGTH_BASE[length_index])
            + self.bits.read(usize::from(LENGTH_EXTRA[length_index]))? as usize;
        let symbol = distance
            .decode(&mut self.bits)?
            .filter(|&symbol| symbol < 30)
            .ok_or(InflateError::InvalidDistanceCode)? as usize;
        let offset = usize::from(DISTANCE_BASE[symbol])
            + self.bits.read(usize::from(DISTANCE_EXTRA[symbol]))? as usize;
        if offset > self.output.len() {
            return Err(InflateError::InvalidDistanceTooFarBack.into());
        }
        self.reserve(length)?;
        let start = self.output.len() - offset;
        for index in 0..length {
            let byte = self.output[start + index];
            self.output.push(byte);
        }
        Ok(())
    }

    fn reserve(&self, additional: usize) -> Result<(), Stop> {
        if self.output.len() + additional > self.output_limit {
            Err(InflateError::OutputLimitExceeded {
                limit: self.output_limit,
            }
            .into())
        } else {
            Ok(())
        }
    }
}
