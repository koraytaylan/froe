//! Resolving `\p{…}` names to sets (spec §3.7, §7.3).
//!
//! The order is observable through which spellings compile, and is pinned
//! by the probe family `prop-*`: `key=value`, then `In<block>`, then
//! `Is<name>`, then the bare names. Some lookups are case-insensitive
//! (binary and POSIX names, scripts, blocks) and some are not (categories,
//! the `java…` names, the ASCII POSIX classes).
//!
//! Written clean-room; no JDK or prior-port source consulted.

use crate::java::unicode::character::category;

use super::charset::{CharSet, Test};
use super::syntax::Flags;
use super::unicode_names;

/// A resolved property: the set and whether it reads a whole code point.
type Resolved = (CharSet, bool);

/// `\p{name}` under `flags`, or the description of Java's error.
pub(super) fn resolve(name: &[u32], flags: Flags) -> Result<Resolved, String> {
    let text: String = name
        .iter()
        .map(|&point| char::from_u32(point).unwrap_or('\u{FFFD}'))
        .collect();
    let case_insensitive = flags.has(Flags::CASE_INSENSITIVE);
    if let Some(equals) = name.iter().position(|&point| point == u32::from('=')) {
        return keyed(&name[..equals], &name[equals + 1..], case_insensitive);
    }
    let unknown = || format!("Unknown character property name {{{text}}}");
    if let Some(block) = text.strip_prefix("In") {
        let _ = block;
        return unicode_names::block_for_name(&name[2..])
            .map(|block| (CharSet::Block(block), true))
            .ok_or_else(unknown);
    }
    if let Some(rest) = text.strip_prefix("Is") {
        return binary(rest, case_insensitive)
            .or_else(|| category_set(rest, case_insensitive))
            .or_else(|| {
                unicode_names::script_for_name(&name[2..])
                    .map(|script| (CharSet::Script(script), true))
            })
            .or_else(|| java_property(rest, case_insensitive))
            .ok_or_else(unknown);
    }
    let unicode = flags.has(Flags::UNICODE_CHARACTER_CLASS);
    let posix_unicode = if unicode {
        posix_unicode(&text, case_insensitive)
    } else {
        None
    };
    posix_unicode
        .or_else(|| category_set(&text, case_insensitive))
        .or_else(|| ascii_posix(&text, case_insensitive))
        .or_else(|| java_property(&text, case_insensitive))
        .ok_or_else(unknown)
}

/// `key=value`.
fn keyed(key: &[u32], value: &[u32], case_insensitive: bool) -> Result<Resolved, String> {
    let key: String = unicode_names::to_lower_case_full(key)
        .into_iter()
        .map(|point| char::from_u32(point).unwrap_or('\u{FFFD}'))
        .collect();
    let value_text: String = value
        .iter()
        .map(|&point| char::from_u32(point).unwrap_or('\u{FFFD}'))
        .collect();
    let found = match key.as_str() {
        "sc" | "script" => {
            unicode_names::script_for_name(value).map(|script| (CharSet::Script(script), true))
        }
        "blk" | "block" => {
            unicode_names::block_for_name(value).map(|block| (CharSet::Block(block), true))
        }
        "gc" | "general_category" => category_set(&value_text, case_insensitive)
            .or_else(|| ascii_posix(&value_text, case_insensitive))
            .or_else(|| java_property(&value_text, case_insensitive)),
        _ => None,
    };
    found.ok_or_else(|| format!("Unknown Unicode property {{name=<{key}>, value=<{value_text}>}}"))
}

/// The binary and POSIX names `Is` accepts, case-insensitively, in their
/// Unicode meaning.
fn binary(name: &str, case_insensitive: bool) -> Option<Resolved> {
    let upper = name.to_ascii_uppercase();
    if !name.is_ascii() {
        return None;
    }
    let test = match upper.as_str() {
        "ALPHABETIC" => Test::Alphabetic,
        "ASSIGNED" => Test::Assigned,
        "CONTROL" => Test::Control,
        "EMOJI" => Test::Emoji,
        "EMOJI_PRESENTATION" => Test::EmojiPresentation,
        "EMOJI_MODIFIER" => Test::EmojiModifier,
        "EMOJI_MODIFIER_BASE" => Test::EmojiModifierBase,
        "EMOJI_COMPONENT" => Test::EmojiComponent,
        "EXTENDED_PICTOGRAPHIC" => Test::ExtendedPictographic,
        "HEXDIGIT" | "HEX_DIGIT" => Test::HexDigit,
        "IDEOGRAPHIC" => Test::Ideographic,
        "JOINCONTROL" | "JOIN_CONTROL" => Test::JoinControl,
        "LETTER" => Test::Letter,
        "LOWERCASE" => cased_or(Test::LowerCase, case_insensitive),
        "NONCHARACTERCODEPOINT" | "NONCHARACTER_CODE_POINT" => Test::Noncharacter,
        "TITLECASE" => cased_or(Test::TitleCase, case_insensitive),
        "PUNCTUATION" => Test::Punctuation,
        "UPPERCASE" => cased_or(Test::UpperCase, case_insensitive),
        "WHITESPACE" | "WHITE_SPACE" => Test::WhiteSpace,
        "WORD" => Test::UnicodeWord,
        _ => return posix_unicode(name, case_insensitive),
    };
    Some((CharSet::Is(test), true))
}

