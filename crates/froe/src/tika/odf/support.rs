//! What the zip-based parsers (`odf`, `idml`, `xlz`) share: Java's string
//! helpers they lean on, attribute lookups as SAX `Attributes` answers
//! them, and parsing a zip entry with the image's Xerces as the container
//! sees the outcome.

use crate::tika::sink::{Halt, Step};
use crate::tika::xml::sax::{self, Attribute, ContentHandler, SaxError};
use crate::tika::{JavaCharsets, Undecidable};
use std::cell::Cell;
use std::rc::Rc;

use crate::tika::sink::Document;
use crate::tika::xml::sax::ByteStream;
use crate::tika::zip::{
    EntryEnd, MAX_INFLATED_BYTES, MAX_STREAMED_BYTES, ZipEntry, ZipError, ZipInputStream,
};

/// The longest entry `IOUtils.toString` is taken to hold: a `String` of
/// as many chars (twice the bytes) and the buffers it grows through, past
/// which whether the JVM's heap holds them decides the outcome.
const STRING_LIMIT: usize = 1 << 28;

/// The `TikaInputStream`'s buffer once the detector's mark grew it.
const TIKA_BUFFER: usize = 1 << 16;

/// A picture entry as its `TikaInputStream` pulled it from the zip stream
/// ([`Entry::read_as_tika_stream`]).
pub(crate) struct TikaEntry {
    /// The bytes delivered (only the detector's prefix where the caller
    /// let the rest go).
    pub(crate) bytes: Vec<u8>,
    /// After each read of the zip stream: the bytes delivered so far and
    /// the position beneath. The last read is the one that returned `-1`
    /// or threw.
    pub(crate) reads: Vec<(u64, u64)>,
    /// How the last read ended: `-1`, or what it threw.
    pub(crate) end: Step,
    /// How many reads the detector's prefix took (all of them for an entry
    /// that ended within it).
    pub(crate) prefix_reads: usize,
    /// The entry's output so far at each fill of the inflater's input
    /// ([`ZipInputStream::fills`]).
    pub(crate) fills: Vec<u64>,
    /// Where the last read threw: whether a later read throws again
    /// rather than returning -1 ([`ZipInputStream::failure_repeats`]).
    pub(crate) throws_again: bool,
    /// Where the last read threw: the bytes it had taken and lost (a STORED
    /// entry's last read, whose CRC check failed; [`ZipInputStream::lost`]).
    /// A reader asking in other sizes loses other bytes, so its model
    /// needs them.
    pub(crate) lost: Vec<u8>,
}

impl TikaEntry {
    /// The position beneath the zip stream when the picture's parser has
    /// taken `consumed` bytes, `past_end` if one of its reads asked for
    /// more than the entry delivered: the reads the `BufferedInputStream`
    /// made to serve it, and never fewer than the detector's.
    pub(crate) fn position(&self, consumed: u64, past_end: bool) -> u64 {
        let first = self.prefix_reads.saturating_sub(1);
        let index = if past_end {
            self.reads.len() - 1
        } else {
            self.reads
                .iter()
                .position(|&(delivered, _)| delivered >= consumed)
                .unwrap_or(self.reads.len() - 1)
        };
        self.reads[index.max(first)].1
    }
}

/// `String.trim()`: strips every char up to U+0020 from both ends.
pub(crate) fn java_trim(text: &str) -> &str {
    text.trim_matches(|c: char| c <= ' ')
}

/// What `Integer.parseInt` does with a string, as far as froe can tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JavaInt {
    /// The value.
    Value(i32),
    /// `NumberFormatException`.
    Invalid,
}

