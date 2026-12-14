//! The European normalizers and lower-casers: German normalization, the
//! two Scandinavian filters, the Greek, Irish and Turkish lower-casers,
//! and elision.
//!
//! The lower-casers call `Character.toLowerCase` — per code point for
//! Greek (from `LUCENE_31`) and Turkish, per `char` for Irish — through
//! the image JVM's own table, and write the result back over the same
//! number of units: no lower-case mapping crosses the BMP boundary.

use super::super::TermSet;
use super::super::words::push_code_point;
use super::categories::{Category, category};
use crate::index::lucene::analysis::code_point_at;
use crate::index::lucene::analysis::unicode::to_lower_case;

/// `GermanNormalizationFilter`'s three states.
#[derive(Clone, Copy, PartialEq, Eq)]
enum German {
    /// Ordinary.
    Ordinary,
    /// Stops a `u` from entering the umlaut state.
    Vowel,
    /// After `a`, `o` or a first `u`: an `e` here is deleted.
    Umlaut,
}

/// `GermanNormalizationFilter`: umlauts folded, `ß` to `ss`, and the `e`
/// of `ae`, `oe`, `ue` deleted.
pub(crate) fn normalize_german(term: &mut Vec<u16>) {
    let mut out = Vec::with_capacity(term.len());
    let mut state = German::Ordinary;
    for &unit in term.iter() {
        match char::from_u32(u32::from(unit)) {
            Some('a' | 'o') => {
                out.push(unit);
                state = German::Umlaut;
            }
            Some('u') => {
                out.push(unit);
                state = if state == German::Ordinary {
                    German::Umlaut
                } else {
                    German::Vowel
                };
            }
            Some('e') => {
                if state != German::Umlaut {
                    out.push(unit);
                }
                state = German::Vowel;
            }
            Some('i' | 'q' | 'y') => {
                out.push(unit);
                state = German::Vowel;
            }
            Some('ä') => {
                out.push(u16::from(b'a'));
                state = German::Vowel;
            }
            Some('ö') => {
                out.push(u16::from(b'o'));
                state = German::Vowel;
            }
            Some('ü') => {
                out.push(u16::from(b'u'));
                state = German::Vowel;
            }
            Some('ß') => {
                out.push(u16::from(b's'));
                out.push(u16::from(b's'));
                state = German::Ordinary;
            }
            _ => {
                out.push(unit);
                state = German::Ordinary;
            }
        }
    }
    *term = out;
}

/// Whether a unit is `a` or `A`.
fn is_a(unit: u16) -> bool {
    unit == u16::from(b'a') || unit == u16::from(b'A')
}

/// Whether a unit is `e` or `E`.
fn is_e(unit: u16) -> bool {
    unit == u16::from(b'e') || unit == u16::from(b'E')
}

/// Whether a unit is `o` or `O`.
fn is_o(unit: u16) -> bool {
    unit == u16::from(b'o') || unit == u16::from(b'O')
}

/// `ScandinavianFoldingFilter`: `åäæ`/`ÅÄÆ` to `a`/`A`, `øö`/`ØÖ` to
/// `o`/`O`, and the second vowel of `aa`, `ae`, `ao`, `oe`, `oo` deleted.
pub(crate) fn fold_scandinavian(term: &mut Vec<u16>) {
    let mut read = 0;
    let mut write = 0;
    while read < term.len() {
        let unit = term[read];
        match unit {
            0xe4..=0xe6 => term[write] = u16::from(b'a'),
            0xc4..=0xc6 => term[write] = u16::from(b'A'),
            0xf8 | 0xf6 => term[write] = u16::from(b'o'),
            0xd8 | 0xd6 => term[write] = u16::from(b'O'),
            _ => {
                term[write] = unit;
                if read + 1 < term.len() {
                    let next = term[read + 1];
                    let folds = (is_a(unit) && (is_a(next) || is_e(next) || is_o(next)))
                        || (is_o(unit) && (is_e(next) || is_o(next)));
                    if folds {
                        read += 1;
                    }
                }
            }
        }
        write += 1;
        read += 1;
    }
    term.truncate(write);
}

