//! The fifth `AudioSystem` reader: Sun/NeXT `.snd` (AU) files, big-endian.
//!
//! Written clean-room from `docs/clean-room/spec-java-sound.md` §2.2.6, the
//! Sun `audio_filehdr` format description and the `javax.sound.sampled`
//! Javadoc, checked against black-box probes of the pinned image
//! (`tests/fixtures/clean-room/wp17-sound/SoundProbe.java`). No JDK or
//! prior-port source consulted.

use super::stream::{Read, Stream, Thrown};
use super::{Encoding, Format};

/// The fixed header's size.
const HEADER: i32 = 24;

/// The reader.
pub(super) fn au(stream: &mut Stream<'_>) -> Read<Format> {
    if stream.int()? != i32::from_be_bytes(*b".snd") {
        return Err(Thrown::Unsupported);
    }
    let header = stream.int()?;
    if header < HEADER {
        return Err(Thrown::Unsupported);
    }
    stream.int()?;
    let code = stream.int()?;
    let sample_rate = stream.int()?;
    let channels = stream.int()?;
    if sample_rate <= 0 || channels <= 0 {
        return Err(Thrown::Unsupported);
    }
    let (encoding, bits) = match code {
        1 => (Encoding::Ulaw, 8),
        2 => (Encoding::PcmSigned, 8),
        3 => (Encoding::PcmSigned, 16),
        4 => (Encoding::PcmSigned, 24),
        5 => (Encoding::PcmSigned, 32),
        6 => (Encoding::PcmFloat, 32),
        7 => (Encoding::PcmFloat, 64),
        27 => (Encoding::Alaw, 8),
        _ => return Err(Thrown::Unsupported),
    };
    stream.skip(i64::from(header - HEADER))?;
    if ((bits + 7) / 8_i32).checked_mul(channels).is_none() {
        return Err(Thrown::Unsupported);
    }
    #[expect(clippy::cast_precision_loss, reason = "Java's int-to-float conversion")]
    let sample_rate = sample_rate as f32;
    Ok(Format {
        content_type: Some("audio/basic"),
        channels,
        sample_rate,
        bits,
        encoding,
        properties: Vec::new(),
    })
}
