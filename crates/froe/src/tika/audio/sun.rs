//! The JDK 21.0.10 readers that read through a `DataInputStream`:
//! `WaveFileReader`, `AuFileReader` and `AiffFileReader`
//! (`com.sun.media.sound`).

use super::stream::{Read, Stream, Thrown};
use super::{Encoding, Format};

/// `"RIFF"`.
const RIFF_MAGIC: i32 = 0x5249_4646;
/// `"WAVE"`.
const WAVE_MAGIC: i32 = 0x5741_5645;
/// `"fmt "`.
const FMT_MAGIC: i32 = 0x666d_7420;
/// `"data"`.
const DATA_MAGIC: i32 = 0x6461_7461;
/// `".snd"`.
const AU_SUN_MAGIC: i32 = 0x2e73_6e64;
/// `AuFileFormat.AU_HEADERSIZE`.
const AU_HEADER_SIZE: i32 = 24;
/// `"FORM"`.
const AIFF_MAGIC: i32 = 0x464f_524d;
/// `"AIFC"`.
const AIFC_MAGIC: i32 = 0x4149_4643;
/// `"COMM"`.
const COMM_MAGIC: i32 = 0x434f_4d4d;
/// `"SSND"`.
const SSND_MAGIC: i32 = 0x5353_4e44;
/// `"NONE"`: AIFF-C linear PCM.
const AIFC_PCM: i32 = 0x4e4f_4e45;
/// `"ulaw"`.
const AIFC_ULAW: i32 = 0x756c_6177;

/// `SunFileReader.calculatePCMFrameSize`: 0 when the product overflows.
fn frame_size(bits: i32, channels: i32) -> i32 {
    ((bits + 7) / 8).checked_mul(channels).unwrap_or(0)
}

/// `WaveFileReader.getAudioFileFormatImpl`.
pub(super) fn wave(stream: &mut Stream<'_>) -> Read<Format> {
    let magic = stream.int()?;
    stream.rl_int()?;
    let wave_magic = stream.int()?;
    if magic != RIFF_MAGIC || wave_magic != WAVE_MAGIC {
        return Err(Thrown::Unsupported);
    }
    // Find the "fmt " chunk; the end of the stream is an
    // `UnsupportedAudioFileException`, as every `EOFException` is.
    let mut read: i32 = 0;
    loop {
        let code = stream.int()?;
        read = read.wrapping_add(4);
        if code == FMT_MAGIC {
            break;
        }
        let mut length = stream.rl_int()?;
        read = read.wrapping_add(4);
        if length % 2 > 0 {
            length = length.wrapping_add(1);
        }
        read = read.wrapping_add(stream.skip_bytes(length)?);
    }
    let length = stream.rl_int()?;
    read = read.wrapping_add(4);
    let end = read.wrapping_add(length);
    let mut encoding = match stream.rl_short()? {
        1 => Encoding::PcmSigned,
        6 => Encoding::Alaw,
        7 => Encoding::Ulaw,
        _ => return Err(Thrown::Unsupported),
    };
    read = read.wrapping_add(2);
    let channels = stream.rl_short()?;
    read = read.wrapping_add(2);
    if channels <= 0 {
        return Err(Thrown::Unsupported);
    }
    let sample_rate = i64::from(stream.rl_int()?);
    stream.rl_int()?;
    stream.rl_short()?;
    let bits = i32::from(stream.rl_short()?);
    read = read.wrapping_add(12);
    if bits <= 0 {
        return Err(Thrown::Unsupported);
    }
    if bits == 8 && encoding == Encoding::PcmSigned {
        encoding = Encoding::PcmUnsigned;
    }
    if end > read {
        stream.skip_bytes(end.wrapping_sub(read))?;
    }
    // Find the "data" chunk.
    loop {
        if stream.int()? == DATA_MAGIC {
            break;
        }
        let mut length = stream.rl_int()?;
        if length % 2 > 0 {
            length = length.wrapping_add(1);
        }
        stream.skip_bytes(length)?;
    }
    stream.rl_int()?;
    Ok(Format {
        content_type: Some("audio/vnd.wave"),
        channels: i32::from(channels),
        sample_rate: long_to_float(sample_rate),
        bits,
        encoding,
        properties: Vec::new(),
    })
}

/// Java's `long` to `float` conversion of a value that fits an `int`.
fn long_to_float(value: i64) -> f32 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "Java's long to float conversion rounds the same way"
    )]
    let value = value as f32;
    value
}

