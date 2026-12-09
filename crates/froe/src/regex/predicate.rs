//! Character predicates: what a class, a property, a shorthand escape or a
//! literal tests a code point against — `docs/analysis/java-regex.md` §3.4,
//! §3.5, §6 and §7.2.
//!
//! Each predicate also knows whether it is **BMP-only** (§4.4): whether its
//! node reads one UTF-16 unit rather than one code point. That never
//! changes a verdict on well-formed input — no BMP-only predicate accepts a
//! surrogate or a supplementary code point — but it decides whether a
//! pattern scans by unit or by code point under `find()`, which does.

use super::unicode::{self, Property, category};

/// A predicate over code points.
#[derive(Clone, Debug)]
pub(super) enum Predicate {
    /// Exactly this code point.
    Exact(u32),
    /// Either ASCII case of an ASCII letter (`CASE_INSENSITIVE` alone).
    AsciiCaseless { lower: u32, upper: u32 },
    /// Equal to `lower` after `toLowerCase(toUpperCase(·))` (§6.1).
    UnicodeCaseless { lower: u32 },
    /// Members of U+0000–U+00FF, as four 64-bit words.
    Latin1([u64; 4]),
    /// An inclusive range.
    Range { first: u32, last: u32 },
    /// A range under `CASE_INSENSITIVE` alone (§6.2).
    AsciiCaselessRange { first: u32, last: u32 },
    /// A range under `CASE_INSENSITIVE` and `UNICODE_CASE` (§6.2).
    UnicodeCaselessRange { first: u32, last: u32 },
    /// `Character.getType` is one of the categories in the mask.
    Categories(u32),
    /// A named predicate.
    Named(Named),
    /// `UnicodeScript.of` is this script (by ordinal).
    Script(u8),
    /// `UnicodeBlock.of` is this block (by index).
    Block(u16),
    /// Either predicate.
    Union(Box<Predicate>, Box<Predicate>),
    /// Both predicates.
    Intersection(Box<Predicate>, Box<Predicate>),
    /// Not the predicate.
    Negation(Box<Predicate>),
}

/// The predicates with a name of their own: shorthand escapes, the ASCII
/// POSIX classes, and the `java.lang.Character` and Unicode properties.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Named {
    /// `\p{all}` and `.` under `DOTALL`.
    All,
    /// `.`: anything but a line terminator.
    Dot,
    /// `.` under `UNIX_LINES`: anything but `\n`.
    UnixDot,
    /// `\d` without `UNICODE_CHARACTER_CLASS`.
    AsciiDigit,
    /// `\s` without `UNICODE_CHARACTER_CLASS`.
    AsciiSpace,
    /// `\w` without `UNICODE_CHARACTER_CLASS`.
    AsciiWord,
    /// `\h`.
    HorizontalWhitespace,
    /// `\v`.
    VerticalWhitespace,
    /// An ASCII POSIX class (`\p{Alpha}` and its siblings).
    Ascii(AsciiClass),
    /// A predicate `java.lang.Character` answers from its tables.
    Java(Property),
    /// `Character.isLetter`.
    Letter,
    /// `Character.isDigit`.
    Digit,
    /// `Character.isLetterOrDigit`.
    LetterOrDigit,
    /// `Character.isDefined`.
    Defined,
    /// `Character.isTitleCase`.
    TitleCase,
    /// Lower, upper or title case: the case predicates under
    /// `CASE_INSENSITIVE` (§3.5).
    AnyCase,
    /// `Character.isSpaceChar`.
    SpaceChar,
    /// `Character.isISOControl`.
    IsoControl,
    /// `WHITE_SPACE` (§7.2).
    WhiteSpace,
    /// `CONTROL`: `getType` is `Cc`.
    Control,
    /// `PUNCTUATION`.
    Punctuation,
    /// `HEX_DIGIT`.
    HexDigit,
    /// `ASSIGNED`.
    Assigned,
    /// `NONCHARACTER_CODE_POINT`.
    NoncharacterCodePoint,
    /// `ALNUM`.
    Alphanumeric,
    /// `BLANK`.
    Blank,
    /// `GRAPH`.
    Graph,
    /// `PRINT`.
    Print,
    /// `JOIN_CONTROL`.
    JoinControl,
    /// `WORD`.
    Word,
}

