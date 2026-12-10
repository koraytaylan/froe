//! A small gzip (RFC 1952) reader over a DEFLATE (RFC 1951) decoder, for
//! the compressed vector files `run-probe.sh` writes with `gzip -9n`.
//!
//! Written from the two RFCs alone, on purpose: the crate's own inflater
//! is one of the modules the clean-room programme rewrites, and the
//! harness must keep loading vectors while that module is stubbed out.
//! Speed is irrelevant here (symbols decode bit by bit); correctness and
//! refusing damaged input are not, so the CRC-32 and length trailers are
//! checked. `froe::checksum::crc32` is pinned by its own known-answer
//! vectors.

use froe::checksum::crc32;

/// Refuse to inflate past this, so a damaged file cannot exhaust memory.
const MAXIMUM_INFLATED_SIZE: usize = 512 << 20;

/// Why a gzip file failed to decode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GzipError(pub String);

fn fail<T>(reason: impl Into<String>) -> Result<T, GzipError> {
    Err(GzipError(reason.into()))
}

/// Decompresses a single-member gzip file.
pub fn gunzip(file: &[u8]) -> Result<Vec<u8>, GzipError> {
    let body_start = member_body_start(file)?;
    let mut reader = BitReader::new(&file[body_start..]);
    let inflated = inflate(&mut reader)?;
    let trailer_start = body_start + reader.byte_position_after_alignment();
    let trailer = file
        .get(trailer_start..trailer_start + 8)
        .ok_or_else(|| GzipError("truncated gzip trailer".into()))?;
    if trailer_start + 8 != file.len() {
        return fail("data after the gzip member");
    }
    let stored_crc = u32::from_le_bytes([trailer[0], trailer[1], trailer[2], trailer[3]]);
    let stored_size = u32::from_le_bytes([trailer[4], trailer[5], trailer[6], trailer[7]]);
    if crc32(&inflated) != stored_crc {
        return fail("gzip CRC-32 mismatch");
    }
    if inflated.len() as u32 != stored_size {
        return fail("gzip ISIZE mismatch");
    }
    Ok(inflated)
}

/// Parses the member header (RFC 1952 §2.3) and returns where the
/// compressed blocks start.
fn member_body_start(file: &[u8]) -> Result<usize, GzipError> {
    const TEXT_CRC: u8 = 0x02;
    const EXTRA: u8 = 0x04;
    const NAME: u8 = 0x08;
    const COMMENT: u8 = 0x10;
    let header = file
        .get(..10)
        .ok_or_else(|| GzipError("truncated gzip header".into()))?;
    if header[..3] != [0x1F, 0x8B, 0x08] {
        return fail("not a deflate gzip member");
    }
    let flags = header[3];
    if flags & 0xE0 != 0 {
        return fail("reserved gzip flag set");
    }
    let mut position = 10;
    if flags & EXTRA != 0 {
        let length = file
            .get(position..position + 2)
            .ok_or_else(|| GzipError("truncated FEXTRA".into()))?;
        position += 2 + usize::from(u16::from_le_bytes([length[0], length[1]]));
    }
    for flag in [NAME, COMMENT] {
        if flags & flag != 0 {
            let terminator = file
                .get(position..)
                .and_then(|rest| rest.iter().position(|&byte| byte == 0))
                .ok_or_else(|| GzipError("unterminated FNAME or FCOMMENT".into()))?;
            position += terminator + 1;
        }
    }
    if flags & TEXT_CRC != 0 {
        position += 2;
    }
    if position > file.len() {
        return fail("truncated gzip header");
    }
    Ok(position)
}

/// Least-significant-bit-first reading over a byte slice (RFC 1951 §3.1.1).
struct BitReader<'a> {
    bytes: &'a [u8],
    bit_position: usize,
}

