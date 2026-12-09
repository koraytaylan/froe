//! A raw (`nowrap`) inflater that behaves, call by call, as the zlib
//! 1.3.1 the image's JDK bundles behaves behind `java.util.zip.Inflater`.
//!
//! `FlateFilter` keeps the output of every `inflate` call that returned and
//! loses the output of the call that threw, so the port needs zlib's exact
//! call boundaries, not just its decoded bytes. This is zlib's `inflate.c`
//! state machine (the slow path: `inflate_fast` decodes the same symbols
//! in the same order and stops at the same points) restricted to raw
//! streams: a call stops when it needs a bit the input does not have, when
//! it must write a byte and the output is full, at the end of the last
//! block, or at an error. Huffman decoding is canonical, bit by bit; it
//! needs exactly the bits zlib's tables need, including the one-bit invalid
//! entries zlib builds for an empty or a single-code table.

/// Where the state machine is, as zlib's `inflate_mode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// `TYPE`/`TYPEDO`: a block header next.
    Type,
    /// `STORED`: a stored block's lengths next.
    Stored,
    /// `COPY`: copying a stored block.
    Copy,
    /// `TABLE`: a dynamic block's counts next.
    Table,
    /// `LENLENS`: the code-length code lengths.
    LengthLengths,
    /// `CODELENS`: the literal/length and distance code lengths.
    CodeLengths,
    /// `LEN`: a literal/length code next.
    Length,
    /// `LENEXT`: the length's extra bits.
    LengthExtra,
    /// `DIST`: a distance code next.
    Distance,
    /// `DISTEXT`: the distance's extra bits.
    DistanceExtra,
    /// `MATCH`: copying a match.
    Match,
    /// `LIT`: writing a literal.
    Literal,
    /// `DONE`: the last block ended.
    Done,
}

/// How an `inflate` call ended without an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stop {
    /// It needs more input (or more output room): `Z_OK`/`Z_BUF_ERROR`.
    Paused,
    /// The last block ended: `Z_STREAM_END`.
    StreamEnd,
}

/// The lengths' base values, zlib's `lbase` (codes 257–285).
const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
/// The lengths' extra bit counts.
const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
/// The distances' base values, zlib's `dbase` (codes 0–29).
const DISTANCE_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
/// The distances' extra bit counts.
const DISTANCE_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
/// The order code-length code lengths are sent in.
const CODE_LENGTH_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// Which table `inflate_table` builds: only the code-length code must be
/// complete.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TableKind {
    /// `CODES`.
    CodeLengths,
    /// `LENS` or `DISTS`.
    LengthsOrDistances,
}

/// A canonical Huffman code.
#[derive(Clone, Debug, Default)]
struct Huffman {
    /// The number of codes of each length, 0–15.
    counts: [u16; 16],
    /// The symbols, ordered by code.
    symbols: Vec<u16>,
    /// The longest code length; 0 for a code without symbols.
    longest: usize,
}

/// What decoding one code found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Decoded {
    /// A symbol.
    Symbol(u16),
    /// zlib's invalid-code marker (`op` 64).
    Invalid,
}

impl Huffman {
    /// `inflate_table`: the code for `lengths`, or `None` for an
    /// over-subscribed code or an incomplete one zlib refuses.
    fn build(lengths: &[u16], kind: TableKind) -> Option<Self> {
        let mut counts = [0_u16; 16];
        for &length in lengths {
            counts[usize::from(length)] += 1;
        }
        let longest = (1..16)
            .rev()
            .find(|&length| counts[length] != 0)
            .unwrap_or(0);
        if longest != 0 {
            let mut left: i32 = 1;
            for &count in &counts[1..] {
                left <<= 1;
                left -= i32::from(count);
                if left < 0 {
                    return None;
                }
            }
            if left > 0 && (kind == TableKind::CodeLengths || longest != 1) {
                return None;
            }
        }
        let mut offsets = [0_usize; 16];
        for length in 1..15 {
            offsets[length + 1] = offsets[length] + usize::from(counts[length]);
        }
        let mut symbols = vec![0_u16; lengths.iter().filter(|&&length| length != 0).count()];
        for (symbol, &length) in lengths.iter().enumerate() {
            if length != 0 {
                let slot = &mut offsets[usize::from(length)];
                symbols[*slot] = u16::try_from(symbol).unwrap_or(u16::MAX);
                *slot += 1;
            }
        }
        counts[0] = 0;
        Some(Self {
            counts,
            symbols,
            longest,
        })
    }

    /// The fixed literal/length code (288 symbols, 286 and 287 included).
    fn fixed_lengths() -> Self {
        let mut lengths = [0_u16; 288];
        for (symbol, length) in lengths.iter_mut().enumerate() {
            *length = match symbol {
                0..=143 | 280..=287 => 8,
                144..=255 => 9,
                _ => 7,
            };
        }
        Self::build(&lengths, TableKind::LengthsOrDistances).unwrap_or_default()
    }