/// `ScandinavianNormalizationFilter`: `ä`/`Ä` to `æ`/`Æ`, `ö`/`Ö` to
/// `ø`/`Ø`, and `aa`/`ao`, `ae`, `oe`/`oo` contracted to `å`, `æ`, `ø`.
pub(crate) fn normalize_scandinavian(term: &mut Vec<u16>) {
    let mut read = 0;
    let mut write = 0;
    while read < term.len() {
        let unit = term[read];
        match unit {
            0xe4 => term[write] = 0xe6,
            0xc4 => term[write] = 0xc6,
            0xf6 => term[write] = 0xf8,
            0xd6 => term[write] = 0xd8,
            _ => {
                if read + 1 < term.len()
                    && let Some(contracted) = scandinavian_contraction(unit, term[read + 1])
                {
                    term[write] = contracted;
                    read += 1;
                } else {
                    term[write] = unit;
                }
            }
        }
        write += 1;
        read += 1;
    }
    term.truncate(write);
}

/// The letter a pair contracts to, in the filter's order of tests.
fn scandinavian_contraction(unit: u16, next: u16) -> Option<u16> {
    let lower = unit == u16::from(b'a') || unit == u16::from(b'o');
    let upper = unit == u16::from(b'A') || unit == u16::from(b'O');
    if !lower && !upper {
        return None;
    }
    if is_a(unit) {
        if is_a(next) || is_o(next) {
            return Some(if lower { 0xe5 } else { 0xc5 });
        }
        if is_e(next) {
            return Some(if lower { 0xe6 } else { 0xc6 });
        }
        return None;
    }
    (is_e(next) || is_o(next)).then_some(if lower { 0xf8 } else { 0xd8 })
}

/// `GreekLowerCaseFilter.lowerCase`: final sigma to sigma, accented vowels
/// to their bare lower case, reserved U+03A2 to final sigma, and the JVM's
/// own lower case for everything else.
fn greek_lower(point: u32) -> u32 {
    match point {
        0x03c2 => 0x03c3,
        0x0386 | 0x03ac => 0x03b1,
        0x0388 | 0x03ad => 0x03b5,
        0x0389 | 0x03ae => 0x03b7,
        0x038a | 0x03aa | 0x03af | 0x03ca | 0x0390 => 0x03b9,
        0x038e | 0x03ab | 0x03cd | 0x03cb | 0x03b0 => 0x03c5,
        0x038c | 0x03cc => 0x03bf,
        0x038f | 0x03ce => 0x03c9,
        0x03a2 => 0x03c2,
        _ => to_lower_case(point),
    }
}

/// `GreekLowerCaseFilter`: per code point when `code_points`, per unit
/// (the `Java4` character utilities before `LUCENE_31`) otherwise.
pub(crate) fn lower_case_greek(term: &mut Vec<u16>, code_points: bool) {
    rewrite_code_points(term, code_points, greek_lower);
}

/// `IrishLowerCaseFilter`: `n` or `t` before an upper-case vowel gains a
/// hyphen, and the rest is lower-cased per `char`.
pub(crate) fn lower_case_irish(term: &mut Vec<u16>) {
    let mut from = 0;
    if term.len() > 1
        && (term[0] == u16::from(b'n') || term[0] == u16::from(b't'))
        && is_upper_irish_vowel(term[1])
    {
        term.insert(1, u16::from(b'-'));
        from = 2;
    }
    for unit in &mut term[from..] {
        *unit = to_lower_case(u32::from(*unit)) as u16;
    }
}

/// `IrishLowerCaseFilter.isUpperVowel`: `AEIOU` and their fada forms.
fn is_upper_irish_vowel(unit: u16) -> bool {
    matches!(
        unit,
        0x41 | 0x45 | 0x49 | 0x4f | 0x55 | 0xc1 | 0xc9 | 0xcd | 0xd3 | 0xda
    )
}

/// Rewrites each code point (or each unit) through a mapping, writing the
/// result back in as many units as it takes.
fn rewrite_code_points(term: &mut Vec<u16>, code_points: bool, map: impl Fn(u32) -> u32) {
    let mut rewritten = Vec::with_capacity(term.len());
    let mut at = 0;
    while at < term.len() {
        let (point, width) = if code_points {
            code_point_at(term, at)
        } else {
            (u32::from(term[at]), 1)
        };
        push_code_point(&mut rewritten, map(point));
        at += width;
    }
    *term = rewritten;
}