impl<'a> BitReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            bit_position: 0,
        }
    }

    fn bit(&mut self) -> Result<u32, GzipError> {
        let byte = self
            .bytes
            .get(self.bit_position / 8)
            .ok_or_else(|| GzipError("deflate stream ends early".into()))?;
        let bit = (byte >> (self.bit_position % 8)) & 1;
        self.bit_position += 1;
        Ok(u32::from(bit))
    }

    /// `count` bits as a number, first bit least significant.
    fn bits(&mut self, count: u32) -> Result<u32, GzipError> {
        let mut value = 0;
        for shift in 0..count {
            value |= self.bit()? << shift;
        }
        Ok(value)
    }

    fn align_to_byte(&mut self) {
        self.bit_position = self.bit_position.div_ceil(8) * 8;
    }

    fn byte_position_after_alignment(&self) -> usize {
        self.bit_position.div_ceil(8)
    }

    fn take_bytes(&mut self, count: usize) -> Result<&'a [u8], GzipError> {
        let start = self.bit_position / 8;
        let taken = self
            .bytes
            .get(start..start + count)
            .ok_or_else(|| GzipError("stored block ends early".into()))?;
        self.bit_position += count * 8;
        Ok(taken)
    }
}

/// Decodes blocks until the one marked final (RFC 1951 §3.2.3).
fn inflate(reader: &mut BitReader<'_>) -> Result<Vec<u8>, GzipError> {
    let mut output = Vec::new();
    loop {
        let is_final = reader.bit()? == 1;
        match reader.bits(2)? {
            0 => copy_stored_block(reader, &mut output)?,
            1 => {
                let (literals, distances) = fixed_codes();
                decode_compressed_block(reader, &literals, &distances, &mut output)?;
            }
            2 => {
                let (literals, distances) = dynamic_codes(reader)?;
                decode_compressed_block(reader, &literals, &distances, &mut output)?;
            }
            _ => return fail("reserved deflate block type"),
        }
        if output.len() > MAXIMUM_INFLATED_SIZE {
            return fail("inflated size over the harness limit");
        }
        if is_final {
            return Ok(output);
        }
    }
}

/// RFC 1951 §3.2.4.
fn copy_stored_block(reader: &mut BitReader<'_>, output: &mut Vec<u8>) -> Result<(), GzipError> {
    reader.align_to_byte();
    let header = reader.take_bytes(4)?;
    let length = u16::from_le_bytes([header[0], header[1]]);
    let complement = u16::from_le_bytes([header[2], header[3]]);
    if length != !complement {
        return fail("stored block LEN and NLEN disagree");
    }
    output.extend_from_slice(reader.take_bytes(usize::from(length))?);
    Ok(())
}

/// A canonical Huffman code (RFC 1951 §3.2.2): how many codes each length
/// has, and the symbols in code order.
struct HuffmanCode {
    counts_by_length: [u16; 16],
    symbols_in_code_order: Vec<u16>,
}

impl HuffmanCode {
    /// Builds the code from per-symbol lengths (0 = unused). Over-subscribed
    /// length sets are refused; incomplete ones are allowed, as RFC 1951
    /// permits for a distance code with one used symbol.
    fn from_lengths(lengths: &[u8]) -> Result<Self, GzipError> {
        let mut counts_by_length = [0u16; 16];
        for &length in lengths {
            counts_by_length[usize::from(length)] += 1;
        }
        let mut unused_codes: i32 = 1;
        for &count in &counts_by_length[1..] {
            unused_codes = unused_codes * 2 - i32::from(count);
            if unused_codes < 0 {
                return fail("over-subscribed Huffman code lengths");
            }
        }
        let mut symbols_in_code_order = Vec::new();
        for length in 1..=15 {
            for (symbol, &symbol_length) in lengths.iter().enumerate() {
                if symbol_length == length {
                    symbols_in_code_order.push(symbol as u16);
                }
            }
        }
        Ok(Self {
            counts_by_length,
            symbols_in_code_order,
        })
    }

    /// Reads one symbol: codes of each length are consecutive integers
    /// starting where the previous length's codes ended, shifted left.
    fn decode(&self, reader: &mut BitReader<'_>) -> Result<u16, GzipError> {
        let mut code: i32 = 0;
        let mut first_code_of_length: i32 = 0;
        let mut first_symbol_index: i32 = 0;
        for &count in &self.counts_by_length[1..] {
            code |= reader.bit()? as i32;
            let count = i32::from(count);
            if code - first_code_of_length < count {
                let index = first_symbol_index + code - first_code_of_length;
                return Ok(self.symbols_in_code_order[index as usize]);
            }
            first_symbol_index += count;
            first_code_of_length = (first_code_of_length + count) << 1;
            code <<= 1;
        }
        fail("invalid Huffman code")
    }
}

