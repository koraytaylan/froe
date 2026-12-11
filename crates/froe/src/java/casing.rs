//! `String.toLowerCase(Locale)` for the locales froe lower-cases with:
//! `ROOT`, `de_DE`, `fr_FR`, `nl_NL` and `pt_BR`, which all behave alike
//! (as does the image's default locale, for `String.toLowerCase()`); and
//! `String.equalsIgnoreCase` ([`equals_ignore_case`], probe corpus
//! `tests/fixtures/clean-room/q13-equals-ignore-case/`).
//!
//! Spec: `docs/clean-room/spec-java-string-character.md` §3. Public
//! references: the Java SE 21 Javadoc of `String.toLowerCase(Locale)` and
//! `Character.toLowerCase(int)`; Unicode 15.0 `SpecialCasing.txt` only as a
//! contrast, since the JDK's final-sigma test is not Unicode's. Probe
//! corpus: `tests/fixtures/clean-room/wp8-break-casing/` (`CasingProbe.java`).
//!
//! Written clean-room; no JDK or prior-port source consulted.
//!
//! The string is read by code point (an unpaired surrogate is its own
//! value). U+0130 becomes `i` followed by U+0307; U+03A3 becomes the final
//! `ς` when [`is_final_sigma`] holds and `σ` otherwise; every other code
//! point takes its simple mapping, `Character.toLowerCase(int)`.

use super::break_iterator::BreakIterator;
use super::unicode::character::{self, category};
use super::unicode::push_utf16;

/// GREEK CAPITAL LETTER SIGMA.
const SIGMA: u16 = 0x03A3;

/// `text.toLowerCase(locale)` for a non-Turkic, non-Lithuanian locale.
pub(crate) fn to_lower_case(text: &[u16]) -> Vec<u16> {
    let mut lowered = Vec::with_capacity(text.len());
    // The word iterator is only needed, and only built, for a sigma.
    let mut words: Option<BreakIterator> = None;
    let mut at = 0;
    while at < text.len() {
        let (point, width) = point_at(text, at);
        match point {
            0x0130 => lowered.extend_from_slice(&[u16::from(b'i'), 0x0307]),
            0x03A3 => {
                let words = words.get_or_insert_with(|| BreakIterator::root_words(text));
                lowered.push(if is_final_sigma(words, text, at) {
                    0x03C2
                } else {
                    0x03C3
                });
            }
            _ => push_utf16(&mut lowered, character::to_lower_case(point)),
        }
        at += width;
    }
    lowered
}

/// Whether the sigma at `at` is final-cased in the JDK's sense: looking
/// back from it, code point by code point and only while the offset is not
/// a word boundary, a cased code point comes first; and looking forward
/// from just after it in the same way, none does.
fn is_final_sigma(words: &BreakIterator, text: &[u16], at: usize) -> bool {
    debug_assert_eq!(text[at], SIGMA);
    let mut offset = at;
    loop {
        if words.is_boundary(offset) {
            return false;
        }
        let (point, width) = point_before(text, offset);
        if is_cased(point) {
            break;
        }
        offset -= width;
    }
    let mut offset = at + 1;
    while !words.is_boundary(offset) {
        let (point, width) = point_at(text, offset);
        if is_cased(point) {
            return false;
        }
        offset += width;
    }
    true
}

/// The "cased" code points of the final-sigma test: the upper, lower and
/// title case letters (`Character.getType` Lu, Ll, Lt) and the few further
/// ranges of [`OTHER_CASED`]. This is narrower than `isUpperCase ||
/// isLowerCase || isTitleCase`: `ª`, `º`, `ⁱ`, `ⁿ` and most modifier
/// letters do not count. Fitted to the probe's `context` run, which pins
/// the answer for every code point that can share a word with a sigma.
fn is_cased(point: u32) -> bool {
    matches!(
        character::general_category(point),
        category::UPPERCASE_LETTER | category::LOWERCASE_LETTER | category::TITLECASE_LETTER
    ) || OTHER_CASED
        .iter()
        .any(|&(first, last)| (first..=last).contains(&point))
}

/// The cased code points that are not Lu, Ll or Lt, as inclusive ranges.
const OTHER_CASED: [(u32, u32); 8] = [
    (0x02B0, 0x02B8),
    (0x02C0, 0x02C1),
    (0x02E0, 0x02E4),
    (0x0345, 0x0345),
    (0x037A, 0x037A),
    (0x1D2C, 0x1D61),
    (0x2160, 0x217F),
    (0x24B6, 0x24E9),
];

/// `left.equalsIgnoreCase(right)` over UTF-16 units.
///
/// The same length in units, and then, code point by code point (an
/// unpaired surrogate is its own value), each pair identical, or equal
/// under `Character.toUpperCase(int)`, or equal under
/// `Character.toLowerCase(int)` of those upper-case forms. A code point and
/// every point it folds with have the same width (no case class spans the
/// BMP and the supplementary planes), so both sides stay aligned. Probe
/// corpus: `tests/fixtures/clean-room/q13-equals-ignore-case/`.
pub(crate) fn equals_ignore_case_utf16(left: &[u16], right: &[u16]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut at = 0;
    while at < left.len() {
        let (first, width) = point_at(left, at);
        let (second, other_width) = point_at(right, at);
        if width != other_width || !points_equal_ignoring_case(first, second) {
            return false;
        }
        at += width;
    }
    true
}

/// `left.equalsIgnoreCase(right)`: [`equals_ignore_case_utf16`] for text
/// with no unpaired surrogates. With the same length in units and the same
/// width at every step, both sides run out together.
pub(crate) fn equals_ignore_case(left: &str, right: &str) -> bool {
    left.encode_utf16().count() == right.encode_utf16().count()
        && left.chars().zip(right.chars()).all(|(first, second)| {
            first.len_utf16() == second.len_utf16()
                && points_equal_ignoring_case(u32::from(first), u32::from(second))
        })
}

/// One code-point step of `equalsIgnoreCase`.
fn points_equal_ignoring_case(first: u32, second: u32) -> bool {
    if first == second {
        return true;
    }
    let (first, second) = (
        character::to_upper_case(first),
        character::to_upper_case(second),
    );
    first == second || character::to_lower_case(first) == character::to_lower_case(second)
}

/// The code point starting at `at` and its width in units.
fn point_at(text: &[u16], at: usize) -> (u32, usize) {
    let unit = text[at];
    if (0xD800..0xDC00).contains(&unit)
        && let Some(&low) = text.get(at + 1)
        && (0xDC00..0xE000).contains(&low)
    {
        return (pair(unit, low), 2);
    }
    (u32::from(unit), 1)
}

/// The code point ending at `at` (which is above 0) and its width.
fn point_before(text: &[u16], at: usize) -> (u32, usize) {
    let unit = text[at - 1];
    if (0xDC00..0xE000).contains(&unit) && at >= 2 && (0xD800..0xDC00).contains(&text[at - 2]) {
        return (pair(text[at - 2], unit), 2);
    }
    (u32::from(unit), 1)
}

fn pair(high: u16, low: u16) -> u32 {
    0x1_0000 + ((u32::from(high) - 0xD800) << 10) + (u32::from(low) - 0xDC00)
}

#[cfg(test)]
mod tests;
