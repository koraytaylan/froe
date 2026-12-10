//! `java.lang.Character` as the pinned image's JDK 21.0.10 answers it, for
//! Lucene's components: they ask the running JVM (`Character.isLetter`,
//! `isWhitespace`, `getType`, `toUpperCase`, `digit`), so the truth is the
//! consumer's JVM, not a Unicode release.
//!
//! The answers come from the shared Unicode foundation,
//! [`crate::java::unicode::character`] (clean-room WP1, probed through the
//! public API on every code point). This module keeps the names its many
//! callers use, plus the UTF-16 helpers they share. A test checks that the
//! lower-case mapping equals the table the default chain already uses
//! ([`super::super::unicode::to_lower_case`]).

use crate::java::unicode::character;

/// Appends `Character.toChars(point)`.
pub(crate) use crate::java::unicode::push_utf16 as push_code_point;

pub(crate) use character::category::{
    COMBINING_SPACING_MARK, DECIMAL_DIGIT_NUMBER, ENCLOSING_MARK, LOWERCASE_LETTER,
    MODIFIER_LETTER, NON_SPACING_MARK, OTHER_LETTER, TITLECASE_LETTER, UPPERCASE_LETTER,
};
pub(crate) use character::{
    general_category, is_digit, is_letter, is_letter_or_digit, is_lower_case, is_upper_case,
    is_whitespace, to_lower_case, to_upper_case,
};

/// `Character.digit(point, 10)`, `None` for `-1`.
pub(crate) fn decimal_digit_value(point: u32) -> Option<u8> {
    character::digit(point, 10)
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
    use super::to_lower_case;

    /// `Character.toLowerCase` and the table the default chain uses agree
    /// on every code point.
    #[test]
    fn lower_case_agrees_with_the_default_chain_table() {
        for point in 0..=0x10_ffff_u32 {
            assert_eq!(
                to_lower_case(point),
                super::super::super::unicode::to_lower_case(point),
                "U+{point:04X}"
            );
        }
    }
}
