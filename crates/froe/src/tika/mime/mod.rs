//! The image's default detector: what
//! `EmbeddedDocumentUtil.getDetector()` answers in the running image —
//! `TikaConfig.getDefaultConfig().getDetector()` — and the
//! `CompositeParser` lookup that picks a parser for the type it gives.
//!
//! Under `OSGi` that detector is a `DefaultDetector` of the tika-parsers
//! bundle's registered `DefaultDetector` (`OverrideDetector` and
//! `MimeTypes`: the bundle's service-loaded `POIFSContainerDetector`,
//! `ZipContainerDetector` and `BPListDetector` do not load there) and the
//! default `MimeTypes` again, as a probe of the running image lists it.
//! With no `Content-Type-Override`, `OverrideDetector` answers
//! `application/octet-stream`, which every type specializes, and the
//! second `MimeTypes` agrees with the first: the detector is
//! `MimeTypes.detect` (tika-core 1.28.5) over `tika-mimetypes.xml`.
//!
//! `MimeTypes.detect` reads a 64 KiB prefix and evaluates the magics in
//! priority order (`magic`), replaces `application/xml` by the type
//! whose `root-XML` names the document's root element (the XML port
//! parses up to it) or, without one, by `text/html` or `text/plain`,
//! falls back to `TextDetector` without any magic match, then lets the
//! name (`patterns`) and the `Content-Type` hint refine the result.

mod magic;
mod media;
mod patterns;
mod reader;
mod uri;

use std::sync::OnceLock;

use crate::regex::{Limit, RegexError};
use crate::tika::sink::Halt;
use crate::tika::xml::sax::{self, Attribute, ContentHandler, SaxError};
use crate::tika::{ExtractionError, JavaCharsets, Undecidable};
use media::MediaType;
use reader::MimeTypes;

/// `MimeTypes.getMinLength()`: the prefix detection reads.
const MIN_LENGTH: usize = 64 * 1024;

/// The registry, read once.
fn types() -> &'static MimeTypes {
    static TYPES: OnceLock<MimeTypes> = OnceLock::new();
    TYPES.get_or_init(MimeTypes::load)
}

/// The type the image's default detector gives `content` with
/// `resourceName` set to `resource_name` (and no `Content-Type`), as
/// `MediaType.toString` writes it.
///
/// # Errors
///
/// What stops the detection: a decided refusal of the XML root's parse,
/// or of a regular expression (`StackDepth` past its depth bound,
/// `Heap` past its length bound).
pub fn detect(
    content: &[u8],
    resource_name: Option<&str>,
    charsets: &dyn JavaCharsets,
) -> Result<String, ExtractionError> {
    let types = types();
    let prefix = &content[..content.len().min(MIN_LENGTH)];
    let mut possible = by_magic(types, prefix, charsets)?;
    if let Some(resource) = resource_name {
        let (name, is_http) = uri::resource_file_name(resource);
        if let Some(name) = name {
            let hint = by_name(types, &name)?;
            if !(is_http
                && types
                    .index(&hint)
                    .is_some_and(|kind| types.interpreted[kind]))
            {
                possible = apply_hint(types, possible, hint);
            }
        }
    }
    Ok(possible
        .into_iter()
        .next()
        .unwrap_or_else(|| "application/octet-stream".to_owned()))
}

/// `TypeDetector.detect` as `AutoDetectParser` writes it back to
/// `Content-Type`: `MediaType.parse(hint).toString()`, or
/// `application/octet-stream` for no hint or one that does not parse.
pub(crate) fn type_detector(hint: Option<&str>) -> String {
    hint.and_then(MediaType::parse).map_or_else(
        || "application/octet-stream".to_owned(),
        |parsed| parsed.to_string(),
    )
}