/// The POSIX names in their Unicode meaning, case-insensitively.
fn posix_unicode(name: &str, case_insensitive: bool) -> Option<Resolved> {
    if !name.is_ascii() {
        return None;
    }
    let test = match name.to_ascii_uppercase().as_str() {
        "ALPHA" => Test::Alphabetic,
        "LOWER" => cased_or(Test::LowerCase, case_insensitive),
        "UPPER" => cased_or(Test::UpperCase, case_insensitive),
        "SPACE" => Test::WhiteSpace,
        "PUNCT" => Test::Punctuation,
        "XDIGIT" => Test::HexDigit,
        "ALNUM" => Test::Alnum,
        "CNTRL" => Test::Control,
        "DIGIT" => Test::Digit,
        "BLANK" => Test::Blank,
        "GRAPH" => Test::Graph,
        "PRINT" => Test::Print,
        _ => return None,
    };
    Some((CharSet::Is(test), true))
}

/// Under `i` the case families mean "lower, upper or title".
fn cased_or(test: Test, case_insensitive: bool) -> Test {
    if case_insensitive { Test::Cased } else { test }
}

const fn bit(category: u8) -> u32 {
    1 << category
}

/// The category names, case-sensitively, plus `LC`, `LD`, `L1`, `all` and
/// `ASCII`.
fn category_set(name: &str, case_insensitive: bool) -> Option<Resolved> {
    let letters = bit(category::UPPERCASE_LETTER)
        | bit(category::LOWERCASE_LETTER)
        | bit(category::TITLECASE_LETTER)
        | bit(category::MODIFIER_LETTER)
        | bit(category::OTHER_LETTER);
    let cased = bit(category::UPPERCASE_LETTER)
        | bit(category::LOWERCASE_LETTER)
        | bit(category::TITLECASE_LETTER);
    let mask = match name {
        "Cn" => bit(category::UNASSIGNED),
        "Lu" | "Ll" | "Lt" if case_insensitive => cased,
        "Lu" => bit(category::UPPERCASE_LETTER),
        "Ll" => bit(category::LOWERCASE_LETTER),
        "Lt" => bit(category::TITLECASE_LETTER),
        "Lm" => bit(category::MODIFIER_LETTER),
        "Lo" => bit(category::OTHER_LETTER),
        "Mn" => bit(category::NON_SPACING_MARK),
        "Me" => bit(category::ENCLOSING_MARK),
        "Mc" => bit(category::COMBINING_SPACING_MARK),
        "Nd" => bit(category::DECIMAL_DIGIT_NUMBER),
        "Nl" => bit(category::LETTER_NUMBER),
        "No" => bit(category::OTHER_NUMBER),
        "Zs" => bit(category::SPACE_SEPARATOR),
        "Zl" => bit(category::LINE_SEPARATOR),
        "Zp" => bit(category::PARAGRAPH_SEPARATOR),
        "Cc" => bit(category::CONTROL),
        "Cf" => bit(category::FORMAT),
        "Co" => bit(category::PRIVATE_USE),
        "Cs" => bit(category::SURROGATE),
        "Pd" => bit(category::DASH_PUNCTUATION),
        "Ps" => bit(category::START_PUNCTUATION),
        "Pe" => bit(category::END_PUNCTUATION),
        "Pc" => bit(category::CONNECTOR_PUNCTUATION),
        "Po" => bit(category::OTHER_PUNCTUATION),
        "Sm" => bit(category::MATH_SYMBOL),
        "Sc" => bit(category::CURRENCY_SYMBOL),
        "Sk" => bit(category::MODIFIER_SYMBOL),
        "So" => bit(category::OTHER_SYMBOL),
        "Pi" => bit(category::INITIAL_QUOTE_PUNCTUATION),
        "Pf" => bit(category::FINAL_QUOTE_PUNCTUATION),
        "L" => letters,
        "M" => {
            bit(category::NON_SPACING_MARK)
                | bit(category::ENCLOSING_MARK)
                | bit(category::COMBINING_SPACING_MARK)
        }
        "N" => {
            bit(category::DECIMAL_DIGIT_NUMBER)
                | bit(category::LETTER_NUMBER)
                | bit(category::OTHER_NUMBER)
        }
        "Z" => {
            bit(category::SPACE_SEPARATOR)
                | bit(category::LINE_SEPARATOR)
                | bit(category::PARAGRAPH_SEPARATOR)
        }
        "C" => {
            bit(category::CONTROL)
                | bit(category::FORMAT)
                | bit(category::PRIVATE_USE)
                | bit(category::SURROGATE)
                | bit(category::UNASSIGNED)
        }
        "P" => {
            bit(category::DASH_PUNCTUATION)
                | bit(category::START_PUNCTUATION)
                | bit(category::END_PUNCTUATION)
                | bit(category::CONNECTOR_PUNCTUATION)
                | bit(category::OTHER_PUNCTUATION)
                | bit(category::INITIAL_QUOTE_PUNCTUATION)
                | bit(category::FINAL_QUOTE_PUNCTUATION)
        }
        "S" => {
            bit(category::MATH_SYMBOL)
                | bit(category::CURRENCY_SYMBOL)
                | bit(category::MODIFIER_SYMBOL)
                | bit(category::OTHER_SYMBOL)
        }
        "LC" => cased,
        "LD" => letters | bit(category::DECIMAL_DIGIT_NUMBER),
        "L1" => return Some((CharSet::Is(Test::Latin1), false)),
        "all" => return Some((CharSet::Is(Test::All), true)),
        "ASCII" => return Some((CharSet::Is(Test::Ascii), false)),
        _ => return None,
    };
    Some((CharSet::Categories(mask), true))
}

