//! Grammars read with the JDK's `InputStreamReader`, against what the
//! pinned image threw for them (`Probe.java`, `ByteArrayInputStream`,
//! system identifier `hyph.xml`): where its reads cut the stream shows in
//! the length the name limit reports, and in the decoder `x-JISAutoDetect`
//! chooses.

use super::super::super::super::super::error::AnalysisError;

/// `亜あい` in EUC-JP; read as `Shift_JIS` it is six halfwidth katakana.
const JAPANESE: [u8; 6] = [0xB0, 0xA1, 0xA4, 0xA2, 0xA4, 0xA4];

/// The `SAXParseException` text loading `bytes` with `encoding` gives.
fn failure(bytes: &[u8], encoding: Option<&str>) -> String {
    match super::super::load(bytes, encoding, "hyph.xml") {
        Ok(_) => "OK".to_owned(),
        Err(AnalysisError::Java(exception)) => {
            let message = exception.message.unwrap_or_default();
            message
                .strip_prefix(
                    "org.xml.sax.SAXParseException; systemId: file:///opt/sling/hyph.xml; lineNumber: 1; ",
                )
                .unwrap_or(&message)
                .to_owned()
        }
        Err(AnalysisError::Unsupported(what) | AnalysisError::Undecidable(_, what)) => {
            format!("unsupported: {what}")
        }
    }
}

fn limit(column: usize, length: &str) -> String {
    format!(
        "columnNumber: {column}; JAXP00010005: The length of entity \"[xml]\" is \"{length}\" that exceeds the \"1,000\" limit set by \"jaxp.properties\"."
    )
}

fn unterminated(column: usize, name: &str) -> String {
    format!(
        "columnNumber: {column}; The element type \"{name}\" must be terminated by the matching end-tag \"</{name}>\"."
    )
}

fn unfollowed(column: usize, name: &str) -> String {
    format!(
        "columnNumber: {column}; Element type \"{name}\" must be followed by either attribute specifications, \">\" or \"/>\"."
    )
}

/// A comment of `pad` characters, then an element named by `name` `a`s.
fn padded_name(declaration: &[u8], pad: usize, name: usize) -> Vec<u8> {
    let mut bytes = declaration.to_vec();
    bytes.extend_from_slice(b"<hyphenation-info><!--");
    bytes.extend(std::iter::repeat_n(b'x', pad));
    bytes.extend_from_slice(b"--><");
    bytes.extend(std::iter::repeat_n(b'a', name));
    bytes.extend_from_slice(b"/></hyphenation-info>");
    bytes
}

#[test]
fn the_name_limit_reports_where_the_jdk_reader_cut_the_stream() {
    let latin1 = b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?>";
    let cases = [
        (padded_name(latin1, 6000, 3000), None, limit(6070, "2,166")),
        (padded_name(latin1, 7000, 1500), None, limit(7070, "1,166")),
        (
            padded_name(latin1, 15000, 1500),
            None,
            limit(15070, "1,358"),
        ),
        (
            padded_name(b"", 6000, 3000),
            Some("ISO-8859-1"),
            limit(6027, "2,166"),
        ),
        (
            padded_name(b"", 15000, 1500),
            Some("ISO-8859-1"),
            limit(15027, "1,358"),
        ),
        (
            padded_name(b"", 7000, 1500),
            Some("Shift_JIS"),
            limit(7027, "1,166"),
        ),
        (
            padded_name(b"", 15000, 1500),
            Some("Shift_JIS"),
            limit(15027, "1,358"),
        ),
    ];
    for (bytes, encoding, expected) in cases {
        assert_eq!(
            failure(&bytes, encoding),
            expected,
            "{encoding:?} {}",
            bytes.len()
        );
    }
    // An encoding named by the input source reads in chunks from the
    // start: the first read already fills the buffer.
    for (spaces, column, length) in [(0, 20, "8,173"), (11, 31, "8,162")] {
        let mut bytes = b"<hyphenation-info>".to_vec();
        bytes.extend(std::iter::repeat_n(b' ', spaces));
        bytes.push(b'<');
        bytes.extend(std::iter::repeat_n(b'a', 9000));
        bytes.extend_from_slice(b"/></hyphenation-info>");
        assert_eq!(failure(&bytes, Some("ISO-8859-1")), limit(column, length));
    }
}

