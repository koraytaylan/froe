//! `org.apache.lucene.util.Version` as 4.7.2 knows it.
//!
//! Oak passes every factory a `luceneMatchVersion` — the definition's own
//! when it sets one, `LUCENE_47` otherwise — and several filters and
//! analyzers branch on it. `Version.parseLeniently` upper-cases the text,
//! rewrites a bare `d.d` into `LUCENE_dd`, and takes the enum constant of
//! that exact name.

use std::fmt;

/// A `Version` constant, in declaration order: `onOrAfter` is `>=`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MatchVersion {
    /// `LUCENE_30`.
    Lucene30,
    /// `LUCENE_31`.
    Lucene31,
    /// `LUCENE_32`.
    Lucene32,
    /// `LUCENE_33`.
    Lucene33,
    /// `LUCENE_34`.
    Lucene34,
    /// `LUCENE_35`.
    Lucene35,
    /// `LUCENE_36`.
    Lucene36,
    /// `LUCENE_40`.
    Lucene40,
    /// `LUCENE_41`.
    Lucene41,
    /// `LUCENE_42`.
    Lucene42,
    /// `LUCENE_43`.
    Lucene43,
    /// `LUCENE_44`.
    Lucene44,
    /// `LUCENE_45`.
    Lucene45,
    /// `LUCENE_46`.
    Lucene46,
    /// `LUCENE_47`, Oak's `LuceneIndexConstants.VERSION`.
    Lucene47,
    /// `LUCENE_CURRENT`, after every other constant.
    Current,
}

/// Every constant with its name, in order.
const NAMES: [(MatchVersion, &str); 16] = [
    (MatchVersion::Lucene30, "LUCENE_30"),
    (MatchVersion::Lucene31, "LUCENE_31"),
    (MatchVersion::Lucene32, "LUCENE_32"),
    (MatchVersion::Lucene33, "LUCENE_33"),
    (MatchVersion::Lucene34, "LUCENE_34"),
    (MatchVersion::Lucene35, "LUCENE_35"),
    (MatchVersion::Lucene36, "LUCENE_36"),
    (MatchVersion::Lucene40, "LUCENE_40"),
    (MatchVersion::Lucene41, "LUCENE_41"),
    (MatchVersion::Lucene42, "LUCENE_42"),
    (MatchVersion::Lucene43, "LUCENE_43"),
    (MatchVersion::Lucene44, "LUCENE_44"),
    (MatchVersion::Lucene45, "LUCENE_45"),
    (MatchVersion::Lucene46, "LUCENE_46"),
    (MatchVersion::Lucene47, "LUCENE_47"),
    (MatchVersion::Current, "LUCENE_CURRENT"),
];

impl MatchVersion {
    /// `Version.parseLeniently`: `None` where Java's `valueOf` throws.
    ///
    /// The upper-casing is `toUpperCase(Locale.ROOT)`; only ASCII is
    /// folded here because no other character upper-cases into a string
    /// that names a constant.
    #[must_use]
    pub fn parse_leniently(text: &str) -> Option<Self> {
        let upper = text.to_ascii_uppercase();
        let bytes = upper.as_bytes();
        let rewritten = if bytes.len() == 3
            && bytes[0].is_ascii_digit()
            && bytes[1] == b'.'
            && bytes[2].is_ascii_digit()
        {
            format!("LUCENE_{}{}", char::from(bytes[0]), char::from(bytes[2]))
        } else {
            upper
        };
        NAMES
            .iter()
            .find(|(_, name)| *name == rewritten)
            .map(|(version, _)| *version)
    }

    /// `Version.onOrAfter`.
    #[must_use]
    pub fn on_or_after(self, other: Self) -> bool {
        self >= other
    }

    /// The constant's name, as `toString()` gives it.
    #[must_use]
    pub fn name(self) -> &'static str {
        NAMES
            .iter()
            .find(|(version, _)| *version == self)
            .map_or("LUCENE_CURRENT", |(_, name)| *name)
    }
}

impl fmt::Display for MatchVersion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::MatchVersion;

    #[test]
    fn parses_dotted_and_named_forms() {
        assert_eq!(
            MatchVersion::parse_leniently("4.7"),
            Some(MatchVersion::Lucene47)
        );
        assert_eq!(
            MatchVersion::parse_leniently("lucene_31"),
            Some(MatchVersion::Lucene31)
        );
        assert_eq!(
            MatchVersion::parse_leniently("LUCENE_CURRENT"),
            Some(MatchVersion::Current)
        );
    }

    #[test]
    fn refuses_what_value_of_refuses() {
        assert_eq!(MatchVersion::parse_leniently("4.7.2"), None);
        assert_eq!(MatchVersion::parse_leniently("3.9"), None);
        assert_eq!(MatchVersion::parse_leniently(""), None);
    }
}