/// The ASCII POSIX classes, case-sensitively.
fn ascii_posix(name: &str, case_insensitive: bool) -> Option<Resolved> {
    let test = match name {
        "Alnum" => Test::AsciiAlnum,
        "Alpha" => Test::AsciiAlpha,
        "Blank" => Test::AsciiBlank,
        "Cntrl" => Test::AsciiControl,
        "Digit" => Test::AsciiDigit,
        "Graph" => Test::AsciiGraph,
        "Lower" | "Upper" if case_insensitive => Test::AsciiAlpha,
        "Lower" => Test::AsciiLower,
        "Upper" => Test::AsciiUpper,
        "Print" => Test::AsciiPrint,
        "Punct" => Test::AsciiPunct,
        "Space" => Test::AsciiSpace,
        "XDigit" => Test::AsciiHexDigit,
        _ => return None,
    };
    Some((CharSet::Is(test), false))
}

/// The `java…` names: `java.lang.Character` predicates, case-sensitively.
fn java_property(name: &str, case_insensitive: bool) -> Option<Resolved> {
    let test = match name {
        "javaLowerCase" => cased_or(Test::LowerCase, case_insensitive),
        "javaUpperCase" => cased_or(Test::UpperCase, case_insensitive),
        "javaTitleCase" => cased_or(Test::TitleCase, case_insensitive),
        "javaAlphabetic" => Test::Alphabetic,
        "javaIdeographic" => Test::Ideographic,
        "javaDigit" => Test::Digit,
        "javaDefined" => Test::Defined,
        "javaLetter" => Test::Letter,
        "javaLetterOrDigit" => Test::LetterOrDigit,
        "javaJavaIdentifierStart" => Test::JavaIdentifierStart,
        "javaJavaIdentifierPart" => Test::JavaIdentifierPart,
        "javaUnicodeIdentifierStart" => Test::UnicodeIdentifierStart,
        "javaUnicodeIdentifierPart" => Test::UnicodeIdentifierPart,
        "javaIdentifierIgnorable" => Test::IdentifierIgnorable,
        "javaSpaceChar" => Test::SpaceChar,
        "javaWhitespace" => Test::JavaWhitespace,
        "javaISOControl" => Test::IsoControl,
        "javaMirrored" => Test::Mirrored,
        _ => return None,
    };
    Some((CharSet::Is(test), true))
}
