//! `java.lang.Character` as the pinned image (Java SE 21, Unicode 15.0)
//! answers it, for every code point.
//!
//! Spec: `docs/clean-room/spec-java-string-character.md` §2. References: the
//! Java SE 21 Javadoc of `Character` (each predicate and mapping below,
//! `UnicodeScript`, `UnicodeBlock`); Unicode 15.0 UAX #44. Probe corpus:
//! `tests/fixtures/clean-room/wp1-unicode/` (`CharacterProbe.java`).
//!
//! Written clean-room; no JDK or prior-port source consulted.
//!
//! `character.txt` is the probe's table with everything removed that the
//! Javadoc defines in terms of `getType` (the `is_*` functions below that
//! read only [`general_category`] say which); the test
//! `clean_room_wp1_unicode_tests.rs` checks every function here against
//! every row the probe wrote, derived ones included.
//!
//! Code points are `u32`; a value above U+10FFFF answers as Java answers an
//! out-of-range `int`: type 0, directionality −1, every predicate false,
//! every mapping the identity and no digit. ([`script`] and [`block`],
//! which throw in Java, return `None`.)

// The whole of `Character` is here for the packages that build on it (regex,
// break iteration, collation, bidi); some items have no reader yet.
#![allow(
    dead_code,
    reason = "the shared foundation API that later packages build on"
)]

use std::sync::OnceLock;

/// `Character.getType` values.
pub(crate) mod category {
    /// `UNASSIGNED` (Cn).
    pub(crate) const UNASSIGNED: u8 = 0;
    /// `UPPERCASE_LETTER` (Lu).
    pub(crate) const UPPERCASE_LETTER: u8 = 1;
    /// `LOWERCASE_LETTER` (Ll).
    pub(crate) const LOWERCASE_LETTER: u8 = 2;
    /// `TITLECASE_LETTER` (Lt).
    pub(crate) const TITLECASE_LETTER: u8 = 3;
    /// `MODIFIER_LETTER` (Lm).
    pub(crate) const MODIFIER_LETTER: u8 = 4;
    /// `OTHER_LETTER` (Lo).
    pub(crate) const OTHER_LETTER: u8 = 5;
    /// `NON_SPACING_MARK` (Mn).
    pub(crate) const NON_SPACING_MARK: u8 = 6;
    /// `ENCLOSING_MARK` (Me).
    pub(crate) const ENCLOSING_MARK: u8 = 7;
    /// `COMBINING_SPACING_MARK` (Mc).
    pub(crate) const COMBINING_SPACING_MARK: u8 = 8;
    /// `DECIMAL_DIGIT_NUMBER` (Nd).
    pub(crate) const DECIMAL_DIGIT_NUMBER: u8 = 9;
    /// `LETTER_NUMBER` (Nl).
    pub(crate) const LETTER_NUMBER: u8 = 10;
    /// `OTHER_NUMBER` (No).
    pub(crate) const OTHER_NUMBER: u8 = 11;
    /// `SPACE_SEPARATOR` (Zs).
    pub(crate) const SPACE_SEPARATOR: u8 = 12;
    /// `LINE_SEPARATOR` (Zl).
    pub(crate) const LINE_SEPARATOR: u8 = 13;
    /// `PARAGRAPH_SEPARATOR` (Zp).
    pub(crate) const PARAGRAPH_SEPARATOR: u8 = 14;
    /// `CONTROL` (Cc).
    pub(crate) const CONTROL: u8 = 15;
    /// `FORMAT` (Cf).
    pub(crate) const FORMAT: u8 = 16;
    /// `PRIVATE_USE` (Co).
    pub(crate) const PRIVATE_USE: u8 = 18;
    /// `SURROGATE` (Cs).
    pub(crate) const SURROGATE: u8 = 19;
    /// `DASH_PUNCTUATION` (Pd).
    pub(crate) const DASH_PUNCTUATION: u8 = 20;
    /// `START_PUNCTUATION` (Ps).
    pub(crate) const START_PUNCTUATION: u8 = 21;
    /// `END_PUNCTUATION` (Pe).
    pub(crate) const END_PUNCTUATION: u8 = 22;
    /// `CONNECTOR_PUNCTUATION` (Pc).
    pub(crate) const CONNECTOR_PUNCTUATION: u8 = 23;
    /// `OTHER_PUNCTUATION` (Po).
    pub(crate) const OTHER_PUNCTUATION: u8 = 24;
    /// `MATH_SYMBOL` (Sm).
    pub(crate) const MATH_SYMBOL: u8 = 25;
    /// `CURRENCY_SYMBOL` (Sc).
    pub(crate) const CURRENCY_SYMBOL: u8 = 26;
    /// `MODIFIER_SYMBOL` (Sk).
    pub(crate) const MODIFIER_SYMBOL: u8 = 27;
    /// `OTHER_SYMBOL` (So).
    pub(crate) const OTHER_SYMBOL: u8 = 28;
    /// `INITIAL_QUOTE_PUNCTUATION` (Pi).
    pub(crate) const INITIAL_QUOTE_PUNCTUATION: u8 = 29;
    /// `FINAL_QUOTE_PUNCTUATION` (Pf).
    pub(crate) const FINAL_QUOTE_PUNCTUATION: u8 = 30;
}

