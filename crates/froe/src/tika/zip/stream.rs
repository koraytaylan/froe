//! JDK 21's `java.util.zip.ZipInputStream` (with the `InflaterInputStream`
//! and `PushbackInputStream` it is built on) over a byte array, as Tika's
//! container parsers open it: `new ZipInputStream(stream)`, UTF-8 names,
//! a 512-byte inflater buffer and a 512-byte pushback buffer.
//!
//! Every exception point is kept: a truncated local header ends the
//! entries silently (`readLOC` answers `null` on `EOFException`), an
//! encrypted entry, a malformed name, a data descriptor on a STORED entry,
//! an unknown method, a truncated or corrupt deflate stream, a wrong size
//! or CRC — each throws where `ZipInputStream` throws, and the data the
//! reads delivered before is known (see [`EntryEnd`]).

use crate::checksum::Crc32;
use crate::zlib::{Inflater, Wrapper};
use std::cell::Cell;
use std::rc::Rc;

/// An exception `ZipInputStream` throws.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ZipError {
    /// The Java exception class.
    pub(crate) class: &'static str,
    /// Its message.
    pub(crate) message: String,
}

impl ZipError {
    fn zip(message: impl Into<String>) -> Self {
        Self {
            class: "java.util.zip.ZipException",
            message: message.into(),
        }
    }

    fn eof(message: &str) -> Self {
        Self {
            class: "java.io.EOFException",
            message: message.to_owned(),
        }
    }
}

impl std::fmt::Display for ZipError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.class, self.message)
    }
}

/// `ZipEntry`, as `readLOC` fills it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ZipEntry {
    /// The decoded name.
    pub(crate) name: String,
    /// The compression method (0 STORED, 8 DEFLATED, anything else throws
    /// on the first read).
    pub(crate) method: u16,
    crc: i64,
    size: i64,
    csize: i64,
}

/// `ZipEntry.STORED`.
const STORED: u16 = 0;
/// `ZipEntry.DEFLATED`.
const DEFLATED: u16 = 8;
/// `LOCSIG`, `EXTSIG`.
const LOCSIG: u32 = 0x0403_4b50;
const EXTSIG: u32 = 0x0807_4b50;
/// `ZIP64_MAGICVAL`.
const ZIP64_MAGICVAL: i64 = 0xFFFF_FFFF;
/// The buffer sizes: `InflaterInputStream`'s `buf`, `PushbackInputStream`'s.
const BUFFER: usize = 512;

fn get16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn get32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn get64(bytes: &[u8], offset: usize) -> i64 {
    let mut word = [0u8; 8];
    word.copy_from_slice(&bytes[offset..offset + 8]);
    i64::from_le_bytes(word)
}

/// `PushbackInputStream(in, 512)` over a `ByteArrayInputStream`, which
/// answers every read as fully as it can.
struct Source<'a> {
    data: &'a [u8],
    pos: usize,
    pushback: [u8; BUFFER],
    pushback_pos: usize,
    /// Raised by a read of the data beneath that asks past its end.
    past_end: Option<Rc<Cell<bool>>>,
}

impl Source<'_> {
    /// `read(b, 0, b.length)` with `b` non-empty: `None` for `-1`.
    fn read(&mut self, b: &mut [u8]) -> Option<usize> {
        let available = (BUFFER - self.pushback_pos).min(b.len());
        b[..available]
            .copy_from_slice(&self.pushback[self.pushback_pos..self.pushback_pos + available]);
        self.pushback_pos += available;
        let wanted = b.len() - available;
        if wanted == 0 {
            return Some(available);
        }
        if wanted > self.data.len() - self.pos
            && let Some(past_end) = &self.past_end
        {
            past_end.set(true);
        }
        if self.pos >= self.data.len() {
            return (available != 0).then_some(available);
        }
        let taken = wanted.min(self.data.len() - self.pos);
        b[available..available + taken].copy_from_slice(&self.data[self.pos..self.pos + taken]);
        self.pos += taken;
        Some(available + taken)
    }

    /// `unread(b, off, len)`.
    fn unread(&mut self, bytes: &[u8]) -> Result<(), ZipError> {
        if bytes.len() > self.pushback_pos {
            return Err(ZipError {
                class: "java.io.IOException",
                message: "Push back buffer is full".to_owned(),
            });
        }
        self.pushback_pos -= bytes.len();
        self.pushback[self.pushback_pos..self.pushback_pos + bytes.len()].copy_from_slice(bytes);
        Ok(())
    }

    /// `readFully`: `EOFException` (no message) when the data ends first.
    fn read_fully(&mut self, b: &mut [u8]) -> Result<(), ZipError> {
        let mut offset = 0;
        while offset < b.len() {
            match self.read(&mut b[offset..]) {
                Some(count) => offset += count,
                None => return Err(ZipError::eof("")),
            }
        }
        Ok(())
    }
}

