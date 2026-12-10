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
    oak_parse(&std::fs::read(path).expect("the fixture"), write_limit)
}

/// Oak's parse of the package `content` (`tika::parse`, as `OakParse`
/// runs it in the image) under `write_limit`. `OakParse` builds Oak's
/// configuration on the class path, where its `DefaultParser` holds the
/// leaves directly; under `OSGi` it holds the bundle's `DefaultParser`, so
/// Oak records one `X-Parsed-By` value more — one more head newline, as
/// the corpus `extract.jsp` outputs (written in the bundle) show and
/// froe reproduces: the image's texts below are one newline longer here.
fn oak_parse(
    content: &[u8],
    write_limit: Option<usize>,
) -> Result<crate::tika::JavaString, crate::tika::ExtractionError> {
    let options = Options {
        write_limit,
        charsets: &JdkCharsets,
    };
    crate::tika::parse(
        content,
        "application/vnd.oasis.opendocument.text",
        &mut Metadata::new(),
        options,
    )
}

// The image's runs below are `OakParse` (Oak's `AutoDetectParser` over
// the package, its default detector, a `WriteOutContentHandler`), whose
// head holds one newline fewer than `tika::parse` writes (8, not 9): the
// limits here are the image's plus one, so that both cut the same text
// after the head.

/// The `Failed` reason, or `None` for another outcome.
fn failure(
    outcome: &Result<crate::tika::JavaString, crate::tika::ExtractionError>,
) -> Option<&str> {
    match outcome {
        Err(crate::tika::ExtractionError::Failed { reason }) => Some(reason),
        _ => None,
    }
}

/// A picture whose text (3 000 022 chars from a 3 KiB package) meets
/// `SecureContentHandler`: the image fails with `Zip bomb detected!`.
#[test]
fn a_picture_meeting_secure_content_handler_fails_the_parse() {
    assert_eq!(
        failure(&parse_fixture("odf-picture-bomb.odt", None)),
        Some("Zip bomb detected!")
    );
}

/// Text pictures either side of the point where the container's
/// `SecureContentHandler` fires: weighed against the position beneath the
/// zip stream after the reads the picture's `TikaInputStream` made to
/// serve each 4096-char `characters` call. The image parses
/// 1 540 972 `a`s after the noise and fails on 1 540 974.
#[test]
fn secure_content_handler_weighs_each_read_of_the_picture() {
    assert!(parse_fixture("odf-picture-band-ok.odt", None).is_ok());
    assert_eq!(
        failure(&parse_fixture("odf-picture-band-bomb.odt", None)),
        Some("Zip bomb detected!")
    );
}

/// A text picture whose entry fails its CRC at the read after its last
/// byte. `TextAndCSVParser` meets the throw at its reader's read past the
/// data, having written 139 264 of the picture's chars (the image's read
/// log, `ReadLog`); the next `getNextEntry` throws again and fails the
/// parse, unless the write limit came first. The image keeps the text for
/// limits up to 139 274 and fails from 139 275.
#[test]
fn a_failing_text_picture_writes_up_to_its_failing_read() {
    for limit in [None, Some(139_276), Some(10_000_000)] {
        let outcome = parse_fixture("odf-picture-crc.odt", limit);
        assert!(
            failure(&outcome).is_some_and(|reason| reason.contains("invalid entry CRC")),
            "{limit:?}: {outcome:?}"
        );
    }
    let words = (0..15_000).fold(String::new(), |mut words, index| {
        let _ = write!(words, "word{index:05} ");
        words
    });
    let whole = format!("\n\n\n\n\n\n\n\n\nHi\n<meta charset=\"UTF-8\">{words}");
    for limit in [1000, 47_000, 139_275] {
        let text = parse_fixture("odf-picture-crc.odt", Some(limit)).expect("the limit");
        assert_eq!(text, whole[..limit], "{limit}");
    }
}

/// An SVG picture whose entry fails its CRC: `DcXMLParser`'s Xerces meets
/// the throw at its read past the data, and its `finally` closes the
/// paragraph. The image writes 89 364 chars (`OakParse`, ending
/// `word08934\n\n`), keeping the text for limits up to 89 363 and failing
/// from 89 364.
#[test]
fn a_failing_svg_picture_writes_up_to_its_failing_read() {
    let outcome = parse_fixture("odf-picture-svgcrc.odt", Some(89_365));
    assert!(failure(&outcome).is_some(), "{outcome:?}");
    let text = parse_fixture("odf-picture-svgcrc.odt", Some(89_364)).expect("the limit");
    assert_eq!(text.len(), 89_364);
    assert!(text.to_string_lossy().ends_with("word08934\n"), "{text:?}");
}

/// Failing mbox and RTF pictures: `MboxParser`'s `BufferedReader` meets
/// the throw at the 8192-byte fill past the data, before the messages it
/// would end; `RTFParser` reads the document to its closing brace and
/// never asks past it, so all of its text reaches the container before
/// the next entry throws. The image writes 501 and 144 013 chars.
#[test]
fn failing_mbox_and_rtf_pictures_write_up_to_their_failing_reads() {
    for (name, written) in [
        ("odf-picture-mbox.odt", 502),
        ("odf-picture-rtf.odt", 144_014),
    ] {
        let outcome = parse_fixture(name, Some(written));
        assert!(failure(&outcome).is_some(), "{name}: {outcome:?}");
        let text = parse_fixture(name, Some(written - 1)).expect("the limit");
        assert_eq!(text.len(), written - 1, "{name}");
    }
}

