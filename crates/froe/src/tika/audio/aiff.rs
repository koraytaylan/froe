//! The sixth `AudioSystem` reader: AIFF and AIFF-C (`FORM` files),
//! big-endian, with the 80-bit extended sample rate.
//!
//! Written clean-room from `docs/clean-room/spec-java-sound.md` §2.2.7,
//! Apple's "Audio Interchange File Format 1.3" and the AIFF-C draft, IEEE
//! 754 (80-bit extended), JLS §5.1.3 and the `javax.sound.sampled` Javadoc,
//! checked against black-box probes of the pinned image
//! (`tests/fixtures/clean-room/wp17-sound/SoundProbe.java`). No JDK or
//! prior-port source consulted.

use super::stream::{Read, Stream, Thrown};
use super::{Encoding, Format};

const fn code(text: [u8; 4]) -> i32 {
    i32::from_be_bytes(text)
}

/// What a `COMM` chunk says.
struct Common {
    channels: i32,
    bits: i32,
    sample_rate: f32,
    encoding: Encoding,
}

/// The reader.
pub(super) fn aiff(stream: &mut Stream<'_>) -> Read<Format> {
    if stream.int()? != code(*b"FORM") {
        return Err(Thrown::Unsupported);
    }
    stream.int()?;
    let compressed = stream.int()? == code(*b"AIFC");
    let mut common = None;
    loop {
        let id = stream.int()?;
        let length = stream.int()?;
        let consumed = if id == code(*b"COMM") {
            common = Some(comm(stream, length, compressed)?);
            if compressed { 22 } else { 18 }
        } else if id == code(*b"SSND") {
            stream.int()?;
            stream.int()?;
            break;
        } else {
            0
        };
        let rest = length.wrapping_sub(consumed);
        if rest > 0 {
            stream.skip(i64::from(rest))?;
        }
    }
    let common = common.ok_or(Thrown::Unsupported)?;
    Ok(Format {
        content_type: Some("audio/x-aiff"),
        channels: common.channels,
        sample_rate: common.sample_rate,
        bits: common.bits,
        encoding: common.encoding,
        properties: Vec::new(),
    })
}

/// A `COMM` chunk's fields.
fn comm(stream: &mut Stream<'_>, length: i32, compressed: bool) -> Read<Common> {
    if length < if compressed { 22 } else { 18 } {
        return Err(Thrown::Unsupported);
    }
    let channels = stream.unsigned_short()?;
    if channels == 0 {
        return Err(Thrown::Unsupported);
    }
    stream.int()?;
    let mut bits = stream.unsigned_short()?;
    if !(1..=32).contains(&bits) {
        return Err(Thrown::Unsupported);
    }
    let exponent = stream.unsigned_short()?;
    let high = stream.int()?.cast_unsigned();
    let low = stream.int()?.cast_unsigned();
    #[expect(clippy::cast_possible_truncation, reason = "Java's (float) narrowing")]
    let sample_rate = extended(exponent, high, low) as f32;
    let mut encoding = Encoding::PcmSigned;
    if compressed {
        let compression = stream.int()?;
        if compression == code(*b"ulaw") {
            encoding = Encoding::Ulaw;
            bits = 8;
        } else if compression != code(*b"NONE") {
            return Err(Thrown::Unsupported);
        }
    }
    Ok(Common {
        channels,
        bits,
        sample_rate,
        encoding,
    })
}

/// An 80-bit extended value as a `double`: the 16-bit exponent field taken
/// whole (its top bit is not treated as a sign), the 64-bit mantissa as
/// two unsigned halves scaled by exact powers of two.
pub(super) fn extended(exponent: i32, high: u32, low: u32) -> f64 {
    if exponent == 0 && high == 0 && low == 0 {
        return 0.0;
    }
    if exponent == 0x7FFF {
        return f64::from(f32::MAX);
    }
    let unbiased = exponent - 16383;
    f64::from(high) * power_of_two(unbiased - 31) + f64::from(low) * power_of_two(unbiased - 63)
}

/// `2^k` exactly: subnormal or zero below the normal range, infinite above.
fn power_of_two(k: i32) -> f64 {
    if k > 1023 {
        f64::INFINITY
    } else if k >= -1022 {
        f64::from_bits(u64::from((k + 1023).cast_unsigned()) << 52)
    } else if k >= -1074 {
        f64::from_bits(1_u64 << (k + 1074))
    } else {
        0.0
    }
}
