//! The JDK's Java-side JPEG metadata parser (`JPEGMetadata(isStream,
//! inThumb, iis, reader)` over a `JPEGBuffer`), as far as `DCTFilter`
//! observes it: the exception it throws, the first `SOF`'s component count
//! (`NumChannels` of the standard tree), and what building the native tree
//! throws or yields (`app14Adobe`'s `transform`).
//!
//! The parser trusts its buffer: segments index the 4096-byte array without
//! bounds checks of their own (an overrun is Java's
//! `ArrayIndexOutOfBoundsException`), `bufAvail` drifts from what was
//! actually consumed (`SOF` and friends subtract the declared length but
//! advance the pointer by what they read), and a negative skip moves the
//! window back over stale bytes. The model keeps the array, the counters and
//! their arithmetic exactly.

use super::icc;
use super::stream::Stream;
use crate::tika::pdf::cos::{PdfError, PdfResult};

/// `JPEGBuffer.BUFFER_SIZE`.
const BUFFER_SIZE: i32 = 4096;

/// `DQTMarkerSegment.Qtable.zigzag`: where natural position `i` sits in the
/// stream.
const ZIGZAG: [i32; 64] = [
    0, 1, 5, 6, 14, 15, 27, 28, 2, 4, 7, 13, 16, 26, 29, 42, 3, 8, 12, 17, 25, 30, 41, 43, 9, 11,
    18, 24, 31, 40, 44, 53, 10, 19, 23, 32, 39, 45, 52, 54, 20, 22, 33, 38, 46, 51, 55, 60, 21, 34,
    37, 47, 50, 56, 59, 61, 35, 36, 48, 49, 57, 58, 62, 63,
];

/// Java's `ArrayIndexOutOfBoundsException` for an array access.
pub(super) fn index_error(index: i64, length: usize) -> PdfError {
    PdfError::Runtime(format!(
        "java.lang.ArrayIndexOutOfBoundsException: Index {index} out of bounds for length {length}"
    ))
}

/// Java's `NegativeArraySizeException` for `new byte[length]`.
pub(super) fn negative_size(length: i32) -> PdfError {
    PdfError::Runtime(format!("java.lang.NegativeArraySizeException: {length}"))
}

/// `new byte[length]`.
fn new_array(length: i32) -> PdfResult<Vec<u8>> {
    usize::try_from(length)
        .map(|size| vec![0; size])
        .map_err(|_| negative_size(length))
}

/// `System.arraycopy`'s checks for byte arrays (`HotSpot`'s messages).
pub(super) fn check_copy(source: (i32, usize), target: (i32, usize), length: i32) -> PdfResult<()> {
    let ((source_position, source_length), (target_position, target_length)) = (source, target);
    let fail = |message: String| {
        Err(PdfError::Runtime(format!(
            "java.lang.ArrayIndexOutOfBoundsException: {message}"
        )))
    };
    if source_position < 0 {
        return fail(format!(
            "arraycopy: source index {source_position} out of bounds for byte[{source_length}]"
        ));
    }
    if target_position < 0 {
        return fail(format!(
            "arraycopy: destination index {target_position} out of bounds for byte[{target_length}]"
        ));
    }
    if length < 0 {
        return fail(format!("arraycopy: length {length} is negative"));
    }
    let source_end = (length as u32).wrapping_add(source_position as u32);
    if source_end > source_length as u32 {
        return fail(format!(
            "arraycopy: last source index {source_end} out of bounds for byte[{source_length}]"
        ));
    }
    let target_end = (length as u32).wrapping_add(target_position as u32);
    if target_end > target_length as u32 {
        return fail(format!(
            "arraycopy: last destination index {target_end} out of bounds for byte[{target_length}]"
        ));
    }
    Ok(())
}

/// `JPEGBuffer`.
struct Buffer<'s, 'a> {
    /// `buf`.
    bytes: Vec<u8>,
    /// `bufAvail`.
    available: i32,
    /// `bufPtr`.
    pointer: i32,
    /// `iis`.
    stream: &'s mut Stream<'a>,
}

impl<'s, 'a> Buffer<'s, 'a> {
    /// A fresh buffer over the stream.
    fn new(stream: &'s mut Stream<'a>) -> Self {
        Self {
            bytes: vec![0; BUFFER_SIZE as usize],
            available: 0,
            pointer: 0,
            stream,
        }
    }