/// The probe `name` of `odf-picture-reads.zip` (see its generator).
fn read_probe(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/tests/fixtures/tika/odf-picture-reads.zip",
        env!("CARGO_MANIFEST_DIR")
    );
    let archive = crate::tika::zip::read_archive(&std::fs::read(path).expect("the fixture"))
        .expect("the archive");
    archive
        .into_iter()
        .find(|(entry, _)| entry == name)
        .map(|(_, bytes)| bytes)
        .expect("the probe")
}

/// The parse of the probe `name` as `media_type` under `write_limit`.
fn parse_probe(
    name: &str,
    media_type: &str,
    write_limit: Option<usize>,
) -> Result<crate::tika::JavaString, crate::tika::ExtractionError> {
    let options = Options {
        write_limit,
        charsets: &JdkCharsets,
    };
    crate::tika::parse(&read_probe(name), media_type, &mut Metadata::new(), options)
}

/// Failing pictures of the parsers that write while they read, each ending
/// where its text ends: the image writes what came before the read that
/// asks past the data (`AFMParser`'s byte reads stop at the newline after
/// `EndFontMetrics`, one byte short of the end; without it they meet the
/// end before anything is written; `IptcAnpaParser`'s body read of a
/// picture under 512 KiB asks one byte past it and comes back empty, one
/// over 512 KiB reads its body from the buffer; the JDK's MIDI reader
/// stops at the end of the track; `MIFParser` loses the lines of its last
/// 8 KiB fill; `WPInputStream` writes the last paragraph before its read
/// of the end; an XLZ picture's zip stream asks for 512 bytes past it).
/// The image's text before the failure, plus the head newline (and the
/// nested XLIFF head's) the harness's parser chain lacks.
#[test]
fn each_parser_writes_up_to_the_read_its_failing_picture_throws_at() {
    for (name, written) in [
        ("afm-nl.odt", 13_761),
        ("afm-nonl.odt", 12),
        ("anpa-70k.odt", 14),
        ("anpa-600k.odt", 507_903),
        ("midi.odt", 67_214),
        ("mif-crlf.odt", 50_962),
        ("wp-par.odt", 70_708),
        ("nested-xlz.odt", 85_231),
    ] {
        let outcome = parse_probe(name, ODT, Some(written));
        assert!(failure(&outcome).is_some(), "{name}: {outcome:?}");
        let text = parse_probe(name, ODT, Some(written - 1)).expect("the limit");
        assert_eq!(text.len(), written - 1, "{name}");
    }
}

/// Intact ANPA pictures: the sections see what the buffer holds and one
/// byte more; a picture of exactly 512 KiB leaves the zip stream's `-1`
/// unread by `scanFormat`, so the body read comes back short and its
/// second read throws `IndexOutOfBoundsException`, swallowed.
#[test]
fn an_anpa_picture_reads_its_sections_from_the_buffer() {
    let text = parse_probe("anpa-70k-ok.odt", ODT, None).expect("parses");
    assert_eq!(text.len(), 67_748);
    let text = parse_probe("anpa-512k-ok.odt", ODT, None).expect("parses");
    assert_eq!(text.to_string_lossy(), "\n\n\n\n\n\n\n\n\nHi\n");
}

/// A DBF picture fails the package with the `NoClassDefFoundError` that
/// `getCharset` meets, before any read of its rows asks past the data.
#[test]
fn a_dbf_picture_fails_at_the_class_poi_lacks() {
    assert_eq!(
        failure(&parse_probe("dbf.odt", ODT, None)),
        Some("java.lang.NoClassDefFoundError: org/apache/poi/util/IOUtils")
    );
}

/// Every `.xlf` entry's inner handler leaves `html` and `body` open: 47
/// entries pass, the 48th nests `SecureContentHandler` 100 deep.
#[test]
fn xlz_entries_nest_two_elements_deeper_each() {
    const XLZ: &str = "application/x-xliff+zip";
    let text = parse_probe("xlz-47.xlz", XLZ, None).expect("parses");
    assert_eq!(text.len(), 3_204);
    assert_eq!(
        failure(&parse_probe("xlz-48.xlz", XLZ, None)),
        Some("Suspected zip bomb: 100 levels of XML element nesting")
    );
}

/// A failing picture inside an ODT picture: the image writes neither, and
/// the outer package parses.
#[test]
fn a_failing_picture_of_a_picture_leaves_the_package_whole() {
    let text = parse_probe("odt-in-odt.odt", ODT, None).expect("parses");
    assert_eq!(text.to_string_lossy(), "\n\n\n\n\n\n\n\n\nOuter\nInner\n\n");
}

/// A CHM picture: `ChmExtractor` reads the whole entry, catching a failing
/// read's `IOException`, so `new HtmlParser()`'s `NoClassDefFoundError` —
/// an `Error`, which no package catches — follows a picture the extractor
/// accepts or whose read throws, failing the package and a package holding
/// it. A picture whose ITSF version the extractor refuses throws its
/// `ChmParsingException`, which the package swallows.
#[test]
fn a_chm_picture_fails_the_package_unless_its_extractor_refuses_it() {
    for name in ["chm-ok.odt", "chm.odt", "chm-v9.odt", "chm-v9-in-odt.odt"] {
        assert_eq!(
            failure(&parse_probe(name, ODT, None)),
            Some("java.lang.NoClassDefFoundError: org/ccil/cowan/tagsoup/Schema"),
            "{name}"
        );
    }
    let text = parse_probe("chm-v9-ok.odt", ODT, None).expect("parses");
    assert_eq!(text.to_string_lossy(), "\n\n\n\n\n\n\n\n\nHi\n");
    let text = parse_probe("chm-v9-ok-in-odt.odt", ODT, None).expect("parses");
    assert_eq!(text.to_string_lossy(), "\n\n\n\n\n\n\n\n\nHi\nHi\n\n");
}

/// The ODT type.
const ODT: &str = "application/vnd.oasis.opendocument.text";
