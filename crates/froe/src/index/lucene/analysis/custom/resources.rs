//! The resource files a factory reads — stop words, synonyms, mappings —
//! and the two places Oak finds them.
//!
//! Oak's `NodeStateResourceLoader` serves a resource from a child node of
//! the factory's own node when one has that name (its
//! `jcr:content/@jcr:data`), and otherwise falls back to the class path of
//! the `oak-lucene` bundle, where Lucene's own stop-word lists live. The
//! bytes are then decoded as UTF-8 by JDK 21's decoder: in `REPORT` mode
//! through Lucene's `IOUtils.getDecodingReader`, which throws on a malformed
//! sequence, and in `REPLACE` mode through a plain `InputStreamReader`,
//! which substitutes U+FFFD — each with the JDK's own idea of how long a
//! malformed sequence is.

use super::definition::{AnalyzerNode, PropertyValue};
use super::error::{AnalysisResult, JavaException};

/// What a malformed UTF-8 sequence does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MalformedInput {
    /// `CodingErrorAction.REPORT`: a `MalformedInputException`.
    Report,
    /// `CodingErrorAction.REPLACE`: one U+FFFD per malformed sequence.
    Replace,
}

/// Decodes `bytes` as JDK 21's `UTF_8` decoder does, through a stream
/// reader (so a truncated sequence at the end is one malformed sequence of
/// all its bytes).
pub(crate) fn decode_utf8(bytes: &[u8], mode: MalformedInput) -> Result<Vec<u16>, JavaException> {
    let mut units = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match decode_one(bytes, at) {
            Decoded::Units(count, decoded) => {
                units.extend_from_slice(decoded.as_slice());
                at += count;
            }
            Decoded::Malformed(length) => {
                if mode == MalformedInput::Report {
                    return Err(JavaException::new(
                        "java.nio.charset.MalformedInputException",
                        format!("Input length = {length}"),
                    ));
                }
                units.push(0xfffd);
                at += length;
            }
        }
    }
    Ok(units)
}

/// One step of the decoder.
enum Decoded {
    /// Consumed this many bytes and produced these units.
    Units(usize, DecodedUnits),
    /// A malformed sequence of this many bytes.
    Malformed(usize),
}

/// One or two UTF-16 units.
struct DecodedUnits {
    units: [u16; 2],
    count: usize,
}

impl DecodedUnits {
    fn as_slice(&self) -> &[u16] {
        &self.units[..self.count]
    }
}

const fn is_continuation(byte: u8) -> bool {
    byte & 0xc0 == 0x80
}

fn decode_one(bytes: &[u8], at: usize) -> Decoded {
    let lead = bytes[at];
    let remaining = bytes.len() - at;
    let one = |unit: u16| DecodedUnits {
        units: [unit, 0],
        count: 1,
    };
    match lead {
        0x00..=0x7f => Decoded::Units(1, one(u16::from(lead))),
        0xc2..=0xdf => {
            if remaining < 2 {
                return Decoded::Malformed(remaining);
            }
            if !is_continuation(bytes[at + 1]) {
                return Decoded::Malformed(1);
            }
            let unit = (u16::from(lead & 0x1f) << 6) | u16::from(bytes[at + 1] & 0x3f);
            Decoded::Units(2, one(unit))
        }
        0xe0..=0xef => decode_three(bytes, at),
        0xf0..=0xf7 => decode_four(bytes, at),
        _ => Decoded::Malformed(1),
    }
}

/// `isMalformed3_2`: an overlong `E0` or a second byte that does not
/// continue.
const fn is_malformed_three_second(lead: u8, second: u8) -> bool {
    (lead == 0xe0 && second & 0xe0 == 0x80) || !is_continuation(second)
}

fn decode_three(bytes: &[u8], at: usize) -> Decoded {
    let lead = bytes[at];
    let remaining = bytes.len() - at;
    if remaining < 3 {
        if remaining > 1 && is_malformed_three_second(lead, bytes[at + 1]) {
            return Decoded::Malformed(1);
        }
        return Decoded::Malformed(remaining);
    }
    let (second, third) = (bytes[at + 1], bytes[at + 2]);
    if is_malformed_three_second(lead, second) {
        return Decoded::Malformed(1);
    }
    if !is_continuation(third) {
        return Decoded::Malformed(2);
    }
    let unit =
        (u16::from(lead & 0x0f) << 12) | (u16::from(second & 0x3f) << 6) | u16::from(third & 0x3f);
    if (0xd800..0xe000).contains(&unit) {
        return Decoded::Malformed(3);
    }
    Decoded::Units(
        3,
        DecodedUnits {
            units: [unit, 0],
            count: 1,
        },
    )
}

/// `isMalformed4_2`: a second byte outside what the lead allows.
const fn is_malformed_four_second(lead: u8, second: u8) -> bool {
    (lead == 0xf0 && (second < 0x90 || second > 0xbf))
        || (lead == 0xf4 && second & 0xf0 != 0x80)
        || !is_continuation(second)
}

