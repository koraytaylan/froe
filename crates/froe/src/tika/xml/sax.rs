//! The SAX surface of the image's XML parsing: Tika 1.28.5's
//! `XMLReaderUtils.parseSAX` over JDK 21's internal Xerces, as the events
//! a `ContentHandler` receives.
//!
//! Parsers that hand a stream to `parseSAX` (directly or through
//! `XMLParser`) implement [`ContentHandler`] and call [`parse`].

use super::input::Rewindable;
pub(crate) use super::input::{ByteStream, SliceStream};
use super::state::Parser;
use crate::tika::JavaCharsets;
use crate::tika::sink::{Halt, Step};

/// One attribute of a `startElement`, as Xerces reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Attribute {
    /// The namespace URI, empty for none.
    pub(crate) uri: String,
    /// The local name.
    pub(crate) local_name: String,
    /// The qualified name.
    pub(crate) qname: String,
    /// The normalized value as UTF-16 units.
    pub(crate) value: Vec<u16>,
}

/// Why [`parse`] stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SaxError {
    /// The handler stopped the parse.
    Handler(Halt),
    /// Xerces threw (`SAXParseException` and the like): its message.
    Parse(String),
    /// Something other than a `SAXException` escaped `parseSAX` — an
    /// `IOException` (an encoding the JDK lacks, say) or a
    /// `RuntimeException`: its class and message.
    Other(String),
    /// The parse of this input depends on what the cause names.
    Undecidable(crate::tika::Undecidable, String),
}

/// `org.xml.sax.ContentHandler`, as far as Tika's handlers use it.
pub(crate) trait ContentHandler {
    /// `startElement`.
    fn start_element(
        &mut self,
        uri: &str,
        local_name: &str,
        qname: &str,
        attributes: &[Attribute],
    ) -> Step;
    /// `endElement`.
    fn end_element(&mut self, uri: &str, local_name: &str, qname: &str) -> Step;
    /// `characters`: one call's UTF-16 units.
    fn characters(&mut self, units: &[u16]) -> Step;
    /// `ignorableWhitespace`.
    fn ignorable_whitespace(&mut self, _units: &[u16]) -> Step {
        Ok(())
    }
    /// `startPrefixMapping`.
    fn start_prefix_mapping(&mut self, _prefix: &str, _uri: &str) -> Step {
        Ok(())
    }
    /// `endPrefixMapping`.
    fn end_prefix_mapping(&mut self, _prefix: &str) -> Step {
        Ok(())
    }
    /// `processingInstruction`.
    fn processing_instruction(&mut self, _target: &str, _data: &str) -> Step {
        Ok(())
    }
    /// `endDocument`.
    fn end_document(&mut self) -> Step {
        Ok(())
    }
    /// `XMLDocumentHandler.comment` in the document (not the DTD).
    fn comment(&mut self, _units: &[u16]) -> Step {
        Ok(())
    }
    /// `startCDATA`.
    fn start_cdata(&mut self) -> Step {
        Ok(())
    }
    /// `endCDATA`.
    fn end_cdata(&mut self) -> Step {
        Ok(())
    }
    /// `startGeneralEntity` of a reference in content that
    /// [`parse_dom`] keeps as a node, its replacement text unread.
    fn entity_reference(&mut self, _name: &str) -> Step {
        Ok(())
    }
    /// Total input bytes Xerces has read so far (`SecureContentHandler`'s
    /// ratio).
    fn bytes_read(&mut self, _total: u64) {}
}

/// `XMLReaderUtils.parseSAX(stream, handler, context)` over `bytes`, as
/// a `ByteArrayInputStream` hands them out: the events in the image's
/// order and chunking, then how the parse ended.
///
/// # Errors
///
/// [`SaxError::Handler`] when the handler stopped the parse,
/// [`SaxError::Parse`] where Xerces throws a `SAXParseException`,
/// [`SaxError::Other`] for anything else that escapes, and
/// [`SaxError::Undecidable`] where the parse reads state the thread's
/// pooled Xerces objects kept from an earlier parse.
pub(crate) fn parse(
    bytes: &[u8],
    handler: &mut dyn ContentHandler,
    charsets: &dyn JavaCharsets,
) -> Result<(), SaxError> {
    parse_stream(&mut SliceStream::new(bytes), handler, charsets)
}

