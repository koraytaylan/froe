//! The marker segments the metadata parser reads, its walk over them and
//! its consistency checks; the parts of the trees `DCTFilter` asks for.
//!
//! Written clean-room (see the parent module); no JDK or prior-port source
//! consulted.

use super::super::stream::ImageStream;
use super::super::{Thrown, icc};
use super::window::{SIZE, Window, index_error};

/// `IIOException` with `message`.
fn iio(message: &str) -> Thrown {
    Thrown::Iio(message.to_owned())
}

/// A segment of a marker sequence, as far as the trees need it.
#[derive(Debug)]
enum Segment {
    /// `dht`: each table's value count.
    Huffman(Vec<i32>),
    /// `app14Adobe`: its transform.
    Adobe(i32),
    /// `sof`: its component ids.
    Frame(Vec<i32>),
    /// `sos`: its component selectors.
    Scan(Vec<i32>),
    /// Anything else.
    Other,
}

/// ICC chunks gathered so far: the declared count and the numbered chunks.
type Pending = (i32, Vec<(i32, Vec<u8>)>);

/// A JFIF `APP0` segment with what joins it.
#[derive(Debug, Default)]
struct Jfif {
    /// The JPEG thumbnails of its JFXX extensions.
    thumbnails: Vec<Metadata>,
    /// The ICC profile its `APP2` chunks assembled.
    profile: Option<Vec<u8>>,
    /// ICC chunks gathered so far: the declared count and the chunks.
    pending: Option<Pending>,
}

/// Parsed image metadata.
#[derive(Debug, Default)]
pub(in super::super) struct Metadata {
    /// The marker sequence.
    sequence: Vec<Segment>,
    /// The JFIF segment, if any.
    jfif: Option<Jfif>,
}

impl Metadata {
    /// The standard tree's `NumChannels`: the first `SOF`'s count.
    pub(in super::super) fn channels(&self) -> Option<usize> {
        self.sequence.iter().find_map(|segment| match segment {
            Segment::Frame(ids) => Some(ids.len()),
            _ => None,
        })
    }

    /// Building the native tree: every Huffman table checked, the JFIF
    /// profile re-validated.
    fn validate(&self) -> Result<(), Thrown> {
        if let Some(jfif) = &self.jfif {
            for thumbnail in &jfif.thumbnails {
                thumbnail.validate()?;
            }
            if let Some(profile) = &jfif.profile {
                icc::get_instance(profile).map_err(|message| {
                    Thrown::Runtime(format!("java.lang.IllegalArgumentException: {message}"))
                })?;
            }
        }
        for segment in &self.sequence {
            if let Segment::Huffman(counts) = segment
                && counts.iter().any(|&count| count == 0 || count > 256)
            {
                return Err(Thrown::Runtime(
                    "java.lang.IllegalArgumentException: Illegal lengths or values".to_owned(),
                ));
            }
        }
        Ok(())
    }

    /// The `transform` of the last `app14Adobe` of the first
    /// `markerSequence` in the native tree (a JPEG thumbnail's comes
    /// first), 0 for none.
    pub(in super::super) fn adobe_transform(&self) -> Result<i32, Thrown> {
        self.validate()?;
        let first = self
            .jfif
            .as_ref()
            .and_then(|jfif| jfif.thumbnails.first())
            .unwrap_or(self);
        Ok(first
            .sequence
            .iter()
            .rev()
            .find_map(|segment| match segment {
                Segment::Adobe(transform) => Some(*transform),
                _ => None,
            })
            .unwrap_or(0))
    }
}

/// The parse in progress.
struct Parser<'w, 's, 'a> {
    /// The window.
    window: &'w mut Window<'s, 'a>,
    /// Stream metadata refuses image segments.
    stream_metadata: bool,
    /// A JFIF thumbnail refuses JFXX segments.
    thumbnail: bool,
    /// What it found.
    metadata: Metadata,
    /// Whether any segment came before (for the JFIF rule).
    seen_segment: bool,
}

