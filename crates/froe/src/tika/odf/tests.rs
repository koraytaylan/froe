//! `OpenDocumentParser` cases the corpus does not hold, against the
//! image's outputs (`OpenDocumentParser.parse` over the same entries, with
//! `Content-Type` the only metadata).

use std::fmt::Write as _;

use crate::java_charset::JdkCharsets;
use crate::tika::Options;
use crate::tika::metadata::Metadata;
use crate::tika::sink::Document;
use crate::tika::test_fixtures::stored_zip;

/// The text of a parse of a package of `entries`.
fn text(entries: &[(&str, &[u8])]) -> String {
    let mut metadata = Metadata::new();
    metadata.set_name("Content-Type", "application/vnd.oasis.opendocument.text");
    let options = Options {
        write_limit: None,
        charsets: &JdkCharsets,
    };
    let content = stored_zip(entries);
    let mut document = Document::new(&mut metadata, None);
    let outcome = super::parse(&content, &mut document, options);
    document
        .finish(outcome)
        .expect("text")
        .to_rust_string()
        .expect("no unpaired surrogate")
}

const OFFICE: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
const TEXT: &str = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";

/// An internal subset declaring element content, so that Xerces reports
/// the whitespace between those elements as ignorable.
const DTD: &str = "<!DOCTYPE office:document-content [
<!ELEMENT office:document-content (office:body)>
<!ELEMENT office:body (office:text)>
<!ELEMENT office:text (text:p|text:list)*>
<!ELEMENT text:list (text:list-item)*>
<!ELEMENT text:list-item (text:p)*>
<!ELEMENT text:p (#PCDATA)>
]>
";

fn body() -> String {
    format!(
        "<office:document-content xmlns:office=\"{OFFICE}\" xmlns:text=\"{TEXT}\">
  <office:body>
\t<office:text>
      <text:p>Hello</text:p>   <text:p>World</text:p>
      <text:list>
        <text:list-item>  <text:p>item</text:p>  </text:list-item>
      </text:list>
    </office:text>
  </office:body>
</office:document-content>"
    )
}

/// Ignorable whitespace reaches `XHTMLContentHandler` wherever it is, even
/// before the head is written; without the DTD it is character data,
/// which the body handler drops outside text elements.
#[test]
fn ignorable_whitespace_is_written() {
    let mimetype: &[u8] = b"application/vnd.oasis.opendocument.text";
    let declared = format!("<?xml version=\"1.0\"?>\n{DTD}{}", body());
    let expected = "\n  \n\t\n      \n\n\n\n\nHello\n   World\n\n      \n        \t  item\n  \n\n      \
                    \n\n    \n  \n";
    assert_eq!(
        text(&[("mimetype", mimetype), ("content.xml", declared.as_bytes())]),
        expected
    );
    let meta = format!("<?xml version=\"1.0\"?><office:document-meta xmlns:office=\"{OFFICE}\"/>");
    assert_eq!(
        text(&[
            ("mimetype", mimetype),
            ("meta.xml", meta.as_bytes()),
            ("content.xml", declared.as_bytes()),
        ]),
        expected
    );
    let undeclared = format!("<?xml version=\"1.0\"?>\n{}", body());
    assert_eq!(
        text(&[
            ("mimetype", mimetype),
            ("content.xml", undeclared.as_bytes())
        ]),
        "\n\n\n\n\nHello\nWorld\n\n        \t  item\n  \n\n      \n"
    );
}

/// A picture inflating to 300 MiB of zeros (`odf-large-picture.py`):
/// `application/octet-stream` reaches `EmptyParser`, so the entry is
/// inflated and checked but never held, and the image's
/// `OpenDocumentParser` gives the body's text.
#[test]
fn a_picture_past_256_mib_is_read_through() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/tika/odf-large-picture.odt"
    );
    let content = std::fs::read(path).expect("the fixture");
    let mut metadata = Metadata::new();
    metadata.set_name("Content-Type", "application/vnd.oasis.opendocument.text");
    let options = Options {
        write_limit: None,
        charsets: &JdkCharsets,
    };
    let mut document = Document::new(&mut metadata, None);
    let outcome = super::parse(&content, &mut document, options);
    assert_eq!(document.finish(outcome), Ok("\n\n\n\n\nHello big\n".into()));
}

