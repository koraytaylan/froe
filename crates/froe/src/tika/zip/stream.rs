//! `ZipInputStream` over a byte array: local headers, STORED and DEFLATED
//! entry data, data descriptors and the checks at the end of an entry.
//!
//! Written clean-room from `docs/clean-room/spec-java-zip.md` §3, the Java
//! SE 21 Javadoc, PKWARE APPNOTE.TXT and the `wp6-zip` probes; no JDK or
//! prior-port source consulted.

use std::cell::Cell;
use std::rc::Rc;

use super::source::{Pushback, Source};
use super::{EOF_EXCEPTION, ZipEntry, ZipError, name};
use crate::checksum::Crc32;
use crate::zlib::{Inflater, Wrapper};

/// `PK\3\4`.
const LOCAL_HEADER: u32 = 0x0403_4b50;
/// `PK\7\8`.
const DESCRIPTOR: u32 = 0x0807_4b50;
/// The local header's fixed part.
const HEADER_LENGTH: usize = 30;
/// What one fill of the inflater asks of the source.
const FILL: usize = 512;
/// The buffer `closeEntry` reads the rest of an entry through.
const SKIP_BUFFER: usize = 512;

const STORED: u16 = 0;
const DEFLATED: u16 = 8;
/// General purpose flag bit 0: encrypted.
const ENCRYPTED: u16 = 1;
/// General purpose flag bit 3: sizes and CRC follow the data.
const DATA_DESCRIPTOR: u16 = 8;

fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("four bytes"))
}

fn u64_at(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().expect("eight bytes"))
}

/// The entry being read.
struct Current {
    entry: ZipEntry,
    flags: u16,
    /// STORED: data bytes not yet read.
    remaining: u64,
}

/// A `ZipInputStream` over the bytes of a container.
pub(crate) struct ZipInputStream<'a> {
    input: Pushback<'a>,
    inflater: Inflater,
    current: Option<Current>,
    crc: Crc32,
    /// A read returned -1 for the current entry (`available()` is 0).
    entry_end: bool,
    /// The current entry's output so far at each fill of the inflater.
    fills: Vec<u64>,
    /// The bytes the last read took and lost by throwing: a STORED entry's
    /// last read, whose CRC check fails after it consumed them.
    lost: usize,
    /// Total inflated/read bytes produced across all entries of the archive.
    total_inflated: u64,
}

/// How reading an entry to its end ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EntryEnd {
    /// The read that returned -1.
    Complete,
    /// A read threw.
    Throws(ZipError),
}

/// The rest of an entry, as [`ZipInputStream::read_to_end`] reads it.
pub(crate) struct EntryData {
    /// The bytes delivered, up to the limit asked for.
    pub(crate) bytes: Vec<u8>,
    /// How many bytes were delivered in all.
    pub(crate) length: u64,
    /// How the reads ended.
    pub(crate) end: EntryEnd,
}

