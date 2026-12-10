//! The namespace-aware, non-validating SAX parse `PatternParser` runs on
//! the image's JDK 21 (its internal Xerces), for what a hyphenation grammar
//! can hold.
//!
//! Well-formed documents parse to the same events Xerces delivers —
//! ignorable whitespace included, which a DTD-declared element content
//! withholds from `characters` — and malformed ones fail with Xerces'
//! fatal error: its message, the line and column it reports, and the
//! system identifier it expands against the Sling process's `user.dir`.
//! XML 1.0 and 1.1 are read, in every encoding the image's Xerces reads
//! itself and every one it hands to the JDK (`crate::java_charset`), whose
//! `InputStreamReader` reads are followed (`jdk_reader`), `x-JISAutoDetect`
//! included. External DTDs, parameter entities and parsed entities are
//! read from the image's file system as the Sling process reads it
//! (`custom::image`) and from its JDK's module image (`jrt`), behind the
//! URLs `java.net.URL` opens (`url`, `jar`). What varies is refused as
//! decided: a UCS-2 odd byte paired with a recycled buffer's byte, files
//! of the deployment's file system (a jar file's temporary copy included),
//! the network, protocols the framework's bundles serve, directory
//! listings the file system orders, and the bundle's `hyphenation.dtd`
//! where its bundle URL (holding Felix's random framework UUID) would
//! show — and the entries of the jar archives the deployment ships (its
//! JDK's `jmods` and `lib`, its Felix bundles), its classes and files.

mod chars;
mod content;
mod declarations;
mod decode;
mod document;
mod dtd;
mod entities;
mod external;
#[cfg(test)]
mod image_cases;
mod input;
mod jdk_reader;
mod jrt;
#[cfg(test)]
mod limit_cases;
mod limits;
mod loads;
mod namespaces;
#[cfg(test)]
mod reader_cases;
mod reads;
mod setup;
mod subset;
#[cfg(test)]
mod sweep;
mod system_id;
#[cfg(test)]
mod vector_cases;
mod version;
mod xerces_uri;

use super::super::super::super::charsets::JavaCharsets;
use super::super::super::super::error::JavaException;
use decode::Decoded;
use input::Scanner;
use std::fmt::Write as _;

/// A refusal: what the port does not reproduce.
#[derive(Debug)]
pub(crate) struct Unsupported(pub(crate) String);

/// `org.xml.sax.SAXParseException` as the error handler receives it.
#[derive(Debug)]
pub(crate) struct Fatal {
    /// The current entity's expanded system identifier.
    pub(crate) system_id: Option<String>,
    /// `getLineNumber()`.
    pub(crate) line: i32,
    /// `getColumnNumber()`.
    pub(crate) column: i32,
    /// The localized message.
    pub(crate) message: String,
    /// The exception the error wraps, a malformed byte sequence's.
    pub(crate) cause: Option<Box<JavaException>>,
}

/// Why a parse stopped.
#[derive(Debug)]
pub(crate) enum XmlError {
    /// A fatal error, thrown by `DefaultHandler.fatalError`.
    Fatal(Fatal),
    /// An exception the content handler threw.
    Handler(JavaException),
    /// Something the port does not reproduce.
    Unsupported(Unsupported),
    /// An outcome the named cause decides (`crate::tika::Undecidable`).
    Undecidable(crate::tika::Undecidable, String),
    /// A cut-dependent JDK reader's reads chose another decoding than the
    /// run read it with: the parse runs again with what they gave.
    Rerun,
}

impl DocumentSource<'_> {
    /// The byte offset of the document's unit `at` under the first reader.
    fn byte_of(&self, at: usize) -> usize {
        self.starts.get(at).copied().unwrap_or(self.bytes.len())
    }
}

impl From<Unsupported> for XmlError {
    fn from(unsupported: Unsupported) -> Self {
        Self::Unsupported(unsupported)
    }
}

impl From<JavaException> for XmlError {
    fn from(exception: JavaException) -> Self {
        Self::Handler(exception)
    }
}

/// An attribute as SAX reports it: qualified name and normalized value.
pub(crate) struct Attribute {
    /// The qualified name.
    pub(crate) name: Vec<u16>,
    /// The normalized value.
    pub(crate) value: Vec<u16>,
}