/// The ASCII POSIX classes of `\p{…}` (code points below 128 only).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AsciiClass {
    Alphanumeric,
    Alphabetic,
    Blank,
    Control,
    Graph,
    Punctuation,
    Space,
    HexDigit,
}

/// The categories Java's `Character.isLetter` accepts.
const LETTER_MASK: u32 = category::bit(category::UPPERCASE_LETTER)
    | category::bit(category::LOWERCASE_LETTER)
    | category::bit(category::TITLECASE_LETTER)
    | category::bit(category::MODIFIER_LETTER)
    | category::bit(category::OTHER_LETTER);

/// The categories of `PUNCTUATION` (§7.2).
pub(super) const PUNCTUATION_MASK: u32 = category::bit(category::DASH_PUNCTUATION)
    | category::bit(category::START_PUNCTUATION)
    | category::bit(category::END_PUNCTUATION)
    | category::bit(category::CONNECTOR_PUNCTUATION)
    | category::bit(category::OTHER_PUNCTUATION)
    | category::bit(category::INITIAL_QUOTE_PUNCTUATION)
    | category::bit(category::FINAL_QUOTE_PUNCTUATION);

/// The separator categories `Zs`, `Zl`, `Zp`.
const SEPARATOR_MASK: u32 = category::bit(category::SPACE_SEPARATOR)
    | category::bit(category::LINE_SEPARATOR)
    | category::bit(category::PARAGRAPH_SEPARATOR);

impl Predicate {
    /// Whether `point` satisfies the predicate.
    pub(super) fn test(&self, point: u32) -> bool {
        match self {
            Self::Exact(expected) => point == *expected,
            Self::AsciiCaseless { lower, upper } => point == *lower || point == *upper,
            Self::UnicodeCaseless { lower } => {
                point == *lower || unicode::to_lower_case(unicode::to_upper_case(point)) == *lower
            }
            Self::Latin1(words) => {
                point < 256 && words[(point / 64) as usize] & (1 << (point % 64)) != 0
            }
            Self::Range { first, last } => (*first..=*last).contains(&point),
            Self::AsciiCaselessRange { first, last } => {
                let range = *first..=*last;
                range.contains(&point)
                    || point < 0x80
                        && (range.contains(&ascii_upper(point))
                            || range.contains(&ascii_lower(point)))
            }
            Self::UnicodeCaselessRange { first, last } => {
                let range = *first..=*last;
                let upper = unicode::to_upper_case(point);
                range.contains(&point)
                    || range.contains(&upper)
                    || range.contains(&unicode::to_lower_case(upper))
            }
            Self::Categories(mask) => in_categories(point, *mask),
            Self::Named(named) => named.test(point),
            Self::Script(script) => unicode::script(point) == *script,
            Self::Block(block) => unicode::block(point) == Some(*block),
            Self::Union(left, right) => left.test(point) || right.test(point),
            Self::Intersection(left, right) => left.test(point) && right.test(point),
            Self::Negation(inner) => !inner.test(point),
        }
    }

