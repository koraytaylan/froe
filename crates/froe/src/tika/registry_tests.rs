use super::*;
use crate::tika::JavaCharsets;

/// No JDK charsets at all.
struct NoCharsets;

impl JavaCharsets for NoCharsets {
    fn decode(&self, _: &str, _: &[u8]) -> Option<Vec<u16>> {
        None
    }
}

/// Every type reaches a parser froe runs, except `TextAndCSVParser`'s.
#[test]
fn every_parser_but_text_and_csv_is_dispatched() {
    for (index, (media_type, _)) in TYPES.iter().enumerate() {
        let parser = leaf_parser(media_type).expect("a listed type");
        assert_eq!(parser.class_name(), CLASSES[index], "{media_type}");
        if let LeafParser::Other(class) = parser {
            assert_eq!(class, TEXT_AND_CSV, "{media_type}");
        }
    }
}

/// `message/rfc822` (no parser of its own: `RFC822Parser` is not listed)
/// resolves through the generated tables' supertypes to `text/plain`.
#[test]
fn a_message_resolves_to_text_and_csv() {
    assert_eq!(leaf_parser("message/rfc822"), None);
    assert_eq!(
        detect::supertype("message/rfc822").as_deref(),
        Some("text/x-tika-text-based-message")
    );
    assert_eq!(
        detect::supertype("text/x-tika-text-based-message").as_deref(),
        Some("text/plain")
    );
    assert_eq!(
        composite_leaf_parser("message/rfc822"),
        LeafParser::Other(TEXT_AND_CSV)
    );
    // The registry normalizes an alias before the lookup.
    assert_eq!(composite_leaf_parser("text/xml"), LeafParser::DcXml);
    assert_eq!(composite_leaf_parser("image/x-unknown"), LeafParser::Empty);
}

/// The embedded `TextAndCSVParser` throws (swallowed) without a charset,
/// and otherwise reads the message as text.
#[test]
fn embedded_text_throws_or_is_refused() {
    let parse = |content: &[u8]| {
        let mut container = Metadata::new();
        let mut document = Document::new(&mut container, None);
        let mut metadata = Metadata::new();
        metadata.set_name("Content-Type", "message/rfc822");
        let options = Options {
            write_limit: None,
            charsets: &NoCharsets,
        };
        let step = parse_embedded_body(&mut document, content, &mut metadata, options);
        (step, document.finish(Ok(())))
    };
    let (step, text) = parse(b"Subject: x\n\nhello\n");
    assert_eq!(step, Ok(()));
    assert_eq!(text, Ok(String::new()));
    let (step, text) = parse(b"<meta charset=\"UTF-8\">h\xc3\xa9\n");
    assert_eq!(step, Ok(()));
    assert!(
        text.as_deref()
            .is_ok_and(|text| text.contains("<meta charset=\"UTF-8\">h\u{e9}\n")),
        "{text:?}"
    );
}

/// An embedded XML document reaches a raw handler unformatted and
/// unfiltered, and an XHTML one filtered and formatted.
#[test]
fn embedded_xml_replays_raw_or_formatted() {
    let parse = |raw: bool| {
        let mut container = Metadata::new();
        let mut document = Document::new(&mut container, None);
        let mut metadata = Metadata::new();
        metadata.set_name("Content-Type", "application/xml");
        let options = Options {
            write_limit: None,
            charsets: &NoCharsets,
        };
        let content = "<a>x\u{85}</a>".as_bytes();
        let step = if raw {
            parse_embedded_raw_body(&mut document, content, &mut metadata, options)
        } else {
            parse_embedded_body(&mut document, content, &mut metadata, options)
        };
        assert_eq!(step, Ok(()));
        document.finish(Ok(())).unwrap()
    };
    assert_eq!(parse(true), " x\u{85}\n");
    assert_eq!(parse(false), "\n\n\n\n x\u{FFFD}\n\n");
}
