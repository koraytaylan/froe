//! `RIFFReader` and the two readers built on it, `WaveExtensibleFileReader`
//! and `WaveFloatFileReader` (JDK 21.0.10 `com.sun.media.sound`).
//!
//! A `RIFFReader` reads through its parent and keeps how much of its chunk
//! is left (`avail`); only the root `RIFF` reader and its current chunk are
//! ever alive, so the port keeps their two counters, the root's first. A
//! chunk is finished — skipped to its end — before the next is read.

use super::stream::{Read, Stream, Thrown};
use super::{Encoding, Format};

/// `RIFFReader`'s initial `avail` (`MAX_UNSIGNED_INT`).
const MAX_AVAIL: u64 = 0xFFFF_FFFF;
/// `WaveFileFormat.WAVE_FORMAT_IEEE_FLOAT`.
const WAVE_FORMAT_IEEE_FLOAT: i64 = 3;
/// `WaveFileFormat.WAVE_FORMAT_EXTENSIBLE`.
const WAVE_FORMAT_EXTENSIBLE: i64 = 0xFFFE;
/// `SUBTYPE_PCM` and `SUBTYPE_IEEE_FLOAT` after their first field.
const GUID_TAIL: [i64; 10] = [
    0x0000, 0x0010, 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71,
];
/// `channelnames`.
const CHANNEL_NAMES: [&str; 18] = [
    "FL", "FR", "FC", "LF", "BL", "BR", "FLC", "FLR", "BC", "SL", "SR", "TC", "TFL", "TFC", "TFR",
    "TBL", "TBC", "TBR",
];

/// The root reader and its current chunk.
struct Riff<'s, 'a> {
    stream: &'s mut Stream<'a>,
    /// `avail` of the root, then of the chunk if one is open.
    avail: Vec<u64>,
    /// The open chunk's four-character code.
    chunk_code: Vec<u8>,
}

impl Riff<'_, '_> {
    /// `read()` at `level`.
    fn byte(&mut self, level: usize) -> Read<Option<u8>> {
        if self.avail[level] == 0 {
            return Ok(None);
        }
        let byte = if level == 0 {
            self.stream.byte()
        } else {
            self.byte(level - 1)?
        };
        match byte {
            None => self.avail[level] = 0,
            Some(_) => self.avail[level] -= 1,
        }
        Ok(byte)
    }

    /// `read(b, off, length)` of the parent of `level`.
    fn parent_read(&mut self, level: usize, length: usize) -> Read<Option<usize>> {
        if level == 0 {
            Ok(self.stream.read(length))
        } else {
            self.read(level - 1, length)
        }
    }

    /// `read(b, off, length)` at `level`.
    fn read(&mut self, level: usize, length: usize) -> Read<Option<usize>> {
        if self.avail[level] == 0 {
            return Ok(None);
        }
        if length as u64 > self.avail[level] {
            let available = usize::try_from(self.avail[level]).unwrap_or(usize::MAX);
            let read = self.parent_read(level, available)?;
            self.avail[level] = 0;
            return Ok(read);
        }
        let read = self.parent_read(level, length)?;
        match read {
            None => self.avail[level] = 0,
            Some(count) => self.avail[level] -= count as u64,
        }
        Ok(read)
    }

    /// `readFully(b, off, length)` at `level`: the bytes it read.
    fn read_fully(&mut self, level: usize, mut length: usize) -> Read<Vec<u8>> {
        let start = self.stream.position();
        while length > 0 {
            match self.read(level, length)? {
                None => return Err(Thrown::Eof),
                Some(count) => length -= count,
            }
        }
        Ok(self.stream.data()[start..self.stream.position()].to_vec())
    }

    /// `skip(count)` at `level`.
    fn skip(&mut self, level: usize, count: i64) -> Read<i64> {
        if count <= 0 || self.avail[level] == 0 {
            return Ok(0);
        }
        let avail = i64::try_from(self.avail[level]).unwrap_or(i64::MAX);
        let mut remaining = count.min(avail);
        while remaining > 0 {
            let skipped = if level == 0 {
                self.stream.skip(remaining)?
            } else {
                self.skip(level - 1, remaining)?
            };
            let mut skipped = skipped.min(remaining);
            if skipped == 0 {
                let byte = if level == 0 {
                    self.stream.byte()
                } else {
                    self.byte(level - 1)?
                };
                if byte.is_none() {
                    self.avail[level] = 0;
                    break;
                }
                skipped = 1;
            } else if skipped < 0 {
                self.avail[level] = 0;
                break;
            }
            remaining -= skipped;
            self.avail[level] -= skipped.cast_unsigned();
        }
        Ok(count - remaining)
    }

