//! The text a parse answers, as the Java `String` Oak indexes holds it.

use std::fmt;

/// A Java `String`: UTF-16 code units, which may hold an unpaired
/// surrogate (a write limit that splits a surrogate pair leaves one at the
/// end). It compares equal to Rust strings with the same units, and
/// converts to one where it holds no unpaired surrogate.
#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub struct JavaString(Vec<u16>);

impl JavaString {
    /// The string of `units`.
    #[must_use]
    pub fn from_units(units: Vec<u16>) -> Self {
        Self(units)
    }

    /// The UTF-16 code units.
    #[must_use]
    pub fn units(&self) -> &[u16] {
        &self.0
    }

    /// The UTF-16 code units, owned.
    #[must_use]
    pub fn into_units(self) -> Vec<u16> {
        self.0
    }

    /// The Rust string with the same units, `None` when an unpaired
    /// surrogate has none.
    #[must_use]
    pub fn to_rust_string(&self) -> Option<String> {
        String::from_utf16(&self.0).ok()
    }

    /// The Rust string with each unpaired surrogate replaced by U+FFFD.
    #[must_use]
    pub fn to_string_lossy(&self) -> String {
        String::from_utf16_lossy(&self.0)
    }

    /// The number of UTF-16 code units (`String.length`).
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the string holds no unit.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn equals(&self, other: &str) -> bool {
        self.0.iter().copied().eq(other.encode_utf16())
    }
}

impl fmt::Debug for JavaString {
    /// As `str`'s `Debug`, with an unpaired surrogate as `\u{d800}`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("\"")?;
        for decoded in char::decode_utf16(self.0.iter().copied()) {
            match decoded {
                Ok(character) => write!(formatter, "{}", character.escape_debug())?,
                Err(error) => write!(formatter, "\\u{{{:x}}}", error.unpaired_surrogate())?,
            }
        }
        formatter.write_str("\"")
    }
}

impl From<&str> for JavaString {
    fn from(text: &str) -> Self {
        Self(text.encode_utf16().collect())
    }
}

impl From<String> for JavaString {
    fn from(text: String) -> Self {
        Self::from(text.as_str())
    }
}

impl PartialEq<str> for JavaString {
    fn eq(&self, other: &str) -> bool {
        self.equals(other)
    }
}

impl PartialEq<&str> for JavaString {
    fn eq(&self, other: &&str) -> bool {
        self.equals(other)
    }
}

impl PartialEq<String> for JavaString {
    fn eq(&self, other: &String) -> bool {
        self.equals(other)
    }
}

impl PartialEq<JavaString> for str {
    fn eq(&self, other: &JavaString) -> bool {
        other.equals(self)
    }
}

impl PartialEq<JavaString> for &str {
    fn eq(&self, other: &JavaString) -> bool {
        other.equals(self)
    }
}

impl PartialEq<JavaString> for String {
    fn eq(&self, other: &JavaString) -> bool {
        other.equals(self)
    }
}

#[cfg(test)]
mod tests {
    use super::JavaString;

    #[test]
    fn a_lone_surrogate_is_kept_and_shown() {
        let text = JavaString::from_units(vec![0x61, 0xD83D]);
        assert_eq!(text.len(), 2);
        assert_eq!(text.to_rust_string(), None);
        assert_eq!(text.to_string_lossy(), "a\u{FFFD}");
        assert_eq!(format!("{text:?}"), "\"a\\u{d83d}\"");
        assert_ne!(text, "a");
        assert_eq!(JavaString::from("a\u{1F600}\n"), "a\u{1F600}\n");
    }
}
