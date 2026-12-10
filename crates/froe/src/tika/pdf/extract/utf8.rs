//! `new String(bytes, StandardCharsets.UTF_8)` as JDK 21 decodes it: one
//! U+FFFD per malformed unit as JDK 21's UTF-8 decoder measures it, which
//! differs from Unicode's maximal subparts for encoded surrogates and
//! truncated sequences at the end (`crate::java_charset`).

use crate::java_charset::Charset;

/// `new String(bytes, UTF_8)`. The JDK's UTF-8 decoder never yields an
/// unpaired surrogate, so the text holds exactly its units.
pub(super) fn java_utf8(bytes: &[u8]) -> String {
    let utf8 = Charset::for_name("UTF-8").expect("the image's JDK has UTF-8");
    String::from_utf16_lossy(&utf8.decode_complete(bytes))
}

#[cfg(test)]
mod tests {
    use super::java_utf8;

    #[test]
    fn malformed_units_follow_the_jdk() {
        assert_eq!(java_utf8(b"\xED\xA0\x80A"), "\u{FFFD}A");
        assert_eq!(java_utf8(b"\xED\xA0A"), "\u{FFFD}A");
        assert_eq!(java_utf8(b"A\xE1\x80"), "A\u{FFFD}");
        assert_eq!(java_utf8(b"\xF0\x80A"), "\u{FFFD}\u{FFFD}A");
        assert_eq!(java_utf8("é€😀".as_bytes()), "é€😀");
    }
}