    /// `readUnsignedByte` at `level`.
    fn unsigned_byte(&mut self, level: usize) -> Read<i64> {
        self.byte(level)?.map(i64::from).ok_or(Thrown::Eof)
    }

    /// `readUnsignedShort` at `level` (little-endian).
    fn unsigned_short(&mut self, level: usize) -> Read<i64> {
        let low = self.byte(level)?;
        let high = self.byte(level)?;
        match (low, high) {
            (Some(low), Some(high)) => Ok(i64::from(low) | (i64::from(high) << 8)),
            _ => Err(Thrown::Eof),
        }
    }

    /// `readUnsignedInt` at `level` (little-endian).
    fn unsigned_int(&mut self, level: usize) -> Read<i64> {
        let mut bytes = [None; 4];
        for byte in &mut bytes {
            *byte = self.byte(level)?;
        }
        let mut value = 0;
        for (shift, byte) in bytes.iter().enumerate() {
            value |= i64::from(byte.ok_or(Thrown::Eof)?) << (8 * shift);
        }
        Ok(value)
    }

    /// The `RIFFReader(stream)` constructor at `level`: the chunk code (empty
    /// when the parent ends in null padding), a `RIFF` or `LIST` chunk's
    /// type, and its size, which becomes its `avail`.
    fn open(&mut self, level: usize) -> Read<(Vec<u8>, Option<Vec<u8>>, u64)> {
        self.avail.truncate(level);
        self.avail.push(MAX_AVAIL);
        let first = loop {
            match self.byte(level)? {
                None => {
                    self.avail[level] = 0;
                    return Ok((Vec::new(), None, 0));
                }
                Some(0) => {}
                Some(byte) => break byte,
            }
        };
        let mut code = vec![first];
        code.extend(self.read_fully(level, 3)?);
        let size = self.unsigned_int(level)?.cast_unsigned();
        self.avail[level] = size;
        let mut kind = None;
        if code == b"RIFF" || code == b"LIST" {
            kind = Some(self.read_fully(level, 4)?);
        }
        Ok((code, kind, size))
    }

    /// `hasNextChunk`, finishing the open chunk first.
    fn has_next_chunk(&mut self) -> Read<bool> {
        self.finish_chunk()?;
        Ok(self.avail[0] != 0)
    }

    /// `finish` of the open chunk.
    fn finish_chunk(&mut self) -> Read<()> {
        if self.avail.len() > 1 && self.avail[1] != 0 {
            let avail = i64::try_from(self.avail[1]).unwrap_or(i64::MAX);
            self.skip(1, avail)?;
        }
        Ok(())
    }

    /// `nextChunk`: opens the next chunk and answers its size.
    fn next_chunk(&mut self) -> Read<u64> {
        self.finish_chunk()?;
        let (code, _, size) = self.open(1)?;
        self.chunk_code = code;
        Ok(size)
    }
}

/// Opens the root, checks `RIFF`/`WAVE`, and walks the chunks up to `data`,
/// reading each `fmt ` chunk with `read_format`; answers the fields the
/// last `fmt ` chunk gave.
fn walk(
    stream: &mut Stream<'_>,
    read_format: impl Fn(&mut Riff<'_, '_>) -> Read<Vec<i64>>,
) -> Read<Vec<i64>> {
    let mut riff = Riff {
        stream,
        avail: Vec::new(),
        chunk_code: Vec::new(),
    };
    let (code, kind, _) = riff.open(0)?;
    if code != b"RIFF" || kind.as_deref() != Some(b"WAVE".as_slice()) {
        return Err(Thrown::Unsupported);
    }
    let mut fields = None;
    let mut data_found = false;
    while riff.has_next_chunk()? {
        riff.next_chunk()?;
        if riff.chunk_code == b"fmt " {
            fields = Some(read_format(&mut riff)?);
        }
        if riff.chunk_code == b"data" {
            data_found = true;
            break;
        }
    }
    match fields {
        Some(fields) if data_found => Ok(fields),
        _ => Err(Thrown::Unsupported),
    }
}

