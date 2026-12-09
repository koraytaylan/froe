//! `java.lang.Character` as the pinned image's JDK 21.0.10 answers it.
//!
//! Lucene's components ask the running JVM — `Character.isLetter`,
//! `isWhitespace`, `getType`, `toUpperCase`, `digit` — so the truth is the
//! consumer's JVM, not a Unicode release (`docs/analysis/lucene-custom-analysis.md`
//! §3). `data/jdk/jdk21-character.bin` was written inside the image by the
//! `CharacterTable.java` program kept beside the vectors in
//! `tests/fixtures/lucene-custom-analysis/`, sha256
//! `ac0b392be6cf0b7d1ff2d1923e062efdd5358fe1b89341bec44d50479c93e881`.
//! Its lower-case section must equal the table the default chain already
//! uses ([`super::super::unicode::to_lower_case`]), which a test checks;
//! lower-casing goes through that existing table.

use std::sync::OnceLock;

/// `Character.UPPERCASE_LETTER`.
pub(crate) const UPPERCASE_LETTER: u8 = 1;
/// `Character.LOWERCASE_LETTER`.
pub(crate) const LOWERCASE_LETTER: u8 = 2;
/// `Character.TITLECASE_LETTER`.
pub(crate) const TITLECASE_LETTER: u8 = 3;
/// `Character.MODIFIER_LETTER`.
pub(crate) const MODIFIER_LETTER: u8 = 4;
/// `Character.OTHER_LETTER`.
pub(crate) const OTHER_LETTER: u8 = 5;
/// `Character.NON_SPACING_MARK`.
pub(crate) const NON_SPACING_MARK: u8 = 6;
/// `Character.ENCLOSING_MARK`.
pub(crate) const ENCLOSING_MARK: u8 = 7;
/// `Character.COMBINING_SPACING_MARK`.
pub(crate) const COMBINING_SPACING_MARK: u8 = 8;
/// `Character.DECIMAL_DIGIT_NUMBER`.
pub(crate) const DECIMAL_DIGIT_NUMBER: u8 = 9;

const WHITESPACE: u8 = 1;
const LOWER_CASE: u8 = 2;
const UPPER_CASE: u8 = 4;

/// The decoded table.
struct Tables {
    /// `(first code point, getType, flags)`, ascending, total.
    runs: Vec<(u32, u8, u8)>,
    /// `toUpperCase` where it is not the identity.
    upper: Vec<(u32, u32)>,
    /// `toLowerCase` where it is not the identity — kept only to check it
    /// against the existing table.
    #[cfg_attr(
        not(test),
        allow(dead_code, reason = "read by the consistency test only")
    )]
    lower: Vec<(u32, u32)>,
    /// `digit(cp, 10)` where it is not `-1`.
    digits: Vec<(u32, u8)>,
}

static TABLES: OnceLock<Tables> = OnceLock::new();

fn tables() -> &'static Tables {
    TABLES.get_or_init(|| decode(include_bytes!("data/jdk/jdk21-character.bin")))
}

/// Reads one little-endian `u32` and advances.
fn next_u32(bytes: &[u8], at: &mut usize) -> u32 {
    let value = u32::from_le_bytes([bytes[*at], bytes[*at + 1], bytes[*at + 2], bytes[*at + 3]]);
    *at += 4;
    value
}

fn decode(bytes: &[u8]) -> Tables {
    let mut at = 0;
    let run_count = next_u32(bytes, &mut at) as usize;
    let mut runs = Vec::with_capacity(run_count);
    for _ in 0..run_count {
        let first = next_u32(bytes, &mut at);
        runs.push((first, bytes[at], bytes[at + 1]));
        at += 2;
    }
    let mut pairs = || {
        let count = next_u32(bytes, &mut at) as usize;
        (0..count)
            .map(|_| (next_u32(bytes, &mut at), next_u32(bytes, &mut at)))
            .collect::<Vec<_>>()
    };
    let upper = pairs();
    let lower = pairs();
    let digits = pairs()
        .into_iter()
        .map(|(point, value)| (point, value as u8))
        .collect();
    Tables {
        runs,
        upper,
        lower,
        digits,
    }
}

/// The run a code point falls in.
fn run_of(point: u32) -> (u8, u8) {
    let runs = &tables().runs;
    let index = runs.partition_point(|(first, _, _)| *first <= point);
    let (_, category, flags) = runs[index.saturating_sub(1)];
    (category, flags)
}

/// `Character.getType(int)`.
pub(crate) fn general_category(point: u32) -> u8 {
    if point > 0x10_ffff {
        return 0;
    }
    run_of(point).0
}

/// `Character.isLetter(int)`.
pub(crate) fn is_letter(point: u32) -> bool {
    matches!(
        general_category(point),
        UPPERCASE_LETTER | LOWERCASE_LETTER | TITLECASE_LETTER | MODIFIER_LETTER | OTHER_LETTER
    )
}

