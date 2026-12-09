//! The grapheme classifier of `\X`, `\b{g}` and `(?c)` —
//! `docs/analysis/java-regex.md` §7.3.
//!
//! JDK 21's `Grapheme` does not read `GraphemeBreakProperty.txt`: it
//! classifies code points from `java.lang.Character` data and applies
//! [UAX #29](https://www.unicode.org/reports/tr29/) of Unicode 15.0 **without** rule `GB9c`. This module is that
//! classifier and its pair rules; the scan itself lives with the matcher,
//! because it reads the input the way Java's does.

use super::unicode::{self, Property, category, general_category};

/// The classifier's types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GraphemeType {
    Other,
    CarriageReturn,
    LineFeed,
    Control,
    Extend,
    ZeroWidthJoiner,
    RegionalIndicator,
    Prepend,
    SpacingMark,
    HangulL,
    HangulV,
    HangulT,
    HangulLv,
    HangulLvt,
    ExtendedPictographic,
}

/// `Grapheme.getType(cp)`.
pub(super) fn grapheme_type(point: u32) -> GraphemeType {
    if point < 0x7F {
        return match point {
            0x0D => GraphemeType::CarriageReturn,
            0x0A => GraphemeType::LineFeed,
            0x00..=0x1F => GraphemeType::Control,
            _ => GraphemeType::Other,
        };
    }
    if unicode::has_property(point, Property::ExtendedPictographic) {
        return GraphemeType::ExtendedPictographic;
    }
    match general_category(point) {
        category::UNASSIGNED if point == 0x0378 => GraphemeType::Other,
        category::UNASSIGNED
        | category::CONTROL
        | category::LINE_SEPARATOR
        | category::PARAGRAPH_SEPARATOR
        | category::SURROGATE => GraphemeType::Control,
        category::FORMAT => format_type(point),
        category::NON_SPACING_MARK | category::ENCLOSING_MARK => GraphemeType::Extend,
        category::COMBINING_SPACING_MARK => spacing_mark_type(point),
        category::OTHER_SYMBOL if (0x1F1E6..=0x1F1FF).contains(&point) => {
            GraphemeType::RegionalIndicator
        }
        category::MODIFIER_LETTER | category::MODIFIER_SYMBOL
            if matches!(point, 0xFF9E | 0xFF9F | 0x1F3FB..=0x1F3FF) =>
        {
            GraphemeType::Extend
        }
        category::OTHER_LETTER => other_letter_type(point),
        _ => GraphemeType::Other,
    }
}

/// `Cf`: ZWNJ and the tags extend, ZWJ joins, a few prepend, the rest are
/// controls.
fn format_type(point: u32) -> GraphemeType {
    match point {
        0x200C | 0xE0020..=0xE007F => GraphemeType::Extend,
        0x200D => GraphemeType::ZeroWidthJoiner,
        0x0600..=0x0605 | 0x06DD | 0x070F | 0x0890 | 0x0891 | 0x08E2 | 0x110BD | 0x110CD => {
            GraphemeType::Prepend
        }
        _ => GraphemeType::Control,
    }
}

/// `Mc`: spacing marks, except the Myanmar and Tai Tham ones Java lists.
fn spacing_mark_type(point: u32) -> GraphemeType {
    match point {
        0x102B
        | 0x102C
        | 0x1038
        | 0x1062..=0x1064
        | 0x1067..=0x106D
        | 0x1083
        | 0x1087..=0x108C
        | 0x108F
        | 0x109A..=0x109C
        | 0x1A61
        | 0x1A63
        | 0x1A64
        | 0xAA7B
        | 0xAA7D => GraphemeType::Other,
        _ => GraphemeType::SpacingMark,
    }
}

/// `Lo`: the Hangul jamo and syllables, two spacing marks, and the
/// prepended letters.
fn other_letter_type(point: u32) -> GraphemeType {
    match point {
        0x0E33 | 0x0EB3 => GraphemeType::SpacingMark,
        0x1100..=0x115F | 0xA960..=0xA97C => GraphemeType::HangulL,
        0x1160..=0x11A7 | 0xD7B0..=0xD7C6 => GraphemeType::HangulV,
        0x11A8..=0x11FF | 0xD7CB..=0xD7FB => GraphemeType::HangulT,
        0xAC00..=0xD7A3 if (point - 0xAC00).is_multiple_of(28) => GraphemeType::HangulLv,
        0xAC00..=0xD7A3 => GraphemeType::HangulLvt,
        0x0D4E
        | 0x111C2
        | 0x111C3
        | 0x1193F
        | 0x11941
        | 0x11A3A
        | 0x11A84..=0x11A89
        | 0x11D46
        | 0x11F02 => GraphemeType::Prepend,
        _ => GraphemeType::Other,
    }
}

/// `Grapheme.shouldBreak(t0, t1)`: the pair rules without context.
pub(super) fn should_break(previous: GraphemeType, current: GraphemeType) -> bool {
    use GraphemeType::{
        CarriageReturn, Control, Extend, HangulL, HangulLv, HangulLvt, HangulT, HangulV, LineFeed,
        Prepend, SpacingMark, ZeroWidthJoiner,
    };
    match (previous, current) {
        (CarriageReturn, LineFeed) => false,
        (CarriageReturn | LineFeed | Control, _) | (_, CarriageReturn | LineFeed | Control) => true,
        (HangulL, HangulL | HangulV | HangulLv | HangulLvt)
        | (HangulLv | HangulV, HangulV | HangulT)
        | (HangulLvt | HangulT, HangulT)
        | (_, Extend | ZeroWidthJoiner | SpacingMark)
        | (Prepend, _) => false,
        _ => true,
    }
}
