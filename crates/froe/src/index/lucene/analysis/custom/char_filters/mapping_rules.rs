//! `MappingCharFilterFactory.parseRules` and `parseString`: a rule line is
//! matched by `find()` with the pattern `"(.*)"\s*=>\s*"(.*)"\s*$`, and each
//! group is unescaped (`\\`, `\"`, `\n`, `\t`, `\r`, `\b`, `\f`, `\uXXXX`;
//! any other escaped character stands for itself).
//!
//! The pattern is simple enough to match by hand with `java.util.regex`'s
//! attempt order: the leftmost opening quote, then the longest first group,
//! then the longest second group. `.` stops at the line terminators
//! `\n`, `\r`, U+0085, U+2028 and U+2029, and `$` also matches before one
//! final terminator.

use super::super::error::{AnalysisResult, JavaException};
use super::super::jdk_character::decimal_digit_value;

/// `"`.
const QUOTE: u16 = b'"' as u16;

/// Whether `.` refuses the unit.
const fn is_line_terminator(unit: u16) -> bool {
    matches!(unit, 0x0a | 0x0d | 0x85 | 0x2028 | 0x2029)
}

/// `\s` without `UNICODE_CHARACTER_CLASS`: `[ \t\n\x0B\f\r]`.
const fn is_space(unit: u16) -> bool {
    matches!(unit, 0x20 | 0x09 | 0x0a | 0x0b | 0x0c | 0x0d)
}

/// A message quoting `units` (a Java string, which may hold unpaired
/// surrogates) between `before` and `after`.
pub(crate) fn quoted(before: &str, units: &[u16], after: &str) -> Vec<u16> {
    let mut message: Vec<u16> = before.encode_utf16().collect();
    message.extend_from_slice(units);
    message.extend(after.encode_utf16());
    message
}

/// The first index at or after `from` that `.` cannot pass.
fn dot_limit(line: &[u16], from: usize) -> usize {
    line[from..]
        .iter()
        .position(|&unit| is_line_terminator(unit))
        .map_or(line.len(), |offset| from + offset)
}

/// `\s*$` at `from`.
fn matches_tail(line: &[u16], from: usize) -> bool {
    let rest = &line[from..];
    let spaces = rest.iter().take_while(|&&unit| is_space(unit)).count();
    let after = &rest[spaces..];
    after.is_empty() || (after.len() == 1 && is_line_terminator(after[0]))
}

/// `\s*=>\s*"` at `from`: where the second group starts.
fn arrow(line: &[u16], from: usize) -> Option<usize> {
    let mut at = from;
    while at < line.len() && is_space(line[at]) {
        at += 1;
    }
    if line.get(at) != Some(&u16::from(b'=')) || line.get(at + 1) != Some(&u16::from(b'>')) {
        return None;
    }
    at += 2;
    while at < line.len() && is_space(line[at]) {
        at += 1;
    }
    (line.get(at) == Some(&QUOTE)).then_some(at + 1)
}

/// The match from an opening quote at `start`: both groups' ranges.
fn match_at(line: &[u16], start: usize) -> Option<((usize, usize), (usize, usize))> {
    let first_limit = dot_limit(line, start + 1);
    for first_end in (start + 1..first_limit).rev() {
        if line[first_end] != QUOTE {
            continue;
        }
        let Some(second_start) = arrow(line, first_end + 1) else {
            continue;
        };
        let second_limit = dot_limit(line, second_start);
        for second_end in (second_start..second_limit).rev() {
            if line[second_end] == QUOTE && matches_tail(line, second_end + 1) {
                return Some(((start + 1, first_end), (second_start, second_end)));
            }
        }
    }
    None
}

/// `Character.digit(unit, 16)`.
fn hexadecimal_digit(unit: u16) -> Option<i32> {
    match unit {
        0x30..=0x39 => Some(i32::from(unit - 0x30)),
        0x41..=0x46 => Some(i32::from(unit - 0x41) + 10),
        0x61..=0x66 => Some(i32::from(unit - 0x61) + 10),
        0xff21..=0xff26 => Some(i32::from(unit - 0xff21) + 10),
        0xff41..=0xff46 => Some(i32::from(unit - 0xff41) + 10),
        _ => decimal_digit_value(u32::from(unit)).map(i32::from),
    }
}

/// `Integer.parseInt(text, 16)` of four units.
fn parse_hexadecimal(text: &[u16]) -> AnalysisResult<i32> {
    let failure = || -> AnalysisResult<i32> {
        Err(JavaException::with_units(
            "java.lang.NumberFormatException",
            &quoted("For input string: \"", text, "\" under radix 16"),
        )
        .into())
    };
    let (negative, digits) = match text[0] {
        0x2d => (true, &text[1..]),
        0x2b => (false, &text[1..]),
        unit if unit < 0x30 => return failure(),
        _ => (false, text),
    };
    let mut value = 0;
    for &unit in digits {
        let Some(digit) = hexadecimal_digit(unit) else {
            return failure();
        };
        value = value * 16 + digit;
    }
    Ok(if negative { -value } else { value })
}

/// `parseString(s)`.
fn parse_string(text: &[u16]) -> AnalysisResult<Vec<u16>> {
    let invalid = || -> AnalysisResult<Vec<u16>> {
        Err(JavaException::with_units(
            "java.lang.IllegalArgumentException",
            &quoted("Invalid escaped char in [", text, "]"),
        )
        .into())
    };
    let mut out = Vec::new();
    let mut read = 0;
    while read < text.len() {
        let mut unit = text[read];
        read += 1;
        if unit == u16::from(b'\\') {
            if read >= text.len() {
                return invalid();
            }
            unit = text[read];
            read += 1;
            unit = match unit {
                0x6e => 0x0a,
                0x74 => 0x09,
                0x72 => 0x0d,
                0x62 => 0x08,
                0x66 => 0x0c,
                0x75 => {
                    if read + 3 >= text.len() {
                        return invalid();
                    }
                    let value = parse_hexadecimal(&text[read..read + 4])?;
                    read += 4;
                    value as u16
                }
                other => other,
            };
        }
        if out.len() == 256 {
            return Err(JavaException::array_index_out_of_bounds(
                "Index 256 out of bounds for length 256",
            )
            .into());
        }
        out.push(unit);
    }
    Ok(out)
}

/// One rule line: the key and its replacement, both unescaped.
pub(crate) fn parse_rule(line: &[u16], mapping: &str) -> AnalysisResult<(Vec<u16>, Vec<u16>)> {
    let found = (0..line.len())
        .filter(|&start| line[start] == QUOTE)
        .find_map(|start| match_at(line, start));
    let Some(((first_start, first_end), (second_start, second_end))) = found else {
        return Err(JavaException::with_units(
            "java.lang.IllegalArgumentException",
            &quoted(
                "Invalid Mapping Rule : [",
                line,
                &format!("], file = {mapping}"),
            ),
        )
        .into());
    };
    let key = parse_string(&line[first_start..first_end])?;
    let value = parse_string(&line[second_start..second_end])?;
    Ok((key, value))
}