    /// Whether the predicate is BMP-only (§4.4), so its node reads one unit.
    pub(super) fn is_bmp_only(&self) -> bool {
        match self {
            Self::Exact(point) => *point < 0x1_0000 && !is_surrogate(*point),
            Self::AsciiCaseless { .. } | Self::Latin1(_) => true,
            Self::Range { first, last } => is_bmp_range(*first, *last),
            Self::Named(named) => matches!(
                named,
                Named::AsciiDigit
                    | Named::AsciiSpace
                    | Named::AsciiWord
                    | Named::HorizontalWhitespace
                    | Named::VerticalWhitespace
                    | Named::Ascii(_)
            ),
            Self::Union(left, right) | Self::Intersection(left, right) => {
                left.is_bmp_only() && right.is_bmp_only()
            }
            Self::UnicodeCaseless { .. }
            | Self::AsciiCaselessRange { .. }
            | Self::UnicodeCaselessRange { .. }
            | Self::Categories(_)
            | Self::Script(_)
            | Self::Block(_)
            | Self::Negation(_) => false,
        }
    }

    /// The union of two predicates.
    pub(super) fn union(self, other: Predicate) -> Predicate {
        Self::Union(Box::new(self), Box::new(other))
    }

    /// The intersection of two predicates.
    pub(super) fn intersection(self, other: Predicate) -> Predicate {
        Self::Intersection(Box::new(self), Box::new(other))
    }

    /// The complement of the predicate.
    pub(super) fn negate(self) -> Predicate {
        Self::Negation(Box::new(self))
    }
}

/// Whether a range predicate is BMP-only: it ends below the surrogates, or
/// lies wholly between them and the supplementary planes.
pub(super) fn is_bmp_range(first: u32, last: u32) -> bool {
    last < 0xD800 || first > 0xDFFF && last < 0x1_0000
}

/// Whether `point` is a UTF-16 surrogate value.
pub(super) fn is_surrogate(point: u32) -> bool {
    (0xD800..=0xDFFF).contains(&point)
}

/// `Character.getType(point)` is in the category mask.
fn in_categories(point: u32, mask: u32) -> bool {
    mask & category::bit(unicode::general_category(point)) != 0
}

/// Java's `ASCII.toUpper`: the upper case of an ASCII lower-case letter.
pub(super) fn ascii_upper(point: u32) -> u32 {
    if (u32::from(b'a')..=u32::from(b'z')).contains(&point) {
        point - 0x20
    } else {
        point
    }
}

/// Java's `ASCII.toLower`: the lower case of an ASCII upper-case letter.
pub(super) fn ascii_lower(point: u32) -> u32 {
    if (u32::from(b'A')..=u32::from(b'Z')).contains(&point) {
        point + 0x20
    } else {
        point
    }
}

/// Java's `ASCII.isSpace`: tab, line feed, vertical tab, form feed,
/// carriage return and space.
pub(super) fn is_ascii_space(point: u32) -> bool {
    matches!(point, 0x09..=0x0D | 0x20)
}

/// Java's `ASCII.isAlpha` / `isDigit` union: an ASCII letter or digit.
fn is_ascii_alphanumeric(point: u32) -> bool {
    u8::try_from(point).is_ok_and(|byte| byte.is_ascii_alphanumeric())
}

impl Named {
    /// Whether `point` satisfies the named predicate.
    fn test(self, point: u32) -> bool {
        match self {
            Self::All => true,
            Self::Dot => !matches!(point, 0x0A | 0x0D | 0x85 | 0x2028 | 0x2029),
            Self::UnixDot => point != 0x0A,
            Self::AsciiDigit => u8::try_from(point).is_ok_and(|byte| byte.is_ascii_digit()),
            Self::AsciiSpace => is_ascii_space(point),
            Self::AsciiWord => point == u32::from(b'_') || is_ascii_alphanumeric(point),
            Self::HorizontalWhitespace => matches!(
                point,
                0x09 | 0x20 | 0xA0 | 0x1680 | 0x180E | 0x2000..=0x200A | 0x202F | 0x205F | 0x3000
            ),
            Self::VerticalWhitespace => matches!(point, 0x0A..=0x0D | 0x85 | 0x2028 | 0x2029),
            Self::Ascii(class) => point < 0x80 && class.test(point),
            Self::Java(property) => unicode::has_property(point, property),
            _ => self.test_derived(point),
        }
    }

