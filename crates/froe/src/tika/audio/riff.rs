//! The two `AudioSystem` readers that walk a RIFF file chunk by chunk: the
//! `WAVE_FORMAT_EXTENSIBLE` reader and the IEEE-float WAVE reader, first
//! and second in the provider chain.
//!
//! Written clean-room from `docs/clean-room/spec-java-sound.md` §2.2.1–2.2.3,
//! Microsoft's "Multimedia Programming Interface and Data Specifications
//! 1.0" and its `WAVEFORMATEXTENSIBLE` documentation, and the
//! `javax.sound.sampled` Javadoc, checked against black-box probes of the
//! pinned image (`tests/fixtures/clean-room/wp17-sound/SoundProbe.java`).
//! No JDK or prior-port source consulted.

use super::stream::{Read, Stream, Thrown};
use super::{Encoding, Format};

/// The tail every Microsoft `KSDATAFORMAT_SUBTYPE_*` GUID shares, after
/// its first 32-bit field: `-0000-0010-8000-00AA00389B71`.
const SUBTYPE_TAIL: [u8; 12] = [
    0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
];

/// Speaker names for the channel-mask bits, from bit 0 upward.
const SPEAKERS: [&str; 18] = [
    "FL", "FR", "FC", "LF", "BL", "BR", "FLC", "FLR", "BC", "SL", "SR", "TC", "TFL", "TFC", "TFR",
    "TBL", "TBC", "TBR",
];

/// A cursor over the file whose reads stop at `limit` (the end of the
/// enclosing chunk) or at the end of the data, whichever comes first.
struct Cursor<'a> {
    data: &'a [u8],
    position: usize,
}