/// [`parse`] over `bytes` as the stream `input` describes hands them out.
///
/// # Errors
///
/// As [`parse`]; a read the stream throws is [`SaxError::Other`].
pub(crate) fn parse_input(
    bytes: &[u8],
    input: &crate::tika::sink::Input,
    handler: &mut dyn ContentHandler,
    charsets: &dyn JavaCharsets,
) -> Result<(), SaxError> {
    parse_stream(
        &mut SliceStream::with_input(bytes, input.clone()),
        handler,
        charsets,
    )
}

/// [`parse`] over a stream whose reads may come back short.
///
/// `_charsets` is not consulted: the readers Xerces leaves to the JDK
/// decode through `crate::java_charset`'s incremental decoders
/// (`super::decoder`), which serve every charset of the image.
///
/// # Errors
///
/// As [`parse`].
pub(crate) fn parse_stream(
    stream: &mut dyn ByteStream,
    handler: &mut dyn ContentHandler,
    _charsets: &dyn JavaCharsets,
) -> Result<(), SaxError> {
    run(&mut Parser::new(Rewindable::new(stream), handler))
}

/// The parse `DocumentBuilder.parse` makes for Tika's
/// `DocumentBuilderFactory` (`setExpandEntityReferences(false)`, so
/// `create-entity-ref-nodes`): JDK 21's scanner then reports a declared
/// (or excusably undeclared) general entity reference in content through
/// [`ContentHandler::entity_reference`] alone and never reads its
/// replacement text. Comments and CDATA sections reach the lexical hooks.
///
/// # Errors
///
/// As [`parse`].
pub(crate) fn parse_dom(
    bytes: &[u8],
    handler: &mut dyn ContentHandler,
    _charsets: &dyn JavaCharsets,
) -> Result<(), SaxError> {
    let mut stream = SliceStream::new(bytes);
    let mut parser = Parser::new(Rewindable::new(&mut stream), handler);
    parser.entity_reference_nodes = true;
    run(&mut parser)
}

/// The `XMLStreamReader` Tika's `ParseContext.getXMLInputFactory()` makes
/// (the JDK's own `StAX` reader) run over `bytes` to the end, its events
/// delivered as SAX calls: elements, `characters` (`CDATA` sections between
/// `start_cdata` and `end_cdata`), and whitespace in DTD-declared element
/// content as `ignorable_whitespace`.
///
/// The reader differs from [`parse`]'s parser where spec-jdk-xml.md §3
/// says: the default entity expansion limit, external DTDs and entities
/// refused, and buffers of its own rather than the thread's recycled ones.
/// Written clean-room from that spec and probes.
///
/// # Errors
///
/// [`SaxError::Parse`] where `next()` throws an `XMLStreamException`
/// (everything delivered before stays delivered), [`SaxError::Handler`]
/// and [`SaxError::Other`] as for [`parse`].
pub(crate) fn parse_stax(bytes: &[u8], handler: &mut dyn ContentHandler) -> Result<(), SaxError> {
    let mut stream = SliceStream::new(bytes);
    let mut parser = Parser::new(Rewindable::new(&mut stream), handler);
    parser.stax = true;
    run(&mut parser)
}