/// `AuFileReader.getAudioFileFormatImpl`.
pub(super) fn au(stream: &mut Stream<'_>) -> Read<Format> {
    if stream.int()? != AU_SUN_MAGIC {
        return Err(Thrown::Unsupported);
    }
    let header_size = stream.int()?;
    if header_size < AU_HEADER_SIZE {
        return Err(Thrown::Unsupported);
    }
    stream.int()?;
    let au_type = stream.int()?;
    let sample_rate = stream.int()?;
    if sample_rate <= 0 {
        return Err(Thrown::Unsupported);
    }
    let channels = stream.int()?;
    if channels <= 0 {
        return Err(Thrown::Unsupported);
    }
    let (encoding, bits) = match au_type {
        1 => (Encoding::Ulaw, 8),
        27 => (Encoding::Alaw, 8),
        2 => (Encoding::PcmSigned, 8),
        3 => (Encoding::PcmSigned, 16),
        4 => (Encoding::PcmSigned, 24),
        5 => (Encoding::PcmSigned, 32),
        6 => (Encoding::PcmFloat, 32),
        7 => (Encoding::PcmFloat, 64),
        _ => return Err(Thrown::Unsupported),
    };
    stream.skip_bytes(header_size - AU_HEADER_SIZE)?;
    if frame_size(bits, channels) <= 0 {
        return Err(Thrown::Unsupported);
    }
    Ok(Format {
        content_type: Some("audio/basic"),
        channels,
        sample_rate: long_to_float(i64::from(sample_rate)),
        bits,
        encoding,
        properties: Vec::new(),
    })
}

/// `AiffFileReader.getAudioFileFormatImpl`.
pub(super) fn aiff(stream: &mut Stream<'_>) -> Read<Format> {
    if stream.int()? != AIFF_MAGIC {
        return Err(Thrown::Unsupported);
    }
    stream.int()?;
    let aifc = stream.int()? == AIFC_MAGIC;
    let mut format = None;
    loop {
        let chunk = stream.int()?;
        let length = stream.int()?;
        let mut chunk_read: i32 = 0;
        // `FVER` and every other chunk are skipped.
        match chunk {
            COMM_MAGIC => {
                if (!aifc && length < 18) || (aifc && length < 22) {
                    return Err(Thrown::Unsupported);
                }
                let channels = stream.unsigned_short()?;
                if channels <= 0 {
                    return Err(Thrown::Unsupported);
                }
                stream.int()?;
                let mut bits = stream.unsigned_short()?;
                if !(1..=32).contains(&bits) {
                    return Err(Thrown::Unsupported);
                }
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "Java's (float) of the extended value"
                )]
                let sample_rate = read_ieee_extended(stream)? as f32;
                chunk_read += 18;
                let mut encoding = Encoding::PcmSigned;
                if aifc {
                    let compression = stream.int()?;
                    chunk_read += 4;
                    match compression {
                        AIFC_PCM => {}
                        AIFC_ULAW => {
                            encoding = Encoding::Ulaw;
                            bits = 8;
                        }
                        _ => return Err(Thrown::Unsupported),
                    }
                }
                format = Some(Format {
                    content_type: Some("audio/x-aiff"),
                    channels,
                    sample_rate,
                    bits,
                    encoding,
                    properties: Vec::new(),
                });
            }
            SSND_MAGIC => {
                stream.int()?;
                stream.int()?;
                break;
            }
            _ => {}
        }
        let to_skip = length.wrapping_sub(chunk_read);
        if to_skip > 0 {
            stream.skip_bytes(to_skip)?;
        }
    }
    format.ok_or(Thrown::Unsupported)
}

/// `AiffFileReader.read_ieee_extended`.
fn read_ieee_extended(stream: &mut Stream<'_>) -> Read<f64> {
    const HUGE: f64 = 3.402_823_466_385_288_6e38;
    let exponent = stream.unsigned_short()?;
    let high = (i64::from(stream.unsigned_short()?) << 16) | i64::from(stream.unsigned_short()?);
    let low = (i64::from(stream.unsigned_short()?) << 16) | i64::from(stream.unsigned_short()?);
    if exponent == 0 && high == 0 && low == 0 {
        return Ok(0.0);
    }
    if exponent == 0x7FFF {
        return Ok(HUGE);
    }
    let exponent = exponent - 16383 - 31;
    #[expect(
        clippy::cast_precision_loss,
        reason = "Java's long to double conversion of a 32-bit value is exact"
    )]
    let value = high as f64 * pow2(exponent) + low as f64 * pow2(exponent - 32);
    Ok(value)
}

/// `Math.pow(2, exponent)`: an exact power of two, subnormal or zero below
/// the normal range, infinite above it.
fn pow2(exponent: i32) -> f64 {
    if exponent > 1023 {
        f64::INFINITY
    } else if exponent >= -1022 {
        f64::from_bits(u64::try_from(exponent + 1023).unwrap_or(0) << 52)
    } else if exponent >= -1074 {
        f64::from_bits(1 << (exponent + 1074))
    } else {
        0.0
    }
}