/// How the data of an entry ended when read to its end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EntryEnd {
    /// The reads delivered everything and then `-1`.
    Complete,
    /// The reads delivered every byte read, then the next read threw —
    /// however large the caller's reads were.
    ThrowsAfter(ZipError),
    /// The read that threw would have delivered some of the bytes: which
    /// of them a caller saw first depends on its read sizes.
    ThrowsWithin(ZipError),
}

/// An entry's data read to its end, and how it ended.
#[derive(Clone, Debug)]
pub(crate) struct EntryData {
    /// The bytes the reads delivered (for [`EntryEnd::ThrowsWithin`]:
    /// those the reads delivered with reads of 64 KiB), or only their
    /// first ones where the caller let the rest go.
    pub(crate) bytes: Vec<u8>,
    /// How many bytes the reads delivered.
    pub(crate) length: u64,
    /// How the reads ended.
    pub(crate) end: EntryEnd,
}

/// `java.util.zip.ZipInputStream`.
pub(crate) struct ZipInputStream<'a> {
    source: Source<'a>,
    inf: Inflater,
    buf: [u8; BUFFER],
    len: usize,
    entry: Option<ZipEntry>,
    flag: u16,
    crc: Crc32,
    remaining: i64,
    /// Output the last `DataFormatException` discarded, if one was thrown.
    data_error: Option<usize>,
    /// The current entry's output so far at each fill of the inflater's
    /// input: where a read of it stops short of its request.
    fills: Vec<u64>,
}