/// Scans the document with `parser`.
pub(super) fn run(parser: &mut Parser<'_, '_>) -> Result<(), SaxError> {
    let result = parser
        .setup_document_entity()
        .and_then(|()| parser.determine_doc_version())
        .and_then(|()| parser.scan_document());
    parser.report_bytes();
    result.map_err(super::Error::into_sax)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoCharsets;

    impl JavaCharsets for NoCharsets {
        fn decode(&self, _: &str, _: &[u8]) -> Option<Vec<u16>> {
            None
        }
    }

    #[derive(Default)]
    struct Events(Vec<String>);

    impl ContentHandler for Events {
        fn start_element(
            &mut self,
            uri: &str,
            local: &str,
            _: &str,
            attributes: &[Attribute],
        ) -> Step {
            let attributes: Vec<String> = attributes
                .iter()
                .map(|attribute| {
                    format!(
                        "{}={}",
                        attribute.qname,
                        String::from_utf16_lossy(&attribute.value)
                    )
                })
                .collect();
            self.0
                .push(format!("<{uri}|{local} {}>", attributes.join(",")));
            Ok(())
        }

        fn end_element(&mut self, _: &str, local: &str, _: &str) -> Step {
            self.0.push(format!("</{local}>"));
            Ok(())
        }

        fn characters(&mut self, units: &[u16]) -> Step {
            self.0.push(String::from_utf16_lossy(units));
            Ok(())
        }

        fn ignorable_whitespace(&mut self, units: &[u16]) -> Step {
            self.0.push(format!("ws{}", units.len()));
            Ok(())
        }
    }

    fn events(input: &str) -> (Vec<String>, Result<(), SaxError>) {
        let mut handler = Events::default();
        let result = parse(input.as_bytes(), &mut handler, &NoCharsets);
        (handler.0, result)
    }

    #[test]
    fn built_in_references_are_chunks_of_their_own() {
        let (found, result) = events("<r xmlns='urn:x' a=' 1\t'>x&amp;y<![CDATA[z]]></r>");
        assert_eq!(result, Ok(()));
        assert_eq!(found, ["<urn:x|r a= 1 >", "x", "&", "y", "z", "</r>"]);
    }

    #[test]
    fn element_content_whitespace_is_ignorable() {
        let input = "<!DOCTYPE r [<!ELEMENT r (a)*><!ATTLIST a t NMTOKEN ' x '>]><r>\n <a/></r>";
        let (found, result) = events(input);
        assert_eq!(result, Ok(()));
        assert_eq!(found, ["<|r >", "ws2", "<|a t=x>", "</a>", "</r>"]);
    }

    #[test]
    fn malformed_documents_throw_where_xerces_does() {
        let (found, result) = events("<r>text</s>");
        assert_eq!(found, ["<|r >", "text"]);
        assert!(matches!(result, Err(SaxError::Parse(_))));
    }

    #[test]
    fn xml_1_1_documents_use_the_xml_1_1_scanners() {
        let (found, result) =
            events("<?xml version='1.1'?><r a='x\u{85}y'>a\u{2028}b\r\u{85}c</r>");
        assert_eq!(result, Ok(()));
        assert_eq!(found.first().map(String::as_str), Some("<|r a=x y>"));
        assert_eq!(found[1..found.len() - 1].concat(), "a\nb\nc");
        let (_, result) = events("<?xml version='1.1'?><r>&#x1;\u{1}</r>");
        assert!(matches!(result, Err(SaxError::Parse(_))));
    }

    #[test]
    fn four_byte_utf8_at_buffer_boundary_before_skip_string_finishes_promptly() {
        // ~8.2 KB well-formed XML with a 4-byte UTF-8 character (`😀`) at offset 8191
        // followed by comment (`--`) and CDATA (`[CDATA[`).
        let mut xml = String::from("<r>");
        xml.push_str(&"a".repeat(8191 - xml.len()));
        assert_eq!(xml.len(), 8191);
        xml.push('😀');
        xml.push_str("<!--comment--><![CDATA[cdata]]></r>");
        let (found, result) = events(&xml);
        assert_eq!(result, Ok(()));
        assert_eq!(found.last().map(String::as_str), Some("</r>"));

        // Exact 8192-char chunk boundary (after initial 64-char prolog read) where
        // `skip_string("--")` or `skip_string("[CDATA[")` hits `entity.count == 8191`
        // with `😀` at index 8191: must return a parse error promptly instead of spinning.
        let mut bad_comment = String::from("<r>");
        bad_comment.push_str(&"a".repeat(64 + 8188 - bad_comment.len()));
        bad_comment.push_str("<!-😀</r>");
        let (_, result) = events(&bad_comment);
        assert!(matches!(result, Err(SaxError::Parse(_))));

        let mut bad_cdata = String::from("<r>");
        bad_cdata.push_str(&"a".repeat(64 + 8183 - bad_cdata.len()));
        bad_cdata.push_str("<![CDATA😀</r>");
        let (_, result) = events(&bad_cdata);
        assert!(matches!(result, Err(SaxError::Parse(_))));
    }
}