/// The first code unit of every run of ten decimal digits in the BMP, as
/// JDK 21's `Character.digit(char, 10)` knows them (dumped from the
/// image's JVM; `isDigit` agrees on every `char`).
const DIGIT_ZEROS: [u16; 37] = [
    0x0030, 0x0660, 0x06F0, 0x07C0, 0x0966, 0x09E6, 0x0A66, 0x0AE6, 0x0B66, 0x0BE6, 0x0C66, 0x0CE6,
    0x0D66, 0x0DE6, 0x0E50, 0x0ED0, 0x0F20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80,
    0x1A90, 0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0,
    0xFF10,
];

/// `Character.digit(unit, 10)`.
pub(crate) fn java_digit(unit: u16) -> Option<u32> {
    DIGIT_ZEROS
        .iter()
        .find(|&&zero| unit >= zero && unit - zero < 10)
        .map(|&zero| u32::from(unit - zero))
}

/// `Integer.parseInt(text)` (radix 10), digits as `Character.digit`
/// reads them.
pub(crate) fn parse_int(text: &str) -> JavaInt {
    let units: Vec<u16> = text.encode_utf16().collect();
    let (negative, digits) = match units.first() {
        Some(&unit) if unit == u16::from(b'-') => (true, &units[1..]),
        Some(&unit) if unit == u16::from(b'+') => (false, &units[1..]),
        _ => (false, &units[..]),
    };
    if digits.is_empty() {
        return JavaInt::Invalid;
    }
    let mut value: i64 = 0;
    for &unit in digits {
        let Some(digit) = java_digit(unit) else {
            return JavaInt::Invalid;
        };
        value = value * 10 + i64::from(digit);
        if value > i64::from(i32::MAX) + 1 {
            return JavaInt::Invalid;
        }
    }
    let value = if negative { -value } else { value };
    i32::try_from(value).map_or(JavaInt::Invalid, JavaInt::Value)
}

/// A Java `String` of UTF-16 units from Xerces's events, which never hold
/// an unpaired surrogate (Xerces fails the parse first; see
/// [`crate::tika::xml::leaf::java_string`]): the conversion loses nothing.
pub(crate) fn string(units: &[u16]) -> String {
    crate::tika::xml::leaf::java_string(units)
}

/// `Attributes.getValue(uri, localName)`.
pub(crate) fn value_by_name<'a>(
    attributes: &'a [Attribute],
    uri: &str,
    local_name: &str,
) -> Option<&'a [u16]> {
    attributes
        .iter()
        .find(|attribute| attribute.uri == uri && attribute.local_name == local_name)
        .map(|attribute| attribute.value.as_slice())
}

/// `Attributes.getValue(qName)`.
pub(crate) fn value_by_qname<'a>(attributes: &'a [Attribute], qname: &str) -> Option<&'a [u16]> {
    attributes
        .iter()
        .find(|attribute| attribute.qname == qname)
        .map(|attribute| attribute.value.as_slice())
}

/// `XMLReaderUtils.getAttrValue(localName, atts)`: the first attribute
/// with that local name, whatever its namespace.
pub(crate) fn value_by_local_name<'a>(
    attributes: &'a [Attribute],
    local_name: &str,
) -> Option<&'a [u16]> {
    attributes
        .iter()
        .find(|attribute| attribute.local_name == local_name)
        .map(|attribute| attribute.value.as_slice())
}

/// Whether `units` spell `text`.
pub(crate) fn units_eq(units: &[u16], text: &str) -> bool {
    units.iter().copied().eq(text.encode_utf16())
}

/// How `XMLReaderUtils.parseSAX` over a zip entry ended, as the code
/// around it sees it.
#[derive(Debug)]
pub(crate) enum XmlEnd {
    /// The parse completed (`endDocument` included).
    Done,
    /// Xerces threw a `SAXParseException`.
    Parse(String),
    /// The handler threw (`Halt` as the handler returned it).
    Handler(Halt),
    /// An `IOException` or `RuntimeException` escaped: the entry's stream
    /// threw, or Xerces did.
    Io(String),
}

