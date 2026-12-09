//! `org.apache.lucene.util.Version` of Lucene 4.7.2: the `luceneMatchVersion`
//! a factory is built for, which selects between generations of several
//! components' behaviour.

use super::error::JavaException;

/// The constants of Lucene 4.7.2's `Version` enum, in declaration order —
/// `onOrAfter` compares ordinals.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Version {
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
    /// `LUCENE_47`, which is what Oak's `LuceneIndexConstants.VERSION` is.
    Lucene47,
    /// `LUCENE_CURRENT`, the deprecated alias that sorts after every release.
    LuceneCurrent,
}

const NAMES: [(Version, &str); 16] = [
    (Version::Lucene30, "LUCENE_30"),
    (Version::Lucene31, "LUCENE_31"),
    (Version::Lucene32, "LUCENE_32"),
    (Version::Lucene33, "LUCENE_33"),
    (Version::Lucene34, "LUCENE_34"),
    (Version::Lucene35, "LUCENE_35"),
    (Version::Lucene36, "LUCENE_36"),
    (Version::Lucene40, "LUCENE_40"),
    (Version::Lucene41, "LUCENE_41"),
    (Version::Lucene42, "LUCENE_42"),
    (Version::Lucene43, "LUCENE_43"),
    (Version::Lucene44, "LUCENE_44"),
    (Version::Lucene45, "LUCENE_45"),
    (Version::Lucene46, "LUCENE_46"),
    (Version::Lucene47, "LUCENE_47"),
    (Version::LuceneCurrent, "LUCENE_CURRENT"),
];

impl Version {
    /// `onOrAfter`.
    #[must_use]
    pub fn on_or_after(self, other: Self) -> bool {
        self >= other
    }

    /// The constant's name, which is what `toString()` gives and what Oak
    /// passes back to every factory as its `luceneMatchVersion` argument.
    #[must_use]
    pub fn name(self) -> &'static str {
        NAMES
            .iter()
            .find(|(version, _)| *version == self)
            .map_or("LUCENE_CURRENT", |(_, name)| name)
    }

    /// `Version.parseLeniently`: upper-cased with `Locale.ROOT`, a bare
    /// `d.d` rewritten to `LUCENE_dd`, then `valueOf`.
    pub fn parse_leniently(text: &str) -> Result<Self, JavaException> {
        let upper = text.to_uppercase();
        let rewritten = rewrite_bare_version(&upper);
        NAMES
            .iter()
            .find(|(_, name)| *name == rewritten)
            .map(|(version, _)| *version)
            .ok_or_else(|| {
                JavaException::illegal_argument(format!(
                    "No enum constant org.apache.lucene.util.Version.{rewritten}"
                ))
            })
    }
}

/// `replaceFirst("^(\\d)\\.(\\d)$", "LUCENE_$1$2")`. Java's `$` also
/// matches before a final line terminator, which is kept.
fn rewrite_bare_version(text: &str) -> String {
    let units: Vec<char> = text.chars().collect();
    let is_digit = |character: char| character.is_ascii_digit();
    if units.len() >= 3 && is_digit(units[0]) && units[1] == '.' && is_digit(units[2]) {
        let rest: String = units[3..].iter().collect();
        if rest.is_empty() || is_final_line_terminator(&rest) {
            return format!("LUCENE_{}{}{rest}", units[0], units[2]);
        }
    }
    text.to_owned()
}

/// Whether `rest` is exactly one line terminator, as `$` without
/// `MULTILINE` accepts before the end of input.
fn is_final_line_terminator(rest: &str) -> bool {
    matches!(
        rest,
        "\n" | "\r\n" | "\r" | "\u{0085}" | "\u{2028}" | "\u{2029}"
    )
}
