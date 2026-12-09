//! The stream `AudioSystem.getAudioFileFormat` hands each reader:
//! `AudioParser`'s `SkipFullyInputStream` over Tika's `TikaInputStream`,
//! rewound to the start between readers (`SunFileReader` marks and resets
//! it). A `skip` either skips every byte asked (`IOUtils.skipFully`) or
//! throws: `EOFException` at the end, `IllegalArgumentException` for a
//! negative count.

/// What a reader throws.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Thrown {
    /// `UnsupportedAudioFileException`.
    Unsupported,
    /// `EOFException`, which `SunFileReader` turns into
    /// `UnsupportedAudioFileException`.
    Eof,
    /// Anything else, which fails the parse.
    Failed(String),
    /// A parse whose outcome depends on the JVM's heap.
    HeapDependent(String),
}

/// A reader's result.
pub(super) type Read<T> = Result<T, Thrown>;

/// The stream, from the start of the input.
pub(super) struct Stream<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> Stream<'a> {
    /// The stream at the start of `data`.
    pub(super) fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    /// The input.
    pub(super) fn data(&self) -> &'a [u8] {
        self.data
    }

    /// How many bytes were read.
    pub(super) fn position(&self) -> usize {
        self.position
    }

    /// `read()`: `None` at the end.
    pub(super) fn byte(&mut self) -> Option<u8> {
        let byte = *self.data.get(self.position)?;
        self.position += 1;
        Some(byte)
    }

    /// `read(b, off, length)`: how many bytes it read, `None` at the end.
    pub(super) fn read(&mut self, length: usize) -> Option<usize> {
        if length == 0 {
            return Some(0);
        }
        let count = length.min(self.data.len() - self.position);
        if count == 0 {
            return None;
        }
        self.position += count;
        Some(count)
    }

    /// `skip(count)`: `IOUtils.skipFully`.
    pub(super) fn skip(&mut self, count: i64) -> Read<i64> {
        let Ok(wanted) = usize::try_from(count) else {
            return Err(Thrown::Failed(format!(
                "IllegalArgumentException: Skip count must be non-negative, actual: {count}"
            )));
        };
        let remaining = self.data.len() - self.position;
        if wanted > remaining {
            self.position = self.data.len();
            return Err(Thrown::Eof);
        }
        self.position += wanted;
        Ok(count)
    }

    /// `DataInputStream.readInt`.
    pub(super) fn int(&mut self) -> Read<i32> {
        let mut bytes = [0; 4];
        for byte in &mut bytes {
            *byte = self.byte().ok_or(Thrown::Eof)?;
        }
        Ok(i32::from_be_bytes(bytes))
    }

    /// `DataInputStream.readShort`.
    pub(super) fn short(&mut self) -> Read<i16> {
        let high = self.byte().ok_or(Thrown::Eof)?;
        let low = self.byte().ok_or(Thrown::Eof)?;
        Ok(i16::from_be_bytes([high, low]))
    }

    /// `DataInputStream.readUnsignedShort`.
    pub(super) fn unsigned_short(&mut self) -> Read<i32> {
        Ok(i32::from(self.short()?.cast_unsigned()))
    }

    /// `SunFileReader.rllong`: a little-endian `int`.
    pub(super) fn rl_int(&mut self) -> Read<i32> {
        Ok(self.int()?.swap_bytes())
    }

    /// `SunFileReader.rlshort`: a little-endian `short`.
    pub(super) fn rl_short(&mut self) -> Read<i16> {
        Ok(self.short()?.swap_bytes())
    }

    /// `DataInputStream.skipBytes(count)`.
    pub(super) fn skip_bytes(&mut self, count: i32) -> Read<i32> {
        if count <= 0 {
            return Ok(0);
        }
        self.skip(i64::from(count))?;
        Ok(count)
    }
}
