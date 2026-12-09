//! The JDK decoders the parsers name.
//!
//! Tika's parsers decode bytes through `java.nio.charset` decoders set to
//! `CodingErrorAction.REPLACE`. froe ports the JDK's charsets in
//! `crate::java_charset`; the parsers reach them only through
//! [`JavaCharsets`], so they need nothing but the canonical name
//! (`Charset.name()`) of the charset the image's JDK 21 resolves. The
//! production implementation is [`crate::java_charset::JdkCharsets`]; the
//! seam stays for tests that need no charsets at all.

/// The image's JDK charsets, as a parser uses them.
pub trait JavaCharsets {
    /// Decodes `bytes` completely — `CharsetDecoder.decode` with
    /// `endOfInput` set and a final `flush`, malformed and unmappable input
    /// replaced — with the charset whose canonical name is `name`, to UTF-16
    /// code units. `None` when froe does not have that charset.
    fn decode(&self, name: &str, bytes: &[u8]) -> Option<Vec<u16>>;
}