impl<'a> ZipInputStream<'a> {
    /// `new ZipInputStream(new ByteArrayInputStream(data))`, names in
    /// UTF-8.
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self::over(Source::new(data))
    }

    /// The stream over `data` with `length` zero bytes inserted at `at`,
    /// never held (the probes' entries past 4 GiB).
    #[cfg(test)]
    pub(super) fn sparse(data: &'a [u8], at: usize, length: usize) -> Self {
        Self::over(Source::sparse(data, at, length))
    }

    fn over(source: Source<'a>) -> Self {
        Self {
            input: Pushback::new(source),
            inflater: Inflater::new(Wrapper::Raw),
            current: None,
            crc: Crc32::new(),
            entry_end: false,
            fills: Vec::new(),
            lost: 0,
            total_inflated: 0,
        }
    }

    /// Raises `flag` once a read of the data beneath asks for more bytes
    /// than are left.
    pub(crate) fn watch_end(&mut self, flag: Rc<Cell<bool>>) {
        self.input.source.watch_end(flag);
    }

    /// Logs every read of the data beneath, as the probes do.
    #[cfg(test)]
    pub(super) fn record_source(&mut self) {
        self.input.source.log = Some(String::new());
    }

    /// The reads of the data beneath logged since the last call.
    #[cfg(test)]
    pub(super) fn take_source_log(&mut self) -> String {
        self.input
            .source
            .log
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// How many bytes the zip stream has taken from the data beneath.
    pub(crate) fn position(&self) -> u64 {
        self.input.source.position() as u64
    }

    /// The current entry's output so far at each fill of its inflater's
    /// input: where a read of a DEFLATED entry can stop short.
    pub(crate) fn fills(&self) -> &[u64] {
        &self.fills
    }

    /// After a read threw: whether the next read throws again. It does for
    /// a DEFLATED entry (its end is redone) and a truncated one; after a
    /// STORED entry's CRC check, which took the last byte, the next read
    /// returns -1.
    pub(crate) fn failure_repeats(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|current| current.entry.method != STORED || current.remaining > 0)
    }

    /// After a read threw: how many bytes it had taken into its buffer and
    /// lost (those of a STORED entry's last read, whose CRC check failed).
    pub(crate) fn lost(&self) -> usize {
        self.lost
    }

    /// `available()`: 0 once a read of the current entry returned -1,
    /// else 1.
    pub(crate) fn available(&self) -> usize {
        usize::from(!self.entry_end)
    }

    /// `getNextEntry()`: closes the current entry (reading the rest of it),
    /// then reads the next local header. `None` at the end of the entries.
    ///
    /// # Errors
    ///
    /// What closing the current entry throws, `EOFException` for a header
    /// cut short in its name or extra field, `IllegalArgumentException` for
    /// a name that is not UTF-8, and `ZipException` for an encrypted entry
    /// or a descriptor on an entry that is not DEFLATED.
    pub(crate) fn next_entry(&mut self) -> Result<Option<ZipEntry>, ZipError> {
        if self.current.is_some() {
            self.close_entry()?;
        }
        self.crc = Crc32::new();
        self.inflater.reset();
        self.fills.clear();
        let entry = self.read_local_header()?;
        if entry.is_some() {
            self.entry_end = false;
        }
        Ok(entry)
    }

    /// `closeEntry()`: reads the rest of the current entry up to
    /// [`super::MAX_INFLATED_BYTES`] per skipped entry and
    /// [`super::MAX_STREAMED_BYTES`] across the archive.
    fn close_entry(&mut self) -> Result<(), ZipError> {
        let mut buffer = [0u8; SKIP_BUFFER];
        let mut skipped = 0_u64;
        while let Some(count) = self.read(&mut buffer)? {
            skipped = skipped.saturating_add(count as u64);
            if skipped > super::MAX_INFLATED_BYTES as u64
                || self.total_inflated > super::MAX_STREAMED_BYTES as u64
            {
                return Err(ZipError::inflate_limit());
            }
        }
        Ok(())
    }

    fn read_local_header(&mut self) -> Result<Option<ZipEntry>, ZipError> {
        let mut header = [0u8; HEADER_LENGTH];
        if !self.input.read_fully(&mut header) || u32_at(&header, 0) != LOCAL_HEADER {
            return Ok(None);
        }
        let flags = u16_at(&header, 6);
        let method = u16_at(&header, 8);
        let mut name_bytes = vec![0u8; usize::from(u16_at(&header, 26))];
        if !self.input.read_fully(&mut name_bytes) {
            return Err(ZipError::eof());
        }
        let name = name::decode(&name_bytes)?;
        if flags & ENCRYPTED != 0 {
            return Err(ZipError::zip("encrypted ZIP entry not supported"));
        }
        let mut entry = ZipEntry {
            name,
            method,
            size: -1,
            compressed_size: -1,
            crc: -1,
        };
        if flags & DATA_DESCRIPTOR != 0 {
            if method != DEFLATED {
                return Err(ZipError::zip(
                    "only DEFLATED entries can have EXT descriptor",
                ));
            }
        } else {
            entry.crc = i64::from(u32_at(&header, 14));
            entry.compressed_size = i64::from(u32_at(&header, 18));
            entry.size = i64::from(u32_at(&header, 22));
        }
        let mut extra = vec![0u8; usize::from(u16_at(&header, 28))];
        if !self.input.read_fully(&mut extra) {
            return Err(ZipError::eof());
        }
        if entry.size == 0xFFFF_FFFF || entry.compressed_size == 0xFFFF_FFFF {
            apply_zip64_extra(&mut entry, &extra);
        }
        let remaining = if method == STORED {
            u64::try_from(entry.size).unwrap_or(0)
        } else {
            0
        };
        self.current = Some(Current {
            entry: entry.clone(),
            flags,
            remaining,
        });
        Ok(Some(entry))
    }

    /// `read(buffer, 0, buffer.len())` on the current entry: `None` at its
    /// end (and when there is none).
    ///
    /// # Errors
    ///
    /// `ZipException` for damaged data, an unknown method, a short STORED
    /// entry or a failed check at the end of the entry; `EOFException`
    /// when the data beneath ends inside a DEFLATED entry or its
    /// descriptor; `IOException` when the push-back buffer overflows.
    pub(crate) fn read(&mut self, buffer: &mut [u8]) -> Result<Option<usize>, ZipError> {
        self.lost = 0;
        let Some(current) = &self.current else {
            return Ok(None);
        };
        if buffer.is_empty() {
            return Ok(Some(0));
        }
        if self.total_inflated > super::MAX_STREAMED_BYTES as u64 {
            return Err(ZipError::inflate_limit());
        }
        let result = match current.entry.method {
            STORED => self.read_stored(buffer)?,
            DEFLATED => {
                if let Some(count) = self.inflate(buffer)? {
                    self.crc.update(&buffer[..count]);
                    Some(count)
                } else {
                    self.end_deflated_entry()?;
                    self.finish_entry();
                    None
                }
            }
            _ => return Err(ZipError::zip("invalid compression method")),
        };
        if let Some(count) = result {
            self.total_inflated = self.total_inflated.saturating_add(count as u64);
            if self.total_inflated > super::MAX_STREAMED_BYTES as u64 {
                return Err(ZipError::inflate_limit());
            }
        }
        Ok(result)
    }

    /// A read of a STORED entry: at most what is left of it, the CRC
    /// checked by the read that takes the last byte.
    fn read_stored(&mut self, buffer: &mut [u8]) -> Result<Option<usize>, ZipError> {
        let remaining = self.current.as_ref().map_or(0, |current| current.remaining);
        if remaining == 0 {
            self.finish_entry();
            return Ok(None);
        }
        let length = buffer
            .len()
            .min(usize::try_from(remaining).unwrap_or(usize::MAX));
        let Some(count) = self.input.read(&mut buffer[..length]) else {
            return Err(ZipError::zip("unexpected EOF"));
        };
        self.crc.update(&buffer[..count]);
        let current = self.current.as_mut().expect("an open entry");
        current.remaining -= count as u64;
        if current.remaining == 0 {
            let expected = current.entry.crc as u32;
            let actual = self.crc.finish();
            if actual != expected {
                self.lost = count;
                return Err(crc_mismatch(expected, actual));
            }
        }
        Ok(Some(count))
    }

    fn finish_entry(&mut self) {
        self.current = None;
        self.entry_end = true;
    }

    /// `InflaterInputStream.read` as `ZipInputStream` configures it.
    fn inflate(&mut self, buffer: &mut [u8]) -> Result<Option<usize>, ZipError> {
        loop {
            if self.inflater.finished() || self.inflater.needs_dictionary() {
                return Ok(None);
            }
            if self.inflater.needs_input() && !self.inflater.output_pending() {
                self.fill()?;
            }
            let count = self
                .inflater
                .inflate(buffer)
                .map_err(|error| ZipError::zip(error.zlib_message()))?;
            if count > 0 {
                return Ok(Some(count));
            }
        }
    }

    /// Gives the inflater one read's worth of the data beneath.
    fn fill(&mut self) -> Result<(), ZipError> {
        self.fills.push(self.inflater.bytes_written());
        let mut chunk = [0u8; FILL];
        let Some(count) = self.input.read(&mut chunk) else {
            return Err(ZipError::new(
                EOF_EXCEPTION,
                "Unexpected end of ZLIB input stream",
            ));
        };
        self.inflater.set_input(&chunk[..count]);
        Ok(())
    }

    /// The end of a DEFLATED entry: push back what the inflater did not
    /// use, read the data descriptor if there is one, then check sizes and
    /// CRC.
    fn end_deflated_entry(&mut self) -> Result<(), ZipError> {
        let remaining = self.inflater.remaining_input().to_vec();
        if !remaining.is_empty() {
            self.input.unread(&remaining)?;
        }
        let written = self.inflater.bytes_written();
        let read = self.inflater.bytes_read();
        let current = self.current.as_mut().expect("an open entry");
        if current.flags & DATA_DESCRIPTOR != 0 {
            let wide = written > 0xFFFF_FFFF || read > 0xFFFF_FFFF;
            let mut descriptor = vec![0u8; if wide { 24 } else { 16 }];
            if !self.input.read_fully(&mut descriptor) {
                return Err(ZipError::eof());
            }
            let signed = u32_at(&descriptor, 0) == DESCRIPTOR;
            let at = if signed { 4 } else { 0 };
            let entry = &mut current.entry;
            entry.crc = i64::from(u32_at(&descriptor, at));
            if wide {
                entry.compressed_size = u64_at(&descriptor, at + 4) as i64;
                entry.size = u64_at(&descriptor, at + 12) as i64;
            } else {
                entry.compressed_size = i64::from(u32_at(&descriptor, at + 4));
                entry.size = i64::from(u32_at(&descriptor, at + 8));
            }
            if !signed {
                let tail = descriptor[descriptor.len() - 4..].to_vec();
                self.input.unread(&tail)?;
            }
        }
        let entry = &current.entry;
        if entry.size as u64 != written {
            return Err(ZipError::zip(format!(
                "invalid entry size (expected {} but got {written} bytes)",
                entry.size
            )));
        }
        if entry.compressed_size as u64 != read {
            return Err(ZipError::zip(format!(
                "invalid entry compressed size (expected {} but got {read} bytes)",
                entry.compressed_size
            )));
        }
        let actual = self.crc.finish();
        if entry.crc as u32 != actual {
            return Err(crc_mismatch(entry.crc as u32, actual));
        }
        Ok(())
    }

    /// The rest of the current entry, read 8,192 bytes at a time, holding
    /// at most `limit` bytes of it and stopping past [`super::MAX_INFLATED_BYTES`].
    pub(crate) fn read_to_end(&mut self, limit: usize) -> EntryData {
        let mut data = EntryData {
            bytes: Vec::new(),
            length: 0,
            end: EntryEnd::Complete,
        };
        let mut buffer = vec![0u8; 8192];
        let cap = limit.min(super::MAX_INFLATED_BYTES);
        loop {
            match self.read(&mut buffer) {
                Ok(Some(count)) => {
                    let keep = count.min(cap.saturating_sub(data.bytes.len()));
                    data.bytes.extend_from_slice(&buffer[..keep]);
                    data.length += count as u64;
                    if data.length > super::MAX_INFLATED_BYTES as u64 {
                        data.end = EntryEnd::Throws(ZipError::inflate_limit());
                        return data;
                    }
                }
                Ok(None) => return data,
                Err(error) => {
                    data.end = EntryEnd::Throws(error);
                    return data;
                }
            }
        }
    }
}

