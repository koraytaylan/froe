//! What the leaf parsers built on `XMLReaderUtils` share: how a parse's
//! outcome maps onto the handler chain, `ElementMetadataHandler`, and
//! commons-codec's lenient Base64. The raw handler some of them write to
//! is `Document::characters_raw`.

use super::sax::SaxError;
use crate::tika::metadata::{Metadata, Property};
use crate::tika::sink::{Document, Halt, Step};

/// How a `parseSAX` that ended as `result` ends the parser: a handler's
/// own stop as it was, anything Xerces threw (`TikaException("XML parse
/// error")`, an `IOException` or a `RuntimeException`) as a failure.
pub(crate) fn outcome(result: Result<(), SaxError>) -> Step {
    match result {
        Ok(()) => Ok(()),
        Err(SaxError::Handler(halt)) => Err(halt),
        Err(SaxError::Parse(message) | SaxError::Other(message)) => Err(Halt::failed(message)),
        Err(SaxError::Undecidable(cause, reason)) => Err(Halt::undecidable(cause, reason)),
    }
}

/// Java's `try { body } finally { tail }`: an exception the `finally`
/// block throws replaces the body's. froe's own refusal stays.
pub(crate) fn finally(body: Step, tail: Step) -> Step {
    match (body, tail) {
        (Err(halt), _) if halt.is_refusal() => Err(halt),
        (_, Err(halt)) => Err(halt),
        (body, Ok(())) => body,
    }
}