    /// `buf[index]` as Java's signed byte.
    fn at(&self, index: i32) -> PdfResult<i8> {
        usize::try_from(index)
            .ok()
            .and_then(|slot| self.bytes.get(slot))
            .map(|&byte| byte as i8)
            .ok_or_else(|| index_error(i64::from(index), self.bytes.len()))
    }

    /// `buf[index] & 0xff`.
    fn unsigned(&self, index: i32) -> PdfResult<i32> {
        Ok(i32::from(self.at(index)? as u8))
    }

    /// `buf[bufPtr++]` as a signed byte.
    fn next(&mut self) -> PdfResult<i8> {
        let index = self.pointer;
        self.pointer = self.pointer.wrapping_add(1);
        self.at(index)
    }

    /// `buf[bufPtr++] & 0xff`.
    fn next_unsigned(&mut self) -> PdfResult<i32> {
        Ok(i32::from(self.next()? as u8))
    }

    /// `loadBuf(count)`.
    fn load(&mut self, count: i32) -> PdfResult<()> {
        if count != 0 {
            if self.available >= count {
                return Ok(());
            }
        } else if self.available == BUFFER_SIZE {
            return Ok(());
        }
        if self.available > 0 && self.available < BUFFER_SIZE {
            check_copy(
                (self.pointer, self.bytes.len()),
                (0, self.bytes.len()),
                self.available,
            )?;
            let start = self.pointer as usize;
            self.bytes
                .copy_within(start..start + self.available as usize, 0);
        }
        let read = self.stream.read_into(
            &mut self.bytes,
            self.available,
            BUFFER_SIZE.wrapping_sub(self.available),
        )?;
        if read != -1 {
            self.available += read;
        }
        self.pointer = 0;
        if self.available < BUFFER_SIZE.min(count) {
            return Err(PdfError::Io("Image Format Error".to_owned()));
        }
        Ok(())
    }

    /// `readData(new byte[length])`, the array allocated first.
    fn read_data(&mut self, length: i32) -> PdfResult<Vec<u8>> {
        let mut data = new_array(length)?;
        let mut count = length;
        if self.available >= count {
            check_copy((self.pointer, self.bytes.len()), (0, data.len()), count)?;
            let start = self.pointer as usize;
            data.copy_from_slice(&self.bytes[start..start + count as usize]);
            self.available -= count;
            self.pointer += count;
            return Ok(data);
        }
        let mut offset = 0;
        if self.available > 0 {
            check_copy(
                (self.pointer, self.bytes.len()),
                (0, data.len()),
                self.available,
            )?;
            let (start, size) = (self.pointer as usize, self.available as usize);
            data[..size].copy_from_slice(&self.bytes[start..start + size]);
            offset = self.available;
            count -= self.available;
            self.available = 0;
            self.pointer = 0;
        }
        if self.stream.read_into(&mut data, offset, count)? != count {
            return Err(PdfError::Io("Image format Error".to_owned()));
        }
        Ok(data)
    }

    /// `skipData(count)`: a negative count moves the window back.
    fn skip_data(&mut self, mut count: i32) -> PdfResult<()> {
        if self.available >= count {
            self.available -= count;
            self.pointer = self.pointer.wrapping_add(count);
            return Ok(());
        }
        if self.available > 0 {
            count -= self.available;
            self.available = 0;
            self.pointer = 0;
        }
        if self.stream.skip(i64::from(count))? != i64::from(count) {
            return Err(PdfError::Io("Image format Error".to_owned()));
        }
        Ok(())
    }

    /// `pushBack()`.
    fn push_back(&mut self) -> PdfResult<()> {
        self.stream
            .seek(self.stream.position() - i64::from(self.available))?;
        self.available = 0;
        self.pointer = 0;
        Ok(())
    }

    /// `getStreamPosition()`.
    fn stream_position(&self) -> i64 {
        self.stream.position() - i64::from(self.available)
    }