/// RFC 1951 §3.2.6.
fn fixed_codes() -> (HuffmanCode, HuffmanCode) {
    let mut literal_lengths = [0u8; 288];
    literal_lengths[..144].fill(8);
    literal_lengths[144..256].fill(9);
    literal_lengths[256..280].fill(7);
    literal_lengths[280..].fill(8);
    let literals = HuffmanCode::from_lengths(&literal_lengths).expect("fixed literal code");
    let distances = HuffmanCode::from_lengths(&[5; 30]).expect("fixed distance code");
    (literals, distances)
}

/// RFC 1951 §3.2.7.
fn dynamic_codes(reader: &mut BitReader<'_>) -> Result<(HuffmanCode, HuffmanCode), GzipError> {
    const CODE_LENGTH_ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let literal_count = reader.bits(5)? as usize + 257;
    let distance_count = reader.bits(5)? as usize + 1;
    let code_length_count = reader.bits(4)? as usize + 4;
    if literal_count > 286 || distance_count > 30 {
        return fail("too many literal or distance codes");
    }
    let mut code_length_lengths = [0u8; 19];
    for &symbol in &CODE_LENGTH_ORDER[..code_length_count] {
        code_length_lengths[symbol] = reader.bits(3)? as u8;
    }
    let code_length_code = HuffmanCode::from_lengths(&code_length_lengths)?;

    let total = literal_count + distance_count;
    let mut lengths = Vec::with_capacity(total);
    while lengths.len() < total {
        let symbol = code_length_code.decode(reader)?;
        let (value, repeat) = match symbol {
            0..=15 => (symbol as u8, 1),
            16 => {
                let previous = *lengths
                    .last()
                    .ok_or_else(|| GzipError("repeat with no previous length".into()))?;
                (previous, 3 + reader.bits(2)? as usize)
            }
            17 => (0, 3 + reader.bits(3)? as usize),
            _ => (0, 11 + reader.bits(7)? as usize),
        };
        if lengths.len() + repeat > total {
            return fail("code length repeat runs past the code");
        }
        lengths.extend(std::iter::repeat_n(value, repeat));
    }
    if lengths[256] == 0 {
        return fail("no end-of-block code");
    }
    Ok((
        HuffmanCode::from_lengths(&lengths[..literal_count])?,
        HuffmanCode::from_lengths(&lengths[literal_count..])?,
    ))
}

/// RFC 1951 §3.2.5: literal bytes, end of block, and length/distance copies.
fn decode_compressed_block(
    reader: &mut BitReader<'_>,
    literals: &HuffmanCode,
    distances: &HuffmanCode,
    output: &mut Vec<u8>,
) -> Result<(), GzipError> {
    const LENGTH_BASES: [u16; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const LENGTH_EXTRA_BITS: [u8; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    const DISTANCE_BASES: [u16; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const DISTANCE_EXTRA_BITS: [u8; 30] = [
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
        13, 13,
    ];
    loop {
        let symbol = literals.decode(reader)?;
        match symbol {
            0..=255 => output.push(symbol as u8),
            256 => return Ok(()),
            257..=285 => {
                let index = usize::from(symbol - 257);
                let length = usize::from(LENGTH_BASES[index])
                    + reader.bits(u32::from(LENGTH_EXTRA_BITS[index]))? as usize;
                let distance_symbol = usize::from(distances.decode(reader)?);
                if distance_symbol >= DISTANCE_BASES.len() {
                    return fail("invalid distance symbol");
                }
                let distance = usize::from(DISTANCE_BASES[distance_symbol])
                    + reader.bits(u32::from(DISTANCE_EXTRA_BITS[distance_symbol]))? as usize;
                if distance > output.len() {
                    return fail("distance reaches before the start of the output");
                }
                for _ in 0..length {
                    output.push(output[output.len() - distance]);
                }
            }
            _ => return fail("invalid literal/length symbol"),
        }
    }
}
