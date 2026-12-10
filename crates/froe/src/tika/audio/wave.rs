//! The third `AudioSystem` reader: plain WAVE (PCM, A-law, µ-law), read
//! sequentially from the start of the stream rather than chunk by chunk.
//!
//! Written clean-room from `docs/clean-room/spec-java-sound.md` §2.2.4,
//! Microsoft's "Multimedia Programming Interface and Data Specifications
//! 1.0" and the `javax.sound.sampled` Javadoc, checked against black-box
//! probes of the pinned image
//! (`tests/fixtures/clean-room/wp17-sound/SoundProbe.java`). No JDK or
//! prior-port source consulted.

use super::stream::{Read, Stream, Thrown};
use super::{Encoding, Format};

/// A four-character code as a big-endian `int`.
const fn code(text: [u8; 4]) -> i32 {
    i32::from_be_bytes(text)
}

/// Reads ids until `wanted`, skipping each other chunk (lengths are
/// little-endian, odd ones padded by a byte).
fn find(stream: &mut Stream<'_>, wanted: i32) -> Read<()> {
    loop {
        if stream.int()? == wanted {
            return Ok(());
        }
        let mut length = stream.rl_int()?;
        if length > 0 && length % 2 == 1 {
            length = length.wrapping_add(1);
        }
        stream.skip_bytes(length)?;
    }
}

/// The reader.
pub(super) fn wave(stream: &mut Stream<'_>) -> Read<Format> {
    let riff = stream.int()?;
    stream.int()?;
    let form = stream.int()?;
    if riff != code(*b"RIFF") || form != code(*b"WAVE") {
        return Err(Thrown::Unsupported);
    }
    find(stream, code(*b"fmt "))?;
    let length = stream.rl_int()?;
    let tag = stream.rl_short()?;
    let channels = i32::from(stream.rl_short()?);
    let sample_rate = stream.rl_int()?;
    stream.rl_int()?;
    stream.rl_short()?;
    let bits = i32::from(stream.rl_short()?);
    let encoding = match tag {
        1 if bits == 8 => Encoding::PcmUnsigned,
        1 => Encoding::PcmSigned,
        6 => Encoding::Alaw,
        7 => Encoding::Ulaw,
        _ => return Err(Thrown::Unsupported),
    };
    if channels <= 0 || bits <= 0 {
        return Err(Thrown::Unsupported);
    }
    // The rest of the chunk, counted with its 8-byte header in `int`
    // arithmetic: a length within 8 of the top of the range wraps negative
    // and skips nothing.
    let total = length.wrapping_add(8);
    if total > 24 {
        stream.skip(i64::from(total) - 24)?;
    }
    find(stream, code(*b"data"))?;
    stream.int()?;
    #[expect(clippy::cast_precision_loss, reason = "Java's int-to-float conversion")]
    let sample_rate = sample_rate as f32;
    Ok(Format {
        content_type: Some("audio/vnd.wave"),
        channels,
        sample_rate,
        bits,
        encoding,
        properties: Vec::new(),
    })
}