    /// The fixed distance code (32 symbols, 30 and 31 included).
    fn fixed_distances() -> Self {
        Self::build(&[5_u16; 32], TableKind::LengthsOrDistances).unwrap_or_default()
    }
}

/// The input bits of the stream, least significant bit first.
struct Bits<'a> {
    /// The input this call may read: everything handed to the inflater so
    /// far.
    data: &'a [u8],
}

impl Bits<'_> {
    /// Whether `count` bits from `position` are available.
    fn has(&self, position: usize, count: usize) -> bool {
        position + count <= self.data.len() * 8
    }

    /// The `count` bits at `position` (the caller checked [`Self::has`]).
    fn get(&self, position: usize, count: usize) -> u32 {
        let mut value = 0_u32;
        for index in 0..count {
            let bit = position + index;
            let byte = self.data[bit / 8];
            value |= u32::from((byte >> (bit % 8)) & 1) << index;
        }
        value
    }

    /// Decodes one code at `position`: the result and its bit length, or
    /// `None` when the input ends first.
    fn decode(&self, position: usize, table: &Huffman) -> Option<(Decoded, usize)> {
        if table.longest == 0 {
            return self.has(position, 1).then_some((Decoded::Invalid, 1));
        }
        let (mut code, mut first, mut index) = (0_i32, 0_i32, 0_i32);
        for length in 1..=table.longest {
            if !self.has(position, length) {
                return None;
            }
            code |= i32::from(u8::from(self.get(position + length - 1, 1) == 1));
            let count = i32::from(table.counts[length]);
            if code - first < count {
                let slot = usize::try_from(index + code - first).unwrap_or(0);
                return Some((Decoded::Symbol(table.symbols[slot]), length));
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Some((Decoded::Invalid, table.longest))
    }
}

/// zlib's inflate state for one raw stream.
pub(super) struct Inflater {
    /// The state machine's position.
    mode: Mode,
    /// Bits consumed so far.
    position: usize,
    /// Whether the current block is the last.
    last: bool,
    /// The pending length (stored block or match), or the literal.
    length: usize,
    /// The pending match distance.
    offset: usize,
    /// Extra bits still to read.
    extra: usize,
    /// Literal/length code lengths in a dynamic header.
    length_count: usize,
    /// Distance code lengths in a dynamic header.
    distance_count: usize,
    /// Code-length code lengths in a dynamic header.
    code_count: usize,
    /// Code lengths read so far.
    have: usize,
    /// The code lengths being read.
    lengths: [u16; 320],
    /// The code-length code.
    code_lengths: Huffman,
    /// The literal/length code.
    literals: Huffman,
    /// The distance code.
    distances: Huffman,
    /// Everything written so far (the window is its tail).
    pub(super) output: Vec<u8>,
}

/// One call's end: how it stopped, or zlib's error message.
pub(super) type CallResult = Result<Stop, &'static str>;

impl Inflater {
    /// `inflateInit2(-15)`.
    pub(super) fn new() -> Self {
        Self {
            mode: Mode::Type,
            position: 0,
            last: false,
            length: 0,
            offset: 0,
            extra: 0,
            length_count: 0,
            distance_count: 0,
            code_count: 0,
            have: 0,
            lengths: [0; 320],
            code_lengths: Huffman::default(),
            literals: Huffman::default(),
            distances: Huffman::default(),
            output: Vec::new(),
        }
    }

    /// One `inflate(Z_PARTIAL_FLUSH)` call over `data` (every input byte
    /// handed over so far), writing at most `room` bytes to
    /// [`Self::output`].
    pub(super) fn inflate(&mut self, data: &[u8], room: usize) -> CallResult {
        let bits = Bits { data };
        let limit = self.output.len() + room;
        loop {
            let progressed = match self.mode {
                Mode::Type => self.block_header(&bits),
                Mode::Stored => self.stored_header(&bits),
                Mode::Copy => self.copy_stored(&bits, limit),
                Mode::Table => self.table_header(&bits),
                Mode::LengthLengths => self.length_lengths(&bits),
                Mode::CodeLengths => self.code_lengths(&bits),
                Mode::Length => self.length_code(&bits),
                Mode::LengthExtra => self.length_extra(&bits),
                Mode::Distance => self.distance_code(&bits),
                Mode::DistanceExtra => self.distance_extra(&bits),
                Mode::Match => self.copy_match(limit, room),
                Mode::Literal => self.literal(limit),
                Mode::Done => return Ok(Stop::StreamEnd),
            }?;
            if !progressed {
                return Ok(Stop::Paused);
            }
        }
    }

    /// `TYPEDO`: the next block header, or the end after the last block.
    fn block_header(&mut self, bits: &Bits<'_>) -> Result<bool, &'static str> {
        if self.last {
            self.position = self.position.div_ceil(8) * 8;
            self.mode = Mode::Done;
            return Ok(true);
        }
        if !bits.has(self.position, 3) {
            return Ok(false);
        }
        self.last = bits.get(self.position, 1) == 1;
        let kind = bits.get(self.position + 1, 2);
        self.position += 3;
        match kind {
            0 => self.mode = Mode::Stored,
            1 => {
                self.literals = Huffman::fixed_lengths();
                self.distances = Huffman::fixed_distances();
                self.mode = Mode::Length;
            }
            2 => self.mode = Mode::Table,
            _ => return Err("invalid block type"),
        }
        Ok(true)
    }

    /// `STORED`: the block's LEN and NLEN.
    fn stored_header(&mut self, bits: &Bits<'_>) -> Result<bool, &'static str> {
        // BYTEBITS: the rest of the current byte, already read, is dropped.
        self.position = self.position.div_ceil(8) * 8;
        if !bits.has(self.position, 32) {
            return Ok(false);
        }
        let length = bits.get(self.position, 16);
        let complement = bits.get(self.position + 16, 16);
        if length != complement ^ 0xffff {
            return Err("invalid stored block lengths");
        }
        self.position += 32;
        self.length = usize::try_from(length).unwrap_or(0);
        self.mode = Mode::Copy;
        Ok(true)
    }

    /// `COPY`: as much of the stored block as input and room allow.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "every mode step shares the state machine's signature"
    )]
    fn copy_stored(&mut self, bits: &Bits<'_>, limit: usize) -> Result<bool, &'static str> {
        if self.length == 0 {
            self.mode = Mode::Type;
            return Ok(true);
        }
        let start = self.position / 8;
        let available = bits.data.len() - start;
        let count = self.length.min(available).min(limit - self.output.len());
        if count == 0 {
            return Ok(false);
        }
        self.output
            .extend_from_slice(&bits.data[start..start + count]);
        self.position += count * 8;
        self.length -= count;
        Ok(true)
    }

    /// `TABLE`: HLIT, HDIST and HCLEN (all 14 bits needed at once).
    fn table_header(&mut self, bits: &Bits<'_>) -> Result<bool, &'static str> {
        if !bits.has(self.position, 14) {
            return Ok(false);
        }
        self.length_count = usize::try_from(bits.get(self.position, 5)).unwrap_or(0) + 257;
        self.distance_count = usize::try_from(bits.get(self.position + 5, 5)).unwrap_or(0) + 1;
        self.code_count = usize::try_from(bits.get(self.position + 10, 4)).unwrap_or(0) + 4;
        self.position += 14;
        if self.length_count > 286 || self.distance_count > 30 {
            return Err("too many length or distance symbols");
        }
        self.have = 0;
        self.mode = Mode::LengthLengths;
        Ok(true)
    }

    /// `LENLENS`: the code-length code, three bits per length.
    fn length_lengths(&mut self, bits: &Bits<'_>) -> Result<bool, &'static str> {
        while self.have < self.code_count {
            if !bits.has(self.position, 3) {
                return Ok(false);
            }
            let length = u16::try_from(bits.get(self.position, 3)).unwrap_or(0);
            self.lengths[CODE_LENGTH_ORDER[self.have]] = length;
            self.position += 3;
            self.have += 1;
        }
        while self.have < 19 {
            self.lengths[CODE_LENGTH_ORDER[self.have]] = 0;
            self.have += 1;
        }
        self.code_lengths = Huffman::build(&self.lengths[..19], TableKind::CodeLengths)
            .ok_or("invalid code lengths set")?;
        self.have = 0;
        self.mode = Mode::CodeLengths;
        Ok(true)
    }

    /// `CODELENS`: the literal/length and distance code lengths, then the
    /// two codes.
    fn code_lengths(&mut self, bits: &Bits<'_>) -> Result<bool, &'static str> {
        let total = self.length_count + self.distance_count;
        while self.have < total {
            let Some((decoded, used)) = bits.decode(self.position, &self.code_lengths) else {
                return Ok(false);
            };
            // zlib reads the value of an invalid entry: 0.
            let symbol = match decoded {
                Decoded::Symbol(symbol) => symbol,
                Decoded::Invalid => 0,
            };
            if symbol < 16 {
                self.position += used;
                self.lengths[self.have] = symbol;
                self.have += 1;
                continue;
            }
            let (extra, base) = match symbol {
                16 => (2, 3),
                17 => (3, 3),
                _ => (7, 11),
            };
            if !bits.has(self.position, used + extra) {
                return Ok(false);
            }
            self.position += used;
            let repeated = if symbol == 16 {
                if self.have == 0 {
                    return Err("invalid bit length repeat");
                }
                self.lengths[self.have - 1]
            } else {
                0
            };
            let copy = base + usize::try_from(bits.get(self.position, extra)).unwrap_or(0);
            self.position += extra;
            if self.have + copy > total {
                return Err("invalid bit length repeat");
            }
            self.lengths[self.have..self.have + copy].fill(repeated);
            self.have += copy;
        }
        self.build_codes()?;
        self.mode = Mode::Length;
        Ok(true)
    }

    /// The end of `CODELENS`: the two codes from the lengths read.
    fn build_codes(&mut self) -> Result<(), &'static str> {
        if self.lengths[256] == 0 {
            return Err("invalid code -- missing end-of-block");
        }
        let lengths = &self.lengths[..self.length_count];
        self.literals = Huffman::build(lengths, TableKind::LengthsOrDistances)
            .ok_or("invalid literal/lengths set")?;
        let distances = &self.lengths[self.length_count..self.length_count + self.distance_count];
        self.distances = Huffman::build(distances, TableKind::LengthsOrDistances)
            .ok_or("invalid distances set")?;
        Ok(())
    }

    /// `LEN`: a literal, the end of the block, or a length.
    fn length_code(&mut self, bits: &Bits<'_>) -> Result<bool, &'static str> {
        let Some((decoded, used)) = bits.decode(self.position, &self.literals) else {
            return Ok(false);
        };
        self.position += used;
        match decoded {
            Decoded::Symbol(symbol @ 0..=255) => {
                self.length = usize::from(symbol);
                self.mode = Mode::Literal;
            }
            Decoded::Symbol(256) => self.mode = Mode::Type,
            Decoded::Symbol(symbol @ 257..=285) => {
                let index = usize::from(symbol - 257);
                self.length = usize::from(LENGTH_BASE[index]);
                self.extra = usize::from(LENGTH_EXTRA[index]);
                self.mode = Mode::LengthExtra;
            }
            _ => return Err("invalid literal/length code"),
        }
        Ok(true)
    }

    /// `LENEXT`: the length's extra bits.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "every mode step shares the state machine's signature"
    )]
    fn length_extra(&mut self, bits: &Bits<'_>) -> Result<bool, &'static str> {
        if !bits.has(self.position, self.extra) {
            return Ok(false);
        }
        self.length += usize::try_from(bits.get(self.position, self.extra)).unwrap_or(0);
        self.position += self.extra;
        self.mode = Mode::Distance;
        Ok(true)
    }

    /// `DIST`: the distance code.
    fn distance_code(&mut self, bits: &Bits<'_>) -> Result<bool, &'static str> {
        let Some((decoded, used)) = bits.decode(self.position, &self.distances) else {
            return Ok(false);
        };
        self.position += used;
        match decoded {
            Decoded::Symbol(symbol @ 0..=29) => {
                let index = usize::from(symbol);
                self.offset = usize::from(DISTANCE_BASE[index]);
                self.extra = usize::from(DISTANCE_EXTRA[index]);
                self.mode = Mode::DistanceExtra;
                Ok(true)
            }
            _ => Err("invalid distance code"),
        }
    }

    /// `DISTEXT`: the distance's extra bits.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "every mode step shares the state machine's signature"
    )]
    fn distance_extra(&mut self, bits: &Bits<'_>) -> Result<bool, &'static str> {
        if !bits.has(self.position, self.extra) {
            return Ok(false);
        }
        self.offset += usize::try_from(bits.get(self.position, self.extra)).unwrap_or(0);
        self.position += self.extra;
        self.mode = Mode::Match;
        Ok(true)
    }

    /// `MATCH`: the match, as far as the room allows. zlib checks the
    /// distance against the window only here, after the room check.
    fn copy_match(&mut self, limit: usize, room: usize) -> Result<bool, &'static str> {
        let written = self.output.len();
        if written == limit {
            return Ok(false);
        }
        let this_call = room - (limit - written);
        // The window holds min(output before this call, 32 KiB); a
        // distance is at most 32 KiB, so this is `offset > written`.
        let window = (written - this_call).min(32768);
        if self.offset > this_call && self.offset - this_call > window {
            return Err("invalid distance too far back");
        }
        let count = self.length.min(limit - written);
        for _ in 0..count {
            let byte = self.output[self.output.len() - self.offset];
            self.output.push(byte);
        }
        self.length -= count;
        if self.length == 0 {
            self.mode = Mode::Length;
        }
        Ok(true)
    }

    /// `LIT`: the literal, if there is room.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "every mode step shares the state machine's signature"
    )]
    fn literal(&mut self, limit: usize) -> Result<bool, &'static str> {
        if self.output.len() == limit {
            return Ok(false);
        }
        self.output.push(u8::try_from(self.length).unwrap_or(0));
        self.mode = Mode::Length;
        Ok(true)
    }
}