#[test]
fn jis_auto_detect_decides_from_the_read_meeting_the_first_non_ascii_byte() {
    let japanese = "a\u{4e9c}\u{3042}\u{3044}";
    // Declared: the reader switches after the declaration, and reads the
    // rest in 8192-byte chunks.
    let declared = b"<?xml version=\"1.0\" encoding=\"x-JISAutoDetect\"?>";
    for (at, expected) in [
        (8180, unterminated(8236, japanese)),
        (8188, unfollowed(8238, "a")),
        (8191, unterminated(8247, japanese)),
        (16380, unfollowed(16430, "a")),
    ] {
        let mut bytes = declared.to_vec();
        bytes.extend_from_slice(b"<hyphenation-info><!--");
        bytes.extend(std::iter::repeat_n(b'x', at - 22 - 4));
        bytes.extend_from_slice(b"--><a");
        bytes.extend_from_slice(&JAPANESE);
        bytes.extend_from_slice(b"></b></hyphenation-info>");
        assert_eq!(failure(&bytes, None), expected, "{at}");
    }
    // Named by the input source: the stream's first read is 28 bytes.
    for (at, expected) in [
        (27, unfollowed(28, "aaaaaaaa")),
        (
            28,
            unterminated(35, &format!("aaaaaaaaa{}", &japanese[1..])),
        ),
        (
            40,
            unterminated(47, &format!("{}{}", "a".repeat(21), &japanese[1..])),
        ),
    ] {
        let mut bytes = b"<hyphenation-info><".to_vec();
        bytes.extend(std::iter::repeat_n(b'a', at - 19));
        bytes.extend_from_slice(&JAPANESE);
        bytes.extend_from_slice(b"></b></hyphenation-info>");
        assert_eq!(failure(&bytes, Some("x-JISAutoDetect")), expected, "{at}");
    }
    let mut bytes = b"<hyphenation-info><!--".to_vec();
    bytes.extend(std::iter::repeat_n(b'x', 8190 - 26));
    bytes.extend_from_slice(b"--><a");
    bytes.extend_from_slice(&JAPANESE);
    bytes.extend_from_slice(b"></b></hyphenation-info>");
    assert_eq!(
        failure(&bytes, Some("x-JISAutoDetect")),
        unterminated(8198, japanese)
    );
}

/// A UCS-2 grammar of odd length on a thread no earlier parse ran on: its
/// last byte pairs with what the pooled reader buffer holds, which the
/// JVM's history decides, and the refusal names that cause.
#[test]
fn an_odd_ucs2_grammar_is_refused_as_decided_by_the_jvm_history() {
    // The read meeting the odd byte is the parse's longest, so no read of
    // this parse stored the byte after it.
    let text = format!("<?xml version=\"1.0\"?><a>{}</a>", " ".repeat(500));
    let mut bytes: Vec<u8> = text.bytes().flat_map(|byte| [0, byte]).collect();
    bytes.push(b'x');
    let outcome =
        std::thread::spawn(move || super::super::load(&bytes, Some("ISO-10646-UCS-2"), "hyph.xml"))
            .join()
            .expect("the parse does not panic");
    match outcome {
        Err(AnalysisError::Undecidable(cause, what)) => {
            assert_eq!(cause, crate::tika::Undecidable::JvmHistory);
            assert!(what.contains(cause.describe()), "{what}");
        }
        Err(other) => panic!("not refused as the JVM's history: {other:?}"),
        Ok(_) => panic!("not refused as the JVM's history: loaded"),
    }
}
