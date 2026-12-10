//! The document entity's reader: `XMLEntityManager.setupCurrentEntity`
//! (an external encoding, else the first four bytes), the reader a
//! declared encoding switches to (`XMLEntityScanner.setEncoding`), and
//! the names both resolve through `EncodingMap` and the JVM's charsets.

use std::collections::HashMap;
use std::sync::OnceLock;

use super::super::super::super::super::charsets::JavaCharsets;
use super::super::super::super::super::error::JavaException;
use super::decode::{ByteOrder, JavaReaderError, ReadPlan, Reader, java_reader};
use super::{Fatal, Unsupported, XmlError};

/// `EncodingMap`'s IANA to Java names.
const ENCODING_MAP: &str = include_str!("../../../../data/jdk/xerces-encoding-map.txt");

fn encoding_map() -> &'static HashMap<&'static str, &'static str> {
    static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| {
        ENCODING_MAP
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| line.split_once('\t'))
            .collect()
    })
}

/// The entity's reader and how it reads.
pub(super) struct Setup {
    /// The reader.
    pub(super) reader: Reader,
    /// The byte order mark bytes skipped.
    pub(super) skip: usize,
    /// The reads the reader gets.
    pub(super) plan: ReadPlan,
    /// The entity's encoding name, which a declared one is compared with.
    pub(super) name: String,
    /// Whether the input source named the encoding.
    pub(super) external: bool,
}

/// `XMLChar.isValidIANAEncoding`.
fn is_valid_iana(name: &str) -> bool {
    let mut characters = name.chars();
    characters
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && characters
            .all(|character| character.is_ascii_alphanumeric() || ".-_".contains(character))
}

/// A fatal error before the entity is set up: no location.
fn unlocated(message: String) -> XmlError {
    XmlError::Fatal(Fatal {
        system_id: None,
        line: -1,
        column: -1,
        message,
        cause: None,
    })
}

/// `EncodingByteOrderUnsupported`.
pub(super) fn byte_order_unsupported(name: &str) -> String {
    format!("Given byte order for encoding \"{name}\" is not supported.")
}

/// `EncodingDeclInvalid`.
pub(super) fn invalid_name(name: &str) -> String {
    format!("Invalid encoding name \"{name}\".")
}

/// `new InputStreamReader(stream, name)`'s failure: the exception, or a
/// refusal of a charset whose decoding the port cannot decide.
pub(super) fn reader_failure(error: JavaReaderError, name: &str) -> XmlError {
    match error {
        JavaReaderError::Missing => XmlError::Handler(JavaException::new(
            "java.io.UnsupportedEncodingException",
            name,
        )),
        JavaReaderError::Undecidable(reason) => Unsupported(reason).into(),
    }
}

/// Sets the document entity up as Xerces does for a byte stream with the
/// input source's `encoding`.
pub(super) fn setup(
    bytes: &[u8],
    encoding: Option<&str>,
    charsets: &dyn JavaCharsets,
) -> Result<Setup, XmlError> {
    match encoding {
        None => Ok(sniff(bytes, charsets)?),
        Some(name) => external(bytes, &name.to_uppercase(), charsets),
    }
}

/// The first four bytes as `readAndBuffer` returns them, -1 at the end.
fn first_four(bytes: &[u8]) -> [u8; 4] {
    let mut four = [0xFF; 4];
    for (slot, &byte) in four.iter_mut().zip(bytes) {
        *slot = byte;
    }
    four
}

/// `getEncodingInfo` and the reader `createReader` makes of it.
fn sniff(bytes: &[u8], charsets: &dyn JavaCharsets) -> Result<Setup, XmlError> {
    let read = bytes.len().min(4);
    let (reader, skip, name) = match first_four(bytes) {
        [0xFE, 0xFF, ..] => (Reader::Utf16(ByteOrder::Big), 2, "UTF-16BE"),
        [0xFF, 0xFE, ..] => (Reader::Utf16(ByteOrder::Little), 2, "UTF-16LE"),
        [0xEF, 0xBB, 0xBF, _] => (Reader::Utf8, 3, "UTF-8"),
        [0x00, 0x00, 0x00, 0x3C] => (ucs4(ByteOrder::Big), 0, "ISO-10646-UCS-4"),
        [0x3C, 0x00, 0x00, 0x00] => (ucs4(ByteOrder::Little), 0, "ISO-10646-UCS-4"),
        [0x00, 0x00, 0x3C, 0x00] | [0x00, 0x3C, 0x00, 0x00] => {
            return Err(unlocated(byte_order_unsupported("ISO-10646-UCS-4")));
        }
        [0x00, 0x3C, 0x00, 0x3F] => (Reader::Utf16(ByteOrder::Big), 0, "UTF-16BE"),
        [0x3C, 0x00, 0x3F, 0x00] => (Reader::Utf16(ByteOrder::Little), 0, "UTF-16LE"),
        [0x4C, 0x6F, 0xA7, 0x94] => {
            let reader =
                java_reader(charsets, "CP037").map_err(|error| reader_failure(error, "CP037"))?;
            (reader, 0, "CP037")
        }
        _ => (Reader::Utf8, 0, "UTF-8"),
    };
    Ok(Setup {
        reader,
        skip: skip.min(read),
        plan: ReadPlan {
            buffered: read.saturating_sub(skip),
            opening: true,
            chunked: false,
        },
        name: name.to_owned(),
        external: false,
    })
}

