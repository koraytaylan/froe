//! Whole grammars, with the system identifier and encoding the input
//! source gives, against what the pinned image threw for them:
//! `hyphenation-xml.inputs.txt` and `hyphenation-xml.expected.txt` in
//! `tests/fixtures/lucene-custom-analysis/` (`hyphenation_xml_cases.py`
//! writes the inputs, `HyphenationXmlCases.java` the image's answers).

use super::super::super::super::super::error::AnalysisError;
use std::fmt::Write as _;

const INPUTS: &str = include_str!(
    "../../../../../../../../../tests/fixtures/lucene-custom-analysis/hyphenation-xml.inputs.txt"
);
const EXPECTED: &str = include_str!(
    "../../../../../../../../../tests/fixtures/lucene-custom-analysis/hyphenation-xml.expected.txt"
);

/// The escapes of the inputs: `\\`, `\t`, `\n`, `\r`, `\xHH` (a byte, or
/// a U+00HH character in text), `\uXXXX` (a UTF-16 unit; a pair of
/// escapes in bytes is one UTF-8 character) and `\*NNNNN<c>` (the ASCII
/// character c, NNNNN times).
fn unescape(text: &str) -> (Vec<u8>, Vec<u16>) {
    let chars: Vec<char> = text.chars().collect();
    let mut bytes = Vec::new();
    let mut units = Vec::new();
    let hex = |from: usize, count: usize| {
        u32::from_str_radix(&chars[from..from + count].iter().collect::<String>(), 16)
            .unwrap_or_else(|_| panic!("escape in {text}"))
    };
    let mut index = 0;
    while index < chars.len() {
        let unit = chars[index];
        if unit != '\\' {
            let mut buffer = [0; 4];
            bytes.extend_from_slice(unit.encode_utf8(&mut buffer).as_bytes());
            units.extend(unit.encode_utf16(&mut [0; 2]).iter());
            index += 1;
            continue;
        }
        let kind = chars[index + 1];
        index += 2;
        let simple = match kind {
            '\\' => Some(b'\\'),
            't' => Some(b'\t'),
            'n' => Some(b'\n'),
            'r' => Some(b'\r'),
            _ => None,
        };
        if let Some(byte) = simple {
            bytes.push(byte);
            units.push(u16::from(byte));
        } else if kind == '*' {
            let count: usize = chars[index..index + 5]
                .iter()
                .collect::<String>()
                .parse()
                .unwrap_or_else(|_| panic!("repeat in {text}"));
            let byte = u8::try_from(chars[index + 5]).unwrap_or(b'?');
            index += 6;
            bytes.extend(std::iter::repeat_n(byte, count));
            units.extend(std::iter::repeat_n(u16::from(byte), count));
        } else if kind == 'x' {
            let value = hex(index, 2);
            index += 2;
            bytes.push(u8::try_from(value).unwrap_or(0));
            units.push(u16::try_from(value).unwrap_or(0));
        } else if kind == 'u' {
            let value = hex(index, 4);
            index += 4;
            let unit = u16::try_from(value).unwrap_or(0);
            units.push(unit);
            let pair = (0xD800..0xDC00).contains(&value)
                && chars.get(index) == Some(&'\\')
                && chars.get(index + 1) == Some(&'u');
            if pair {
                let low = hex(index + 2, 4);
                index += 6;
                units.push(u16::try_from(low).unwrap_or(0));
                let point = 0x10000 + ((value - 0xD800) << 10) + (low - 0xDC00);
                let character = char::from_u32(point).unwrap_or('\u{FFFD}');
                let mut buffer = [0; 4];
                bytes.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
            } else {
                let character = char::from_u32(value).unwrap_or('\u{FFFD}');
                let mut buffer = [0; 4];
                bytes.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
            }
        } else {
            panic!("escape \\{kind} in {text}");
        }
    }
    (bytes, units)
}

/// Printable ASCII as it is, a backslash doubled, anything else `\uXXXX`.
fn escape(text: &str) -> String {
    let mut out = String::new();
    for unit in text.encode_utf16() {
        match unit {
            0x5C => out.push_str("\\\\"),
            0x20..=0x7E => out.push(char::from(u8::try_from(unit).unwrap_or(b'?'))),
            _ => {
                let _ = write!(out, "\\u{unit:04x}");
            }
        }
    }
    out
}

fn outcome(system: &str, encoding: Option<&str>, bytes: &[u8]) -> String {
    match super::super::load(bytes, encoding, system) {
        Ok(_) => "OK".to_owned(),
        Err(AnalysisError::Java(exception)) => escape(&exception.to_string()),
        Err(AnalysisError::Unsupported(what)) => format!("unsupported: {}", escape(&what)),
    }
}

/// Whether the port's refusal is a decided one where the image's answer
/// came from what the grammar does not hold: the network (an FTP or HTTP
/// connection the container had no route for), or a file outside the JDK
/// and the bundles, which the deployment's file system decides.
fn decided(image: &str, port: &str) -> bool {
    let network = image.starts_with("java.net.UnknownHostException")
        || image.starts_with("java.net.ConnectException")
        || image.starts_with("java.net.SocketException");
    let deployment_file = [
        "java.io.FileNotFoundException: /",
        "java.nio.file.NoSuchFileException: /",
    ]
    .iter()
    .any(|class| {
        image.strip_prefix(class).is_some_and(|path| {
            !path.starts_with("opt/java/openjdk/") && !path.starts_with("opt/sling/artifacts/")
        })
    });
    let refused_network = port.contains("a file URL with a host, which opens an FTP connection")
        || port.contains("the network");
    let refused_file = port.contains("on the deployment's file system");
    // `URLJarFile.retrieve` copies a jar file it does not open in place into
    // a temporary file the deployment's file system holds.
    let temporary = port.contains("copied into a temporary file on the deployment's file system");
    (network && refused_network) || (deployment_file && refused_file) || temporary
}

/// Whether the port refused an entry of an archive the image ships, whose
/// entries it does not carry (`docs/analysis/lucene-custom-analysis.md`
/// §5 gives what carrying them would take). Only an image answer that the
/// entry's lookup or bytes decided qualifies.
fn archive_entry(image: &str, port: &str) -> bool {
    port.contains("whose entries the port does not carry")
        && (image == "OK"
            || image.starts_with("java.io.FileNotFoundException: JAR entry ")
            || image
                .starts_with("java.io.IOException: org.xml.sax.SAXParseException; systemId: jar:"))
}

#[test]
fn grammars_load_as_in_the_image() {
    compare(INPUTS, EXPECTED);
}

fn compare(inputs: &str, expected: &str) {
    let expected: std::collections::HashMap<&str, &str> = expected
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .collect();
    let mut failures = Vec::new();
    let mut count = 0;
    for line in inputs.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        let [name, system, encoding, grammar] = fields[..] else {
            panic!("malformed input line {line}");
        };
        let (_, system_units) = unescape(system);
        let system = String::from_utf16_lossy(&system_units);
        let (bytes, _) = unescape(grammar);
        let encoding = (encoding != "-").then_some(encoding);
        let actual = outcome(&system, encoding, &bytes);
        let wanted = expected.get(name).copied().unwrap_or("<missing>");
        if actual != wanted && !decided(wanted, &actual) && !archive_entry(wanted, &actual) {
            failures.push(format!("{name}\n  image {wanted}\n  port  {actual}"));
        }
        count += 1;
    }
    assert!(
        failures.is_empty(),
        "{} of {count} differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