/// The current entry of a `ZipInputStream`, as a parser reads it.
pub(crate) struct Entry<'z, 'a> {
    zip: &'z mut ZipInputStream<'a>,
    position: Rc<Cell<u64>>,
}

#[cfg(test)]
impl<'z, 'a> Entry<'z, 'a> {
    /// The current entry of `zip`, as [`each_entry`] hands it out (for the
    /// zip stream's caller tests, which drive `getNextEntry` themselves).
    pub(crate) fn over(zip: &'z mut ZipInputStream<'a>) -> Self {
        let position = Rc::new(Cell::new(zip.position()));
        Self { zip, position }
    }
}

impl Entry<'_, '_> {
    /// The position of the stream beneath the zip stream, kept current as
    /// the entry is read: what `SecureContentHandler` weighs the output
    /// against.
    pub(crate) fn position(&self) -> Rc<Cell<u64>> {
        Rc::clone(&self.position)
    }

    /// The rest of the entry's data, read to its end by
    /// `IOUtils.toString(zip, UTF_8)` (the `mimetype` entry), whose
    /// failure fails the parse.
    ///
    /// # Errors
    ///
    /// The entry's failure; [`Undecidable::Heap`] for an entry inflating
    /// past [`STRING_LIMIT`], which Java holds whole as a `String`.
    pub(crate) fn read_all(&mut self) -> Result<Vec<u8>, Halt> {
        let data = self.zip.read_to_end(STRING_LIMIT + 1);
        self.position.set(self.zip.position());
        if data.length > STRING_LIMIT as u64 {
            return Err(Halt::undecidable(
                Undecidable::Heap,
                "a zip entry past 256 MiB that IOUtils.toString holds whole in the JVM's heap",
            ));
        }
        match data.end {
            EntryEnd::Complete => Ok(data.bytes),
            EntryEnd::Throws(error) if error.is_inflate_limit() => Err(Halt::undecidable(
                Undecidable::Heap,
                "zip entry inflated bytes exceed limit",
            )),
            EntryEnd::Throws(error) => Err(Halt::failed(error.to_string())),
        }
    }

    /// The rest of the entry's data as `TikaInputStream.get(zip)` pulls it
    /// for a picture: the zip stream's reads exactly as Java makes them,
    /// with the position beneath after each.
    ///
    /// The detector's `mark(65536)` makes the `BufferedInputStream` fill
    /// its 8192-byte buffer, then grow it twofold up to 64 KiB, each fill
    /// asking for the room left; past it, whatever the picture's parser
    /// reads, the buffer refills from its start (its marks are invalidated
    /// or within 64 KiB), asking for 65536 bytes each time. Past the
    /// detector's prefix `keep` decides whether the data is held.
    pub(crate) fn read_as_tika_stream(&mut self, keep: &mut dyn FnMut(&[u8]) -> bool) -> TikaEntry {
        let mut entry = TikaEntry {
            bytes: Vec::new(),
            reads: Vec::new(),
            end: Ok(()),
            prefix_reads: 0,
            fills: Vec::new(),
            throws_again: false,
            lost: Vec::new(),
        };
        let mut chunk = vec![0u8; TIKA_BUFFER];
        let (mut delivered, mut buffer, mut keeping) = (0_usize, 8192_usize, true);
        loop {
            let request = if delivered < TIKA_BUFFER {
                if delivered >= buffer {
                    buffer = (delivered * 2).min(TIKA_BUFFER);
                }
                buffer - delivered
            } else {
                TIKA_BUFFER
            };
            let read = self.zip.read(&mut chunk[..request]);
            self.position.set(self.zip.position());
            match read {
                Ok(Some(count)) => {
                    delivered += count;
                    let limit = if keeping {
                        MAX_INFLATED_BYTES
                    } else {
                        MAX_STREAMED_BYTES
                    };
                    if delivered > limit {
                        entry.reads.push((delivered as u64, self.zip.position()));
                        entry.end = Err(Halt::undecidable(
                            Undecidable::Heap,
                            "zip entry inflated bytes exceed limit",
                        ));
                        break;
                    }
                    if keeping {
                        entry.bytes.extend_from_slice(&chunk[..count]);
                    }
                    entry.reads.push((delivered as u64, self.zip.position()));
                    if delivered >= TIKA_BUFFER && entry.prefix_reads == 0 {
                        entry.prefix_reads = entry.reads.len();
                        keeping = keep(&entry.bytes);
                    }
                }
                Ok(None) => {
                    entry.reads.push((delivered as u64, self.zip.position()));
                    break;
                }
                Err(error) => {
                    entry.reads.push((delivered as u64, self.zip.position()));
                    entry.throws_again = self.zip.failure_repeats();
                    entry.lost = chunk[..self.zip.lost()].to_vec();
                    entry.end = Err(Halt::failed(error.to_string()));
                    break;
                }
            }
        }
        if entry.prefix_reads == 0 {
            entry.prefix_reads = entry.reads.len();
        }
        entry.fills = self.zip.fills().to_vec();
        entry
    }

