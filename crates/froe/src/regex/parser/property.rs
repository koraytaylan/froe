//! Property names of `\p{…}` — `docs/analysis/java-regex.md` §3.5.
//!
//! The name resolution is case-sensitive in places and case-folding in
//! others, exactly as `Pattern.family` and `CharPredicates` are: the `Is`
//! and `In` prefixes and the general-category names are exact, the binary
//! properties, POSIX names, scripts and blocks are upper-cased first.

use super::{Flags, Parser};
use crate::regex::RegexError;
use crate::regex::predicate::{AsciiClass, Named, PUNCTUATION_MASK, Predicate};
use crate::regex::unicode::{self, Property, StringCase, category, to_ascii_case};

/// Whether case-insensitivity widens the case predicates (§3.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Caseless {
    Yes,
    No,
}

impl Parser<'_> {
    /// The predicate a property name denotes, or Java's error.
    pub(super) fn resolve_property(&self, name: &[u32]) -> Result<Predicate, RegexError> {
        let caseless = if self.flags.has(Flags::CASE_INSENSITIVE) {
            Caseless::Yes
        } else {
            Caseless::No
        };
        let text = to_text(name);
        if let Some(equals) = name.iter().position(|&point| point == u32::from(b'=')) {
            let value = &name[equals + 1..];
            let key = to_ascii_case(&name[..equals], StringCase::Lower);
            let predicate = match key.as_deref() {
                Some("sc" | "script") => for_script(value),
                Some("blk" | "block") => for_block(value),
                Some("gc" | "general_category") => for_property(&to_text(value), caseless),
                _ => None,
            };
            return predicate
                .ok_or_else(|| self.error(format!("Unknown Unicode property {{{text}}}")));
        }
        let predicate = if text.starts_with("In") {
            for_block(&name[2..])
        } else if let Some(short) = text.strip_prefix("Is") {
            for_unicode_property(&name[2..], caseless)
                .or_else(|| for_property(short, caseless))
                .or_else(|| for_script(&name[2..]))
        } else {
            let posix = if self.flags.has(Flags::UNICODE_CHARACTER_CLASS) {
                to_ascii_case(name, StringCase::Upper).and_then(|upper| for_posix(&upper, caseless))
            } else {
                None
            };
            posix.or_else(|| for_property(&text, caseless))
        };
        predicate.ok_or_else(|| self.error(format!("Unknown character property name {{{text}}}")))
    }
}

/// The code points as a string (the pattern holds only scalar values).
fn to_text(points: &[u32]) -> String {
    points
        .iter()
        .map(|&point| char::from_u32(point).unwrap_or('\u{FFFD}'))
        .collect()
}

/// `UnicodeScript.forName`.
fn for_script(name: &[u32]) -> Option<Predicate> {
    let upper = to_ascii_case(name, StringCase::Upper)?;
    unicode::script_for_name(&upper).map(Predicate::Script)
}

/// `UnicodeBlock.forName`.
fn for_block(name: &[u32]) -> Option<Predicate> {
    let upper = to_ascii_case(name, StringCase::Upper)?;
    unicode::block_for_name(&upper).map(Predicate::Block)
}

/// The case predicate, or all three case predicates under
/// `CASE_INSENSITIVE`.
fn case_predicate(named: Named, caseless: Caseless) -> Predicate {
    Predicate::Named(if caseless == Caseless::Yes {
        Named::AnyCase
    } else {
        named
    })
}