/// The predicates `character.txt` stores, because the Javadoc defines them
/// by Unicode properties rather than by `getType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stored {
    /// `isLowerCase`: Ll or `Other_Lowercase`.
    LowerCase,
    /// `isUpperCase`: Lu or `Other_Uppercase`.
    UpperCase,
    /// `isAlphabetic`.
    Alphabetic,
    /// `isIdeographic`.
    Ideographic,
    /// `isMirrored`.
    Mirrored,
    /// `isUnicodeIdentifierStart`.
    UnicodeIdentifierStart,
    /// `isUnicodeIdentifierPart`.
    UnicodeIdentifierPart,
    /// `isEmoji`.
    Emoji,
    /// `isEmojiPresentation`.
    EmojiPresentation,
    /// `isEmojiModifier`.
    EmojiModifier,
    /// `isEmojiModifierBase`.
    EmojiModifierBase,
    /// `isEmojiComponent`.
    EmojiComponent,
    /// `isExtendedPictographic`.
    ExtendedPictographic,
}

impl Stored {
    const ALL: [Self; 13] = [
        Self::LowerCase,
        Self::UpperCase,
        Self::Alphabetic,
        Self::Ideographic,
        Self::Mirrored,
        Self::UnicodeIdentifierStart,
        Self::UnicodeIdentifierPart,
        Self::Emoji,
        Self::EmojiPresentation,
        Self::EmojiModifier,
        Self::EmojiModifierBase,
        Self::EmojiComponent,
        Self::ExtendedPictographic,
    ];

    /// The Java method name, as `character.txt` spells it.
    const fn java_name(self) -> &'static str {
        match self {
            Self::LowerCase => "isLowerCase",
            Self::UpperCase => "isUpperCase",
            Self::Alphabetic => "isAlphabetic",
            Self::Ideographic => "isIdeographic",
            Self::Mirrored => "isMirrored",
            Self::UnicodeIdentifierStart => "isUnicodeIdentifierStart",
            Self::UnicodeIdentifierPart => "isUnicodeIdentifierPart",
            Self::Emoji => "isEmoji",
            Self::EmojiPresentation => "isEmojiPresentation",
            Self::EmojiModifier => "isEmojiModifier",
            Self::EmojiModifierBase => "isEmojiModifierBase",
            Self::EmojiComponent => "isEmojiComponent",
            Self::ExtendedPictographic => "isExtendedPictographic",
        }
    }

    const fn bit(self) -> u16 {
        1 << self as u16
    }
}

const LAST: u32 = 0x10_FFFF;
const BMP: usize = 0x1_0000;