impl Cursor<'_> {
    fn bytes(&mut self, count: usize, limit: usize) -> Read<&[u8]> {
        let end = self.position.checked_add(count).ok_or(Thrown::Eof)?;
        if end > limit.min(self.data.len()) {
            return Err(Thrown::Eof);
        }
        let start = self.position;
        self.position = end;
        Ok(&self.data[start..end])
    }

    fn u16(&mut self, limit: usize) -> Read<u16> {
        let bytes = self.bytes(2, limit)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    fn u32(&mut self, limit: usize) -> Read<u32> {
        let bytes = self.bytes(4, limit)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    /// Opens a chunk inside `limit`: zero bytes before it are passed over;
    /// `None` when nothing else is left.
    fn open(&mut self, limit: usize) -> Read<Option<Header>> {
        let end = limit.min(self.data.len());
        while self.position < end && self.data[self.position] == 0 {
            self.position += 1;
        }
        if self.position >= limit {
            return Ok(None);
        }
        let mut id = [0; 4];
        id.copy_from_slice(self.bytes(4, limit)?);
        let size = self.u32(limit)? as usize;
        let body = self.position;
        let end = body.saturating_add(size);
        let mut form = None;
        if &id == b"RIFF" || &id == b"LIST" {
            let mut kind = [0; 4];
            kind.copy_from_slice(self.bytes(4, end.min(limit))?);
            form = Some(kind);
        }
        Ok(Some(Header { id, form, end }))
    }
}

/// A chunk's header: its id, its form type for `RIFF` and `LIST`, and
/// where its data ends.
struct Header {
    id: [u8; 4],
    form: Option<[u8; 4]>,
    end: usize,
}

/// Walks a `RIFF`/`WAVE` file to its `data` chunk, handing each `fmt `
/// chunk to `parse` (which reads it with the chunk's end as its limit).
fn walk<T>(data: &[u8], mut parse: impl FnMut(&mut Cursor<'_>, usize) -> Read<T>) -> Read<T> {
    let mut cursor = Cursor { data, position: 0 };
    let Some(root) = cursor.open(usize::MAX)? else {
        return Err(Thrown::Unsupported);
    };
    if &root.id != b"RIFF" || root.form != Some(*b"WAVE") {
        return Err(Thrown::Unsupported);
    }
    let mut format = None;
    while cursor.position < root.end {
        let Some(chunk) = cursor.open(root.end)? else {
            break;
        };
        let limit = chunk.end.min(root.end);
        match &chunk.id {
            b"fmt " => format = Some(parse(&mut cursor, limit)?),
            b"data" => return format.ok_or(Thrown::Unsupported),
            _ => {}
        }
        if limit > data.len() {
            return Err(Thrown::Eof);
        }
        cursor.position = cursor.position.max(limit);
    }
    Err(Thrown::Unsupported)
}

/// The `fmt ` fields both readers share, after the format tag.
struct Common {
    channels: u16,
    sample_rate: u32,
    block_align: u16,
    bits: u16,
}

fn common(cursor: &mut Cursor<'_>, limit: usize) -> Read<Common> {
    let channels = cursor.u16(limit)?;
    let sample_rate = cursor.u32(limit)?;
    cursor.u32(limit)?;
    let block_align = cursor.u16(limit)?;
    let bits = cursor.u16(limit)?;
    Ok(Common {
        channels,
        sample_rate,
        block_align,
        bits,
    })
}

/// The extensible reader: `fmt ` with format tag `0xFFFE`.
pub(super) fn wave_extensible(stream: &mut Stream<'_>) -> Read<Format> {
    struct Extensible {
        common: Common,
        valid_bits: u16,
        mask: u32,
        subtype: u32,
        tail: [u8; 12],
    }
    let parsed = walk(stream.data(), |cursor, limit| {
        if cursor.u16(limit)? != 0xFFFE {
            return Err(Thrown::Unsupported);
        }
        let common = common(cursor, limit)?;
        if cursor.u16(limit)? != 22 {
            return Err(Thrown::Unsupported);
        }
        let valid_bits = cursor.u16(limit)?;
        if valid_bits > common.bits {
            return Err(Thrown::Unsupported);
        }
        let mask = cursor.u32(limit)?;
        let subtype = cursor.u32(limit)?;
        let mut tail = [0; 12];
        tail.copy_from_slice(cursor.bytes(12, limit)?);
        Ok(Extensible {
            common,
            valid_bits,
            mask,
            subtype,
            tail,
        })
    })?;
    let common = &parsed.common;
    // The GUID's last eight bytes are stored as they are; its 16-bit
    // fields little-endian.
    let tail_matches = parsed.tail == SUBTYPE_TAIL;
    let encoding = match parsed.subtype {
        1 if tail_matches && common.bits == 8 => Encoding::PcmUnsigned,
        1 if tail_matches => Encoding::PcmSigned,
        3 if tail_matches => Encoding::PcmFloat,
        _ => return Err(Thrown::Unsupported),
    };
    if common.block_align == 0 {
        return Err(Thrown::Failed("ArithmeticException: / by zero".to_owned()));
    }
    // The order the image's `properties()` map iterates in.
    let mut properties = vec![("validBitsPerSample", parsed.valid_bits.to_string())];
    if parsed.mask != 0 {
        let names: Vec<String> = (0..32)
            .filter(|bit| parsed.mask & (1 << bit) != 0)
            .map(|bit| match SPEAKERS.get(bit) {
                Some(name) => (*name).to_owned(),
                None => format!("w{}", bit + 1),
            })
            .collect();
        properties.push(("channelOrder", names.join(" ")));
        properties.push(("channelMask", parsed.mask.to_string()));
    }
    Ok(Format {
        content_type: Some("audio/vnd.wave"),
        channels: i32::from(common.channels),
        sample_rate: rate(common.sample_rate),
        bits: i32::from(common.bits),
        encoding,
        properties,
    })
}

/// The float reader: `fmt ` with format tag 3.
pub(super) fn wave_float(stream: &mut Stream<'_>) -> Read<Format> {
    let common = walk(stream.data(), |cursor, limit| {
        if cursor.u16(limit)? != 3 {
            return Err(Thrown::Unsupported);
        }
        let common = common(cursor, limit)?;
        if common.block_align == 0 {
            return Err(Thrown::Unsupported);
        }
        Ok(common)
    })?;
    Ok(Format {
        content_type: Some("audio/vnd.wave"),
        channels: i32::from(common.channels),
        sample_rate: rate(common.sample_rate),
        bits: i32::from(common.bits),
        encoding: Encoding::PcmFloat,
        properties: Vec::new(),
    })
}

/// An unsigned 32-bit rate as the nearest `float`.
#[expect(
    clippy::cast_precision_loss,
    reason = "Java's long-to-float conversion"
)]
fn rate(value: u32) -> f32 {
    value as f32
}