/// `CharPredicates.forUnicodeProperty`: the binary properties, then the
/// POSIX names in their Unicode meaning, after upper-casing.
fn for_unicode_property(name: &[u32], caseless: Caseless) -> Option<Predicate> {
    let upper = to_ascii_case(name, StringCase::Upper)?;
    let named = match upper.as_str() {
        "ALPHABETIC" => Named::Java(Property::Alphabetic),
        "ASSIGNED" => Named::Assigned,
        "CONTROL" => Named::Control,
        "EMOJI" => Named::Java(Property::Emoji),
        "EMOJI_PRESENTATION" => Named::Java(Property::EmojiPresentation),
        "EMOJI_MODIFIER" => Named::Java(Property::EmojiModifier),
        "EMOJI_MODIFIER_BASE" => Named::Java(Property::EmojiModifierBase),
        "EMOJI_COMPONENT" => Named::Java(Property::EmojiComponent),
        "EXTENDED_PICTOGRAPHIC" => Named::Java(Property::ExtendedPictographic),
        "HEXDIGIT" | "HEX_DIGIT" => Named::HexDigit,
        "IDEOGRAPHIC" => Named::Java(Property::Ideographic),
        "JOINCONTROL" | "JOIN_CONTROL" => Named::JoinControl,
        "LETTER" => Named::Letter,
        "LOWERCASE" => return Some(case_predicate(Named::Java(Property::LowerCase), caseless)),
        "NONCHARACTERCODEPOINT" | "NONCHARACTER_CODE_POINT" => Named::NoncharacterCodePoint,
        "TITLECASE" => return Some(case_predicate(Named::TitleCase, caseless)),
        "PUNCTUATION" => Named::Punctuation,
        "UPPERCASE" => return Some(case_predicate(Named::Java(Property::UpperCase), caseless)),
        "WHITESPACE" | "WHITE_SPACE" => Named::WhiteSpace,
        "WORD" => Named::Word,
        _ => return for_posix(&upper, caseless),
    };
    Some(Predicate::Named(named))
}

/// `CharPredicates.getPosixPredicate`, on an upper-cased name.
fn for_posix(upper: &str, caseless: Caseless) -> Option<Predicate> {
    let named = match upper {
        "ALPHA" => Named::Java(Property::Alphabetic),
        "LOWER" => return Some(case_predicate(Named::Java(Property::LowerCase), caseless)),
        "UPPER" => return Some(case_predicate(Named::Java(Property::UpperCase), caseless)),
        "SPACE" => Named::WhiteSpace,
        "PUNCT" => Named::Punctuation,
        "XDIGIT" => Named::HexDigit,
        "ALNUM" => Named::Alphanumeric,
        "CNTRL" => Named::Control,
        "DIGIT" => Named::Digit,
        "BLANK" => Named::Blank,
        "GRAPH" => Named::Graph,
        "PRINT" => Named::Print,
        _ => return None,
    };
    Some(Predicate::Named(named))
}

/// `CharPredicates.forProperty`: exact, case-sensitive names.
fn for_property(name: &str, caseless: Caseless) -> Option<Predicate> {
    if let Some(mask) = category_mask(name, caseless) {
        return Some(Predicate::Categories(mask));
    }
    let range = |first: u8, last: u8| Predicate::Range {
        first: u32::from(first),
        last: u32::from(last),
    };
    let ascii = |class: AsciiClass| Predicate::Named(Named::Ascii(class));
    let java = |property: Property| Predicate::Named(Named::Java(property));
    Some(match name {
        "L1" => range(0x00, 0xFF),
        "all" => Predicate::Named(Named::All),
        "ASCII" => range(0x00, 0x7F),
        "Alnum" => ascii(AsciiClass::Alphanumeric),
        "Alpha" => ascii(AsciiClass::Alphabetic),
        "Blank" => ascii(AsciiClass::Blank),
        "Cntrl" => ascii(AsciiClass::Control),
        "Digit" => range(b'0', b'9'),
        "Graph" => ascii(AsciiClass::Graph),
        "Lower" | "Upper" if caseless == Caseless::Yes => ascii(AsciiClass::Alphabetic),
        "Lower" => range(b'a', b'z'),
        "Print" => range(0x20, 0x7E),
        "Punct" => ascii(AsciiClass::Punctuation),
        "Space" => ascii(AsciiClass::Space),
        "Upper" => range(b'A', b'Z'),
        "XDigit" => ascii(AsciiClass::HexDigit),
        "javaLowerCase" => case_predicate(Named::Java(Property::LowerCase), caseless),
        "javaUpperCase" => case_predicate(Named::Java(Property::UpperCase), caseless),
        "javaTitleCase" => case_predicate(Named::TitleCase, caseless),
        "javaAlphabetic" => java(Property::Alphabetic),
        "javaIdeographic" => java(Property::Ideographic),
        "javaDigit" => Predicate::Named(Named::Digit),
        "javaDefined" => Predicate::Named(Named::Defined),
        "javaLetter" => Predicate::Named(Named::Letter),
        "javaLetterOrDigit" => Predicate::Named(Named::LetterOrDigit),
        "javaJavaIdentifierStart" => java(Property::JavaIdentifierStart),
        "javaJavaIdentifierPart" => java(Property::JavaIdentifierPart),
        "javaUnicodeIdentifierStart" => java(Property::UnicodeIdentifierStart),
        "javaUnicodeIdentifierPart" => java(Property::UnicodeIdentifierPart),
        "javaIdentifierIgnorable" => java(Property::IdentifierIgnorable),
        "javaSpaceChar" => Predicate::Named(Named::SpaceChar),
        "javaWhitespace" => java(Property::Whitespace),
        "javaISOControl" => Predicate::Named(Named::IsoControl),
        "javaMirrored" => java(Property::Mirrored),
        _ => return None,
    })
}