impl<'a> ZipInputStream<'a> {
    /// `new ZipInputStream(new ByteArrayInputStream(data))`.
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self {
            source: Source {
                data,
                pos: 0,
                pushback: [0; BUFFER],
                pushback_pos: BUFFER,
                past_end: None,
            },
            inf: Inflater::new(Wrapper::Raw),
            buf: [0; BUFFER],
            len: 0,
            entry: None,
            flag: 0,
            crc: Crc32::new(),
            remaining: 0,
            data_error: None,
            fills: Vec::new(),
        }
    }

    /// The bytes read from the underlying stream so far — the position of
    /// the `TikaInputStream` beneath the zip stream.
    pub(crate) fn position(&self) -> u64 {
        self.source.pos as u64
    }

    /// Raises `past_end` at each read of the data beneath that asks past
    /// its end: where the data is a zip entry's, the read a throwing end
    /// fails.
    pub(crate) fn watch_end(&mut self, past_end: Rc<Cell<bool>>) {
        self.source.past_end = Some(past_end);
    }

    /// The current entry's output so far at each fill of the inflater's
    /// input (none for a stored entry).
    pub(crate) fn fills(&self) -> &[u64] {
        &self.fills
    }

    /// `getNextEntry()`: closes the current entry (reading it to its end),
    /// then reads the next local header; `None` at the end of the entries.
    pub(crate) fn next_entry(&mut self) -> Result<Option<ZipEntry>, ZipError> {
        if self.entry.is_some() {
            self.close_entry()?;
        }
        self.crc = Crc32::new();
        self.inf.reset();
        self.fills.clear();
        self.entry = self.read_loc()?;
        if let Some(entry) = &self.entry
            && entry.method == STORED
        {
            self.remaining = entry.size;
        }
        Ok(self.entry.clone())
    }

    /// `closeEntry()`.
    fn close_entry(&mut self) -> Result<(), ZipError> {
        let mut tmpbuf = [0u8; BUFFER];
        while self.read(&mut tmpbuf)?.is_some() {}
        Ok(())
    }

    /// `available()`: 1 until the entry's data reached its end (or before
    /// any entry), then 0.
    pub(crate) fn available(&self) -> usize {
        usize::from(self.entry.is_some())
    }

    /// `read(b, 0, b.length)` with `b` non-empty: `None` for `-1`.
    pub(crate) fn read(&mut self, b: &mut [u8]) -> Result<Option<usize>, ZipError> {
        let Some(method) = self.entry.as_ref().map(|entry| entry.method) else {
            return Ok(None);
        };
        match method {
            DEFLATED => match self.inflater_read(b)? {
                None => {
                    self.read_end()?;
                    self.entry = None;
                    Ok(None)
                }
                Some(count) => {
                    self.crc.update(&b[..count]);
                    Ok(Some(count))
                }
            },
            STORED => self.read_stored(b),
            _ => Err(ZipError::zip("invalid compression method")),
        }
    }

    fn read_stored(&mut self, b: &mut [u8]) -> Result<Option<usize>, ZipError> {
        if self.remaining <= 0 {
            self.entry = None;
            return Ok(None);
        }
        let wanted = (b.len() as i64).min(self.remaining) as usize;
        let Some(count) = self.source.read(&mut b[..wanted]) else {
            return Err(ZipError::zip("unexpected EOF"));
        };
        self.crc.update(&b[..count]);
        self.remaining -= count as i64;
        let expected = self.entry.as_ref().map_or(0, |entry| entry.crc);
        if self.remaining == 0 && expected != i64::from(self.crc.finish()) {
            return Err(ZipError::zip(format!(
                "invalid entry CRC (expected 0x{expected:x} but got 0x{:x})",
                self.crc.finish()
            )));
        }
        Ok(Some(count))
    }

    /// `InflaterInputStream.read`.
    fn inflater_read(&mut self, b: &mut [u8]) -> Result<Option<usize>, ZipError> {
        loop {
            if self.inf.finished() || self.inf.needs_dictionary() {
                return Ok(None);
            }
            if self.inf.needs_input() && !self.inf.has_pending_output() {
                self.fill()?;
            }
            let written_before = self.inf.bytes_written();
            let count = self.inf.inflate(b).map_err(|error| {
                // Java counts the output the throwing call discarded.
                let discarded = self.inf.bytes_written() - written_before;
                self.data_error = Some(usize::try_from(discarded).unwrap_or(usize::MAX));
                ZipError::zip(error.zlib_message())
            })?;
            if count != 0 {
                return Ok(Some(count));
            }
        }
    }

    /// `InflaterInputStream.fill`.
    fn fill(&mut self) -> Result<(), ZipError> {
        self.fills.push(self.inf.bytes_written());
        let Some(count) = self.source.read(&mut self.buf) else {
            return Err(ZipError::eof("Unexpected end of ZLIB input stream"));
        };
        self.len = count;
        self.inf.set_input(&self.buf[..count]);
        Ok(())
    }

    /// `readLOC()`.
    fn read_loc(&mut self) -> Result<Option<ZipEntry>, ZipError> {
        let mut header = [0u8; 30];
        if self.source.read_fully(&mut header).is_err() {
            return Ok(None);
        }
        if get32(&header, 0) != LOCSIG {
            return Ok(None);
        }
        self.flag = get16(&header, 6);
        let mut name = vec![0u8; usize::from(get16(&header, 26))];
        self.source.read_fully(&mut name)?;
        // `ZipCoder.toStringUTF8` and the UTF-8 `ZipCoder` alike decode
        // with `newStringUTF8NoRepl`, which throws on malformed input.
        let name = String::from_utf8(name).map_err(|_| ZipError {
            class: "java.lang.IllegalArgumentException",
            message: "java.nio.charset.MalformedInputException".to_owned(),
        })?;
        if self.flag & 1 == 1 {
            return Err(ZipError::zip("encrypted ZIP entry not supported"));
        }
        let mut entry = ZipEntry {
            name,
            method: get16(&header, 8),
            crc: -1,
            size: -1,
            csize: -1,
        };
        if self.flag & 8 == 8 {
            if entry.method != DEFLATED {
                return Err(ZipError::zip(
                    "only DEFLATED entries can have EXT descriptor",
                ));
            }
        } else {
            entry.crc = i64::from(get32(&header, 14));
            entry.csize = i64::from(get32(&header, 18));
            entry.size = i64::from(get32(&header, 22));
        }
        let extra_length = usize::from(get16(&header, 28));
        if extra_length > 0 {
            let mut extra = vec![0u8; extra_length];
            self.source.read_fully(&mut extra)?;
            if entry.csize == ZIP64_MAGICVAL || entry.size == ZIP64_MAGICVAL {
                zip64_extra(&mut entry, &extra);
            }
        }
        Ok(Some(entry))
    }

    /// `readEnd(e)`: gives back the input past the deflate data, reads the
    /// data descriptor, and checks sizes and CRC.
    fn read_end(&mut self) -> Result<(), ZipError> {
        let unused = self.inf.remaining();
        if unused > 0 {
            let start = self.len - unused;
            let rest = self.buf;
            self.source.unread(&rest[start..self.len])?;
        }
        let Some(mut entry) = self.entry.clone() else {
            return Ok(());
        };
        if self.flag & 8 == 8 {
            if self.inf.bytes_written() > ZIP64_MAGICVAL as u64
                || self.inf.bytes_read() > ZIP64_MAGICVAL as u64
            {
                let mut descriptor = [0u8; 24];
                self.source.read_fully(&mut descriptor)?;
                let signature = get32(&descriptor, 0);
                if signature == EXTSIG {
                    entry.crc = i64::from(get32(&descriptor, 4));
                    entry.csize = get64(&descriptor, 8);
                    entry.size = get64(&descriptor, 16);
                } else {
                    entry.crc = i64::from(signature);
                    entry.csize = get64(&descriptor, 4);
                    entry.size = get64(&descriptor, 12);
                    self.source.unread(&descriptor[20..24])?;
                }
            } else {
                let mut descriptor = [0u8; 16];
                self.source.read_fully(&mut descriptor)?;
                let signature = get32(&descriptor, 0);
                if signature == EXTSIG {
                    entry.crc = i64::from(get32(&descriptor, 4));
                    entry.csize = i64::from(get32(&descriptor, 8));
                    entry.size = i64::from(get32(&descriptor, 12));
                } else {
                    entry.crc = i64::from(signature);
                    entry.csize = i64::from(get32(&descriptor, 4));
                    entry.size = i64::from(get32(&descriptor, 8));
                    self.source.unread(&descriptor[12..16])?;
                }
            }
            self.entry = Some(entry.clone());
        }
        let written = self.inf.bytes_written() as i64;
        if entry.size != written {
            return Err(ZipError::zip(format!(
                "invalid entry size (expected {} but got {written} bytes)",
                entry.size
            )));
        }
        let read = self.inf.bytes_read() as i64;
        if entry.csize != read {
            return Err(ZipError::zip(format!(
                "invalid entry compressed size (expected {} but got {read} bytes)",
                entry.csize
            )));
        }
        let crc = i64::from(self.crc.finish());
        if entry.crc != crc {
            return Err(ZipError::zip(format!(
                "invalid entry CRC (expected 0x{:x} but got 0x{crc:x})",
                entry.crc
            )));
        }
        Ok(())
    }

    /// Reads the current entry to its end, as a caller reading until `-1`
    /// would, and says how it ended.
    pub(crate) fn read_entry(&mut self) -> EntryData {
        self.read_entry_keeping(usize::MAX, &mut |_| true)
    }

    /// [`ZipInputStream::read_entry`], holding the bytes past the first
    /// `decide_at` only where `keep`, shown those first bytes once they
    /// are read, answers true: the rest is still inflated and checked, as
    /// `closeEntry` does, without being held.
    pub(crate) fn read_entry_keeping(
        &mut self,
        decide_at: usize,
        keep: &mut dyn FnMut(&[u8]) -> bool,
    ) -> EntryData {
        let mut bytes = Vec::new();
        let mut length: u64 = 0;
        let mut keeping = None;
        let mut chunk = vec![0u8; 1 << 16];
        let stored = self
            .entry
            .as_ref()
            .is_some_and(|entry| entry.method == STORED);
        self.data_error = None;
        loop {
            match self.read(&mut chunk) {
                Ok(Some(count)) => {
                    length += count as u64;
                    if keeping != Some(false) {
                        bytes.extend_from_slice(&chunk[..count]);
                    }
                    if keeping.is_none() && bytes.len() >= decide_at {
                        keeping = Some(keep(&bytes));
                    }
                }
                Ok(None) => {
                    return EntryData {
                        bytes,
                        length,
                        end: EntryEnd::Complete,
                    };
                }
                Err(error) => {
                    let within = if stored {
                        // The CRC check throws on the read that delivers
                        // the last bytes; a short entry throws on a read
                        // after them.
                        error.message.starts_with("invalid entry CRC")
                    } else {
                        // A corrupt deflate stream throws on the read that
                        // meets the error, discarding what that read had
                        // decoded: unless nothing at all came before it.
                        self.data_error
                            .is_some_and(|discarded| length != 0 || discarded != 0)
                    };
                    let end = if within {
                        EntryEnd::ThrowsWithin(error)
                    } else {
                        EntryEnd::ThrowsAfter(error)
                    };
                    return EntryData { bytes, length, end };
                }
            }
        }
    }
}

/// `ZipEntry.setExtra0(extra, true, true)` for a local header: a ZIP64
/// field of 16 bytes or more gives both sizes.
fn zip64_extra(entry: &mut ZipEntry, extra: &[u8]) {
    let mut offset = 0;
    while offset + 4 < extra.len() {
        let tag = get16(extra, offset);
        let size = usize::from(get16(extra, offset + 2));
        offset += 4;
        if offset + size > extra.len() {
            break;
        }
        if tag == 0x0001 && size >= 16 {
            entry.size = get64(extra, offset);
            entry.csize = get64(extra, offset + 8);
        }
        offset += size;
    }
}