    /// `XMLReaderUtils.parseSAX` over the rest of the entry's data.
    pub(crate) fn parse_xml(
        &mut self,
        handler: &mut dyn ContentHandler,
        charsets: &dyn JavaCharsets,
    ) -> Result<XmlEnd, Halt> {
        match sax::parse_stream(self, handler, charsets) {
            Ok(()) => Ok(XmlEnd::Done),
            Err(SaxError::Handler(halt)) => Ok(XmlEnd::Handler(halt)),
            Err(SaxError::Parse(message)) => Ok(XmlEnd::Parse(message)),
            Err(SaxError::Other(message)) => Ok(XmlEnd::Io(message)),
            Err(SaxError::Undecidable(cause, reason)) => Err(Halt::undecidable(cause, reason)),
        }
    }
}

impl ByteStream for Entry<'_, '_> {
    fn read(&mut self, buf: &mut [u8]) -> Result<Option<usize>, SaxError> {
        let read = self.zip.read(buf);
        self.position.set(self.zip.position());
        read.map_err(|error| SaxError::Other(error.to_string()))
    }

    fn available(&self) -> usize {
        self.zip.available()
    }
}

/// `handleZipStream`'s loop over `new ZipInputStream(stream)`: `each`
/// gets every entry, to read as much of as it reads; the next
/// `getNextEntry` reads the rest (`closeEntry`), and its exception fails
/// the parse. An empty archive throws
/// `IOException("No entries found in ZipInputStream")`.
pub(crate) fn each_entry<'d>(
    content: &[u8],
    document: &mut Document<'d>,
    mut each: impl FnMut(&ZipEntry, &mut Entry<'_, '_>, &mut Document<'d>) -> Step,
) -> Step {
    let mut zip = ZipInputStream::new(content);
    zip.watch_end(Rc::clone(&document.input.past_end));
    let mut next = zip.next_entry().map_err(|error| zip_halt(&error))?;
    if next.is_none() {
        return Err(Halt::failed(
            "java.io.IOException: No entries found in ZipInputStream",
        ));
    }
    while let Some(entry) = next {
        document.bytes_read = zip.position();
        let position = Rc::new(Cell::new(zip.position()));
        let mut stream = Entry {
            zip: &mut zip,
            position,
        };
        each(&entry, &mut stream, document)?;
        next = zip.next_entry().map_err(|error| zip_halt(&error))?;
    }
    Ok(())
}

/// Maps a [`ZipError`] from `ZipInputStream::next_entry` to a [`Halt`].
fn zip_halt(error: &ZipError) -> Halt {
    if error.is_inflate_limit() {
        Halt::undecidable(Undecidable::Heap, "zip entry inflated bytes exceed limit")
    } else {
        Halt::failed(error.to_string())
    }
}