/// `XMLParser.parse` and `DIFParser.parse`: the XHTML `p` around a
/// `parseSAX` whose handler writes to the raw handler, closed in a
/// `finally` block.
pub(crate) fn in_paragraph(
    document: &mut Document<'_>,
    parse: impl FnOnce(&mut Document<'_>) -> Result<(), SaxError>,
) -> Step {
    document.start("p")?;
    let body = outcome(parse(document));
    let tail = document.end("p").and_then(|()| document.end_document());
    finally(body, tail)
}

/// `String.trim()`: units up to U+0020 off both ends.
pub(crate) fn trim(units: &[u16]) -> &[u16] {
    let start = units
        .iter()
        .position(|&unit| unit > 0x20)
        .unwrap_or(units.len());
    let end = units
        .iter()
        .rposition(|&unit| unit > 0x20)
        .map_or(start, |index| index + 1);
    &units[start..end]
}

/// A Java string as metadata holds it; refused when it is not valid
/// UTF-16. Unreachable from a document Xerces accepts (it rejects an
/// unpaired surrogate in text and attribute values before the element
/// ends), and kept because the handlers compare values: a lossy copy
/// ([`crate::tika::metadata::head_value`]) would merge distinct ones.
pub(crate) fn java_string(units: &[u16]) -> Result<String, Halt> {
    String::from_utf16(units)
        .map_err(|_| Halt::unsupported("a metadata value with a lone surrogate"))
}

/// The RDF namespace `ElementMetadataHandler` looks for bags in.
const URI_RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";

/// `ElementMetadataHandler(uri, localName, metadata, property)`: the
/// text of an element (or of the `rdf:li` items of an `rdf:Bag` in it)
/// as `property`.
pub(crate) struct ElementMetadata {
    uri: &'static str,
    local_name: &'static str,
    property: &'static Property,
    bagged: Vec<u16>,
    bagless: Vec<u16>,
    is_bagless: bool,
    match_level: i32,
    parent_match_level: i32,
}

impl ElementMetadata {
    /// A handler for `uri`'s `local_name` elements.
    pub(crate) fn new(
        uri: &'static str,
        local_name: &'static str,
        property: &'static Property,
    ) -> Self {
        Self {
            uri,
            local_name,
            property,
            bagged: Vec::new(),
            bagless: Vec::new(),
            is_bagless: true,
            match_level: 0,
            parent_match_level: 0,
        }
    }

    fn is_matching_parent(&self, uri: &str, local_name: &str) -> bool {
        uri == self.uri && local_name == self.local_name
    }

    fn is_matching(&self, uri: &str, local_name: &str) -> bool {
        self.is_matching_parent(uri, local_name)
            || (self.parent_match_level > 0
                && uri == URI_RDF
                && (local_name == "Bag" || local_name == "li"))
    }

    /// `startElement`.
    pub(crate) fn start_element(&mut self, uri: &str, local_name: &str) {
        if self.is_matching(uri, local_name) {
            self.match_level += 1;
        }
        if self.is_matching_parent(uri, local_name) {
            self.parent_match_level += 1;
        }
    }

    /// `endElement`.
    pub(crate) fn end_element(
        &mut self,
        uri: &str,
        local_name: &str,
        metadata: &mut Metadata,
    ) -> Step {
        if self.is_matching_parent(uri, local_name) {
            self.parent_match_level -= 1;
        }
        if self.is_matching(uri, local_name) {
            self.match_level -= 1;
            if self.match_level == 2 {
                let value = java_string(trim(&self.bagged))?;
                self.add_metadata(metadata, &value)?;
                self.bagged.clear();
                self.is_bagless = false;
            }
            if self.match_level == 0 && self.is_bagless {
                let value = java_string(&self.bagless)?;
                if !value.is_empty() && !value.contains("Bag") {
                    let value = java_string(trim(&self.bagless))?;
                    self.add_metadata(metadata, &value)?;
                    self.bagless.clear();
                }
                self.is_bagless = true;
            }
        }
        Ok(())
    }

    /// `characters` (and `ignorableWhitespace`).
    pub(crate) fn characters(&mut self, units: &[u16]) {
        if self.parent_match_level > 0 && self.match_level > 2 {
            self.bagged.extend_from_slice(units);
        }
        if self.parent_match_level > 0 && self.match_level > 0 {
            self.bagless.extend_from_slice(units);
        }
    }

    /// `ElementMetadataHandler.addMetadata`, falling back to
    /// `AbstractMetadataHandler.addMetadata`.
    fn add_metadata(&self, metadata: &mut Metadata, value: &str) -> Step {
        let property = self.property;
        let name = property.name;
        if property.multi_valued {
            if !value.is_empty() && !metadata.values(name).iter().any(|found| found == value) {
                add(metadata, property, value)?;
            }
            return Ok(());
        }
        if value.is_empty() {
            return Ok(());
        }
        if metadata.values(name).len() > 1 {
            if !metadata.values(name).iter().any(|found| found == value) {
                add(metadata, property, value)?;
            }
        } else if metadata.get(name).is_none_or(|previous| previous != value) {
            metadata.set(property, value);
        }
        Ok(())
    }
}

/// `Metadata.add(Property, String)`: a `PropertyTypeException` fails the
/// parse.
fn add(metadata: &mut Metadata, property: &Property, value: &str) -> Step {
    metadata
        .add(property, value)
        .map_err(|error| Halt::failed(format!("PropertyTypeException: {} : TEXT", error.name)))
}

/// commons-codec 1.21's `Base64.decodeBase64(String)`: the string's UTF-8
/// bytes (a lone surrogate as `?`), lenient — bytes outside the (standard
/// and URL-safe) alphabet are skipped, `=` ends the data, and a final
/// partial quantum yields what its bits hold.
pub(crate) fn decode_base64(units: &[u16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(units.len() / 4 * 3);
    let mut work: u32 = 0;
    let mut modulus = 0;
    for &unit in units {
        let Ok(byte) = u8::try_from(unit) else {
            continue;
        };
        let value = match byte {
            b'=' => break,
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => continue,
        };
        work = (work << 6) | u32::from(value);
        modulus = (modulus + 1) % 4;
        if modulus == 0 {
            out.extend_from_slice(&[(work >> 16) as u8, (work >> 8) as u8, work as u8]);
        }
    }
    match modulus {
        2 => out.push((work >> 4) as u8),
        3 => out.extend_from_slice(&[(work >> 10) as u8, (work >> 2) as u8]),
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_is_lenient_like_commons_codec() {
        let units = |text: &str| text.encode_utf16().collect::<Vec<_>>();
        assert_eq!(decode_base64(&units("aGVsbG8=")), b"hello");
        assert_eq!(decode_base64(&units("aGVs\nbG8")), b"hello");
        assert_eq!(decode_base64(&units("aGVsbG8=ignored")), b"hello");
        assert_eq!(decode_base64(&units("a")), b"");
        assert_eq!(decode_base64(&units("-_-_")), [0xFB, 0xFF, 0xBF]);
    }

    #[test]
    fn trim_strips_java_whitespace() {
        let units: Vec<u16> = " \t a b \u{1}".encode_utf16().collect();
        assert_eq!(trim(&units), &units[3..6]);
        assert!(trim(&[0x20, 0x09]).is_empty());
    }
}
