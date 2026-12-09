//! `IptcAnpaParser.scanFormat`, `getSection`, `parseHeader` and
//! `parseFooter`.
//!
//! The parse reads Oak's blob stream through Tika's stream wrappers (see
//! [`BlobStream`]: a read returns all that is asked for when it is there,
//! `mark` and `reset` work, `available()` depends on the blob). `getSection`
//! marks the stream, reads
//! `min(maxsize, available())` bytes, resets, and — only when it found the
//! finish byte — skips to that byte, so a section that does not finish
//! leaves the next one to rescan the same bytes.

use super::WireFormat;
use crate::tika::oakstream::BlobStream;
use crate::tika::sink::{Halt, Step};

/// A section's limit and delimiters (`getSection(InputStream, String)`).
#[derive(Clone, Copy)]
pub(super) struct Kind {
    max_size: usize,
    start: u8,
    finish: u8,
}

/// `residual`: `SYN` to `SOH`, 8 KiB.
pub(super) const RESIDUAL: Kind = Kind {
    max_size: 8192,
    start: 0x16,
    finish: 0x01,
};
/// `header`: `SOH` to `STX`, 8 KiB.
pub(super) const HEADER: Kind = Kind {
    max_size: 8192,
    start: 0x01,
    finish: 0x02,
};
/// `body`: `STX` to `ETX`, 512 KiB.
pub(super) const BODY: Kind = Kind {
    max_size: 524_288,
    start: 0x02,
    finish: 0x03,
};
/// `footer`: `ETX` to `EOT`, 8 KiB.
pub(super) const FOOTER: Kind = Kind {
    max_size: 8192,
    start: 0x03,
    finish: 0x04,
};

/// The input stream's position over the content.
pub(super) struct Stream<'a> {
    content: &'a [u8],
    position: usize,
    model: BlobStream,
}

impl<'a> Stream<'a> {
    /// The stream at the start of `content`, read as `model` answers.
    pub(super) fn new(content: &'a [u8], model: BlobStream) -> Self {
        Self {
            content,
            position: 0,
            model,
        }
    }

    /// `getSection(is, maxsize, bstart, bfinish, true)`.
    pub(super) fn section(&mut self, kind: Kind) -> Vec<u8> {
        let available = self.model.available(self.content.len() - self.position);
        let buffer = &self.content[self.position..self.position + kind.max_size.min(available)];
        let mut started = false;
        let mut start = 0;
        let mut read = 0;
        let mut finished = false;
        while read < buffer.len() {
            let byte = buffer[read];
            if !started {
                started = byte == kind.start;
                start = read + 1;
                read += 1;
                continue;
            }
            if byte == kind.finish {
                finished = true;
                break;
            }
            read += 1;
        }
        if finished {
            // `is.reset(); is.skip(read)`: onto the finish byte.
            self.position += read;
            buffer[start..read].to_vec()
        } else if started {
            buffer[start..read].to_vec()
        } else {
            Vec::new()
        }
    }
}

/// `scanFormat`: the wire service the first 512 KiB name, if any — the
/// last of "ap-wf", "reuters", "new york times" and "bloomberg news" in
/// that order that occurs in `new String(buf, UTF_8).toLowerCase(ROOT)`.
pub(super) fn scan_format(content: &[u8]) -> Option<WireFormat> {
    let head = &content[..content.len().min(524_288)];
    // ASCII bytes are never part of a malformed UTF-8 sequence, and the
    // only character whose lower case is a lone ASCII letter is U+212A
    // KELVIN SIGN (E2 84 AA), which lowers to `k`; every other non-ASCII
    // character lowers to non-ASCII (U+0130 to `i` and U+0307, which keeps
    // the `i` from the `m` of "times").
    let mut folded = Vec::with_capacity(head.len());
    let mut index = 0;
    while index < head.len() {
        if head[index..].starts_with(&[0xE2, 0x84, 0xAA]) {
            folded.push(b'k');
            index += 3;
        } else {
            let byte = head[index];
            folded.push(if byte.is_ascii() {
                byte.to_ascii_lowercase()
            } else {
                0xFF
            });
            index += 1;
        }
    }
    let contains = |needle: &[u8]| folded.windows(needle.len()).any(|window| window == needle);
    let mut format = None;
    if contains(b"ap-wf") {
        format = Some(WireFormat::AssociatedPress);
    }
    if contains(b"reuters") {
        format = Some(WireFormat::Reuters);
    }
    if contains(b"new york times") {
        format = Some(WireFormat::NewYorkTimes);
    }
    if contains(b"bloomberg news") {
        format = Some(WireFormat::Bloomberg);
    }
    format
}

/// `value[index]`, or the `ArrayIndexOutOfBoundsException` it throws.
pub(super) fn at(value: &[u8], index: usize) -> Step<u8> {
    value
        .get(index)
        .copied()
        .ok_or_else(|| Halt::failed("ArrayIndexOutOfBoundsException in IptcAnpaParser"))
}

/// `parseHeader`. Nothing it finds is kept; it matters only for the
/// `ArrayIndexOutOfBoundsException` it throws when the envelope's `0x13`
/// is the header's last byte.
pub(super) fn parse_header(value: &[u8]) -> Step {
    const FS: u8 = 0x1F;
    const XS: u8 = 0x13;
    let mut read = 0;
    // The service id, up to `FS`.
    while read < value.len() {
        let next = value[read];
        read += 1;
        if next == FS {
            break;
        }
    }
    // The category, up to `XS` (and an optional `XQ`).
    while read < value.len() {
        let next = value[read];
        read += 1;
        if next == XS {
            // `value[read]`, the optional `XQ` after it.
            at(value, read)?;
            break;
        }
    }
    // The subject and the date and time only read within bounds.
    Ok(())
}

/// `parseFooter`: the publisher text and the date-time text (empty when
/// there is none), or the `ArrayIndexOutOfBoundsException` of the peek
/// past a two-byte footer.
pub(super) fn parse_footer(value: &[u8]) -> Step<(Vec<u8>, Vec<u8>)> {
    const LT: i8 = 0x3C;
    const CR: i8 = 0x0D;
    const LF: i8 = 0x0A;
    let byte = |index: usize| value[index].cast_signed();
    let mut source = Vec::new();
    let mut datetime = Vec::new();
    let mut read = 0;
    if read < value.len() {
        let mut next = byte(read);
        read += 1;
        // `val_peek = (read < value.length) ? value[read+1] : 0`.
        if read < value.len() {
            at(value, read + 1)?;
        }
        // Everything up to the first digit (bytes are signed).
        while (!(0x30..=0x39).contains(&next)) && next != 0 {
            source.push(next.cast_unsigned());
            next = if read < value.len() { byte(read) } else { 0 };
            read += 1;
            if read >= value.len() {
                break;
            }
        }
        while next != LT && next != CR && next != LF && next != 0 {
            datetime.push(next.cast_unsigned());
            next = if read < value.len() {
                read += 1;
                byte(read - 1)
            } else {
                0
            };
            if read >= value.len() {
                break;
            }
        }
    }
    Ok((source, datetime))
}
