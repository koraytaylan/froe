//! The file access and the value types `OneNoteParser` works with: Tika's
//! `OneNoteDirectFileResource` (a `RandomAccessFile` over the input), the
//! `OneNotePtr` cursor's primitive reads, and the structures
//! `OneNoteDocument` records.
//!
//! The cursor keeps its own `offset` beside the file's position, and the
//! two drift apart exactly where Tika lets them: the integer reads seek to
//! the offset first, the GUID reads read wherever the file is, and a byte
//! read at the end of the file advances the offset but not the file. The
//! text depends on that drift — a GUID read after a reposition reads at the
//! reposition — so it is kept.

use std::collections::HashMap;

/// Why a step of the parse stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Fault {
    /// A Java `IOException`, which one `catch` in
    /// `deserializePropertyValueFromPropertyID` swallows.
    Io(&'static str),
    /// Any other `Throwable`: the image's parse throws.
    Thrown(String),
    /// The image's outcome depends on what the cause names.
    Undecidable(crate::tika::Undecidable, String),
    /// `WriteOutContentHandler`'s limit stopped the parse.
    Limit,
}

impl Fault {
    /// A Java exception other than an `IOException`.
    pub(super) fn thrown(reason: impl Into<String>) -> Self {
        Self::Thrown(reason.into())
    }

    /// A parse whose outcome in the image depends on `cause`.
    pub(super) fn undecidable(cause: crate::tika::Undecidable, reason: impl Into<String>) -> Self {
        Self::Undecidable(cause, reason.into())
    }
}

/// A step that may fault.
pub(super) type Outcome<T = ()> = Result<T, Fault>;

/// `OneNoteDirectFileResource`: the input as a `RandomAccessFile`.
pub(super) struct FileAccess<'a> {
    bytes: &'a [u8],
    position: i64,
}

impl<'a> FileAccess<'a> {
    /// The file over `bytes`, positioned at its start.
    pub(super) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    /// `size()`.
    pub(super) fn size(&self) -> i64 {
        self.bytes.len() as i64
    }

    /// `position()`.
    pub(super) fn position(&self) -> i64 {
        self.position
    }

    /// `position(long)`: past the end is refused by the resource, a
    /// negative position by `RandomAccessFile.seek`.
    pub(super) fn seek(&mut self, position: i64) -> Outcome {
        if position > self.size() {
            return Err(Fault::Io("requesting seek past end of stream"));
        }
        if position < 0 {
            return Err(Fault::Io("Negative seek offset"));
        }
        self.position = position;
        Ok(())
    }

    /// `read()`: the next byte, or -1 at the end without moving.
    pub(super) fn read_byte(&mut self) -> i32 {
        match self.bytes.get(self.position as usize) {
            Some(&byte) => {
                self.position += 1;
                i32::from(byte)
            }
            None => -1,
        }
    }

    /// Zero-copy [`Self::read_exact`]: borrows the consumed slice without
    /// allocating, updating `position` and checking EOF identically.
    pub(super) fn slice_exact(&mut self, length: usize) -> Outcome<&'a [u8]> {
        let start = self.position as usize;
        let available = self.bytes.len().saturating_sub(start);
        let taken = available.min(length);
        let bytes = &self.bytes[start..start + taken];
        self.position += taken as i64;
        if taken < length {
            return Err(Fault::Io("End of stream reached earlier than expected"));
        }
        Ok(bytes)
    }

    /// Zero-copy [`Self::read_allocated`]: borrows the slice after checking
    /// for a negative length.
    pub(super) fn slice_allocated(&mut self, length: i32) -> Outcome<&'a [u8]> {
        let Ok(length) = usize::try_from(length) else {
            return Err(Fault::thrown(format!(
                "IllegalArgumentException: capacity < 0: ({length} < 0)"
            )));
        };
        self.slice_exact(length)
    }

    /// `read(ByteBuffer)` into a buffer of `length` bytes: what is there is
    /// consumed, and a buffer the file cannot fill throws once the file
    /// is exhausted.
    pub(super) fn read_exact(&mut self, length: usize) -> Outcome<Vec<u8>> {
        self.slice_exact(length).map(<[u8]>::to_vec)
    }

    /// `ByteBuffer.allocate(length)` then `read`: a negative length is
    /// `IllegalArgumentException`.
    pub(super) fn read_allocated(&mut self, length: i32) -> Outcome<Vec<u8>> {
        self.slice_allocated(length).map(<[u8]>::to_vec)
    }
}

