use super::*;
use crate::tika::{JavaCharsets, JavaString};

/// No JDK charsets at all.
struct NoCharsets;

impl JavaCharsets for NoCharsets {
    fn decode(&self, _: &str, _: &[u8]) -> Option<Vec<u16>> {
        None
    }
}

/// Every type reaches a parser froe runs.
#[test]
fn every_listed_type_is_dispatched() {
    for (index, (media_type, _)) in TYPES.iter().enumerate() {
        let parser = leaf_parser(media_type).expect("a listed type");
        assert_eq!(parser.class_name(), CLASSES[index], "{media_type}");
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
        LeafParser::TextAndCsv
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
    assert_eq!(text, Ok(JavaString::default()));
    let (step, text) = parse(b"<meta charset=\"UTF-8\">h\xc3\xa9\n");
    assert_eq!(step, Ok(()));
    assert!(
        text.as_ref().is_ok_and(|text| text
            .to_string_lossy()
            .contains("<meta charset=\"UTF-8\">h\u{e9}\n")),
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

/// An embedded `OneNote` or text payload parsed under a small `write_limit`
/// halts promptly with exact write-limit parity.
#[test]
fn embedded_payload_under_small_write_limit_halts_promptly() {
    use crate::java_charset::JdkCharsets;

    let mut container = Metadata::new();
    let mut document = Document::new(&mut container, Some(12));
    let mut metadata = Metadata::new();
    metadata.set_name("Content-Type", "text/plain; charset=UTF-8");
    let options = Options {
        write_limit: Some(12),
        charsets: &JdkCharsets,
    };
    let content = vec![b'a'; 1_000_000];
    let step = parse_embedded_body(&mut document, &content, &mut metadata, options);
    assert_eq!(step, Err(Halt::WriteLimit));
    assert_eq!(document.finish(step).unwrap(), "\n\n\n\naaaaaaaa");

    // Also verify an embedded OneNote payload emitting text under a small write limit.
    let mut onenote_bytes = vec![0_u8; 300];
    onenote_bytes[32] = 1;
    onenote_bytes[48..64].copy_from_slice(&[
        0x2F, 0xE9, 0x8D, 0x63, 0xD4, 0xA6, 0xC1, 0x4B, 0x9A, 0x36, 0xB3, 0xFC, 0x25, 0x11, 0xA5,
        0xB7,
    ]);
    for _ in 0..10_000 {
        onenote_bytes.extend_from_slice(b"OneNote body line\0");
    }
    let mut on_container = Metadata::new();
    let mut on_doc = Document::new(&mut on_container, Some(10));
    let mut on_meta = Metadata::new();
    on_meta.set_name("Content-Type", "application/onenote; format=one");
    let on_options = Options {
        write_limit: Some(10),
        charsets: &JdkCharsets,
    };
    let on_step = parse_embedded_body(&mut on_doc, &onenote_bytes, &mut on_meta, on_options);
    assert_eq!(on_step, Err(Halt::WriteLimit));
    assert_eq!(on_doc.finish(on_step).unwrap().to_string_lossy().len(), 10);
}
