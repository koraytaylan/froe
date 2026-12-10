//! Tika 1.28.5's `odf.OpenDocumentParser`: a packaged `OpenDocument` file
//! (`.odt`, `.ods`, `.odp`, `.odg`, their templates and the rest), read
//! entry by entry through `ZipInputStream` (the `zip` module).
//!
//! In the archive's order: a name containing `manifest.xml` is checked
//! for `encryption-data` (an `EncryptedDocumentException`; other XML
//! errors are swallowed); `mimetype` sets the `Content-Type`; `meta.xml`
//! fills the metadata (any error fails the parse); a name ending in
//! `content.xml` or `styles.xml` is written through
//! `OpenDocumentBodyHandler` (the `body` module), its XML errors collected and the
//! first thrown once every entry is read; `Thumbnails/` and `Pictures/`
//! entries are embedded documents (macros are not extracted: Oak's
//! configuration leaves `extractMacros` false).
//!
//! The head goes out with the first body content, with the metadata read
//! by then — so whether `meta.xml` precedes `content.xml` shows in the
//! text — and `endDocument` reaches `XHTMLContentHandler` only if a body
//! entry parsed to its end: an archive without one yields no text at all.
//!
//! Pictures and thumbnails are parsed as embedded documents (the
//! `picture` module): refused where their parser is one froe does not
//! forward, as is what the XML port refuses.

mod body;
mod matcher;
pub(crate) mod meta;
mod picture;
pub(crate) mod support;
#[cfg(test)]
mod tests;

pub(crate) use body::BodyHandler;

use super::sink::{Document, Halt, Step};
use super::xml::sax::{Attribute, ContentHandler};
use super::{ExtractionError, Metadata, Options};
use support::{Entry, XmlEnd};

/// The text the image's Tika writes for `content` parsed by
/// `OpenDocumentParser` as `media_type`, and the metadata it leaves.
///
/// # Errors
///
/// [`ExtractionError::Failed`] where the image's parse throws,
/// [`ExtractionError::Undecidable`] where the image's outcome depends on what froe cannot know.
pub fn parse_odf(
    content: &[u8],
    media_type: &str,
    metadata: &mut Metadata,
    options: Options<'_>,
) -> Result<super::JavaString, ExtractionError> {
    super::embedded::parse_leaf(
        content,
        media_type,
        metadata,
        options,
        "org.apache.tika.parser.odf.OpenDocumentParser",
        parse,
    )
}

/// `OpenDocumentParser.parse` over the binary's bytes into `document`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, options: Options<'_>) -> Step {
    let mut state = State::default();
    support::each_entry(content, document, |zip_entry, entry, document| {
        handle_entry(&zip_entry.name, entry, document, options, &mut state)
    })?;
    if let Some(error) = state.collected {
        return Err(error);
    }
    if state.ended {
        document.end_document()?;
    }
    Ok(())
}

/// What the parse carries from entry to entry.
#[derive(Default)]
struct State {
    /// `EndDocumentShieldingContentHandler.getEndDocumentWasCalled`.
    ended: bool,
    /// The first `SAXException` a body entry threw.
    collected: Option<Halt>,
}

/// `handleZipEntry`.
fn handle_entry(
    name: &str,
    entry: &mut Entry<'_, '_>,
    document: &mut Document<'_>,
    options: Options<'_>,
    state: &mut State,
) -> Step {
    if name.contains("manifest.xml") {
        check_for_encryption(entry, options)?;
    }
    if name == "mimetype" {
        let bytes = entry.read_all()?;
        let value = String::from_utf8_lossy(&bytes);
        document
            .metadata
            .set_name("Content-Type", support::java_trim(&value));
        Ok(())
    } else if name == "meta.xml" {
        parse_meta(entry, document.metadata, options)
    } else if name.ends_with("content.xml") || name.ends_with("styles.xml") {
        parse_body(entry, document, options, state)
    } else if name.contains("Thumbnails/") || name.contains("Pictures/") {
        picture::parse_picture(name, entry, document, options)
    } else {
        Ok(())
    }
}

/// `OpenDocumentManifestHandler`: throws at an `encryption-data` element.
struct Manifest;

impl ContentHandler for Manifest {
    fn start_element(
        &mut self,
        _uri: &str,
        local_name: &str,
        _qname: &str,
        _attributes: &[Attribute],
    ) -> Step {
        if local_name == "encryption-data" {
            return Err(Halt::failed(
                "org.apache.tika.exception.EncryptedDocumentException",
            ));
        }
        Ok(())
    }
    fn end_element(&mut self, _uri: &str, _local_name: &str, _qname: &str) -> Step {
        Ok(())
    }
    fn characters(&mut self, _units: &[u16]) -> Step {
        Ok(())
    }
}

/// `checkForEncryption`: its `SAXException`s are swallowed but for the
/// encryption one; an `IOException` escapes.
fn check_for_encryption(entry: &mut Entry<'_, '_>, options: Options<'_>) -> Step {
    match entry.parse_xml(&mut Manifest, options.charsets)? {
        XmlEnd::Done | XmlEnd::Parse(_) => Ok(()),
        XmlEnd::Handler(halt) => Err(halt),
        XmlEnd::Io(message) => Err(Halt::failed(message)),
    }
}

/// `OpenDocumentMetaParser.parse` (an `XMLParser`): any XML error is a
/// `TikaException`, which fails the parse; then a non-empty `cp:subject`
/// becomes the description if there is none.
fn parse_meta(entry: &mut Entry<'_, '_>, metadata: &mut Metadata, options: Options<'_>) -> Step {
    let end = entry.parse_xml(&mut meta::MetaHandler::new(metadata), options.charsets)?;
    match end {
        XmlEnd::Done => {}
        XmlEnd::Parse(message) => {
            return Err(Halt::failed(format!(
                "org.apache.tika.exception.TikaException: XML parse error: {message}"
            )));
        }
        XmlEnd::Handler(halt) => return Err(halt),
        XmlEnd::Io(message) => return Err(Halt::failed(message)),
    }
    if let Some(subject) = metadata
        .get("cp:subject")
        .filter(|subject| !subject.is_empty())
        && metadata.get("dc:description").is_none_or(str::is_empty)
    {
        let subject = subject.to_owned();
        metadata.set(&meta::DESCRIPTION, &subject);
    }
    Ok(())
}

/// `OpenDocumentContentParser.parseInternal` for `content.xml` or
/// `styles.xml`.
fn parse_body(
    entry: &mut Entry<'_, '_>,
    document: &mut Document<'_>,
    options: Options<'_>,
    state: &mut State,
) -> Step {
    let mut handler = BodyHandler::new(document, Some(entry.position()));
    let end = entry.parse_xml(&mut handler, options.charsets)?;
    let runtime = handler.runtime.is_some();
    state.ended |= handler.end_document;
    let collected = match end {
        XmlEnd::Done => return Ok(()),
        XmlEnd::Io(message) => return Err(Halt::failed(message)),
        // A `RuntimeException` (`NumberFormatException`) escapes at once.
        XmlEnd::Handler(halt) if runtime => return Err(halt),
        XmlEnd::Handler(halt) if halt == Halt::WriteLimit || halt.is_refusal() => {
            return Err(halt);
        }
        // `SecureContentHandler`'s exceptions are `SAXException`s too.
        XmlEnd::Handler(halt) => halt,
        XmlEnd::Parse(message) => Halt::failed(message),
    };
    state.collected.get_or_insert(collected);
    Ok(())
}
