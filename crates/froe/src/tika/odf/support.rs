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
use crate::tika::zip::{EntryEnd, ZipEntry, ZipInputStream};

/// The longest entry `IOUtils.toString` is taken to hold: a `String` of
/// as many chars (twice the bytes) and the buffers it grows through, past
/// which whether the JVM's heap holds them decides the outcome.
const STRING_LIMIT: usize = 1 << 28;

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
        let data = self
            .zip
            .read_entry_keeping(STRING_LIMIT + 1, &mut |_| false);
        self.position.set(self.zip.position());
        if data.length > STRING_LIMIT as u64 {
            return Err(Halt::undecidable(
                Undecidable::Heap,
                "a zip entry past 256 MiB that IOUtils.toString holds whole in the JVM's heap",
            ));
        }
        match data.end {
            EntryEnd::Complete => Ok(data.bytes),
            EntryEnd::ThrowsAfter(error) | EntryEnd::ThrowsWithin(error) => {
                Err(Halt::failed(error.to_string()))
            }
        }
    }

    /// The rest of the entry's data as far as it inflates, and how the
    /// reads end: an embedded document's detector reads the first
    /// `decide_at` bytes of it, and `keep`, shown them, says whether its
    /// parser reads on (else the rest is inflated and checked but not
    /// held).
    pub(crate) fn read_rest(
        &mut self,
        decide_at: usize,
        keep: &mut dyn FnMut(&[u8]) -> bool,
    ) -> (Vec<u8>, Step) {
        let data = self.zip.read_entry_keeping(decide_at, keep);
        self.position.set(self.zip.position());
        let end = match data.end {
            EntryEnd::Complete => Ok(()),
            EntryEnd::ThrowsAfter(error) | EntryEnd::ThrowsWithin(error) => {
                Err(Halt::failed(error.to_string()))
            }
        };
        (data.bytes, end)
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
    let mut next = zip
        .next_entry()
        .map_err(|error| Halt::failed(error.to_string()))?;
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
        next = zip
            .next_entry()
            .map_err(|error| Halt::failed(error.to_string()))?;
    }
    Ok(())
}