/// The decoded `character.txt`.
struct Table {
    /// `getType` for each BMP code point.
    bmp_types: Box<[u8]>,
    /// `getType` run starts, ascending, total.
    types: Vec<(u32, u8)>,
    /// `getDirectionality` run starts.
    directions: Vec<(u32, i8)>,
    /// `UnicodeScript.of(..).name()` run starts.
    scripts: Vec<(u32, &'static str)>,
    /// `UnicodeBlock.of(..)` run starts (`None`: no block).
    blocks: Vec<(u32, Option<&'static str>)>,
    /// [`Stored`] bits for each BMP code point.
    bmp_stored: Box<[u16]>,
    /// The `(first, last)` runs where each [`Stored`] predicate holds,
    /// indexed by the predicate.
    stored: Vec<Vec<(u32, u32)>>,
    /// `toLowerCase` where it is not the identity, ascending.
    lower: Vec<(u32, u32)>,
    /// `toUpperCase` where it is not the identity, ascending.
    upper: Vec<(u32, u32)>,
    /// `toTitleCase` where it differs from `toUpperCase`, ascending.
    title: Vec<(u32, u32)>,
    /// `(first, last, digit of first)` runs of `digit(point, 36)`.
    digits: Vec<(u32, u32, u8)>,
}

static TABLE: OnceLock<Table> = OnceLock::new();

fn table() -> &'static Table {
    TABLE.get_or_init(|| Table::parse(include_str!("character.txt")))
}

fn hex(field: &str) -> u32 {
    u32::from_str_radix(field, 16).expect("character.txt holds hex code points")
}

impl Table {
    fn parse(text: &'static str) -> Self {
        let mut table = Self {
            bmp_types: vec![0; BMP].into_boxed_slice(),
            types: Vec::new(),
            directions: Vec::new(),
            scripts: Vec::new(),
            blocks: Vec::new(),
            bmp_stored: vec![0; BMP].into_boxed_slice(),
            stored: vec![Vec::new(); Stored::ALL.len()],
            lower: Vec::new(),
            upper: Vec::new(),
            title: Vec::new(),
            digits: Vec::new(),
        };
        for line in text.lines().filter(|line| !line.starts_with('#')) {
            let fields: Vec<&'static str> = line.split(' ').collect();
            match fields[..] {
                ["t", first, value] => table
                    .types
                    .push((hex(first), value.parse().expect("a type"))),
                ["b", first, value] => table
                    .directions
                    .push((hex(first), value.parse().expect("a directionality"))),
                ["s", first, name] => table.scripts.push((hex(first), name)),
                ["k", first, name] => table
                    .blocks
                    .push((hex(first), (name != "-").then_some(name))),
                ["p", name, first, last] => {
                    let predicate = Stored::ALL
                        .into_iter()
                        .find(|predicate| predicate.java_name() == name)
                        .expect("a stored predicate");
                    table.stored[predicate as usize].push((hex(first), hex(last)));
                }
                ["l", point, mapped] => table.lower.push((hex(point), hex(mapped))),
                ["u", point, mapped] => table.upper.push((hex(point), hex(mapped))),
                ["i", point, mapped] => table.title.push((hex(point), hex(mapped))),
                ["n", first, last, value] => {
                    table
                        .digits
                        .push((hex(first), hex(last), value.parse().expect("a digit")));
                }
                _ => panic!("character.txt: unexpected line {line}"),
            }
        }
        table.title.sort_unstable();
        for (index, &(first, value)) in table.types.iter().enumerate() {
            let end = table.types.get(index + 1).map_or(LAST + 1, |next| next.0);
            for point in first..end.min(BMP as u32) {
                table.bmp_types[point as usize] = value;
            }
        }
        for predicate in Stored::ALL {
            for &(first, last) in &table.stored[predicate as usize] {
                for point in first..=last.min(BMP as u32 - 1) {
                    table.bmp_stored[point as usize] |= predicate.bit();
                }
            }
        }
        table
    }
}

/// The value of the run containing `point` in a table of run starts.
fn run_value<Value: Copy>(runs: &[(u32, Value)], point: u32) -> Value {
    let after = runs.partition_point(|(first, _)| *first <= point);
    runs[after.saturating_sub(1)].1
}

/// The mapping of `point` in an ascending `(from, to)` table.
fn mapped(pairs: &[(u32, u32)], point: u32) -> Option<u32> {
    pairs
        .binary_search_by_key(&point, |(from, _)| *from)
        .ok()
        .map(|at| pairs[at].1)
}

/// `Character.getType(point)`.
pub(crate) fn general_category(point: u32) -> u8 {
    let table = table();
    if (point as usize) < BMP {
        table.bmp_types[point as usize]
    } else if point <= LAST {
        run_value(&table.types, point)
    } else {
        category::UNASSIGNED
    }
}

/// `Character.getDirectionality(point)`: a `DIRECTIONALITY_*` value, −1
/// (`DIRECTIONALITY_UNDEFINED`) for an unassigned code point.
pub(crate) fn directionality(point: u32) -> i8 {
    if point > LAST {
        return -1;
    }
    run_value(&table().directions, point)
}

/// `Character.UnicodeScript.of(point).name()`; `None` above U+10FFFF.
pub(crate) fn script(point: u32) -> Option<&'static str> {
    (point <= LAST).then(|| run_value(&table().scripts, point))
}

