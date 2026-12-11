//! Whole grammars against what the pinned image's
//! `HyphenationTree.loadPatterns` threw for them (`Probe.java`: the grammar
//! from a `ByteArrayInputStream`, system identifier `hyph.xml`, run as the
//! Sling process in `/opt/sling`).

use super::super::super::super::super::error::AnalysisError;

/// The exception chain loading `bytes` gives, `OK`, or `unsupported`.
fn outcome(bytes: &[u8]) -> String {
    match super::super::load(bytes, None, "hyph.xml") {
        Ok(_) => "OK".to_owned(),
        Err(AnalysisError::Java(exception)) => exception.to_string(),
        Err(AnalysisError::Unsupported(_) | AnalysisError::Undecidable(..)) => {
            "unsupported".to_owned()
        }
    }
}

fn doctype(system: &str) -> Vec<u8> {
    format!(
        "<!DOCTYPE hyphenation-info SYSTEM \"{system}\"><hyphenation-info><classes>a</classes></hyphenation-info>"
    )
    .into_bytes()
}

/// A system literal holding a surrogate, paired or not, fails before any
/// expansion: no system identifier the port expands holds one.
#[test]
fn surrogates_in_system_literals_fail_before_expansion() {
    let expected = "java.io.IOException: org.xml.sax.SAXParseException; systemId: file:///opt/sling/hyph.xml; lineNumber: 1; columnNumber: 49; An invalid XML character (Unicode: 0xd800) was found in the system identifier. | org.xml.sax.SAXParseException: An invalid XML character (Unicode: 0xd800) was found in the system identifier.";
    for literal in [&[0x61, 0xD800, 0x62][..], &[0x61, 0xD800, 0xDC00, 0x62]] {
        let mut text: Vec<u16> = "<!DOCTYPE hyphenation-info [<!ENTITY e SYSTEM \""
            .encode_utf16()
            .collect();
        text.extend_from_slice(literal);
        text.extend("\">]><hyphenation-info/>".encode_utf16());
        let mut bytes = vec![0xFE, 0xFF];
        for unit in text {
            bytes.extend_from_slice(&unit.to_be_bytes());
        }
        assert_eq!(outcome(&bytes), expected);
    }
}

/// External subsets behind URLs other than a local `file:` one.
#[test]
fn external_subsets_behind_other_urls_open_as_in_the_image() {
    let cases = [
        (
            "mailto:a@b",
            "java.net.UnknownServiceException: protocol doesn't support input",
        ),
        (
            "mailto: ",
            "java.net.UnknownServiceException: protocol doesn't support input",
        ),
        (
            "mailto:",
            "java.net.MalformedURLException: No email address | java.lang.RuntimeException: No email address",
        ),
        (
            "jmod:/x!/y",
            "java.io.IOException: Can't connect to jmod URL",
        ),
        (
            "jmod:x",
            "java.net.MalformedURLException: no !/ found in url spec:jmod:x",
        ),
        (
            "jar:x",
            "java.net.MalformedURLException: no !/ in spec | java.lang.NullPointerException: no !/ in spec",
        ),
        (
            "jar:!/x",
            "java.net.MalformedURLException: invalid url: !/x (java.net.MalformedURLException: no protocol: ) | java.lang.NullPointerException: invalid url: !/x (java.net.MalformedURLException: no protocol: )",
        ),
        (
            "http://a:x/",
            "java.net.MalformedURLException: Error at index 0 in: \"x\" | java.lang.NumberFormatException: Error at index 0 in: \"x\"",
        ),
        (
            "file:///opt/java/openjdk/%zz",
            "java.lang.IllegalArgumentException: Malformed escape pair: /opt/java/openjdk/%zz",
        ),
        (
            "file:///opt/java/openjdk/%C3",
            "java.lang.IllegalArgumentException: Error decoding percent encoded characters",
        ),
        (
            "file:///opt/java/openjdk/%+41",
            "java.io.FileNotFoundException: /opt/java/openjdk/\u{4}1 (No such file or directory)",
        ),
        (
            "file:///opt/java/openjdk/a%00b",
            "java.io.FileNotFoundException: Invalid file path",
        ),
        (
            "file:/opt/java/openjdk/rel?ease",
            "java.io.FileNotFoundException: /opt/java/openjdk/rel (No such file or directory)",
        ),
        (
            "file:/opt/java/openjdk/release?x/y",
            "java.io.IOException: org.xml.sax.SAXParseException; systemId: file:/opt/java/openjdk/release?x/y; lineNumber: 1; columnNumber: 1; The markup declarations contained or pointed to by the document type declaration must be well-formed. | org.xml.sax.SAXParseException: The markup declarations contained or pointed to by the document type declaration must be well-formed.",
        ),
        (
            "file://u@h@k/opt/java/openjdk/release",
            "java.io.IOException: org.xml.sax.SAXParseException; systemId: file://u@h@k/opt/java/openjdk/release; lineNumber: 1; columnNumber: 1; The markup declarations contained or pointed to by the document type declaration must be well-formed. | org.xml.sax.SAXParseException: The markup declarations contained or pointed to by the document type declaration must be well-formed.",
        ),
        (
            "file://:5/opt/java/openjdk/release",
            "java.io.IOException: org.xml.sax.SAXParseException; systemId: file://:5/opt/java/openjdk/release; lineNumber: 1; columnNumber: 1; The markup declarations contained or pointed to by the document type declaration must be well-formed. | org.xml.sax.SAXParseException: The markup declarations contained or pointed to by the document type declaration must be well-formed.",
        ),
        (
            "file:",
            "java.io.FileNotFoundException:  (No such file or directory)",
        ),
        (
            "file://localhost?q",
            "java.io.FileNotFoundException:  (No such file or directory)",
        ),
        (
            "file:#x",
            "java.io.FileNotFoundException:  (No such file or directory)",
        ),
        // Decided: the network, or protocols Felix serves from the
        // framework's URL handler services. Not built: archives.
        ("http://localhost/x", "unsupported"),
        ("file://host/x", "unsupported"),
        ("foo:bar", "unsupported"),
        (
            "jar:file:/opt/java/openjdk/lib/jrt-fs.jar!/META-INF/MANIFEST.MF",
            "unsupported",
        ),
    ];
    for (system, expected) in cases {
        assert_eq!(outcome(&doctype(system)), expected, "{system}");
    }
}