/// `CompositeParser.getParser`'s lookup: the normalized type, then each
/// supertype in turn, until `parser_for` knows one. `None` for the
/// fallback parser.
pub(crate) fn composite_lookup<T>(
    media_type: &str,
    parser_for: impl Fn(&str) -> Option<T>,
) -> Option<T> {
    let types = types();
    let mut current = MediaType::parse(media_type).map(|parsed| types.normalize(&parsed));
    // A chain ends at octet-stream; the bound only guards a cycle.
    for _ in 0..64 {
        let media_type = current?;
        if let Some(parser) = parser_for(&media_type.to_string()) {
            return Some(parser);
        }
        current = types.supertype(&media_type);
    }
    None
}

/// `MimeTypes.getMimeType(byte[])`, as type names.
fn by_magic(
    types: &MimeTypes,
    data: &[u8],
    charsets: &dyn JavaCharsets,
) -> Result<Vec<String>, ExtractionError> {
    if data.is_empty() {
        return Ok(vec!["application/octet-stream".to_owned()]);
    }
    let mut result = Vec::new();
    let mut current_priority = -1;
    for magic in &types.magics {
        if current_priority > 0 && current_priority > magic.priority {
            break;
        }
        if magic.clause.eval(data)? {
            result.push(types.names[magic.kind].clone());
            current_priority = magic.priority;
        }
    }
    if result.is_empty() {
        return Ok(vec![text_detector(data).to_owned()]);
    }
    let mut root: Option<Option<(String, String)>> = None;
    for slot in &mut result {
        if slot != "application/xml" && slot != "text/html" {
            continue;
        }
        if root.is_none() {
            root = Some(root_element(data, charsets)?);
        }
        match root.as_ref().and_then(Option::as_ref) {
            Some((uri, local)) => {
                if let Some(&kind) = types.xmls.iter().find(|&&kind| {
                    types.root_xml[kind]
                        .iter()
                        .any(|root| root_matches(root, uri, local))
                }) {
                    slot.clone_from(&types.names[kind]);
                }
            }
            None if slot == "application/xml" => {
                let mut is_html = false;
                for magic in &types.magics {
                    if types.names[magic.kind] == "text/html" && magic.clause.eval(data)? {
                        is_html = true;
                        break;
                    }
                }
                if is_html { "text/html" } else { "text/plain" }.clone_into(slot);
            }
            None => {}
        }
    }
    Ok(result)
}

/// A regular expression's verdict as the detector meets it. Its patterns
/// are the registry's own and its inputs are bounded (8 KiB regions, entry
/// names), so froe runs every match to completion
/// ([`crate::regex::Pattern::matches_to_completion`]); what remains is the
/// recursion bound, which is the JVM's stack (`StackOverflowError`), and
/// an input longer than a Java `String` can be, which only a heap past
/// the JVM's could hold. The JDK's own exceptions (none of the registry's
/// patterns can throw one) propagate as the `RuntimeException` they are.
fn regex_verdict(result: Result<bool, RegexError>) -> Result<bool, ExtractionError> {
    match result {
        Ok(verdict) => Ok(verdict),
        Err(RegexError::TooComplex(Limit::Depth)) => Err(ExtractionError::undecidable(
            Undecidable::StackDepth,
            "a type detection regex recursing past froe's bound",
        )),
        Err(RegexError::TooComplex(Limit::Length)) => Err(ExtractionError::undecidable(
            Undecidable::Heap,
            "a type detection regex over a name longer than a Java string",
        )),
        Err(error) => Err(ExtractionError::failed(error.to_string())),
    }
}

/// `RootXML.matches`: an empty part matches only an empty one.
fn root_matches(root: &(Option<String>, Option<String>), uri: &str, local: &str) -> bool {
    let part =
        |own: &Option<String>, given: &str| match own.as_deref().filter(|own| !own.is_empty()) {
            Some(own) => own == given,
            None => given.is_empty(),
        };
    part(&root.0, uri) && part(&root.1, local)
}

/// `MimeTypes.getMimeType(String)`: the name, then its lower-case form,
/// else `application/octet-stream`.
fn by_name(types: &MimeTypes, name: &str) -> Result<String, ExtractionError> {
    let kind = match types.patterns.matches(name)? {
        Some(kind) => Some(kind),
        None => types.patterns.matches(&name.to_lowercase())?,
    };
    Ok(kind.map_or_else(
        || "application/octet-stream".to_owned(),
        |kind| types.names[kind].clone(),
    ))
}

