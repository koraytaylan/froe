//! The packed-integer writers every Lucene format embeds.
//!
//! `docs/analysis/lucene-4-7-codec.md` §2, from
//! `util/packed/PackedInts.java`, `AbstractBlockPackedWriter.java`,
//! `BlockPackedWriter.java` and `MonotonicBlockPackedWriter.java`.
//!
//! Three layers: a header-less bit packer, a block writer that
//! delta-encodes each block against its own minimum, and a monotonic one
//! for a stream that only increases.
//!
//! The writers that name their format write `PACKED`, as Lucene's do. The
//! one that lets `fastestFormatAndBits` choose — `Lucene41`'s `ForUtil` —
//! gets `PACKED_SINGLE_BLOCK` for 1, 2 and 4 bits, the widths that fill a
//! long with no bit to spare ([`for_util_format`]), and froe writes those
//! blocks in that format too ([`write_packed_single_block`]) — §10.3.

use std::io::Write;

use crate::error::Result;
use crate::index::lucene::codec::data_output::CodecOutput;

/// `PackedInts.VERSION_CURRENT` (`VERSION_BYTE_ALIGNED`).
pub const PACKED_VERSION_CURRENT: i32 = 1;

/// `PackedInts.Format.PACKED.getId()`.
pub const FORMAT_PACKED: i32 = 0;

/// `PackedInts.Format.PACKED_SINGLE_BLOCK.getId()`.
pub const FORMAT_PACKED_SINGLE_BLOCK: i32 = 1;

/// The format `ForUtil`'s constructor gets from
/// `PackedInts.fastestFormatAndBits(128, bits, PackedInts.COMPACT)`.
///
/// With no overhead allowed, the widths of 8, 16 and 32 bits keep
/// `PACKED`, every other width but 1, 2 and 4 has no single-block form
/// without wasted bits, and those three have one with none: 64, 32 and 16
/// values to a long.
#[must_use]
pub const fn for_util_format(bits_per_value: u32) -> i32 {
    match bits_per_value {
        1 | 2 | 4 => FORMAT_PACKED_SINGLE_BLOCK,
        _ => FORMAT_PACKED,
    }
}

/// `AbstractBlockPackedWriter.MIN_BLOCK_SIZE`.
pub const MIN_BLOCK_SIZE: usize = 64;

/// `AbstractBlockPackedWriter.MIN_VALUE_EQUALS_0`.
const MIN_VALUE_EQUALS_0: u32 = 1;

/// `AbstractBlockPackedWriter.BPV_SHIFT`.
const BPV_SHIFT: u32 = 1;

/// `PackedInts.bitsRequired`: never zero, because it is `max(1, …)`.
///
/// The block writers have their own zero cases and do not call this for an
/// all-equal block.
#[must_use]
pub fn bits_required(max_value: u64) -> u32 {
    (64 - max_value.leading_zeros()).max(1)
}

/// `PackedInts.maxValue`.
#[must_use]
pub const fn max_value(bits_per_value: u32) -> u64 {
    if bits_per_value >= 64 {
        i64::MAX as u64
    } else {
        !(!0u64 << bits_per_value)
    }
}

/// `PackedInts.Format.PACKED.byteCount` at `VERSION_CURRENT`.
///
/// **Byte**-aligned, not long-aligned: `ceil(count * bits / 8)`. A writer
/// that pads to eight bytes makes every later offset in the enclosing file
/// wrong.
#[must_use]
pub const fn packed_byte_count(value_count: usize, bits_per_value: u32) -> usize {
    (value_count * bits_per_value as usize).div_ceil(8)
}

/// `AbstractBlockPackedWriter.zigZagEncode`.
#[must_use]
pub const fn zig_zag_encode(value: i64) -> i64 {
    (value >> 63) ^ (value << 1)
}

/// Writes `values` contiguously at `bits_per_value`, with no header.
///
/// This is `PackedInts.getWriterNoHeader(…, Format.PACKED, …)` followed by
/// `finish`: the bits run together across byte boundaries, most significant
/// bit of the first value first, and the last byte is zero-padded.
pub fn write_packed<Sink: Write>(
    output: &mut CodecOutput<Sink>,
    values: &[u64],
    bits_per_value: u32,
) -> Result<()> {
    if bits_per_value == 0 || bits_per_value > 64 {
        return Err(crate::error::Error::InvalidFormat {
            details: format!("{bits_per_value} bits per value is outside 1..=64"),
        });
    }
    let mut buffer = vec![0u8; packed_byte_count(values.len(), bits_per_value)];
    let mut bit = 0usize;
    for value in values {
        // Most significant bit first, so a value straddling a byte boundary
        // continues into the next byte's high bits — which is what makes the
        // stream readable without knowing where a value started.
        for offset in (0..bits_per_value).rev() {
            if (value >> offset) & 1 == 1 {
                buffer[bit / 8] |= 0x80 >> (bit % 8);
            }
            bit += 1;
        }
    }
    output.write_bytes(&buffer)
}

/// Writes `values` in the `PACKED_SINGLE_BLOCK` format: whole longs of
/// `64 / bits_per_value` values each, the first value in the long's least
/// significant bits, every long big-endian.
///
/// This is `BulkOperationPackedSingleBlock.encode`, which `ForUtil`'s
/// encoders run for the widths [`for_util_format`] gives that format; the
/// width must divide 64.
pub fn write_packed_single_block<Sink: Write>(
    output: &mut CodecOutput<Sink>,
    values: &[u64],
    bits_per_value: u32,
) -> Result<()> {
    if bits_per_value == 0 || 64 % bits_per_value != 0 || bits_per_value == 64 {
        return Err(crate::error::Error::InvalidFormat {
            details: format!("{bits_per_value} bits per value has no single-block form"),
        });
    }
    let per_long = (64 / bits_per_value) as usize;
    for chunk in values.chunks(per_long) {
        let mut long = 0u64;
        for (at, value) in chunk.iter().enumerate() {
            long |= value << (at as u32 * bits_per_value);
        }
        output.write_bytes(&long.to_be_bytes())?;
    }
    Ok(())
}

