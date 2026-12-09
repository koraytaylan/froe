//! The `java.lang.String` operations the Hunspell reader leans on, over
//! UTF-16 units: `split("\\s+")` and `split(",")`, `readLine`, `trim`,
//! `toLowerCase(Locale.ROOT)`, and `CharArrayMap`'s case folding.

use crate::index::lucene::analysis::language::MatchVersion;
use crate::index::lucene::analysis::language::stemmers::jvm::lower_case_with_locale;
use crate::index::lucene::analysis::language::words::lower_case_code_points;
use crate::index::lucene::analysis::unicode::to_lower_case;

/// UTF-16 units of a string literal.
#[cfg(test)]
pub(super) fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// `\s` of `java.util.regex` without flags.
fn is_space(unit: u16) -> bool {
    matches!(unit, 0x20 | 0x09 | 0x0a | 0x0b | 0x0c | 0x0d)
}

/// `String.split(regex)` with limit 0, for a separator given as runs of
/// units: the whole input when nothing matches; otherwise the pieces
/// between matches — a leading empty piece kept when the input starts with
/// a separator — with every trailing empty piece dropped.
fn split_runs(text: &[u16], separator: impl Fn(u16) -> bool, runs: bool) -> Vec<&[u16]> {
    let mut pieces = Vec::new();
    let mut start = 0;
    let mut at = 0;
    let mut matched = false;
    while at < text.len() {
        if separator(text[at]) {
            matched = true;
            pieces.push(&text[start..at]);
            at += 1;
            while runs && at < text.len() && separator(text[at]) {
                at += 1;
            }
            start = at;
        } else {
            at += 1;
        }
    }
    if !matched {
        return vec![text];
    }
    pieces.push(&text[start..]);
    while pieces.last().is_some_and(|piece| piece.is_empty()) {
        pieces.pop();
    }
    pieces
}

/// `split("\\s+")`.
pub(super) fn split_whitespace(text: &[u16]) -> Vec<&[u16]> {
    split_runs(text, is_space, true)
}

/// `split(",")`.
pub(super) fn split_commas(text: &[u16]) -> Vec<&[u16]> {
    split_runs(text, |unit| unit == u16::from(b','), false)
}

/// `BufferedReader.readLine` over a decoded stream.
pub(super) fn read_lines(text: &[u16]) -> Vec<&[u16]> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut at = 0;
    while at < text.len() {
        match text[at] {
            0x0a => {
                lines.push(&text[start..at]);
                at += 1;
                start = at;
            }
            0x0d => {
                lines.push(&text[start..at]);
                at += 1;
                if text.get(at) == Some(&0x0a) {
                    at += 1;
                }
                start = at;
            }
            _ => at += 1,
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// `String.trim`.
pub(super) fn trim(text: &[u16]) -> &[u16] {
    let start = text
        .iter()
        .position(|&unit| unit > 0x20)
        .unwrap_or(text.len());
    let end = text
        .iter()
        .rposition(|&unit| unit > 0x20)
        .map_or(start, |last| last + 1);
    &text[start..end]
}

/// `startsWith` over units and an ASCII prefix.
pub(super) fn starts_with(text: &[u16], prefix: &str) -> bool {
    text.len() >= prefix.len()
        && text
            .iter()
            .zip(prefix.bytes())
            .all(|(&unit, byte)| unit == u16::from(byte))
}

/// Whether the units spell an ASCII string exactly.
pub(super) fn equals(text: &[u16], ascii: &str) -> bool {
    text.len() == ascii.len() && starts_with(text, ascii)
}

/// `CharArrayMap`'s folding for an ignore-case map of this version: per
/// code point from `LUCENE_31`, per `char` before.
pub(super) fn fold(text: &[u16], version: MatchVersion) -> Vec<u16> {
    if version.on_or_after(MatchVersion::Lucene31) {
        lower_case_code_points(text)
    } else {
        text.iter()
            .map(|&unit| to_lower_case(u32::from(unit)) as u16)
            .collect()
    }
}

/// `String.toLowerCase(Locale.ROOT)`: `Character.toLowerCase` per code
/// point, except `İ` (`i` and a combining dot above) and a final-cased
/// capital sigma (`ς`). The root locale has no language-specific casing
/// and the same word-break rules as the stemmers' locales, so this is the
/// stemmers' port of the JVM's lower-casing, word `BreakIterator` and all.
pub(super) fn to_lower_case_root(text: &[u16]) -> Vec<u16> {
    lower_case_with_locale(text)
}

#[cfg(test)]
mod tests {
    use super::{read_lines, split_commas, split_whitespace, to_lower_case_root, trim, units};

    fn strings(pieces: &[&[u16]]) -> Vec<String> {
        pieces
            .iter()
            .map(|piece| String::from_utf16_lossy(piece))
            .collect()
    }

    #[test]
    fn whitespace_split_keeps_a_leading_empty_piece() {
        assert_eq!(
            strings(&split_whitespace(&units("  SFX A  0 s ."))),
            ["", "SFX", "A", "0", "s", "."]
        );
        assert_eq!(strings(&split_whitespace(&units("a b  "))), ["a", "b"]);
        assert!(split_whitespace(&units("   ")).is_empty());
        assert_eq!(strings(&split_whitespace(&units(""))), [""]);
    }

    #[test]
    fn comma_split_drops_trailing_empties() {
        assert_eq!(strings(&split_commas(&units("1,,2,,"))), ["1", "", "2"]);
        assert!(split_commas(&units(",")).is_empty());
    }

    #[test]
    fn lines_and_trim_follow_java() {
        assert_eq!(strings(&read_lines(&units("a\r\nb\rc\n"))), ["a", "b", "c"]);
        assert_eq!(String::from_utf16_lossy(trim(&units("\u{1} x \t"))), "x");
    }

    #[test]
    fn root_lower_case_specials() {
        assert_eq!(
            String::from_utf16_lossy(&to_lower_case_root(&units("İSTANBUL"))),
            "i\u{307}stanbul"
        );
        assert_eq!(
            String::from_utf16_lossy(&to_lower_case_root(&units("ΟΔΟΣ"))),
            "οδος"
        );
        assert_eq!(
            String::from_utf16_lossy(&to_lower_case_root(&units("Σ"))),
            "σ"
        );
    }
}
