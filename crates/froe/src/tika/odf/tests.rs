//! `OpenDocumentParser` cases the corpus does not hold, against the
//! image's outputs (`OpenDocumentParser.parse` over the same entries, with
//! `Content-Type` the only metadata).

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
    document.finish(outcome).expect("text")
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
    assert_eq!(
        document.finish(outcome),
        Ok("\n\n\n\n\nHello big\n".to_owned())
    );
}
