//! What the old stemmers ask of the running JVM.
//!
//! `GermanStemmer`, `FrenchStemmer`, `DutchStemmer` and `BrazilianStemmer`
//! test `Character.isLetter(char)` (and the French one
//! `Character.isUpperCase(char)`), and lower-case the whole term with
//! `String.toLowerCase(Locale)`; `FrenchLightStemmer` tests
//! `Character.isLetter(char)` too. Those answers are the JVM's Unicode, not
//! Lucene's, so they come from the pinned image's own JDK 21.0.10:
//! `data/jvm-characters.tsv` was written there by
//! `tests/fixtures/lucene-language/stemmers/StemmersJudge.java`.
//!
//! `String.toLowerCase(Locale)` for a locale that is not Turkish, Azeri or
//! Lithuanian — the stemmers use `de_DE`, `fr_FR`, `nl_NL` and `pt_BR` —
//! is `Character.toLowerCase(int)` per code point except for two code
//! points `ConditionalSpecialCasing` handles: `İ` (U+0130) becomes `i`
//! and a combining dot above, and `Σ` (U+03A3) becomes the final `ς` when
//! it is *final-cased* — a cased letter before it and none after it
//! within the word, the word's bounds being whatever the JVM's word
//! `BreakIterator` answers ([`super::word_breaks`]).

use std::sync::LazyLock;

use super::word_breaks::WordBreaks;
use crate::index::lucene::analysis::code_point_at;
use crate::index::lucene::analysis::language::words::push_code_point;
use crate::index::lucene::analysis::unicode::to_lower_case;

/// The three tables, as sorted inclusive ranges.
struct Tables {
    letter: Vec<(u32, u32)>,
    upper: Vec<(u32, u32)>,
    cased: Vec<(u32, u32)>,
}

static TABLES: LazyLock<Tables> = LazyLock::new(|| {
    let mut tables = Tables {
        letter: Vec::new(),
        upper: Vec::new(),
        cased: Vec::new(),
    };
    for line in include_str!("data/jvm-characters.tsv").lines() {
        if line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        let range = (
            u32::from_str_radix(fields[1], 16).expect("a hex start"),
            u32::from_str_radix(fields[2], 16).expect("a hex end"),
        );
        match fields[0] {
            "letter" => tables.letter.push(range),
            "upper" => tables.upper.push(range),
            "cased" => tables.cased.push(range),
            other => panic!("unknown table {other}"),
        }
    }
    tables
});

fn contains(ranges: &[(u32, u32)], point: u32) -> bool {
    let at = ranges.partition_point(|(_, last)| *last < point);
    at < ranges.len() && ranges[at].0 <= point
}

/// `Character.isLetter(char)`: a surrogate is never a letter.
pub(super) fn is_letter(unit: u16) -> bool {
    contains(&TABLES.letter, u32::from(unit))
}

/// `Character.isUpperCase(char)`.
pub(super) fn is_upper_case(unit: u16) -> bool {
    contains(&TABLES.upper, u32::from(unit))
}

/// `ConditionalSpecialCasing.isCased(int)`.
fn is_cased(point: u32) -> bool {
    contains(&TABLES.cased, point)
}

/// `String.toLowerCase(Locale)` for a locale without language-specific
/// casing rules.
pub(crate) fn lower_case_with_locale(term: &[u16]) -> Vec<u16> {
    let mut lowered = Vec::with_capacity(term.len());
    let mut at = 0;
    while at < term.len() {
        let (point, width) = code_point_at(term, at);
        match point {
            0x03a3 if is_final_cased(term, at) => lowered.push(0x03c2),
            0x0130 => lowered.extend([0x0069, 0x0307]),
            _ => push_code_point(&mut lowered, to_lower_case(point)),
        }
        at += width;
    }
    lowered
}

/// `ConditionalSpecialCasing.isFinalCased`: walking back from the sigma
/// to a word boundary there is a cased code point, and walking forward to
/// the next boundary there is none. The boundaries come from one iterator,
/// asked in Java's order, because its answers depend on what it was asked
/// before.
fn is_final_cased(text: &[u16], index: usize) -> bool {
    let mut breaks = WordBreaks::new(text);
    let mut at = index;
    while !breaks.is_boundary(at) {
        let (point, width) = code_point_before(text, at);
        if is_cased(point) {
            let mut after = index + code_point_at(text, index).1;
            while after < text.len() && !breaks.is_boundary(after) {
                let (point, width) = code_point_at(text, after);
                if is_cased(point) {
                    return false;
                }
                after += width;
            }
            return true;
        }
        at -= width;
    }
    false
}

/// `String.codePointBefore`: the code point ending just before `at`, and
/// its width; a lone surrogate stands for itself.
fn code_point_before(text: &[u16], at: usize) -> (u32, usize) {
    let low = text[at - 1];
    if at >= 2 && (0xdc00..=0xdfff).contains(&low) && (0xd800..=0xdbff).contains(&text[at - 2]) {
        return code_point_at(text, at - 2);
    }
    (u32::from(low), 1)
}

#[cfg(test)]
mod tests {
    use super::{is_letter, is_upper_case, lower_case_with_locale};

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn letters_and_upper_case_follow_the_jvm() {
        assert!(is_letter(u16::from(b'a')));
        assert!(!is_letter(u16::from(b'1')));
        assert!(!is_letter(0xd800));
        assert!(is_upper_case(u16::from(b'A')));
        assert!(!is_upper_case(u16::from(b'a')));
    }

    #[test]
    fn sigma_is_final_only_after_a_cased_letter_and_at_the_end() {
        assert_eq!(lower_case_with_locale(&units("ΟΔΟΣ")), units("οδος"));
        assert_eq!(lower_case_with_locale(&units("ΣΑ")), units("σα"));
        assert_eq!(lower_case_with_locale(&units("Σ")), units("σ"));
    }

    #[test]
    fn dotted_capital_i_grows_by_a_combining_dot() {
        assert_eq!(lower_case_with_locale(&units("İ")), units("i\u{307}"));
    }
}