/// `Character.UnicodeBlock.of(point).toString()`; `None` for a code point
/// in no block or above U+10FFFF.
pub(crate) fn block(point: u32) -> Option<&'static str> {
    if point > LAST {
        return None;
    }
    run_value(&table().blocks, point)
}

/// Whether the stored predicate holds for `point`.
pub(crate) fn has(point: u32, predicate: Stored) -> bool {
    let table = table();
    if (point as usize) < BMP {
        return table.bmp_stored[point as usize] & predicate.bit() != 0;
    }
    let runs = &table.stored[predicate as usize];
    let after = runs.partition_point(|(first, _)| *first <= point);
    after.checked_sub(1).is_some_and(|at| point <= runs[at].1)
}

/// `Character.isLowerCase(point)`: Ll or `Other_Lowercase`.
pub(crate) fn is_lower_case(point: u32) -> bool {
    has(point, Stored::LowerCase)
}

/// `Character.isUpperCase(point)`: Lu or `Other_Uppercase`.
pub(crate) fn is_upper_case(point: u32) -> bool {
    has(point, Stored::UpperCase)
}

/// `Character.isMirrored(point)`.
pub(crate) fn is_mirrored(point: u32) -> bool {
    has(point, Stored::Mirrored)
}

/// `Character.isAlphabetic(point)`.
pub(crate) fn is_alphabetic(point: u32) -> bool {
    has(point, Stored::Alphabetic)
}

/// `Character.isIdeographic(point)`.
pub(crate) fn is_ideographic(point: u32) -> bool {
    has(point, Stored::Ideographic)
}

/// `Character.isTitleCase(point)`: type Lt.
pub(crate) fn is_title_case(point: u32) -> bool {
    general_category(point) == category::TITLECASE_LETTER
}

/// `Character.isLetter(point)`: Lu, Ll, Lt, Lm or Lo.
pub(crate) fn is_letter(point: u32) -> bool {
    matches!(
        general_category(point),
        category::UPPERCASE_LETTER..=category::OTHER_LETTER
    )
}

/// `Character.isDigit(point)`: Nd.
pub(crate) fn is_digit(point: u32) -> bool {
    general_category(point) == category::DECIMAL_DIGIT_NUMBER
}

/// `Character.isLetterOrDigit(point)`.
pub(crate) fn is_letter_or_digit(point: u32) -> bool {
    is_letter(point) || is_digit(point)
}

/// `Character.isDefined(point)`: any type but Cn.
pub(crate) fn is_defined(point: u32) -> bool {
    general_category(point) != category::UNASSIGNED
}

/// `Character.isSpaceChar(point)`: Zs, Zl or Zp.
pub(crate) fn is_space_char(point: u32) -> bool {
    matches!(
        general_category(point),
        category::SPACE_SEPARATOR..=category::PARAGRAPH_SEPARATOR
    )
}