/// Parses metadata from the stream's position, then gives back what the
/// window read beyond it.
pub(super) fn parse(
    stream: &mut ImageStream<'_>,
    stream_metadata: bool,
    thumbnail: bool,
) -> Result<Metadata, Thrown> {
    let mut window = Window::new(stream);
    let mut parser = Parser {
        window: &mut window,
        stream_metadata,
        thumbnail,
        metadata: Metadata::default(),
        seen_segment: false,
    };
    parser.walk()?;
    let metadata = std::mem::take(&mut parser.metadata);
    window.push_back()?;
    if !stream_metadata {
        check_consistency(&metadata)?;
    }
    Ok(metadata)
}

impl Parser<'_, '_, '_> {
    /// The walk from `SOI` to `EOI` (or the end of the data). Each step
    /// needs a byte to start from; the data may then end while looking for
    /// an `FF` or for the code after it.
    fn walk(&mut self) -> Result<(), Thrown> {
        // After `FF D8 FF` the window is topped up again; the first
        // marker's code follows at once.
        if !self.window.try_load(3)?
            || self.window.peek(0)? != 0xff
            || self.window.peek(1)? != 0xd8
            || self.window.peek(2)? != 0xff
        {
            return Err(iio("Image format error"));
        }
        self.window.consume(3);
        self.window.refill()?;
        let mut first = true;
        loop {
            // A marker's fill `FF`s are passed over in the window; past
            // the last `FF`, the window is compacted and topped up again
            // before the code is read (probe `steps/m/210`: the stream
            // stands one window past the code), except for the first
            // marker, whose `FF` was read above (probe `fuzz/22280`).
            if first {
                first = false;
                loop {
                    if !self.window.try_load(1)? {
                        return Ok(());
                    }
                    if self.window.peek(0)? != 0xff {
                        break;
                    }
                    self.window.consume(1);
                }
            } else {
                self.window.load(1)?;
                if !self.window.scan_for_ff()? {
                    return Ok(());
                }
                if !self.window.try_load(2)? {
                    return Ok(());
                }
                if self.window.peek(1)? == 0xff {
                    self.window.consume(1);
                    continue;
                }
                self.window.consume(1);
                self.window.refill()?;
            }
            let code = self.window.peek(0)?;
            match code {
                0x00 | 0xd0..=0xd7 => self.window.consume(1),
                0xd9 => {
                    self.window.consume(1);
                    return Ok(());
                }
                _ => {
                    self.window.consume(1);
                    self.segment(code)?;
                    self.seen_segment = true;
                }
            }
        }
    }

    /// The declared payload length of the segment that starts here.
    fn length(&mut self) -> Result<i32, Thrown> {
        self.window.load(2)?;
        let length = self.window.take_u16()? - 2;
        if length < 0 {
            return Err(Thrown::Iio(format!("Invalid segment length: {length}")));
        }
        Ok(length)
    }

    /// Refuses `what` in stream metadata.
    fn refuse_in_stream(&self, what: &str) -> Result<(), Thrown> {
        if self.stream_metadata {
            return Err(Thrown::Iio(format!(
                "{what} not permitted in stream metadata"
            )));
        }
        Ok(())
    }

    /// One marker segment after its marker.
    fn segment(&mut self, code: u8) -> Result<(), Thrown> {
        let length = self.length()?;
        let segment = match code {
            0xc0..=0xc2 => {
                self.refuse_in_stream("SOF")?;
                let ids = self.frame()?;
                self.skip_rest(length, 6 + 3 * ids.len() as i32)?;
                Segment::Frame(ids)
            }
            0xda => {
                self.refuse_in_stream("SOS")?;
                let selectors = self.scan()?;
                self.skip_rest(length, 4 + 2 * selectors.len() as i32)?;
                Segment::Scan(selectors)
            }
            0xdb => {
                let read = self.quantization(length)?;
                self.skip_rest(length, read)?;
                Segment::Other
            }
            0xc4 => {
                let (counts, read) = self.huffman(length)?;
                self.skip_rest(length, read)?;
                Segment::Huffman(counts)
            }
            // DRI: its two-byte interval is read whatever the declared
            // length, which is then accounted (hold-out `fuzz-3002`
            // `fuzz/43187`, `grid/dri/*`); declared empty, the window is
            // compacted and topped up first (`grid/dri/srgb/0/*`: the
            // stream stands three bytes further on).
            0xdd => {
                if length == 0 {
                    self.window.refill()?;
                }
                self.window.load(2)?;
                self.window.consume(2);
                if length < 2 {
                    self.window.overcount(2 - length);
                } else if length - 2 <= self.window.available {
                    // Declared longer, the rest is only counted off: the
                    // walk goes on right after the interval and the window
                    // holds that many bytes fewer (`grid/dri/srgb/3/*`).
                    self.window.overcount(2 - length);
                } else {
                    self.window.skip(length - 2)?;
                }
                Segment::Other
            }
            0xe0 => return self.app0(length),
            0xe2 => return self.app2(length),
            0xee if self.identified(b"Adobe")? => {
                self.refuse_in_stream("Adobe APP14 markers")?;
                self.window.load(length)?;
                let transform = self.window.peek(11)?;
                self.window.consume(length);
                Segment::Adobe(i32::from(transform))
            }
            _ => {
                let mut data = vec![0u8; length as usize];
                self.window.read_data(&mut data)?;
                Segment::Other
            }
        };
        self.metadata.sequence.push(segment);
        Ok(())
    }

    /// What the declared length covers beyond the `read` bytes
    /// interpreted, skipped.
    ///
    /// An overrun is still accounted as the declared length: the window
    /// then believes it holds `read − length` more bytes than it does
    /// (probes `grid` `dht/*`, `dqt/*`: a later compaction copies past the
    /// array's end).
    fn skip_rest(&mut self, length: i32, read: i32) -> Result<(), Thrown> {
        if length > read {
            self.window.skip(length - read)?;
        } else {
            self.window.overcount(read - length);
        }
        Ok(())
    }

    /// An `SOF`'s component ids.
    fn frame(&mut self) -> Result<Vec<i32>, Thrown> {
        self.window.load(6)?;
        let count = i32::from(self.window.peek(5)?);
        self.window.load(6 + 3 * count)?;
        let ids = (0..count)
            .map(|index| self.window.peek(6 + index * 3).map(i32::from))
            .collect::<Result<Vec<_>, _>>()?;
        self.window.consume(6 + 3 * count);
        Ok(ids)
    }

    /// An `SOS`'s component selectors; a count byte above 127 is a
    /// negative array size.
    fn scan(&mut self) -> Result<Vec<i32>, Thrown> {
        self.window.load(1)?;
        let count = i32::from(self.window.peek(0)? as i8);
        if count < 0 {
            return Err(Thrown::NegativeArraySize(count));
        }
        self.window.load(4 + 2 * count)?;
        let selectors = (0..count)
            .map(|index| self.window.peek(1 + index * 2).map(i32::from))
            .collect::<Result<Vec<_>, _>>()?;
        self.window.consume(4 + 2 * count);
        Ok(selectors)
    }

    /// A `DQT`'s tables (8-bit only), one at a time while the declared
    /// length lasts; the bytes read.
    fn quantization(&mut self, length: i32) -> Result<i32, Thrown> {
        let mut read = 0;
        while read < length {
            // The whole table is loaded before its precision is looked at
            // (probe `explore` run: a second table cut short by the end
            // of the data is `Image Format Error`).
            self.window.load(65)?;
            if self.window.peek(0)? >> 4 != 0 {
                return Err(iio("Unsupported element precision"));
            }
            self.window.consume(65);
            read += 65;
        }
        Ok(read)
    }

    /// A `DHT`'s tables' value counts, one table at a time while the
    /// declared length lasts; the bytes read.
    fn huffman(&mut self, length: i32) -> Result<(Vec<i32>, i32), Thrown> {
        let mut counts = Vec::new();
        let mut read = 0;
        while read < length {
            self.window.load(17)?;
            let mut total = 0;
            for index in 1..=16 {
                total += i32::from(self.window.peek(index)?);
            }
            // Only the values the declared length still covers are loaded;
            // the rest are read straight from the array: past its end they
            // throw, short of the data they are stale bytes (probe
            // `explore` runs, DHT after the scan with 10 to 4,080 values;
            // hold-out `fuzz-2005` `fuzz/42799`).
            self.window
                .load(17 + total.min(length - read - 17).max(0))?;
            if self.window.next + 17 + total > SIZE {
                return Err(index_error(i64::from(SIZE), i64::from(SIZE)));
            }
            self.window.consume(17 + total);
            counts.push(total);
            read += 17 + total;
        }
        Ok((counts, read))
    }

    /// Whether a segment starts with `id`, whatever its declared length
    /// (read from the window, which is loaded that far; probe
    /// `fuzz/1129`: a JFXX segment declared too short is still one).
    fn identified(&mut self, id: &[u8]) -> Result<bool, Thrown> {
        let size = id.len() as i32;
        self.window.load(size)?;
        for (offset, &byte) in id.iter().enumerate() {
            if self.window.peek(offset as i32)? != byte {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// An ordinary segment: its data copied out.
    fn skip_segment(&mut self, length: i32) -> Result<(), Thrown> {
        let mut data = vec![0u8; length as usize];
        self.window.read_data(&mut data)?;
        self.metadata.sequence.push(Segment::Other);
        Ok(())
    }

    /// `APP0`: JFIF, JFXX, or an ordinary segment. JFIF's fields are read
    /// whatever the declared length and its RGB thumbnail skipped by its
    /// dimensions; nothing else is skipped, so a JFIF declared longer goes
    /// on with its own bytes as markers (probes `grid` `jfif/*`).
    fn app0(&mut self, length: i32) -> Result<(), Thrown> {
        if self.identified(b"JFIF\0")? {
            self.refuse_in_stream("JFIF")?;
            if self.seen_segment {
                return Err(iio("JFIF APP0 must be first marker after SOI"));
            }
            self.window.load(14)?;
            let thumbnail = 3 * i32::from(self.window.peek(12)?) * i32::from(self.window.peek(13)?);
            self.window.consume(14);
            self.window.skip(thumbnail)?;
            self.metadata.jfif = Some(Jfif::default());
            return Ok(());
        }
        if self.identified(b"JFXX\0")? {
            self.refuse_in_stream("JFXX")?;
            if self.thumbnail {
                return Err(iio("JFXX markers not allowed in JFIF JPEG thumbnail"));
            }
            if self.metadata.jfif.is_none() {
                return Err(iio("JFXX encountered without prior JFIF!"));
            }
            return self.jfxx(length);
        }
        self.skip_segment(length)
    }

    /// A JFXX extension: a JPEG thumbnail is parsed as metadata of its
    /// own; palette and RGB thumbnails are skipped by their dimensions.
    fn jfxx(&mut self, length: i32) -> Result<(), Thrown> {
        self.window.load(6)?;
        let code = self.window.peek(5)?;
        match code {
            0x10 => {
                self.window.consume(6);
                // The thumbnail is parsed straight from the stream, past
                // the segment's end if its own markers go on (probes
                // `grid` `thumb/*`); the walk then goes on from the
                // segment's end with an empty window.
                self.window.push_back()?;
                let start = self.window.stream.position() as i64;
                let thumbnail = parse(self.window.stream, false, true)?;
                self.window.stream.seek(start + i64::from(length - 6))?;
                if let Some(jfif) = self.metadata.jfif.as_mut() {
                    jfif.thumbnails.push(thumbnail);
                }
            }
            0x11 | 0x13 => {
                self.window.load(8)?;
                let pixels = i32::from(self.window.peek(6)?) * i32::from(self.window.peek(7)?);
                self.window.consume(8);
                let size = if code == 0x11 {
                    768 + pixels
                } else {
                    3 * pixels
                };
                self.window.skip(size)?;
                let rest = length - 8 - size;
                if rest > 0 {
                    self.window.skip(rest)?;
                }
            }
            _ => {
                self.window.consume(6);
                self.window.skip(length - 6)?;
            }
        }
        Ok(())
    }

    /// `APP2`: an ICC chunk joins the JFIF segment, if there is one.
    fn app2(&mut self, length: i32) -> Result<(), Thrown> {
        if !self.identified(b"ICC_PROFILE\0")? {
            return self.skip_segment(length);
        }
        if self.stream_metadata {
            return Err(iio("ICC profiles not permitted in stream metadata"));
        }
        if self.metadata.jfif.is_none() {
            return self.skip_segment(length);
        }
        self.window.load(14)?;
        let (number, count) = (self.window.peek(12)?, self.window.peek(13)?);
        self.window.consume(14);
        let size = length - 14;
        let jfif = self.metadata.jfif.as_mut().expect("checked above");
        match jfif.pending.as_ref() {
            None => {
                if jfif.profile.is_some() {
                    return Err(iio("> 1 ICC APP2 Marker Segment not supported"));
                }
                if number > count {
                    return Err(iio("Image format Error; chunk num > num chunks"));
                }
            }
            Some((expected, _)) => {
                if i32::from(number) > *expected {
                    return Err(iio("Image format Error; chunk num > num chunks"));
                }
                if i32::from(count) != *expected {
                    return Err(iio("Image format Error; icc num chunks mismatch"));
                }
            }
        }
        if size < 0 {
            return Err(Thrown::NegativeArraySize(size));
        }
        let mut chunk = vec![0u8; size as usize];
        self.window.read_data(&mut chunk)?;
        let jfif = self.metadata.jfif.as_mut().expect("checked above");
        // A chunk number of 128 or more never matches (it is kept signed).
        let number = i32::from(number as i8);
        match jfif.pending.as_mut() {
            None => jfif.pending = Some((i32::from(count), vec![(number, chunk)])),
            Some((_, chunks)) => chunks.push((number, chunk)),
        }
        Self::complete(jfif)
    }

    /// Assembles the profile once every chunk is there.
    fn complete(jfif: &mut Jfif) -> Result<(), Thrown> {
        let Some((count, chunks)) = jfif.pending.as_ref() else {
            return Ok(());
        };
        if chunks.len() as i32 != *count {
            return Ok(());
        }
        let mut profile = Vec::new();
        for number in 1..=*count {
            let Some(arrival) = chunks.iter().position(|(found, _)| *found == number) else {
                return Err(Thrown::Iio(format!(
                    "Image Format Error: Missing ICC chunk num {number}"
                )));
            };
            let chunk = &chunks[arrival].1;
            // A chunk after the first to arrive is copied out of a
            // segment whose two header bytes it then skips: with fewer
            // than two data bytes the copy fails.
            if arrival > 0 && chunk.len() < 2 {
                return Err(if chunk.is_empty() {
                    super::window::index_error(0, 0)
                } else {
                    Thrown::Runtime(
                        "java.lang.ArrayIndexOutOfBoundsException: arraycopy: length -1 is \
                         negative"
                            .to_owned(),
                    )
                });
            }
            profile.extend_from_slice(chunk);
        }
        jfif.profile = Some(profile);
        jfif.pending = None;
        Ok(())
    }
}

/// The image metadata's consistency checks.
fn check_consistency(metadata: &Metadata) -> Result<(), Thrown> {
    let inconsistent = || Err(iio("Inconsistent metadata read from stream"));
    let frame = metadata.sequence.iter().find_map(|segment| match segment {
        Segment::Frame(ids) => Some(ids),
        _ => None,
    });
    let adobe = metadata.sequence.iter().find_map(|segment| match segment {
        Segment::Adobe(transform) => Some(*transform),
        _ => None,
    });
    let mut selectors: Vec<i32> = Vec::new();
    for segment in &metadata.sequence {
        if let Segment::Scan(scan) = segment {
            for &selector in scan {
                if !selectors.contains(&selector) {
                    selectors.push(selector);
                }
            }
        }
    }
    let has_scan = metadata
        .sequence
        .iter()
        .any(|segment| matches!(segment, Segment::Scan(_)));
    let Some(ids) = frame else {
        if metadata.jfif.is_some() || adobe.is_some() || has_scan {
            return inconsistent();
        }
        return Ok(());
    };
    if has_scan && selectors.len() != ids.len() {
        return inconsistent();
    }
    if metadata.jfif.is_some() {
        let ordered = ids
            .iter()
            .enumerate()
            .all(|(index, &id)| id == index as i32 + 1);
        if !(ids.len() == 1 || ids.len() == 3) || !ordered {
            return inconsistent();
        }
        if let Some(transform) = adobe {
            let expected = i32::from(ids.len() != 1);
            if transform != expected {
                return inconsistent();
            }
        }
    }
    Ok(())
}
