//! Sets of code points: what one character of a class, a property, a
//! shorthand or `.` admits (spec §3.2, §3.3, §3.7, §7.3, §8).
//!
//! Case-insensitivity is decided where the member is written and baked
//! into the member ([`Fold`]), because each construct uses the flags in
//! force at its own position.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use crate::java::unicode::character::{self, Stored, category};

/// How a literal or class member compares under the case flags in force
/// where it was written (spec §8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fold {
    /// Exact code points.
    None,
    /// `i` alone: ASCII letters match their other case.
    Ascii,
    /// `i` with `u` (or `U`): simple Unicode case mapping, both ways.
    Unicode,
}

/// The single-character tests that are not plain categories.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Test {
    AsciiDigit,
    AsciiSpace,
    AsciiWord,
    AsciiLower,
    AsciiUpper,
    AsciiAlpha,
    AsciiAlnum,
    AsciiPunct,
    AsciiGraph,
    AsciiPrint,
    AsciiBlank,
    AsciiControl,
    AsciiHexDigit,
    Ascii,
    Latin1,
    All,
    Horizontal,
    Vertical,
    WhiteSpace,
    UnicodeWord,
    Digit,
    Alphabetic,
    Ideographic,
    Letter,
    LetterOrDigit,
    LowerCase,
    UpperCase,
    TitleCase,
    Punctuation,
    HexDigit,
    Assigned,
    Control,
    Noncharacter,
    Alnum,
    Blank,
    Graph,
    Print,
    JoinControl,
    Emoji,
    EmojiPresentation,
    EmojiModifier,
    EmojiModifierBase,
    EmojiComponent,
    ExtendedPictographic,
    Defined,
    JavaIdentifierStart,
    JavaIdentifierPart,
    UnicodeIdentifierStart,
    UnicodeIdentifierPart,
    IdentifierIgnorable,
    SpaceChar,
    JavaWhitespace,
    IsoControl,
    Mirrored,
    /// Lower, upper or title case (`isLowerCase ∨ isUpperCase ∨
    /// isTitleCase`): the case families under `i`.
    Cased,
    /// `.`: anything but a line terminator.
    NotLineTerminator,
    /// `.` under `d`: anything but `\n`.
    NotNewline,
}

impl Test {
    fn contains(self, point: u32) -> bool {
        self.posix(point)
            .or_else(|| self.stored(point))
            .unwrap_or_else(|| self.derived(point))
    }

    /// The ASCII and POSIX-style tests; `None` for the others.
    fn posix(self, point: u32) -> Option<bool> {
        let ascii = |test: fn(&u8) -> bool| {
            u8::try_from(point).is_ok_and(|byte| byte < 0x80 && test(&byte))
        };
        Some(match self {
            Self::AsciiDigit => ascii(u8::is_ascii_digit),
            Self::AsciiSpace => matches!(point, 0x09..=0x0D | 0x20),
            Self::AsciiWord => ascii(|byte| byte.is_ascii_alphanumeric() || *byte == b'_'),
            Self::AsciiLower => ascii(u8::is_ascii_lowercase),
            Self::AsciiUpper => ascii(u8::is_ascii_uppercase),
            Self::AsciiAlpha => ascii(u8::is_ascii_alphabetic),
            Self::AsciiAlnum => ascii(u8::is_ascii_alphanumeric),
            Self::AsciiPunct => ascii(u8::is_ascii_punctuation),
            Self::AsciiGraph => ascii(u8::is_ascii_graphic),
            Self::AsciiPrint => ascii(|byte| (0x20..0x7F).contains(byte)),
            Self::AsciiBlank => point == 0x20 || point == 0x09,
            Self::AsciiControl => point < 0x20 || point == 0x7F,
            Self::AsciiHexDigit => ascii(u8::is_ascii_hexdigit),
            Self::Ascii => point < 0x80,
            Self::Latin1 => point < 0x100,
            Self::All => true,
            Self::Horizontal => matches!(
                point,
                0x09 | 0x20 | 0xA0 | 0x1680 | 0x180E | 0x2000..=0x200A | 0x202F | 0x205F | 0x3000
            ),
            Self::Vertical => matches!(point, 0x0A..=0x0D | 0x85 | 0x2028 | 0x2029),
            Self::NotLineTerminator => !matches!(point, 0x0A | 0x0D | 0x85 | 0x2028 | 0x2029),
            Self::NotNewline => point != 0x0A,
            _ => return None,
        })
    }