/// `TurkishLowerCaseFilter`'s letters.
const CAPITAL_I: u32 = 0x49;
/// `COMBINING_DOT_ABOVE`.
const COMBINING_DOT_ABOVE: u32 = 0x0307;

/// Whether `Character.getType(point)` is `NON_SPACING_MARK`.
fn is_non_spacing_mark(point: u32) -> bool {
    category(point) == Some(Category::Mn)
}

/// `TurkishLowerCaseFilter`: `I` becomes dotless `ı` unless a combining
/// dot above follows among the non-spacing marks after it, in which case
/// it becomes `i` and the dot goes; the rest is the JVM's lower case.
pub(crate) fn lower_case_turkish(term: &mut Vec<u16>) {
    let mut out = Vec::with_capacity(term.len());
    let mut after_capital_i = false;
    let mut at = 0;
    while at < term.len() {
        let (point, width) = code_point_at(term, at);
        after_capital_i = point == CAPITAL_I || (after_capital_i && is_non_spacing_mark(point));
        if after_capital_i && point == COMBINING_DOT_ABOVE {
            at += width;
            continue;
        }
        if after_capital_i && point == CAPITAL_I {
            if is_before_dot(&term[at + 1..]) {
                out.push(u16::from(b'i'));
            } else {
                out.push(0x0131);
                after_capital_i = false;
            }
            at += 1;
            continue;
        }
        push_code_point(&mut out, to_lower_case(point));
        at += width;
    }
    *term = out;
}

/// `TurkishLowerCaseFilter.isBeforeDot`: whether a combining dot above
/// comes before the first code point that is not a non-spacing mark.
fn is_before_dot(rest: &[u16]) -> bool {
    let mut at = 0;
    while at < rest.len() {
        let (point, width) = code_point_at(rest, at);
        if !is_non_spacing_mark(point) {
            return false;
        }
        if point == COMBINING_DOT_ABOVE {
            return true;
        }
        at += width;
    }
    false
}

/// `ElisionFilter`: everything up to and including the first `'` or `’`
/// goes when what precedes it is an article.
pub(crate) fn elide(term: &mut Vec<u16>, articles: &TermSet) {
    let apostrophe = term.iter().position(|&unit| unit == 0x27 || unit == 0x2019);
    if let Some(index) = apostrophe
        && articles.contains(&term[..index])
    {
        term.drain(..=index);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        fold_scandinavian, lower_case_irish, lower_case_turkish, normalize_german,
        normalize_scandinavian,
    };

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn apply(rewrite: fn(&mut Vec<u16>), text: &str) -> String {
        let mut term = units(text);
        rewrite(&mut term);
        String::from_utf16_lossy(&term)
    }

    #[test]
    fn german_folds_umlauts_and_their_spellings() {
        assert_eq!(apply(normalize_german, "schaltflächen"), "schaltflachen");
        assert_eq!(apply(normalize_german, "schaltflaechen"), "schaltflachen");
        assert_eq!(apply(normalize_german, "weißbier"), "weissbier");
    }

    #[test]
    fn scandinavian_filters_fold_and_contract() {
        assert_eq!(apply(fold_scandinavian, "blåbærsyltetøj"), "blabarsyltetoj");
        assert_eq!(
            apply(normalize_scandinavian, "blaabaersyltetoej"),
            "blåbærsyltetøj"
        );
    }

    #[test]
    fn irish_hyphenates_before_upper_vowels() {
        assert_eq!(apply(lower_case_irish, "nAthair"), "n-athair");
    }

    #[test]
    fn turkish_capital_i_is_dotless_unless_dotted() {
        assert_eq!(apply(lower_case_turkish, "ISTANBUL"), "ıstanbul");
        assert_eq!(apply(lower_case_turkish, "I\u{0307}stanbul"), "istanbul");
    }

    #[test]
    fn normalizes_100k_char_european_tokens_in_linear_time() {
        assert_eq!(
            apply(normalize_german, &"ß".repeat(100_000)),
            "ss".repeat(100_000)
        );
        assert_eq!(
            apply(fold_scandinavian, &"aa".repeat(50_000)),
            "a".repeat(50_000)
        );
        assert_eq!(
            apply(normalize_scandinavian, &"aa".repeat(50_000)),
            "å".repeat(50_000)
        );
        assert_eq!(
            apply(lower_case_turkish, &"I\u{0307}".repeat(50_000)),
            "i".repeat(50_000)
        );
    }
}