/// `Character.isDigit(int)`.
pub(crate) fn is_digit(point: u32) -> bool {
    general_category(point) == DECIMAL_DIGIT_NUMBER
}

/// `Character.isLetterOrDigit(int)`.
pub(crate) fn is_letter_or_digit(point: u32) -> bool {
    is_letter(point) || is_digit(point)
}

/// `Character.isWhitespace(int)`.
pub(crate) fn is_whitespace(point: u32) -> bool {
    point <= 0x10_ffff && run_of(point).1 & WHITESPACE != 0
}

/// `Character.isLowerCase(int)`, which includes `Other_Lowercase`.
pub(crate) fn is_lower_case(point: u32) -> bool {
    point <= 0x10_ffff && run_of(point).1 & LOWER_CASE != 0
}

/// `Character.isUpperCase(int)`, which includes `Other_Uppercase`.
pub(crate) fn is_upper_case(point: u32) -> bool {
    point <= 0x10_ffff && run_of(point).1 & UPPER_CASE != 0
}

/// `Character.toUpperCase(int)`.
pub(crate) fn to_upper_case(point: u32) -> u32 {
    let upper = &tables().upper;
    upper
        .binary_search_by_key(&point, |(from, _)| *from)
        .map_or(point, |index| upper[index].1)
}

/// `Character.toLowerCase(int)`, from the table the default chain uses.
pub(crate) fn to_lower_case(point: u32) -> u32 {
    super::super::unicode::to_lower_case(point)
}

/// `Character.digit(point, 10)`, `None` for `-1`.
pub(crate) fn decimal_digit_value(point: u32) -> Option<u8> {
    let digits = &tables().digits;
    digits
        .binary_search_by_key(&point, |(from, _)| *from)
        .ok()
        .map(|index| digits[index].1)
}

/// The table's own `toLowerCase` section, for the consistency test.
#[cfg(test)]
pub(crate) fn lower_case_pairs() -> &'static [(u32, u32)] {
    &tables().lower
}

/// Appends `Character.toChars(point)`.
pub(crate) fn push_code_point(units: &mut Vec<u16>, point: u32) {
    if point >= 0x1_0000 {
        let offset = point - 0x1_0000;
        units.push(0xd800 + (offset >> 10) as u16);
        units.push(0xdc00 + (offset & 0x3ff) as u16);
    } else {
        units.push(point as u16);
    }
}

/// Writes `Character.toChars(point)` at `at` and returns how many units it
/// wrote, as `Character.toChars(int, char[], int)` does.
pub(crate) fn write_code_point(units: &mut [u16], at: usize, point: u32) -> usize {
    if point >= 0x1_0000 {
        let offset = point - 0x1_0000;
        units[at] = 0xd800 + (offset >> 10) as u16;
        units[at + 1] = 0xdc00 + (offset & 0x3ff) as u16;
        2
    } else {
        units[at] = point as u16;
        1
    }
}

/// `Character.charCount(point)`.
pub(crate) const fn char_count(point: u32) -> usize {
    if point >= 0x1_0000 { 2 } else { 1 }
}

/// `Character.codePointAt(units, at, limit)`: a surrogate pair inside the
/// limit decodes to its supplementary code point, anything else is the unit.
pub(crate) fn code_point_at(units: &[u16], at: usize, limit: usize) -> u32 {
    let first = units[at];
    if (0xd800..0xdc00).contains(&first) && at + 1 < limit {
        let second = units[at + 1];
        if (0xdc00..0xe000).contains(&second) {
            return 0x1_0000 + ((u32::from(first) - 0xd800) << 10) + (u32::from(second) - 0xdc00);
        }
    }
    u32::from(first)
}

/// `Character.isHighSurrogate`.
pub(crate) const fn is_high_surrogate(unit: u16) -> bool {
    unit >= 0xd800 && unit < 0xdc00
}

/// `Character.isLowSurrogate`.
pub(crate) const fn is_low_surrogate(unit: u16) -> bool {
    unit >= 0xdc00 && unit < 0xe000
}

#[cfg(test)]
mod tests {
    use super::{lower_case_pairs, to_lower_case};

    /// The JDK table's lower-case section and the table the default chain
    /// uses agree on every code point.
    #[test]
    fn lower_case_agrees_with_the_default_chain_table() {
        let pairs = lower_case_pairs();
        assert!(!pairs.is_empty());
        for point in 0..=0x10_ffff_u32 {
            let expected = pairs
                .binary_search_by_key(&point, |(from, _)| *from)
                .map_or(point, |index| pairs[index].1);
            assert_eq!(to_lower_case(point), expected, "U+{point:04X}");
        }
    }
}