    /// `scanForFF`: to the byte after the next `FF`s, or an inserted `EOI`
    /// at the end of the data.
    fn scan_for_ff(&mut self) -> PdfResult<()> {
        let mut found = false;
        while !found {
            while self.available > 0 {
                let byte = self.next()?;
                self.available -= 1;
                if byte == -1 {
                    found = true;
                    break;
                }
            }
            self.load(0)?;
            if found {
                while self.available > 0 && self.at(self.pointer)? == -1 {
                    self.pointer += 1;
                    self.available -= 1;
                }
            }
            if self.available == 0 {
                self.bytes[0] = 0xd9;
                self.available = 1;
                self.pointer = 0;
                found = true;
            }
        }
        Ok(())
    }

    /// `MarkerSegment(buffer)`: the tag and the length without itself; the
    /// segment (or a full buffer) loaded.
    fn segment_header(&mut self) -> PdfResult<i32> {
        self.load(3)?;
        self.next()?;
        let mut length = self.next_unsigned()? << 8;
        length |= self.next_unsigned()?;
        length -= 2;
        if length < 0 {
            return Err(PdfError::Io(format!("Invalid segment length: {length}")));
        }
        self.available -= 3;
        self.load(length)?;
        Ok(length)
    }

    /// Whether `buf[bufPtr + 3 ..]` spells `signature` (Java's `&&` chain:
    /// it stops at the first mismatch).
    fn identifies(&self, signature: &[u8]) -> PdfResult<bool> {
        for (offset, &expected) in (3..).zip(signature) {
            if self.at(self.pointer + offset)? != expected as i8 {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// A parsed segment, kept as far as the reader looks at it.
#[derive(Debug)]
enum Segment {
    /// `JFIFMarkerSegment`.
    Jfif(Jfif),
    /// `SOFMarkerSegment`: the component identifiers (signed bytes).
    Frame(Vec<i8>),
    /// `SOSMarkerSegment`: the component selectors (signed bytes).
    Scan(Vec<i8>),
    /// `AdobeMarkerSegment`: `transform`.
    Adobe(i32),
    /// `DHTMarkerSegment`: each table's value count.
    Huffman(Vec<usize>),
    /// Any other segment (`DQT`, `DRI`, `COM`, unknown).
    Other,
}

/// `JFIFMarkerSegment`'s extensions and ICC state.
#[derive(Debug, Default)]
struct Jfif {
    /// Each `JFXX` extension: the thumbnail's metadata for a JPEG one.
    extensions: Vec<Option<Metadata>>,
    /// `iccSegment.profile`.
    profile: Option<Vec<u8>>,
    /// `tempICCSegment`, while chunks are still missing.
    pending: Option<IccChunks>,
    /// `inICC`.
    in_icc: bool,
}

/// An `ICCMarkerSegment` being assembled.
#[derive(Debug)]
struct IccChunks {
    /// `chunks`: each with its two header bytes.
    chunks: Vec<Vec<u8>>,
    /// `length`.
    length: i32,
    /// `numChunks`.
    count: i32,
}

/// The metadata of one image (or a JFXX thumbnail).
#[derive(Debug)]
pub(super) struct Metadata {
    /// `markerSequence`.
    segments: Vec<Segment>,
}

/// Where the parse runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// Stream (tables-only) metadata.
    Stream,
    /// An image's metadata.
    Image,
    /// A JFXX JPEG thumbnail's metadata.
    Thumbnail,
}

/// `new JPEGMetadata(kind, iis, reader)` from the stream's position.
pub(super) fn parse(stream: &mut Stream<'_>, kind: Kind) -> PdfResult<Metadata> {
    let mut buffer = Buffer::new(stream);
    buffer.load(0)?;
    if buffer.unsigned(0)? != 0xff || buffer.unsigned(1)? != 0xd8 || buffer.unsigned(2)? != 0xff {
        return Err(PdfError::Io("Image format error".to_owned()));
    }
    buffer.available -= 2;
    buffer.pointer = 2;
    let mut metadata = Metadata {
        segments: Vec::new(),
    };
    loop {
        buffer.load(1)?;
        buffer.scan_for_ff()?;
        let marker = buffer.unsigned(buffer.pointer)?;
        match marker {
            0 | 0xd0..=0xd7 | 0xd9 => {
                buffer.available -= 1;
                buffer.pointer += 1;
                if marker == 0xd9 {
                    break;
                }
            }
            _ => metadata.read_segment(&mut buffer, marker, kind)?,
        }
    }
    buffer.push_back()?;
    if !metadata.is_consistent(kind) {
        return Err(PdfError::Io(
            "Inconsistent metadata read from stream".to_owned(),
        ));
    }
    Ok(metadata)
}

/// `IIOException` for a segment the stream metadata may not hold.
fn not_in_stream(what: &str) -> PdfError {
    PdfError::Io(format!("{what} not permitted in stream metadata"))
}

impl Metadata {
    /// One segment's constructor, by marker.
    fn read_segment(
        &mut self,
        buffer: &mut Buffer<'_, '_>,
        marker: i32,
        kind: Kind,
    ) -> PdfResult<()> {
        let segment = match marker {
            0xc0..=0xc2 if kind == Kind::Stream => return Err(not_in_stream("SOF")),
            0xc0..=0xc2 => read_frame(buffer)?,
            0xdb => read_quantization(buffer)?,
            0xc4 => read_huffman(buffer)?,
            0xdd => {
                let length = buffer.segment_header()?;
                buffer.next()?;
                buffer.next()?;
                buffer.available -= length;
                Segment::Other
            }
            0xe0 => match self.read_app0(buffer, kind)? {
                Some(segment) => segment,
                None => return Ok(()),
            },
            0xe2 => match self.read_app2(buffer, kind)? {
                Some(segment) => segment,
                None => return Ok(()),
            },
            0xee => {
                buffer.load(8)?;
                if buffer.identifies(b"Adobe")? {
                    if kind == Kind::Stream {
                        return Err(not_in_stream("Adobe APP14 markers"));
                    }
                    read_adobe(buffer)?
                } else {
                    read_unknown(buffer)?
                }
            }
            0xda if kind == Kind::Stream => return Err(not_in_stream("SOS")),
            0xda => read_scan(buffer)?,
            _ => read_unknown(buffer)?,
        };
        self.segments.push(segment);
        Ok(())
    }

    /// The first segment if it is the JFIF one (`findMarkerSegment`: JFIF
    /// can only be first).
    fn jfif(&mut self) -> Option<&mut Jfif> {
        match self.segments.first_mut() {
            Some(Segment::Jfif(jfif)) => Some(jfif),
            _ => None,
        }
    }

    /// The `APP0` case: JFIF, JFXX, or an unknown segment.
    fn read_app0(&mut self, buffer: &mut Buffer<'_, '_>, kind: Kind) -> PdfResult<Option<Segment>> {
        buffer.load(8)?;
        if buffer.identifies(b"JFIF\0")? {
            return match kind {
                Kind::Thumbnail => {
                    read_jfif(buffer)?;
                    Ok(None)
                }
                Kind::Stream => Err(not_in_stream("JFIF")),
                Kind::Image if !self.segments.is_empty() => Err(PdfError::Io(
                    "JFIF APP0 must be first marker after SOI".to_owned(),
                )),
                Kind::Image => Ok(Some(Segment::Jfif(read_jfif(buffer)?))),
            };
        }
        if buffer.identifies(b"JFXX\0")? {
            match kind {
                Kind::Stream => return Err(not_in_stream("JFXX")),
                Kind::Thumbnail => {
                    return Err(PdfError::Io(
                        "JFXX markers not allowed in JFIF JPEG thumbnail".to_owned(),
                    ));
                }
                Kind::Image => {}
            }
            let Some(jfif) = self.jfif() else {
                return Err(PdfError::Io(
                    "JFXX encountered without prior JFIF!".to_owned(),
                ));
            };
            let extension = read_extension(buffer)?;
            jfif.extensions.push(extension);
            return Ok(None);
        }
        Ok(Some(read_unknown(buffer)?))
    }

    /// The `APP2` case: an ICC chunk joins the JFIF segment if there is
    /// one, else it is an unknown segment.
    fn read_app2(&mut self, buffer: &mut Buffer<'_, '_>, kind: Kind) -> PdfResult<Option<Segment>> {
        buffer.load(15)?;
        if !buffer.identifies(b"ICC_PROFILE\0")? {
            return Ok(Some(read_unknown(buffer)?));
        }
        if kind == Kind::Stream {
            return Err(not_in_stream("ICC profiles"));
        }
        let Some(jfif) = self.jfif() else {
            return Ok(Some(read_unknown(buffer)?));
        };
        jfif.add_icc(buffer)?;
        Ok(None)
    }

    /// `isConsistent()`.
    fn is_consistent(&self, kind: Kind) -> bool {
        if kind == Kind::Stream {
            return true;
        }
        let jfif = matches!(self.segments.first(), Some(Segment::Jfif(_)));
        let adobe = self.segments.iter().find_map(|segment| match segment {
            Segment::Adobe(transform) => Some(*transform),
            _ => None,
        });
        let Some(identifiers) = self.frame() else {
            let scan = self
                .segments
                .iter()
                .any(|segment| matches!(segment, Segment::Scan(_)));
            return !(jfif || adobe.is_some() || scan);
        };
        let count = identifiers.len();
        let scanned = self.count_scan_bands();
        if scanned != 0 && scanned != count {
            return false;
        }
        if jfif {
            if count != 1 && count != 3 {
                return false;
            }
            if (1..)
                .zip(identifiers)
                .any(|(expected, &identifier)| i32::from(identifier) != expected)
            {
                return false;
            }
            if let Some(transform) = adobe
                && ((count == 1 && transform != 0) || (count == 3 && transform != 1))
            {
                return false;
            }
        }
        true
    }

    /// The first `SOF`'s component identifiers.
    fn frame(&self) -> Option<&Vec<i8>> {
        self.segments.iter().find_map(|segment| match segment {
            Segment::Frame(identifiers) => Some(identifiers),
            _ => None,
        })
    }

    /// `countScanBands()`: distinct selectors over all scans.
    fn count_scan_bands(&self) -> usize {
        let mut seen: Vec<i8> = Vec::new();
        for segment in &self.segments {
            if let Segment::Scan(selectors) = segment {
                for selector in selectors {
                    if !seen.contains(selector) {
                        seen.push(*selector);
                    }
                }
            }
        }
        seen.len()
    }

    /// `NumChannels` of the standard tree: the first `SOF`'s component
    /// count, none without a `SOF`.
    pub(super) fn channel_count(&self) -> Option<usize> {
        self.frame().map(Vec::len)
    }

    /// `getAdobeTransform(metadata)`: builds the native tree (what that
    /// throws), then the last `app14Adobe` of the first `markerSequence` in
    /// document order — a JFXX JPEG thumbnail's, if there is one.
    pub(super) fn adobe_transform(&self) -> PdfResult<i32> {
        let mut sequence = self;
        let mut thumbnail_found = false;
        if let Some(Segment::Jfif(jfif)) = self.segments.first() {
            for thumbnail in jfif.extensions.iter().flatten() {
                thumbnail.check_native_nodes()?;
                if !thumbnail_found {
                    sequence = thumbnail;
                    thumbnail_found = true;
                }
            }
            if let Some(profile) = &jfif.profile {
                drop(icc::get_instance(profile)?);
            }
        }
        self.check_native_nodes()?;
        let transform = sequence
            .segments
            .iter()
            .rev()
            .find_map(|segment| match segment {
                Segment::Adobe(transform) => Some(*transform),
                _ => None,
            });
        Ok(transform.unwrap_or(0))
    }

    /// The segments' `getNativeNode()` after the JFIF one: a `DHT` table
    /// with no values (or more than 256) fails `JPEGHuffmanTable`.
    fn check_native_nodes(&self) -> PdfResult<()> {
        for segment in &self.segments {
            if let Segment::Huffman(tables) = segment
                && tables.iter().any(|&count| count == 0 || count > 256)
            {
                return Err(PdfError::Runtime(
                    "java.lang.IllegalArgumentException: Illegal lengths or values".to_owned(),
                ));
            }
        }
        Ok(())
    }
}

/// `SOFMarkerSegment(buffer)`.
fn read_frame(buffer: &mut Buffer<'_, '_>) -> PdfResult<Segment> {
    let length = buffer.segment_header()?;
    for _ in 0..5 {
        buffer.next()?;
    }
    let count = buffer.next_unsigned()?;
    let mut identifiers = Vec::with_capacity(count as usize);
    for _ in 0..count {
        identifiers.push(buffer.next()?);
        buffer.next()?;
        buffer.next()?;
    }
    buffer.available -= length;
    Ok(Segment::Frame(identifiers))
}

/// `SOSMarkerSegment(buffer)`: the count is a signed byte.
fn read_scan(buffer: &mut Buffer<'_, '_>) -> PdfResult<Segment> {
    let length = buffer.segment_header()?;
    let count = i32::from(buffer.next()?);
    if count < 0 {
        return Err(negative_size(count));
    }
    let mut selectors = Vec::with_capacity(count as usize);
    for _ in 0..count {
        selectors.push(buffer.next()?);
        buffer.next()?;
    }
    buffer.next()?;
    buffer.next()?;
    buffer.at(buffer.pointer)?;
    buffer.next()?;
    buffer.available -= length;
    Ok(Segment::Scan(selectors))
}

/// `DQTMarkerSegment(buffer)`.
fn read_quantization(buffer: &mut Buffer<'_, '_>) -> PdfResult<Segment> {
    let length = buffer.segment_header()?;
    let mut count = length;
    while count > 0 {
        let precision = (i32::from(buffer.at(buffer.pointer)?) as u32) >> 4;
        buffer.next()?;
        if precision != 0 {
            return Err(PdfError::Io("Unsupported element precision".to_owned()));
        }
        for offset in ZIGZAG {
            buffer.at(buffer.pointer + offset)?;
        }
        buffer.pointer += 64;
        count -= 65;
    }
    buffer.available -= length;
    Ok(Segment::Other)
}

/// `DHTMarkerSegment(buffer)`.
fn read_huffman(buffer: &mut Buffer<'_, '_>) -> PdfResult<Segment> {
    let length = buffer.segment_header()?;
    let mut count = length;
    let mut tables = Vec::new();
    while count > 0 {
        buffer.at(buffer.pointer)?;
        buffer.next()?;
        let mut values = 0;
        for _ in 0..16 {
            values += buffer.next_unsigned()?;
        }
        for _ in 0..values {
            buffer.next()?;
        }
        tables.push(values as usize);
        count -= 17 + values;
    }
    buffer.available -= length;
    Ok(Segment::Huffman(tables))
}

/// `AdobeMarkerSegment(buffer)`.
fn read_adobe(buffer: &mut Buffer<'_, '_>) -> PdfResult<Segment> {
    let length = buffer.segment_header()?;
    let start = buffer.pointer + 5;
    for offset in 0..6 {
        buffer.at(start + offset)?;
    }
    let transform = buffer.unsigned(start + 6)?;
    buffer.available -= length;
    buffer.pointer += length;
    Ok(Segment::Adobe(transform))
}

/// `MarkerSegment(buffer)` and `loadData`.
fn read_unknown(buffer: &mut Buffer<'_, '_>) -> PdfResult<Segment> {
    let length = buffer.segment_header()?;
    buffer.read_data(length)?;
    Ok(Segment::Other)
}

/// `JFIFMarkerSegment(buffer)`: an RGB thumbnail is skipped.
fn read_jfif(buffer: &mut Buffer<'_, '_>) -> PdfResult<Jfif> {
    buffer.segment_header()?;
    buffer.pointer += 5;
    for _ in 0..7 {
        buffer.next()?;
    }
    let width = buffer.next_unsigned()?;
    let height = buffer.next_unsigned()?;
    buffer.available -= 14;
    if width > 0 {
        buffer.skip_data(width * height * 3)?;
    }
    Ok(Jfif::default())
}

/// `JFIFExtensionMarkerSegment(buffer, reader)`: a JPEG thumbnail is parsed
/// where it stands, then the stream moves past the segment.
fn read_extension(buffer: &mut Buffer<'_, '_>) -> PdfResult<Option<Metadata>> {
    let length = buffer.segment_header()?;
    buffer.pointer += 5;
    let code = buffer.next_unsigned()?;
    buffer.available -= 6;
    if code == 0x10 {
        let start = buffer.stream_position();
        let end = start + i64::from(length - 6);
        buffer.stream.seek(start)?;
        let thumbnail = parse(buffer.stream, Kind::Thumbnail)?;
        buffer.stream.seek(end)?;
        buffer.available = 0;
        buffer.pointer = 0;
        return Ok(Some(thumbnail));
    }
    buffer.load(2)?;
    let width = buffer.next_unsigned()?;
    let height = buffer.next_unsigned()?;
    buffer.available -= 2;
    let skip = if code == 0x11 {
        768 + width * height
    } else {
        width * height * 3
    };
    buffer.skip_data(skip)?;
    Ok(None)
}

impl Jfif {
    /// `addICC(buffer)`.
    fn add_icc(&mut self, buffer: &mut Buffer<'_, '_>) -> PdfResult<()> {
        if self.in_icc {
            return self.add_chunk(buffer);
        }
        if self.profile.is_some() {
            return Err(PdfError::Io(
                "> 1 ICC APP2 Marker Segment not supported".to_owned(),
            ));
        }
        self.read_first_chunk(buffer)
    }

    /// `new ICCMarkerSegment(buffer)`.
    fn read_first_chunk(&mut self, buffer: &mut Buffer<'_, '_>) -> PdfResult<()> {
        let mut length = buffer.segment_header()?;
        buffer.pointer += 12;
        buffer.available -= 12;
        length -= 12;
        let number = buffer.unsigned(buffer.pointer)?;
        let count = buffer.unsigned(buffer.pointer + 1)?;
        if number > count {
            return Err(PdfError::Io(
                "Image format Error; chunk num > num chunks".to_owned(),
            ));
        }
        if count == 1 {
            length -= 2;
            new_array(length)?;
            buffer.pointer += 2;
            buffer.available -= 2;
            self.profile = Some(buffer.read_data(length)?);
            self.in_icc = false;
        } else {
            let chunk = buffer.read_data(length)?;
            length -= 2;
            self.pending = Some(IccChunks {
                chunks: vec![chunk],
                length,
                count,
            });
            self.in_icc = true;
        }
        Ok(())
    }

    /// `ICCMarkerSegment.addData(buffer)`: reads no fresh buffer, and two
    /// bytes short of the chunk.
    fn add_chunk(&mut self, buffer: &mut Buffer<'_, '_>) -> PdfResult<()> {
        let Some(mut pending) = self.pending.take() else {
            return Ok(());
        };
        buffer.next()?;
        buffer.available -= 1;
        let mut length = buffer.next_unsigned()? << 8;
        length |= buffer.next_unsigned()?;
        buffer.available -= 2;
        length -= 2;
        buffer.pointer += 12;
        buffer.available -= 12;
        length -= 12;
        let number = buffer.unsigned(buffer.pointer)?;
        if number > pending.count {
            return Err(PdfError::Io(
                "Image format Error; chunk num > num chunks".to_owned(),
            ));
        }
        if pending.count != buffer.unsigned(buffer.pointer + 1)? {
            return Err(PdfError::Io(
                "Image format Error; icc num chunks mismatch".to_owned(),
            ));
        }
        length -= 2;
        let chunk = buffer.read_data(length)?;
        pending.chunks.push(chunk);
        pending.length += length;
        if (pending.chunks.len() as i32) < pending.count {
            self.pending = Some(pending);
            self.in_icc = true;
            return Ok(());
        }
        self.profile = Some(assemble(&pending)?);
        self.in_icc = false;
        Ok(())
    }
}

/// The profile from the chunks, in chunk-number order (a chunk number above
/// 127 never matches: Java compares the signed byte).
fn assemble(pending: &IccChunks) -> PdfResult<Vec<u8>> {
    let mut profile = new_array(pending.length)?;
    let mut index = 0i32;
    for number in 1..=pending.count {
        let mut found = false;
        for chunk in &pending.chunks {
            let first = *chunk.first().ok_or_else(|| index_error(0, 0))?;
            if i32::from(first as i8) != number {
                continue;
            }
            let length = chunk.len() as i32 - 2;
            check_copy((2, chunk.len()), (index, profile.len()), length)?;
            let start = index as usize;
            profile[start..start + length as usize].copy_from_slice(&chunk[2..]);
            index += length;
            found = true;
        }
        if !found {
            return Err(PdfError::Io(format!(
                "Image Format Error: Missing ICC chunk num {number}"
            )));
        }
    }
    Ok(profile)
}