/// `MimeTypes.applyHint`.
fn apply_hint(types: &MimeTypes, possible: Vec<String>, hint: String) -> Vec<String> {
    if possible.is_empty()
        || possible
            .iter()
            .any(|kind| *kind == hint || types.is_specialization(&hint, kind))
    {
        return vec![hint];
    }
    possible
}

/// `TextDetector(64 KiB).detect`: `TextStatistics` over the prefix.
fn text_detector(data: &[u8]) -> &'static str {
    let mut counts = [0_usize; 256];
    for &byte in data {
        counts[usize::from(byte)] += 1;
    }
    let count = |from: usize, to: usize| counts[from..to].iter().sum::<usize>();
    let total = data.len();
    let control = count(0, 0x20);
    let safe = counts[0x09] + counts[0x0A] + counts[0x0D] + counts[0x0C] + counts[0x1B];
    let mostly_ascii = total > 0
        && (control - safe) * 100 < total * 2
        && (count(0x20, 0x80) + safe) * 100 > total * 90;
    let leading = [count(0xC0, 0xE0), count(0xE0, 0xF0), count(0xF0, 0xF8)];
    let utf8 = count(0x20, 0x80) + leading.iter().sum::<usize>();
    let expected = leading[0] + 2 * leading[1] + 3 * leading[2];
    let continuation = count(0x80, 0xC0);
    // `count(0xf80, 0x100) == 0` counts an empty range: always true.
    let looks_utf8 = utf8 > 0
        && continuation <= expected
        && continuation + 3 >= expected
        && (control - safe) * 100 < utf8 * 2;
    if mostly_ascii || looks_utf8 {
        "text/plain"
    } else {
        "application/octet-stream"
    }
}

/// `XmlRootExtractor.extractRootElement(byte[])`: the root element's
/// namespace URI and local name, retried on half the data while Xerces
/// throws a `CharConversionException`.
fn root_element(
    data: &[u8],
    charsets: &dyn JavaCharsets,
) -> Result<Option<(String, String)>, ExtractionError> {
    let mut data = data;
    loop {
        let mut handler = RootHandler { root: None };
        let result = sax::parse(data, &mut handler, charsets);
        if let Err(SaxError::Undecidable(cause, reason)) = result {
            return Err(ExtractionError::undecidable(cause, reason));
        }
        match result {
            Err(SaxError::Parse(message)) if is_char_conversion(&message) => {
                let mut length = data.len() / 2;
                if length % 2 == 1 {
                    length -= 1;
                }
                if length == 0 {
                    return Ok(None);
                }
                data = &data[..length];
            }
            _ => return Ok(handler.root),
        }
    }
}

/// Whether the XML port's fatal error is a `MalformedByteSequenceException`
/// (a `CharConversionException`), by its message key.
fn is_char_conversion(message: &str) -> bool {
    [
        "ExpectedByte ",
        "InvalidByte ",
        "InvalidHighSurrogate",
        "InvalidASCII",
    ]
    .iter()
    .any(|key| message.starts_with(key))
}

/// `XmlRootExtractor.ExtractorHandler`: aborts at the first element.
struct RootHandler {
    root: Option<(String, String)>,
}

impl ContentHandler for RootHandler {
    fn start_element(
        &mut self,
        uri: &str,
        local_name: &str,
        _: &str,
        _: &[Attribute],
    ) -> Result<(), Halt> {
        self.root = Some((uri.to_owned(), local_name.to_owned()));
        Err(Halt::failed("Aborting: root element received"))
    }

    fn end_element(&mut self, _: &str, _: &str, _: &str) -> Result<(), Halt> {
        Ok(())
    }

    fn characters(&mut self, _: &[u16]) -> Result<(), Halt> {
        Ok(())
    }
}

#[cfg(test)]
mod tests;