/// The general categories and their groups (§3.5); `Lu`, `Ll` and `Lt`
/// each mean all three under `CASE_INSENSITIVE`.
fn category_mask(name: &str, caseless: Caseless) -> Option<u32> {
    use category::bit;
    let cased = bit(category::UPPERCASE_LETTER)
        | bit(category::LOWERCASE_LETTER)
        | bit(category::TITLECASE_LETTER);
    let letters = cased | bit(category::MODIFIER_LETTER) | bit(category::OTHER_LETTER);
    let single = |value: u8| Some(bit(value));
    let case = |value: u8| {
        Some(if caseless == Caseless::Yes {
            cased
        } else {
            bit(value)
        })
    };
    match name {
        "Cn" => single(category::UNASSIGNED),
        "Lu" => case(category::UPPERCASE_LETTER),
        "Ll" => case(category::LOWERCASE_LETTER),
        "Lt" => case(category::TITLECASE_LETTER),
        "Lm" => single(category::MODIFIER_LETTER),
        "Lo" => single(category::OTHER_LETTER),
        "Mn" => single(category::NON_SPACING_MARK),
        "Me" => single(category::ENCLOSING_MARK),
        "Mc" => single(category::COMBINING_SPACING_MARK),
        "Nd" => single(category::DECIMAL_DIGIT_NUMBER),
        "Nl" => single(category::LETTER_NUMBER),
        "No" => single(category::OTHER_NUMBER),
        "Zs" => single(category::SPACE_SEPARATOR),
        "Zl" => single(category::LINE_SEPARATOR),
        "Zp" => single(category::PARAGRAPH_SEPARATOR),
        "Cc" => single(category::CONTROL),
        "Cf" => single(category::FORMAT),
        "Co" => single(category::PRIVATE_USE),
        "Cs" => single(category::SURROGATE),
        "Pd" => single(category::DASH_PUNCTUATION),
        "Ps" => single(category::START_PUNCTUATION),
        "Pe" => single(category::END_PUNCTUATION),
        "Pc" => single(category::CONNECTOR_PUNCTUATION),
        "Po" => single(category::OTHER_PUNCTUATION),
        "Sm" => single(category::MATH_SYMBOL),
        "Sc" => single(category::CURRENCY_SYMBOL),
        "Sk" => single(category::MODIFIER_SYMBOL),
        "So" => single(category::OTHER_SYMBOL),
        "Pi" => single(category::INITIAL_QUOTE_PUNCTUATION),
        "Pf" => single(category::FINAL_QUOTE_PUNCTUATION),
        "L" => Some(letters),
        "M" => Some(
            bit(category::NON_SPACING_MARK)
                | bit(category::ENCLOSING_MARK)
                | bit(category::COMBINING_SPACING_MARK),
        ),
        "N" => Some(
            bit(category::DECIMAL_DIGIT_NUMBER)
                | bit(category::LETTER_NUMBER)
                | bit(category::OTHER_NUMBER),
        ),
        "Z" => Some(
            bit(category::SPACE_SEPARATOR)
                | bit(category::LINE_SEPARATOR)
                | bit(category::PARAGRAPH_SEPARATOR),
        ),
        "C" => Some(
            bit(category::CONTROL)
                | bit(category::FORMAT)
                | bit(category::PRIVATE_USE)
                | bit(category::SURROGATE)
                | bit(category::UNASSIGNED),
        ),
        "P" => Some(PUNCTUATION_MASK),
        "S" => Some(
            bit(category::MATH_SYMBOL)
                | bit(category::CURRENCY_SYMBOL)
                | bit(category::MODIFIER_SYMBOL)
                | bit(category::OTHER_SYMBOL),
        ),
        "LC" => Some(cased),
        "LD" => Some(letters | bit(category::DECIMAL_DIGIT_NUMBER)),
        _ => None,
    }
}