    /// The tests that read one `java.lang.Character` predicate or stored
    /// property; `None` for the others.
    fn stored(self, point: u32) -> Option<bool> {
        Some(match self {
            Self::Digit => character::is_digit(point),
            Self::Alphabetic => character::is_alphabetic(point),
            Self::Ideographic => character::is_ideographic(point),
            Self::Letter => character::is_letter(point),
            Self::LetterOrDigit => character::is_letter_or_digit(point),
            Self::LowerCase => character::is_lower_case(point),
            Self::UpperCase => character::is_upper_case(point),
            Self::TitleCase => character::is_title_case(point),
            Self::Emoji => character::has(point, Stored::Emoji),
            Self::EmojiPresentation => character::has(point, Stored::EmojiPresentation),
            Self::EmojiModifier => character::has(point, Stored::EmojiModifier),
            Self::EmojiModifierBase => character::has(point, Stored::EmojiModifierBase),
            Self::EmojiComponent => character::has(point, Stored::EmojiComponent),
            Self::ExtendedPictographic => character::has(point, Stored::ExtendedPictographic),
            Self::Defined => character::is_defined(point),
            Self::JavaIdentifierStart => character::is_java_identifier_start(point),
            Self::JavaIdentifierPart => character::is_java_identifier_part(point),
            Self::UnicodeIdentifierStart => character::is_unicode_identifier_start(point),
            Self::UnicodeIdentifierPart => character::is_unicode_identifier_part(point),
            Self::IdentifierIgnorable => character::is_identifier_ignorable(point),
            Self::SpaceChar => character::is_space_char(point),
            Self::JavaWhitespace => character::is_whitespace(point),
            Self::IsoControl => character::is_iso_control(point),
            Self::Mirrored => character::is_mirrored(point),
            _ => return None,
        })
    }

    /// The tests built from several properties.
    fn derived(self, point: u32) -> bool {
        match self {
            Self::WhiteSpace => is_white_space(point),
            Self::UnicodeWord => is_unicode_word(point),
            Self::Punctuation => is_punctuation(point),
            Self::HexDigit => is_hex_digit(point),
            Self::Assigned => character::general_category(point) != category::UNASSIGNED,
            Self::Control => character::general_category(point) == category::CONTROL,
            Self::Noncharacter => (point & 0xFFFE) == 0xFFFE || (0xFDD0..=0xFDEF).contains(&point),
            Self::Alnum => character::is_alphabetic(point) || character::is_digit(point),
            Self::Blank => {
                point == 0x09 || character::general_category(point) == category::SPACE_SEPARATOR
            }
            Self::Graph => is_graph(point),
            Self::Print => {
                (is_graph(point) || Self::Blank.derived(point))
                    && character::general_category(point) != category::CONTROL
            }
            Self::JoinControl => point == 0x200C || point == 0x200D,
            Self::Cased => {
                character::is_lower_case(point)
                    || character::is_upper_case(point)
                    || character::is_title_case(point)
            }
            _ => false,
        }
    }
}

/// Unicode `\s`: `Zs Zl Zp`, U+0009–U+000D, U+0085.
pub(super) fn is_white_space(point: u32) -> bool {
    matches!(point, 0x09..=0x0D | 0x85)
        || matches!(
            character::general_category(point),
            category::SPACE_SEPARATOR | category::LINE_SEPARATOR | category::PARAGRAPH_SEPARATOR
        )
}

/// Unicode `\w`: alphabetic, `Mn Me Mc Nd Pc`, or a join control.
pub(super) fn is_unicode_word(point: u32) -> bool {
    character::is_alphabetic(point)
        || matches!(
            character::general_category(point),
            category::NON_SPACING_MARK
                | category::ENCLOSING_MARK
                | category::COMBINING_SPACING_MARK
                | category::DECIMAL_DIGIT_NUMBER
                | category::CONNECTOR_PUNCTUATION
        )
        || point == 0x200C
        || point == 0x200D
}

fn is_punctuation(point: u32) -> bool {
    matches!(
        character::general_category(point),
        category::CONNECTOR_PUNCTUATION
            | category::DASH_PUNCTUATION
            | category::START_PUNCTUATION
            | category::END_PUNCTUATION
            | category::OTHER_PUNCTUATION
            | category::INITIAL_QUOTE_PUNCTUATION
            | category::FINAL_QUOTE_PUNCTUATION
    )
}

fn is_hex_digit(point: u32) -> bool {
    character::is_digit(point)
        || matches!(point, 0x30..=0x39 | 0x41..=0x46 | 0x61..=0x66)
        || matches!(point, 0xFF10..=0xFF19 | 0xFF21..=0xFF26 | 0xFF41..=0xFF46)
}