/// The `ContentHandler` calls `PatternParser` implements.
pub(crate) trait Handler {
    /// `startElement`, by local name.
    fn start_element(
        &mut self,
        local_name: &[u16],
        attributes: &[Attribute],
    ) -> Result<(), JavaException>;
    /// `endElement`, by local name.
    fn end_element(&mut self, local_name: &[u16]) -> Result<(), JavaException>;
    /// `characters`.
    fn characters(&mut self, text: &[u16]) -> Result<(), JavaException>;
}

/// The document's bytes past any byte order mark, how its reader reads
/// them, and the charsets a declared encoding resolves through.
pub(crate) struct DocumentSource<'charsets> {
    /// The bytes after the byte order mark.
    bytes: Vec<u8>,
    /// The offset each unit of the first reader starts at.
    starts: Vec<usize>,
    /// The entity's encoding name.
    name: String,
    /// Whether the input source named the encoding.
    external: bool,
    /// The JVM's charsets.
    charsets: &'charsets dyn JavaCharsets,
    /// The units the version detector sees, reading in the first reads.
    view: usize,
    /// Whether the reader fails after them.
    undecodable: bool,
}

/// `XMLReader.parse` of an `InputSource` with a byte stream, an optional
/// encoding and the system identifier `system_id`, expanded against the
/// working directory `user_directory` (a `file:` URI ending in `/`); the
/// readers of encodings Xerces leaves to the JDK come from `charsets`.
pub(crate) fn parse(
    bytes: &[u8],
    encoding: Option<&str>,
    system_id: &str,
    user_directory: &str,
    charsets: &dyn JavaCharsets,
    handler: &mut dyn Handler,
) -> Result<(), XmlError> {
    decode::start_run();
    let units: Vec<u16> = system_id.encode_utf16().collect();
    let expanded = system_id::expand_system_id(&units, user_directory)?;
    let setup = setup::setup(bytes, encoding, charsets)?;
    let rest = &bytes[setup.skip.min(bytes.len())..];
    let declaration = declaration_end(rest, &setup.reader);
    let decoded = decode::decode(rest, &setup.reader);
    let model = reads::Model::new(
        rest,
        &decoded,
        &setup.reader,
        setup.plan,
        declaration,
        false,
    );
    let source = DocumentSource {
        bytes: rest.to_vec(),
        starts: decoded.starts.clone(),
        name: setup.name,
        external: setup.external,
        charsets,
        view: decode::detector_view(&decoded, setup.plan, declaration),
        undecodable: decoded.error.is_some(),
    };
    let mut scanner = Scanner::new(decoded, model, expanded, source, handler);
    scanner.xml11 = version::detect(&mut scanner)?;
    scanner.scan_document()
}

/// Where the declaration the reader reads in small pieces ends: after its
/// first `?>`, or never when the bytes run out first.
pub(super) fn declaration_end(bytes: &[u8], reader: &decode::Reader) -> Option<usize> {
    let Decoded { units, starts, .. } = decode::decode(bytes, reader);
    let opening: Vec<u16> = "<?xml".encode_utf16().collect();
    let opens = units.starts_with(&opening)
        && units
            .get(opening.len())
            .is_some_and(|&unit| matches!(unit, 0x20 | 0x09 | 0x0A | 0x0D));
    if !opens {
        return None;
    }
    let close = units.windows(2).position(|pair| pair == [0x3F, 0x3E]);
    Some(close.map_or(usize::MAX, |at| {
        starts.get(at + 2).copied().unwrap_or(bytes.len())
    }))
}

/// Starts a grammar's parses afresh: what an earlier grammar's reads gave
/// for a cut-dependent charset is forgotten.
pub(crate) fn forget_reads() {
    decode::forget();
}

/// The `file:` URI of a working directory as `XMLEntityManager.getUserDir`
/// escapes it.
pub(crate) fn user_directory_uri(path: &str) -> String {
    let mut out = String::from("file://");
    if !path.starts_with('/') {
        out.push('/');
    }
    for byte in path.bytes() {
        let escaped = !(0x20..0x7F).contains(&byte) || b" <>#%\"{}|\\^~[]`".contains(&byte);
        if escaped {
            let _ = write!(out, "%{byte:02X}");
        } else {
            out.push(char::from(byte));
        }
    }
    if !out.ends_with('/') {
        out.push('/');
    }
    out
}
