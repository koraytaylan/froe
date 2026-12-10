//! The JDK decoders the parsers name.
//!
//! Tika's parsers decode bytes through `java.nio.charset` decoders set to
//! `CodingErrorAction.REPLACE`. froe ports the JDK's charsets in
//! `crate::java_charset`. A parser that names its charset in its own code
//! (a constant, or a table entry) decodes with `decode_fixed`: the image's
//! JDK has every such charset, which the tests below check name by name, so
//! no input reaches a missing one. [`JavaCharsets`] is the seam for the
//! remaining parsers; its production implementation is
//! [`crate::java_charset::JdkCharsets`].

use crate::java_charset::Charset;

/// The image's JDK charsets, as a parser uses them.
pub trait JavaCharsets {
    /// Decodes `bytes` completely — `CharsetDecoder.decode` with
    /// `endOfInput` set and a final `flush`, malformed and unmappable input
    /// replaced — with the charset whose canonical name is `name`, to UTF-16
    /// code units. `None` when froe does not have that charset.
    fn decode(&self, name: &str, bytes: &[u8]) -> Option<Vec<u16>>;
}

/// `new String(bytes, charset)` (a `REPLACE` decoder over the complete
/// input) with the charset whose canonical name in the image's JDK is
/// `name`, a name the parser fixes in its code.
pub(crate) fn decode_fixed(name: &'static str, bytes: &[u8]) -> Vec<u16> {
    Charset::fixed(name).decode_complete(bytes)
}

#[cfg(test)]
mod tests {
    use crate::java_charset::Charset;

    /// The names parsers pass to [`super::decode_fixed`] as constants.
    const CONSTANT_NAMES: &[&str] = &[
        "US-ASCII",
        "ISO-8859-1",
        "UTF-8",
        "UTF-16",
        "UTF-16BE",
        "UTF-16LE",
        "windows-1252",
    ];

    /// Whether `name` is the canonical name of a charset of the image.
    fn is_canonical(name: &str) -> bool {
        Charset::for_name(name).is_some_and(|charset| charset.name() == name)
    }

    #[test]
    fn every_fixed_name_is_a_canonical_charset_of_the_image() {
        for name in CONSTANT_NAMES {
            assert!(is_canonical(name), "{name}");
        }
        for number in -1..=70_000 {
            for name in [
                crate::tika::rtf::font_charset_name(number),
                crate::tika::rtf::ansi_code_page_name(number),
            ]
            .into_iter()
            .flatten()
            {
                assert!(is_canonical(name), "{number}: {name}");
            }
        }
        // What `HtmlEncodingDetector` resolves a `<meta charset>` to (MIF).
        for (_, name) in crate::tika::htmlcharset::SUPPORTED {
            assert!(is_canonical(name), "{name}");
        }
    }

    #[test]
    fn decodes_as_the_jdk_does() {
        assert_eq!(
            super::decode_fixed("UTF-8", b"a\xffb\xe2\x82"),
            [0x61, 0xFFFD, 0x62, 0xFFFD]
        );
        assert_eq!(
            super::decode_fixed("windows-1252", b"\x80\x81"),
            [0x20AC, 0xFFFD]
        );
    }
}