fn decode_four(bytes: &[u8], at: usize) -> Decoded {
    let lead = bytes[at];
    let remaining = bytes.len() - at;
    if remaining < 4 {
        if lead > 0xf4 || (remaining > 1 && is_malformed_four_second(lead, bytes[at + 1])) {
            return Decoded::Malformed(1);
        }
        if remaining > 2 && !is_continuation(bytes[at + 2]) {
            return Decoded::Malformed(2);
        }
        return Decoded::Malformed(remaining);
    }
    let (second, third, fourth) = (bytes[at + 1], bytes[at + 2], bytes[at + 3]);
    let point = (u32::from(lead & 0x07) << 18)
        | (u32::from(second & 0x3f) << 12)
        | (u32::from(third & 0x3f) << 6)
        | u32::from(fourth & 0x3f);
    let well_formed = is_continuation(second)
        && is_continuation(third)
        && is_continuation(fourth)
        && (0x1_0000..=0x10_ffff).contains(&point);
    if !well_formed {
        // `malformedN(src, 4)`.
        if lead > 0xf4 || is_malformed_four_second(lead, second) {
            return Decoded::Malformed(1);
        }
        if !is_continuation(third) {
            return Decoded::Malformed(2);
        }
        return Decoded::Malformed(3);
    }
    let offset = point - 0x1_0000;
    Decoded::Units(
        4,
        DecodedUnits {
            units: [
                0xd800 + (offset >> 10) as u16,
                0xdc00 + (offset & 0x3ff) as u16,
            ],
            count: 2,
        },
    )
}

/// `BufferedReader.readLine()` over the whole text: lines split at `\n`,
/// `\r` or `\r\n`, without the terminators, and no empty line after a
/// final terminator.
pub(crate) fn read_lines(units: &[u16]) -> Vec<Vec<u16>> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut at = 0;
    while at < units.len() {
        match units[at] {
            0x0a => {
                lines.push(units[start..at].to_vec());
                at += 1;
                start = at;
            }
            0x0d => {
                lines.push(units[start..at].to_vec());
                at += 1;
                if at < units.len() && units[at] == 0x0a {
                    at += 1;
                }
                start = at;
            }
            _ => at += 1,
        }
    }
    if start < units.len() {
        lines.push(units[start..].to_vec());
    }
    lines
}

/// `WordlistLoader.getLines(stream, UTF_8)`: strict decoding, a leading BOM
/// dropped from the first kept line, `#` comments and blank lines skipped,
/// every line trimmed.
pub(crate) fn get_lines(bytes: &[u8]) -> Result<Vec<Vec<u16>>, JavaException> {
    let units = decode_utf8(bytes, MalformedInput::Report)?;
    let mut lines: Vec<Vec<u16>> = Vec::new();
    for mut word in read_lines(&units) {
        if lines.is_empty() && word.first() == Some(&0xfeff) {
            word.remove(0);
        }
        if word.first() == Some(&u16::from(b'#')) {
            continue;
        }
        let trimmed = super::java::trim(&word);
        if trimmed.is_empty() {
            continue;
        }
        lines.push(trimmed.to_vec());
    }
    Ok(lines)
}

/// Every non-class file of the `oak-lucene` 1.90.0 bundle — Lucene's
/// stop-word lists and stemmer tables, the DTDs, `META-INF` — which a
/// class-path lookup reaches.
const CLASSPATH: &[(&str, &[u8])] = &include!("data/classpath.rs");

/// A non-class file of the `oak-lucene` bundle, by its entry name.
pub(crate) fn classpath_resource(name: &str) -> Option<&'static [u8]> {
    CLASSPATH
        .iter()
        .find(|(path, _)| *path == name)
        .map(|(_, bytes)| *bytes)
}

/// `ClasspathResourceLoader.openResource` with the bundle's class loader:
/// what the image's `OSGi` framework resolves the name to, or Java's
/// "Resource not found".
pub(crate) fn open_classpath_resource(name: &str) -> AnalysisResult<Vec<u8>> {
    match super::osgi::resource(name) {
        Some(bytes) => Ok(bytes.to_vec()),
        None => Err(JavaException::io(format!("Resource not found: {name}")).into()),
    }
}

/// The loader Oak hands a `ResourceLoaderAware` factory: the factory's own
/// node first, the class path second.
pub(crate) struct ResourceLoader<'node> {
    node: &'node AnalyzerNode,
}

impl<'node> ResourceLoader<'node> {
    /// The loader for the factory configured by `node`.
    pub(crate) fn new(node: &'node AnalyzerNode) -> Self {
        Self { node }
    }

    /// `NodeStateResourceLoader.openResource`.
    pub(crate) fn open_resource(&self, name: &str) -> AnalysisResult<Vec<u8>> {
        match self.node.child(name) {
            Some(child) => blob_of(child, name),
            None => open_classpath_resource(name),
        }
    }
}

/// `ConfigUtil.getBlob(node, name).getNewStream()`: the node's
/// `jcr:content/@jcr:data`, refused without `jcr:content` and a null blob
/// (a `NullPointerException` on reading it) without `jcr:data`.
pub(crate) fn blob_of(node: &AnalyzerNode, name: &str) -> AnalysisResult<Vec<u8>> {
    let Some(content) = node.child("jcr:content") else {
        return Err(JavaException::illegal_argument(format!(
            "Was expecting to find jcr:content node to read resource {name}"
        ))
        .into());
    };
    match content.property("jcr:data") {
        None => Err(JavaException::null_pointer().into()),
        Some(PropertyValue::Binary(bytes)) => Ok(bytes.clone()),
        Some(PropertyValue::String(text)) => Ok(text.as_bytes().to_vec()),
        Some(PropertyValue::Other { as_string, .. }) => Ok(as_string.as_bytes().to_vec()),
        // `MultiPropertyState.getValue(Type.BINARY)`: `checkState(type.isArray())`.
        Some(PropertyValue::Multiple { .. }) => {
            Err(JavaException::illegal_state("Type must be an array type").into())
        }
    }
}