/// `Character.isWhitespace(point)`: a space character other than the
/// no-break spaces U+00A0, U+2007 and U+202F, or U+0009–U+000D, or
/// U+001C–U+001F.
pub(crate) fn is_whitespace(point: u32) -> bool {
    match point {
        0x09..=0x0D | 0x1C..=0x1F => true,
        0xA0 | 0x2007 | 0x202F => false,
        _ => is_space_char(point),
    }
}

/// `Character.isISOControl(point)`: U+0000–U+001F or U+007F–U+009F.
pub(crate) const fn is_iso_control(point: u32) -> bool {
    matches!(point, 0x00..=0x1F | 0x7F..=0x9F)
}

/// `Character.isIdentifierIgnorable(point)`: the ISO controls that are not
/// whitespace (U+0000–U+0008, U+000E–U+001B, U+007F–U+009F) and type Cf.
pub(crate) fn is_identifier_ignorable(point: u32) -> bool {
    matches!(point, 0x00..=0x08 | 0x0E..=0x1B | 0x7F..=0x9F)
        || general_category(point) == category::FORMAT
}

/// `Character.isJavaIdentifierStart(point)`: a letter, Nl, Sc or Pc.
pub(crate) fn is_java_identifier_start(point: u32) -> bool {
    matches!(
        general_category(point),
        category::UPPERCASE_LETTER
            ..=category::OTHER_LETTER
                | category::LETTER_NUMBER
                | category::CURRENCY_SYMBOL
                | category::CONNECTOR_PUNCTUATION
    )
}

/// `Character.isJavaIdentifierPart(point)`: an identifier start, Nd, Mc,
/// Mn, or identifier-ignorable.
pub(crate) fn is_java_identifier_part(point: u32) -> bool {
    is_java_identifier_start(point)
        || matches!(
            general_category(point),
            category::DECIMAL_DIGIT_NUMBER
                | category::COMBINING_SPACING_MARK
                | category::NON_SPACING_MARK
        )
        || is_identifier_ignorable(point)
}

/// `Character.isUnicodeIdentifierStart(point)`.
pub(crate) fn is_unicode_identifier_start(point: u32) -> bool {
    has(point, Stored::UnicodeIdentifierStart)
}

/// `Character.isUnicodeIdentifierPart(point)`.
pub(crate) fn is_unicode_identifier_part(point: u32) -> bool {
    has(point, Stored::UnicodeIdentifierPart)
}

/// `Character.toLowerCase(point)`: the simple lower-case mapping.
pub(crate) fn to_lower_case(point: u32) -> u32 {
    if point < 0x80 {
        return if (0x41..=0x5A).contains(&point) {
            point + 0x20
        } else {
            point
        };
    }
    mapped(&table().lower, point).unwrap_or(point)
}

/// `Character.toUpperCase(point)`: the simple upper-case mapping.
pub(crate) fn to_upper_case(point: u32) -> u32 {
    if point < 0x80 {
        return if (0x61..=0x7A).contains(&point) {
            point - 0x20
        } else {
            point
        };
    }
    mapped(&table().upper, point).unwrap_or(point)
}

/// `Character.toTitleCase(point)`: the simple title-case mapping.
pub(crate) fn to_title_case(point: u32) -> u32 {
    let table = table();
    mapped(&table.title, point).unwrap_or_else(|| to_upper_case(point))
}

/// `Character.digit(point, radix)`; `None` for Java's −1, which includes
/// every radix outside `Character.MIN_RADIX..=MAX_RADIX` (2..=36).
pub(crate) fn digit(point: u32, radix: u32) -> Option<u8> {
    if !(2..=36).contains(&radix) {
        return None;
    }
    let digits = &table().digits;
    let after = digits.partition_point(|(first, _, _)| *first <= point);
    let (first, last, value) = digits[after.checked_sub(1)?];
    if point > last {
        return None;
    }
    let value = value + (point - first) as u8;
    (u32::from(value) < radix).then_some(value)
}