fn is_graph(point: u32) -> bool {
    !matches!(
        character::general_category(point),
        category::SPACE_SEPARATOR
            | category::LINE_SEPARATOR
            | category::PARAGRAPH_SEPARATOR
            | category::CONTROL
            | category::SURROGATE
            | category::UNASSIGNED
    )
}

/// `toLowerCase(toUpperCase(point))`: the key two code points share when
/// they match each other case-insensitively under `u`.
pub(super) fn case_key(point: u32) -> u32 {
    character::to_lower_case(character::to_upper_case(point))
}

/// The other ASCII case of an ASCII letter, else the code point itself.
pub(super) fn ascii_other_case(point: u32) -> u32 {
    match point {
        0x41..=0x5A => point + 0x20,
        0x61..=0x7A => point - 0x20,
        _ => point,
    }
}

/// One character's worth of admitted code points.
#[derive(Clone, Debug)]
pub(super) enum CharSet {
    /// One code point, compared as its fold says.
    Single(u32, Fold),
    /// A range, compared as its fold says.
    Range(u32, u32, Fold),
    /// Code points whose `getType` is in the bit mask.
    Categories(u32),
    /// A named test.
    Is(Test),
    /// `UnicodeScript.of(point)` is the script (its constant name).
    Script(&'static str),
    /// `UnicodeBlock.of(point)` is the block (its constant name).
    Block(&'static str),
    Union(Vec<CharSet>),
    Intersection(Box<CharSet>, Box<CharSet>),
    Complement(Box<CharSet>),
}

impl CharSet {
    /// Whether the set admits `point`.
    pub(super) fn contains(&self, point: u32) -> bool {
        match self {
            Self::Single(member, fold) => single_contains(*member, *fold, point),
            Self::Range(low, high, fold) => range_contains(*low, *high, *fold, point),
            Self::Categories(mask) => {
                point <= 0x10_FFFF && mask & (1 << character::general_category(point)) != 0
            }
            Self::Is(test) => test.contains(point),
            Self::Script(name) => character::script(point) == Some(name),
            Self::Block(name) => character::block(point) == Some(name),
            Self::Union(members) => members.iter().any(|member| member.contains(point)),
            Self::Intersection(left, right) => left.contains(point) && right.contains(point),
            Self::Complement(inner) => !inner.contains(point),
        }
    }
}

fn single_contains(member: u32, fold: Fold, point: u32) -> bool {
    if point == member {
        return true;
    }
    match fold {
        Fold::None => false,
        Fold::Ascii => point < 0x80 && member < 0x80 && ascii_other_case(member) == point,
        Fold::Unicode => unicode_case_matches(member, point),
    }
}

/// Whether input `point` matches the pattern's `member` under `iu`: their
/// [`case_key`]s agree, unless the member has no simple case mapping of
/// its own (then only itself matches: `(?iu)ß` does not match U+1E9E,
/// though `(?iu)\x{1E9E}` matches `ß`).
pub(super) fn unicode_case_matches(member: u32, point: u32) -> bool {
    if point == member {
        return true;
    }
    let caseless =
        character::to_upper_case(member) == member && character::to_lower_case(member) == member;
    !caseless && case_key(point) == case_key(member)
}

/// Whether a code point below U+0100 matches, under `iu`, some code point
/// at or above U+0100 (`k` and U+212A, `s` and U+017F, `ÿ` and U+0178).
pub(super) fn has_wide_case_partner(point: u32) -> bool {
    static TABLE: std::sync::OnceLock<[bool; 0x100]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut table = [false; 0x100];
        let mut by_key: std::collections::HashMap<u32, Vec<u32>> = std::collections::HashMap::new();
        for low in 0..0x100 {
            by_key.entry(case_key(low)).or_default().push(low);
        }
        for candidate in 0x100..=0x10_FFFF {
            let Some(lows) = by_key.get(&case_key(candidate)) else {
                continue;
            };
            for &low in lows {
                if unicode_case_matches(low, candidate) {
                    table[low as usize] = true;
                }
            }
        }
        table
    });
    table.get(point as usize).copied().unwrap_or(false)
}

fn range_contains(low: u32, high: u32, fold: Fold, point: u32) -> bool {
    let inside = |candidate: u32| (low..=high).contains(&candidate);
    if inside(point) {
        return true;
    }
    match fold {
        Fold::None => false,
        Fold::Ascii => point < 0x80 && inside(ascii_other_case(point)),
        Fold::Unicode => {
            let upper = character::to_upper_case(point);
            inside(upper) || inside(character::to_lower_case(upper))
        }
    }
}