/// Picture names `new URI` parses (the picture is typed by the last
/// segment of the path, here `a.txt`, and `TextAndCSVParser` writes it) or
/// throws `URISyntaxException` for (the whole name, which no glob
/// matches): the image's Oak parse of each package (`OakParse`, the
/// `OSGi` default detector), whether the picture's text follows `Hi`.
#[test]
fn picture_names_parse_as_uris_as_in_the_image() {
    const CASES: &[(&str, bool)] = &[
        ("//[::1]/Pictures/a.txt?q", true),
        ("//[zz]/Pictures/a.txt?q", false),
        ("//host/Pictures/a.txt?q", true),
        ("//[::99999999999.1.1.1]/Pictures/a.txt?q", false),
        ("//[::1]:99999999999/Pictures/a.txt?q", false),
        ("//u@[::1%eth0]:80/Pictures/a.txt?q", true),
        ("//[::1%]/Pictures/a.txt?q", false),
        ("//a-/Pictures/a.txt?q", true),
        ("//[1:2:3:4:5:6:7:8]/Pictures/a.txt?q", true),
        ("//[1:2:3:4:5:6:7]/Pictures/a.txt?q", false),
        ("///Pictures/a.txt?q", true),
        ("//%zz/Pictures/a.txt?q", false),
        ("Pictures/%E2%82.txt", true),
        ("Pictures/a%2Fb.txt?q", true),
        ("Pictures/%FF%FE%41.txt", true),
        ("//[::1]x/Pictures/a.txt?q", false),
        ("//1.2.3.4:5/Pictures/a.txt?q", true),
        ("//1.2.3.400/Pictures/a.txt?q", true),
        ("//a.-b/Pictures/a.txt?q", true),
        ("//a.1b/Pictures/a.txt?q", true),
        ("//[::1.2.3.4]/Pictures/a.txt?q", true),
        ("//[1::2:3.4.5.6]/Pictures/a.txt?q", true),
        ("//[12345::]/Pictures/a.txt?q", false),
        ("//[::1%e_1.x]/Pictures/a.txt?q", true),
        ("//u[@h/Pictures/a.txt?q", false),
        ("//h:/Pictures/a.txt?q", true),
        ("//h:x/Pictures/a.txt?q", true),
        ("//[::1]:/Pictures/a.txt?q", true),
        ("//x%41[/Pictures/a.txt?q", false),
        ("//[::99999999999]/Pictures/a.txt?q", false),
        ("Pictures/%41%42.txt", true),
        ("Pictures/%C3%A9.txt", true),
        ("Pictures/%ED%A0%80.txt", true),
    ];
    let mimetype: &[u8] = b"application/vnd.oasis.opendocument.text";
    let content = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><office:document-content \
         xmlns:office=\"{OFFICE}\" xmlns:text=\"{TEXT}\"><office:body><office:text>\
         <text:p>Hi</text:p></office:text></office:body></office:document-content>"
    );
    let picture: &[u8] = b"\0\0\0\0<meta charset=\"UTF-8\">pic";
    let written = "Hi\n\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}<meta charset=\"UTF-8\">pic\n\n";
    for &(name, typed) in CASES {
        let text = text(&[
            ("mimetype", mimetype),
            ("content.xml", content.as_bytes()),
            (name, picture),
        ]);
        let expected = if typed { written } else { "Hi\n" };
        assert!(text.ends_with(expected), "{name}: {text:?}");
    }
}

/// The parse of the fixture `name` under `write_limit`.
fn parse_fixture(
    name: &str,
    write_limit: Option<usize>,
) -> Result<crate::tika::JavaString, crate::tika::ExtractionError> {
    let path = format!("{}/tests/fixtures/tika/{name}", env!("CARGO_MANIFEST_DIR"));
    let content = std::fs::read(path).expect("the fixture");
    let mut metadata = Metadata::new();
    metadata.set_name("Content-Type", "application/vnd.oasis.opendocument.text");
    let options = Options {
        write_limit,
        charsets: &JdkCharsets,
    };
    let mut document = Document::new(&mut metadata, write_limit);
    let outcome = super::parse(&content, &mut document, options);
    document.finish(outcome)
}

/// A picture whose text (3 000 022 chars from a 3 KiB package) meets
/// `SecureContentHandler`: the image's Oak parse (`OakParse`) fails with
/// `Zip bomb detected!`.
#[test]
fn a_picture_meeting_secure_content_handler_fails_the_parse() {
    assert_eq!(
        parse_fixture("odf-picture-bomb.odt", None),
        Err(crate::tika::ExtractionError::Failed {
            reason: "Zip bomb detected!".to_owned()
        })
    );
}

/// A text picture whose entry fails its CRC at the read after its last
/// byte (`odf-picture-probes.py`). In the image (`OakParse`, 8 head
/// newlines where `OpenDocumentParser` alone writes 5) the picture's
/// parser swallows the failure, the next `getNextEntry` rethrows it, and
/// the parse fails for limits from 139 275 up, 139 264 of the picture's
/// chars having been written (`ReadLog`); below that, the write limit is
/// reached first and the text up to it is kept.
#[test]
fn a_failing_text_picture_fails_unless_the_write_limit_comes_first() {
    for limit in [None, Some(10_000_000), Some(150_035)] {
        assert!(
            matches!(
                parse_fixture("odf-picture-crc.odt", limit),
                Err(crate::tika::ExtractionError::Failed { .. })
            ),
            "{limit:?}"
        );
    }
    let words: String = (0..15_000).fold(String::new(), |mut words, index| {
        let _ = write!(words, "word{index:05} ");
        words
    });
    let whole = format!("\n\n\n\n\nHi\n<meta charset=\"UTF-8\">{words}");
    for limit in [1000, 47_000] {
        let text = parse_fixture("odf-picture-crc.odt", Some(limit)).expect("the limit");
        assert_eq!(text, whole[..limit], "{limit}");
    }
}