    /// The predicates §7.2 derives from `getType` and the property bits.
    fn test_derived(self, point: u32) -> bool {
        let general_category = unicode::general_category(point);
        let is_in = |mask: u32| mask & category::bit(general_category) != 0;
        let digit = general_category == category::DECIMAL_DIGIT_NUMBER;
        match self {
            Self::Letter => is_in(LETTER_MASK),
            Self::Digit => digit,
            Self::LetterOrDigit => digit || is_in(LETTER_MASK),
            Self::Defined | Self::Assigned => general_category != category::UNASSIGNED,
            Self::TitleCase => general_category == category::TITLECASE_LETTER,
            Self::AnyCase => {
                general_category == category::TITLECASE_LETTER
                    || unicode::has_property(point, Property::LowerCase)
                    || unicode::has_property(point, Property::UpperCase)
            }
            Self::SpaceChar => is_in(SEPARATOR_MASK),
            Self::IsoControl => point < 0x20 || (0x7F..=0x9F).contains(&point),
            Self::WhiteSpace => is_in(SEPARATOR_MASK) || matches!(point, 0x09..=0x0D | 0x85),
            Self::Control => general_category == category::CONTROL,
            Self::Punctuation => is_in(PUNCTUATION_MASK),
            Self::HexDigit => {
                digit
                    || u8::try_from(point).is_ok_and(|byte| byte.is_ascii_hexdigit())
                    || matches!(point, 0xFF10..=0xFF19 | 0xFF21..=0xFF26 | 0xFF41..=0xFF46)
            }
            Self::NoncharacterCodePoint => {
                point & 0xFFFE == 0xFFFE || (0xFDD0..=0xFDEF).contains(&point)
            }
            Self::Alphanumeric => digit || unicode::has_property(point, Property::Alphabetic),
            Self::Blank => general_category == category::SPACE_SEPARATOR || point == 0x09,
            Self::Graph => !is_in(GRAPH_EXCLUDED_MASK),
            Self::Print => {
                (!is_in(GRAPH_EXCLUDED_MASK)
                    || general_category == category::SPACE_SEPARATOR
                    || point == 0x09)
                    && general_category != category::CONTROL
            }
            Self::JoinControl => (0x200C..=0x200D).contains(&point),
            Self::Word => {
                unicode::has_property(point, Property::Alphabetic)
                    || is_in(WORD_CATEGORY_MASK)
                    || (0x200C..=0x200D).contains(&point)
            }
            _ => unreachable!("Named::test handles {self:?} itself"),
        }
    }
}

/// The categories `GRAPH` excludes: separators, `Cc`, `Cs` and `Cn`.
const GRAPH_EXCLUDED_MASK: u32 = SEPARATOR_MASK
    | category::bit(category::CONTROL)
    | category::bit(category::SURROGATE)
    | category::bit(category::UNASSIGNED);

/// The categories `WORD` accepts besides the alphabetic code points.
const WORD_CATEGORY_MASK: u32 = category::bit(category::NON_SPACING_MARK)
    | category::bit(category::ENCLOSING_MARK)
    | category::bit(category::COMBINING_SPACING_MARK)
    | category::bit(category::DECIMAL_DIGIT_NUMBER)
    | category::bit(category::CONNECTOR_PUNCTUATION);

impl AsciiClass {
    /// Whether the ASCII code point `point` is in the class.
    fn test(self, point: u32) -> bool {
        let byte = point as u8;
        match self {
            Self::Alphanumeric => byte.is_ascii_alphanumeric(),
            Self::Alphabetic => byte.is_ascii_alphabetic(),
            Self::Blank => byte == b' ' || byte == b'\t',
            Self::Control => byte < 0x20 || byte == 0x7F,
            Self::Graph => byte.is_ascii_graphic(),
            Self::Punctuation => byte.is_ascii_punctuation(),
            Self::Space => is_ascii_space(point),
            Self::HexDigit => byte.is_ascii_hexdigit(),
        }
    }
}