fn crc_mismatch(expected: u32, actual: u32) -> ZipError {
    ZipError::zip(format!(
        "invalid entry CRC (expected 0x{expected:x} but got 0x{actual:x})"
    ))
}

/// Sizes from the ZIP64 extended information records (tag 1) of at least
/// 16 bytes: the uncompressed size, then the compressed size; a later such
/// record overrides an earlier one. The walk stops at a record that runs
/// past the field.
fn apply_zip64_extra(entry: &mut ZipEntry, extra: &[u8]) {
    let mut offset = 0;
    while offset + 4 <= extra.len() {
        let tag = u16_at(extra, offset);
        let length = usize::from(u16_at(extra, offset + 2));
        offset += 4;
        if offset + length > extra.len() {
            return;
        }
        if tag == 1 && length >= 16 {
            entry.size = u64_at(extra, offset) as i64;
            entry.compressed_size = u64_at(extra, offset + 8) as i64;
        }
        offset += length;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checksum::Crc32;
    use crate::zlib::{CompressionLevel, Deflater, FlushMode, Wrapper};

    fn deflate_zeros(uncompressed_bytes: usize) -> (Vec<u8>, u32) {
        let mut deflater = Deflater::new(CompressionLevel::BEST_COMPRESSION, Wrapper::Raw);
        let mut crc = Crc32::new();
        let zeros = vec![0_u8; 65_536];
        let mut compressed = Vec::new();
        let mut out = [0_u8; 16_384];
        let mut remaining = uncompressed_bytes;
        while remaining > 0 {
            let chunk = remaining.min(zeros.len());
            crc.update(&zeros[..chunk]);
            deflater.set_input(&zeros[..chunk]);
            while !deflater.needs_input() {
                let n = deflater.deflate(&mut out, FlushMode::None).unwrap();
                compressed.extend_from_slice(&out[..n]);
            }
            remaining -= chunk;
        }
        deflater.finish();
        while !deflater.finished() {
            let n = deflater.deflate(&mut out, FlushMode::None).unwrap();
            compressed.extend_from_slice(&out[..n]);
        }
        (compressed, crc.finish())
    }

    fn push_deflated_entry(
        zip: &mut Vec<u8>,
        name: &[u8],
        compressed: &[u8],
        crc: u32,
        uncompressed_bytes: usize,
    ) {
        zip.extend_from_slice(&LOCAL_HEADER.to_le_bytes());
        zip.extend_from_slice(&20_u16.to_le_bytes());
        zip.extend_from_slice(&0_u16.to_le_bytes());
        zip.extend_from_slice(&DEFLATED.to_le_bytes());
        zip.extend_from_slice(&[0_u8; 4]);
        zip.extend_from_slice(&crc.to_le_bytes());
        zip.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(uncompressed_bytes as u32).to_le_bytes());
        zip.extend_from_slice(&(name.len() as u16).to_le_bytes());
        zip.extend_from_slice(&0_u16.to_le_bytes());
        zip.extend_from_slice(name);
        zip.extend_from_slice(compressed);
    }

    fn deflated_bomb_zip(uncompressed_bytes: usize) -> Vec<u8> {
        let (compressed, crc) = deflate_zeros(uncompressed_bytes);
        let mut zip = Vec::new();
        push_deflated_entry(&mut zip, b"bomb.bin", &compressed, crc, uncompressed_bytes);
        zip.extend_from_slice(&0x0605_4b50_u32.to_le_bytes());
        zip.extend_from_slice(&[0_u8; 18]);
        zip
    }

    #[test]
    fn read_to_end_and_close_entry_stop_deflate_bomb_at_cap() {
        let bomb = deflated_bomb_zip(100 * 1024 * 1024);

        let mut zip = ZipInputStream::new(&bomb);
        assert!(zip.next_entry().unwrap().is_some());
        let data = zip.read_to_end(usize::MAX);
        assert!(matches!(data.end, EntryEnd::Throws(ref err) if err.is_inflate_limit()));
        assert!(data.bytes.len() <= super::super::MAX_INFLATED_BYTES);

        let mut zip = ZipInputStream::new(&bomb);
        assert!(zip.next_entry().unwrap().is_some());
        let err = zip.next_entry().unwrap_err();
        assert!(err.is_inflate_limit(), "unexpected error: {err:?}");
    }

    #[test]
    fn skipped_entries_enforce_cumulative_streamed_cap() {
        const ENTRY_BYTES: usize = 60 * 1024 * 1024;
        const ENTRY_COUNT: usize = 7; // 420 MiB > MAX_STREAMED_BYTES (384 MiB), each <= 64 MiB.
        let (compressed, crc) = deflate_zeros(ENTRY_BYTES);
        let mut archive = Vec::new();
        for index in 0..ENTRY_COUNT {
            let name = format!("skip{index}.bin");
            push_deflated_entry(&mut archive, name.as_bytes(), &compressed, crc, ENTRY_BYTES);
        }
        archive.extend_from_slice(&0x0605_4b50_u32.to_le_bytes());
        archive.extend_from_slice(&[0_u8; 18]);

        let mut zip = ZipInputStream::new(&archive);
        for index in 0..ENTRY_COUNT {
            let entry = zip.next_entry().expect("within archive cap");
            assert!(entry.is_some(), "missing entry {index}");
        }
        let err = zip.next_entry().unwrap_err();
        assert!(err.is_inflate_limit(), "unexpected error: {err:?}");
    }
}