const fn ucs4(order: ByteOrder) -> Reader {
    Reader::Ucs { four: true, order }
}

/// The byte order `<?` or a mark gives a UTF-16 or UCS name.
fn order_from_mark(four: [u8; 4], width: usize) -> Option<ByteOrder> {
    match (width, four) {
        (2, [0x00, 0x3C, 0x00, 0x3F]) | (4, [0x00, 0x00, 0x00, 0x3C]) => Some(ByteOrder::Big),
        (2, [0x3C, 0x00, 0x3F, 0x00]) | (4, [0x3C, 0x00, 0x00, 0x00]) => Some(ByteOrder::Little),
        _ => None,
    }
}

/// An encoding the input source names, upper-cased.
fn external(bytes: &[u8], name: &str, charsets: &dyn JavaCharsets) -> Result<Setup, XmlError> {
    let four = first_four(bytes);
    let read = |count: usize| bytes.len().min(count);
    let setup = |reader, skip, buffered| Setup {
        reader,
        skip,
        plan: ReadPlan {
            buffered,
            opening: true,
            chunked: true,
        },
        name: name.to_owned(),
        external: true,
    };
    match name {
        "UTF-8" => {
            let skip = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
                3
            } else {
                0
            };
            Ok(setup(Reader::Utf8, skip, read(3) - skip))
        }
        "UTF-16" => {
            let marked = match four {
                [0xFE, 0xFF, ..] if bytes.len() >= 2 => Some((ByteOrder::Big, 2)),
                [0xFF, 0xFE, ..] if bytes.len() >= 2 => Some((ByteOrder::Little, 2)),
                _ if bytes.len() >= 4 => order_from_mark(four, 2).map(|order| (order, 0)),
                _ => None,
            };
            match marked {
                Some((order, skip)) => Ok(setup(Reader::Utf16(order), skip, read(4) - skip)),
                None => Ok(setup(mapped_reader(name, charsets)?, 0, read(4))),
            }
        }
        "UTF-16BE" => Ok(setup(Reader::Utf16(ByteOrder::Big), 0, 0)),
        "UTF-16LE" => Ok(setup(Reader::Utf16(ByteOrder::Little), 0, 0)),
        "ISO-10646-UCS-4" | "ISO-10646-UCS-2" => {
            let width = if name.ends_with('4') { 4 } else { 2 };
            let order = (bytes.len() >= 4)
                .then(|| order_from_mark(four, width))
                .flatten()
                .ok_or_else(|| unlocated(byte_order_unsupported(name)))?;
            let reader = Reader::Ucs {
                four: width == 4,
                order,
            };
            Ok(setup(reader, 0, read(4)))
        }
        _ => {
            let buffered = 0;
            Ok(setup(mapped_reader(name, charsets)?, 0, buffered))
        }
    }
}

/// `XMLEntityManager.createReader` past its own readers: the name checked,
/// mapped through `EncodingMap` (Java names allowed), and handed to
/// `InputStreamReader`.
fn mapped_reader(name: &str, charsets: &dyn JavaCharsets) -> Result<Reader, XmlError> {
    if !is_valid_iana(name) {
        return Err(unlocated(invalid_name(name)));
    }
    let java = encoding_map().get(name).copied().unwrap_or(name);
    java_reader(charsets, java).map_err(|error| reader_failure(error, java))
}

/// What a declared encoding does to the document's reader.
pub(super) enum Declared {
    /// The reader stays.
    Keep,
    /// The rest of the document is read with this reader.
    Switch(Reader),
    /// A fatal error at the declaration's end.
    Fatal(String),
}

/// `XMLEntityScanner.setEncoding(declared)` on an entity read in `current`.
pub(super) fn declared_reader(
    current: &str,
    declared: &str,
    charsets: &dyn JavaCharsets,
) -> Result<Declared, XmlError> {
    if current == declared {
        return Ok(Declared::Keep);
    }
    let upper = declared.to_uppercase();
    if current.starts_with("UTF-16") {
        let order = if current == "UTF-16BE" {
            ByteOrder::Big
        } else {
            ByteOrder::Little
        };
        match upper.as_str() {
            "UTF-16" => return Ok(Declared::Keep),
            "ISO-10646-UCS-4" => return Ok(Declared::Switch(Reader::Ucs { four: true, order })),
            "ISO-10646-UCS-2" => return Ok(Declared::Switch(Reader::Ucs { four: false, order })),
            _ => {}
        }
    }
    match upper.as_str() {
        "UTF-8" => return Ok(Declared::Switch(Reader::Utf8)),
        "US-ASCII" => return Ok(Declared::Switch(Reader::Ascii)),
        "ISO-10646-UCS-4" | "ISO-10646-UCS-2" => {
            return Ok(Declared::Fatal(byte_order_unsupported(declared)));
        }
        _ => {}
    }
    if !is_valid_iana(declared) {
        return Ok(Declared::Fatal(invalid_name(declared)));
    }
    let java = match encoding_map().get(upper.as_str()) {
        Some(&"ASCII") => return Ok(Declared::Switch(Reader::Ascii)),
        Some(&java) => java,
        None => declared,
    };
    java_reader(charsets, java)
        .map(Declared::Switch)
        .map_err(|error| reader_failure(error, java))
}
