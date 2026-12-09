//! `WordDelimiterFilterFactory.parseTypes`: a character type table from
//! `c => TYPE` rules.

use std::collections::BTreeMap;

use super::super::super::error::JavaException;
use super::super::super::java;
use super::super::super::jdk_character;
use super::iterator::{ALPHA, ALPHANUMERIC, DIGIT, LOWER, SUBWORD_DELIMITER, UPPER, type_of};

/// The length of `parseString`'s output buffer, `new char[256]`.
const OUTPUT_LENGTH: usize = 256;

/// `parseTypes(rules)`.
pub(super) fn parse_types(rules: &[Vec<u16>]) -> Result<Vec<u8>, JavaException> {
    let mut mappings = BTreeMap::new();
    for rule in rules {
        let invalid = |suffix: &str| {
            JavaException::illegal_argument(format!(
                "Invalid Mapping Rule : [{}]{suffix}",
                String::from_utf16_lossy(rule)
            ))
        };
        let Some((left, right)) = match_rule(rule) else {
            return Err(invalid(""));
        };
        let left = parse_string(java::trim(left))?;
        let right = parse_type(java::trim(right));
        if left.len() != 1 {
            return Err(invalid(". Only a single character is allowed."));
        }
        let Some(right) = right else {
            return Err(invalid(". Illegal type."));
        };
        mappings.insert(left[0], right);
    }
    let Some((&last, _)) = mappings.last_key_value() else {
        return Err(JavaException::without_message(
            "java.util.NoSuchElementException",
        ));
    };
    let length = (usize::from(last) + 1).max(OUTPUT_LENGTH);
    let mut table: Vec<u8> = (0..length)
        .map(|point| type_of(u32::try_from(point).unwrap_or_default()))
        .collect();
    for (unit, word_type) in mappings {
        table[usize::from(unit)] = word_type;
    }
    Ok(table)
}

/// Whether `unit` ends a line for `.` and `$` of `java.util.regex`.
const fn is_line_terminator(unit: u16) -> bool {
    matches!(unit, 0x0A | 0x0D | 0x85 | 0x2028 | 0x2029)
}

/// `\s` of `java.util.regex`.
const fn is_regex_space(unit: u16) -> bool {
    matches!(unit, 0x20 | 0x09 | 0x0A | 0x0B | 0x0C | 0x0D)
}

/// `(.*)\s*=>\s*(.*)\s*$` found in `rule`: its two groups.
///
/// `.` stops at line terminators and `$` matches only at the end or before
/// one final terminator, so the match lies in the one terminator-free run
/// reaching the end that way; inside it the greedy first group ends at the
/// run's last `=>`.
fn match_rule(rule: &[u16]) -> Option<(&[u16], &[u16])> {
    let length = rule.len();
    let segment_end = if length > 0 && is_line_terminator(rule[length - 1]) {
        length - 1
    } else {
        length
    };
    let segment_start = rule[..segment_end]
        .iter()
        .rposition(|&unit| is_line_terminator(unit))
        .map_or(0, |at| at + 1);
    let segment = &rule[segment_start..segment_end];
    let arrow = segment
        .windows(2)
        .rposition(|pair| pair == [u16::from(b'='), u16::from(b'>')])?;
    let mut value_start = arrow + 2;
    while value_start < segment.len() && is_regex_space(segment[value_start]) {
        value_start += 1;
    }
    Some((&segment[..arrow], &segment[value_start..]))
}

/// `parseType(s)`.
fn parse_type(text: &[u16]) -> Option<u8> {
    match String::from_utf16_lossy(text).as_str() {
        "LOWER" => Some(LOWER),
        "UPPER" => Some(UPPER),
        "ALPHA" => Some(ALPHA),
        "DIGIT" => Some(DIGIT),
        "ALPHANUM" => Some(ALPHANUMERIC),
        "SUBWORD_DELIM" => Some(SUBWORD_DELIMITER),
        _ => None,
    }
}

/// `parseString(s)`: backslash escapes resolved into the 256-unit buffer.
fn parse_string(text: &[u16]) -> Result<Vec<u16>, JavaException> {
    let invalid = || {
        JavaException::illegal_argument(format!(
            "Invalid escaped char in [{}]",
            String::from_utf16_lossy(text)
        ))
    };
    let length = text.len();
    let mut read = 0;
    let mut out = Vec::new();
    while read < length {
        let mut unit = text[read];
        read += 1;
        if unit == u16::from(b'\\') {
            if read >= length {
                return Err(invalid());
            }
            unit = text[read];
            read += 1;
            unit = match unit {
                0x6E => 0x0A,
                0x74 => 0x09,
                0x72 => 0x0D,
                0x62 => 0x08,
                0x66 => 0x0C,
                0x75 => {
                    if read + 3 >= length {
                        return Err(invalid());
                    }
                    let value = parse_hex(&text[read..read + 4])?;
                    read += 4;
                    // `(char)` keeps the low sixteen bits.
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let unit = value as u16;
                    unit
                }
                other => other,
            };
        }
        if out.len() == OUTPUT_LENGTH {
            return Err(JavaException::array_index_out_of_bounds(format!(
                "Index {OUTPUT_LENGTH} out of bounds for length {OUTPUT_LENGTH}"
            )));
        }
        out.push(unit);
    }
    Ok(out)
}

/// `Character.digit(ch, 16)`.
fn hex_digit(unit: u16) -> Option<i32> {
    match unit {
        0x41..=0x46 => Some(i32::from(unit - 0x41 + 10)),
        0x61..=0x66 => Some(i32::from(unit - 0x61 + 10)),
        0xFF21..=0xFF26 => Some(i32::from(unit - 0xFF21 + 10)),
        0xFF41..=0xFF46 => Some(i32::from(unit - 0xFF41 + 10)),
        _ => jdk_character::decimal_digit_value(u32::from(unit)).map(i32::from),
    }
}

/// `Integer.parseInt(s, 16)` over four units, which cannot overflow.
fn parse_hex(text: &[u16]) -> Result<i32, JavaException> {
    let failure = || {
        JavaException::number_format(format!(
            "For input string: \"{}\" under radix 16",
            String::from_utf16_lossy(text)
        ))
    };
    let (negative, digits) = match text.first() {
        Some(0x2D) => (true, &text[1..]),
        Some(0x2B) => (false, &text[1..]),
        _ => (false, text),
    };
    if digits.is_empty() {
        return Err(failure());
    }
    let mut value = 0;
    for &unit in digits {
        value = value * 16 + hex_digit(unit).ok_or_else(failure)?;
    }
    Ok(if negative { -value } else { value })
}