/// `BlockPackedWriter`: one self-describing block per call.
///
/// The caller supplies a whole block. Lucene buffers to a block size and
/// flushes; froe's callers already have their values, so the block boundary
/// is theirs to choose and the block size is not state here.
pub fn write_block_packed<Sink: Write>(
    output: &mut CodecOutput<Sink>,
    values: &[i64],
) -> Result<()> {
    if values.is_empty() {
        return Err(crate::error::Error::InvalidFormat {
            details: "a block-packed block holds at least one value".to_owned(),
        });
    }

    let minimum = values.iter().copied().min().unwrap_or(0);
    let maximum = values.iter().copied().max().unwrap_or(0);

    // Signed overflow is not an error here: it means the block spans more
    // than `Long.MAX_VALUE`, and Lucene gives up on delta-encoding.
    let delta = maximum.wrapping_sub(minimum);
    let bits = match delta {
        negative if negative < 0 => 64,
        0 => 0,
        positive => bits_required(positive as u64),
    };

    let minimum = if bits == 64 {
        0
    } else if minimum > 0 {
        // Lowered so its vlong is shorter. A writer that emits the true
        // minimum produces a longer, readable block — and one that differs
        // from Lucene's byte for byte.
        0.max(maximum.wrapping_sub(max_value(bits) as i64))
    } else {
        minimum
    };

    let token = (bits << BPV_SHIFT) | if minimum == 0 { MIN_VALUE_EQUALS_0 } else { 0 };
    output.write_byte(token as u8)?;

    if minimum != 0 {
        // The zero case is already carried by the token bit, so the encoded
        // range starts at one and the reader adds it back.
        output.write_vlong_signed(zig_zag_encode(minimum).wrapping_sub(1))?;
    }

    if bits > 0 {
        let shifted: Vec<u64> = values
            .iter()
            .map(|value| value.wrapping_sub(minimum) as u64)
            .collect();
        write_packed(output, &shifted, bits)?;
    }
    Ok(())
}

/// `MonotonicBlockPackedWriter`: one block of a non-decreasing stream.
///
/// The block carries its first value, the average as a **float**, and the
/// zigzag deltas from the line those two describe — or nothing at all when
/// every delta is zero, which is what a linear address stream produces and
/// is therefore the common case.
pub fn write_monotonic_block_packed<Sink: Write>(
    output: &mut CodecOutput<Sink>,
    values: &[i64],
) -> Result<()> {
    if values.is_empty() {
        return Err(crate::error::Error::InvalidFormat {
            details: "a monotonic block holds at least one value".to_owned(),
        });
    }

    // The block's *first* value, not its smallest.
    let minimum = values[0];
    let count = values.len();
    // The narrowing to `f32` is the format, not an approximation of it.
    // Lucene computes this average as a float precisely so that a writer and
    // a reader agree on the rounding, and writes its four bytes into the
    // block so neither has to re-derive it. Computing it in double here
    // would reconstruct different values on the reader's side.
    #[expect(
        clippy::cast_precision_loss,
        reason = "docs/analysis/lucene-4-7-codec.md §2.3: the average is a float by design"
    )]
    let average: f32 = if count == 1 {
        // Exactly `0f` for a single value, not the value itself.
        0.0
    } else {
        (values[count - 1].wrapping_sub(minimum)) as f32 / (count - 1) as f32
    };

    // The reader replays this arithmetic: a float multiply, then a
    // truncation toward zero. Computing it in double, or rounding instead of
    // truncating, reconstructs different values for large indices.
    let deltas: Vec<i64> = values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            #[expect(
                clippy::cast_precision_loss,
                clippy::cast_possible_truncation,
                reason = "the reader replays exactly this: a float multiply, then a \
                          truncation toward zero (§2.3)"
            )]
            let expected = (average * index as f32) as i64;
            zig_zag_encode(value.wrapping_sub(minimum).wrapping_sub(expected))
        })
        .collect();
    let widest: u64 = deltas.iter().fold(0u64, |acc, &delta| acc | (delta as u64));

    output.write_vlong(minimum)?;
    output.write_int(average.to_bits() as i32)?;
    if widest == 0 {
        output.write_vint(0)?;
    } else {
        let bits = bits_required(widest);
        output.write_vint(bits as i32)?;
        let encoded: Vec<u64> = deltas.iter().map(|delta| *delta as u64).collect();
        write_packed(output, &encoded, bits)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::write_monotonic_block_packed;
    use crate::index::lucene::codec::data_output::CodecOutput;

    #[test]
    fn monotonic_block_packed_uses_unsigned_widest_for_high_bit_zigzag_deltas() {
        let mut out = CodecOutput::new(Vec::new());
        // minimum = 0, average = 0.0; middle delta = i64::MAX -> zig_zag_encode(i64::MAX) = -2i64 (0xFFFF_FFFF_FFFF_FFFE_u64)
        write_monotonic_block_packed(&mut out, &[0, i64::MAX, 0]).expect("writes");
        let bytes = out.into_inner();
        // vlong(0) = 1 byte, int(avg) = 4 bytes, bits = vint(64) = 1 byte, packed = 3 * 8 = 24 bytes
        assert_eq!(bytes[5], 64);
        assert_eq!(bytes.len(), 1 + 4 + 1 + 24);
    }
}