/// `WaveExtensibleFileReader.getAudioFileFormatImpl`.
pub(super) fn wave_extensible(stream: &mut Stream<'_>) -> Read<Format> {
    let fields = walk(stream, |riff| {
        if riff.unsigned_short(1)? != WAVE_FORMAT_EXTENSIBLE {
            return Err(Thrown::Unsupported);
        }
        let channels = riff.unsigned_short(1)?;
        let sample_rate = riff.unsigned_int(1)?;
        riff.unsigned_int(1)?;
        let frame_size = riff.unsigned_short(1)?;
        let bits = riff.unsigned_short(1)?;
        if riff.unsigned_short(1)? != 22 {
            return Err(Thrown::Unsupported);
        }
        let valid_bits = riff.unsigned_short(1)?;
        if valid_bits > bits {
            return Err(Thrown::Unsupported);
        }
        let channel_mask = riff.unsigned_int(1)?;
        // `GUID.read`.
        let mut fields = vec![
            channels,
            sample_rate,
            frame_size,
            bits,
            valid_bits,
            channel_mask,
        ];
        fields.push(riff.unsigned_int(1)?);
        fields.push(riff.unsigned_short(1)?);
        fields.push(riff.unsigned_short(1)?);
        for _ in 0..8 {
            fields.push(riff.unsigned_byte(1)?);
        }
        Ok(fields)
    })?;
    let [
        channels,
        sample_rate,
        frame_size,
        bits,
        valid_bits,
        channel_mask,
        sub_type,
        tail @ ..,
    ] = fields.as_slice()
    else {
        return Err(Thrown::Unsupported);
    };
    let encoding = match (*sub_type, tail == GUID_TAIL) {
        (1, true) if *bits == 8 => Encoding::PcmUnsigned,
        (1, true) => Encoding::PcmSigned,
        (3, true) => Encoding::PcmFloat,
        _ => return Err(Thrown::Unsupported),
    };
    // `dataSize / audioformat.getFrameSize()`.
    if *frame_size == 0 {
        return Err(Thrown::Failed("ArithmeticException: / by zero".to_owned()));
    }
    let mut properties = Vec::new();
    if *channel_mask != 0 {
        properties.push(("channelOrder", channel_order(*channel_mask)));
        properties.push(("channelMask", channel_mask.to_string()));
    }
    properties.push(("validBitsPerSample", valid_bits.to_string()));
    Ok(Format {
        content_type: Some("audio/vnd.wave"),
        channels: i32::try_from(*channels).unwrap_or(0),
        sample_rate: long_to_float(*sample_rate),
        bits: i32::try_from(*bits).unwrap_or(0),
        encoding,
        properties,
    })
}

/// Java's `long` to `float` conversion of an unsigned 32-bit value.
fn long_to_float(value: i64) -> f32 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "Java's long to float conversion rounds the same way"
    )]
    let value = value as f32;
    value
}

/// `decodeChannelMask` of a non-zero mask.
fn channel_order(mask: i64) -> String {
    let mut names = Vec::new();
    for bit in 0..64 {
        if mask & (1 << bit) != 0 {
            names.push(
                CHANNEL_NAMES
                    .get(bit)
                    .map_or_else(|| format!("w{}", bit + 1), |name| (*name).to_owned()),
            );
        }
    }
    names.join(" ")
}

/// `WaveFloatFileReader.getAudioFileFormatImpl`.
pub(super) fn wave_float(stream: &mut Stream<'_>) -> Read<Format> {
    let fields = walk(stream, |riff| {
        if riff.unsigned_short(1)? != WAVE_FORMAT_IEEE_FLOAT {
            return Err(Thrown::Unsupported);
        }
        let channels = riff.unsigned_short(1)?;
        let sample_rate = riff.unsigned_int(1)?;
        riff.unsigned_int(1)?;
        let frame_size = riff.unsigned_short(1)?;
        if frame_size == 0 {
            return Err(Thrown::Unsupported);
        }
        let bits = riff.unsigned_short(1)?;
        Ok(vec![channels, sample_rate, bits])
    })?;
    let [channels, sample_rate, bits] = fields.as_slice() else {
        return Err(Thrown::Unsupported);
    };
    Ok(Format {
        content_type: Some("audio/vnd.wave"),
        channels: i32::try_from(*channels).unwrap_or(0),
        sample_rate: long_to_float(*sample_rate),
        bits: i32::try_from(*bits).unwrap_or(0),
        encoding: Encoding::PcmFloat,
        properties: Vec::new(),
    })
}