/// Tika's `GUID`: sixteen `int`s, the first eight reordered from the file's
/// little-endian fields, -1 where the file ended.
pub(super) type Guid = [i16; 16];

/// `ExtendedGUID`: a GUID and a number.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct ExtendedGuid {
    /// The GUID.
    pub(super) guid: Guid,
    /// `n`.
    pub(super) number: i64,
}

/// `FileChunkReference`: a start and a byte count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ChunkReference {
    /// `stp`.
    pub(super) start: i64,
    /// `cb`.
    pub(super) count: i64,
}

impl ChunkReference {
    /// `FileChunkReference.nil()`.
    pub(super) const NIL: Self = Self {
        start: -1,
        count: 0,
    };
}

/// `OneNotePtr`'s position: the offset it reads at and the end it reads
/// up to.
#[derive(Clone, Copy, Debug)]
pub(super) struct Cursor {
    /// `offset`.
    pub(super) offset: i64,
    /// `end`.
    pub(super) end: i64,
}

impl Cursor {
    /// `new OneNotePtr(document, resource)`: at the file's position,
    /// ending at its size.
    pub(super) fn at_file(file: &FileAccess<'_>) -> Self {
        Self {
            offset: file.position(),
            end: file.size(),
        }
    }

    /// `reposition(FileChunkReference)`.
    pub(super) fn reposition(
        &mut self,
        file: &mut FileAccess<'_>,
        chunk: ChunkReference,
    ) -> Outcome {
        self.reposition_offset(file, chunk.start)?;
        self.end = self.offset.wrapping_add(chunk.count);
        Ok(())
    }

    /// `reposition(long)`: the offset moves, the end stays.
    pub(super) fn reposition_offset(&mut self, file: &mut FileAccess<'_>, offset: i64) -> Outcome {
        self.offset = offset;
        file.seek(offset)
    }

    /// `end - offset`, as `size()` and `roomLeft()` read it.
    pub(super) fn room(&self) -> i64 {
        self.end.wrapping_sub(self.offset)
    }

    /// Seeks the file to the offset when it is elsewhere, as every read but
    /// the GUID's does first.
    fn synchronize(&self, file: &mut FileAccess<'_>) -> Outcome {
        if file.position() != self.offset {
            file.seek(self.offset)?;
        }
        Ok(())
    }

    /// `deserializeGUID`: sixteen single-byte reads wherever the file is.
    pub(super) fn guid(&mut self, file: &mut FileAccess<'_>) -> Guid {
        let mut read = [0; 16];
        for byte in &mut read {
            *byte = file.read_byte() as i16;
        }
        self.offset = file.position();
        let mut guid = read;
        guid[..4].copy_from_slice(&[read[3], read[2], read[1], read[0]]);
        guid[4..8].copy_from_slice(&[read[5], read[4], read[7], read[6]]);
        guid
    }

    /// `deserializeExtendedGUID`.
    pub(super) fn extended_guid(&mut self, file: &mut FileAccess<'_>) -> Outcome<ExtendedGuid> {
        let guid = self.guid(file);
        let number = self.u32(file)?;
        Ok(ExtendedGuid { guid, number })
    }

    /// `deserializeLittleEndianChar`: one byte as a `char`; at the end of
    /// the file -1, which is `0xFFFF`, and the offset moves regardless.
    pub(super) fn char(&mut self, file: &mut FileAccess<'_>) -> Outcome<i64> {
        self.synchronize(file)?;
        let read = file.read_byte();
        self.offset = self.offset.wrapping_add(1);
        Ok(i64::from(read as u16))
    }

