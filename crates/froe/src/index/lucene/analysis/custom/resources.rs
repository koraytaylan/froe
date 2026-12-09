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
use crate::java_charset::{Availability, Charset, CoderResult};

/// What a malformed UTF-8 sequence does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MalformedInput {
    /// `CodingErrorAction.REPORT`: a `MalformedInputException`.
    Report,
    /// `CodingErrorAction.REPLACE`: one U+FFFD per malformed sequence.
    Replace,
}

/// Decodes `bytes` as JDK 21's `UTF_8` decoder does, through a stream
/// reader (`crate::java_charset`; a truncated sequence at the end is one
/// malformed sequence of all its bytes).
pub(crate) fn decode_utf8(bytes: &[u8], mode: MalformedInput) -> Result<Vec<u16>, JavaException> {
    let utf8 = Charset::for_name("UTF-8").expect("the image's JDK has UTF-8");
    match mode {
        MalformedInput::Replace => Ok(utf8.decode(bytes, Availability::Remaining)),
        MalformedInput::Report => utf8
            .decode_reporting(bytes, Availability::Remaining)
            .map_err(|error| {
                let (CoderResult::Malformed(length) | CoderResult::Unmappable(length)) = error
                else {
                    unreachable!("a reader throws only for an error")
                };
                JavaException::new(
                    "java.nio.charset.MalformedInputException",
                    format!("Input length = {length}"),
                )
            }),
    }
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