    /// `deserializeLittleEndianShort`: two single-byte reads.
    pub(super) fn u16(&mut self, file: &mut FileAccess<'_>) -> Outcome<i64> {
        self.synchronize(file)?;
        let low = file.read_byte() & 0xff;
        let high = file.read_byte() & 0xff;
        self.offset = file.position();
        Ok(i64::from(low + (high << 8)))
    }

    /// `deserializeLittleEndianInt`: an unsigned 32-bit value.
    pub(super) fn u32(&mut self, file: &mut FileAccess<'_>) -> Outcome<i64> {
        let bytes = self.bytes(file, 4)?;
        Ok(i64::from(u32::from_le_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3],
        ])))
    }

    /// `deserializeLittleEndianLong`.
    pub(super) fn i64(&mut self, file: &mut FileAccess<'_>) -> Outcome<i64> {
        let bytes = self.bytes(file, 8)?;
        let mut array = [0; 8];
        array.copy_from_slice(&bytes);
        Ok(i64::from_le_bytes(array))
    }

    /// `deserializeBytes`.
    pub(super) fn bytes(&mut self, file: &mut FileAccess<'_>, length: usize) -> Outcome<Vec<u8>> {
        self.synchronize(file)?;
        let bytes = file.read_exact(length)?;
        self.offset = file.position();
        Ok(bytes)
    }

    /// `deserializeFileChunkReference64`: two 32-bit values.
    pub(super) fn chunk_reference_64(
        &mut self,
        file: &mut FileAccess<'_>,
    ) -> Outcome<ChunkReference> {
        let start = self.u32(file)?;
        let count = self.u32(file)?;
        Ok(ChunkReference { start, count })
    }

    /// `deserializeFileChunkReference64x32`: a 64-bit start, a 32-bit count.
    pub(super) fn chunk_reference_64x32(
        &mut self,
        file: &mut FileAccess<'_>,
    ) -> Outcome<ChunkReference> {
        let start = self.i64(file)?;
        let count = self.u32(file)?;
        Ok(ChunkReference { start, count })
    }
}

/// `Revision`: the global identification table of one revision and the
/// revision it depends on.
#[derive(Clone, Debug, Default)]
pub(super) struct Revision {
    /// `globalId`: compact index to GUID.
    pub(super) global_ids: HashMap<i64, Guid>,
    /// `dependent`.
    pub(super) dependent: ExtendedGuid,
}

/// `PropertyValue`: one property of a property set.
#[derive(Clone, Debug, Default)]
pub(super) struct PropertyValue {
    /// `propertyId.pid`; 0 for a value never deserialized.
    pub(super) property_id: i64,
    /// `propertyId.type`.
    pub(super) property_type: i64,
    /// `scalar`.
    pub(super) scalar: i64,
    /// `compactIDs`, resolved.
    pub(super) compact_ids: Vec<ExtendedGuid>,
    /// `propertySet`.
    pub(super) property_set: Vec<PropertyValue>,
    /// `rawData`: where a type-7 value's bytes are.
    pub(super) raw_data: ChunkReference,
}

/// `FileNodeList`.
#[derive(Clone, Debug, Default)]
pub(super) struct FileNodeList {
    /// Whether a fragment header was read (`fileNodeListHeader != null`).
    pub(super) has_header: bool,
    /// `children`.
    pub(super) children: Vec<FileNode>,
}

/// `FileNode`, as far as the walk reads it.
#[derive(Clone, Debug, Default)]
pub(super) struct FileNode {
    /// `id`.
    pub(super) id: i64,
    /// `size`.
    pub(super) size: i64,
    /// `baseType`.
    pub(super) base_type: i64,
    /// `gosid`.
    pub(super) gosid: ExtendedGuid,
    /// `ref`.
    pub(super) reference: ChunkReference,
    /// `childFileNodeList`.
    pub(super) children: FileNodeList,
    /// `propertySet`.
    pub(super) property_set: Option<Vec<PropertyValue>>,
    /// `subType.fileDataStoreObjectReference.ref.fileData`.
    pub(super) file_data: Option<ChunkReference>,
}
