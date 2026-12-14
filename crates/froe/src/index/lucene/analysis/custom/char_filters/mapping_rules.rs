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
use crate::java_number::{NumberFormatError, parse_int};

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

/// Matches `"(.*)"\s*=>\s*"(.*)"\s*$` in O(L) time, preserving Java's
/// leftmost-start, longest-first-group, longest-second-group order.
fn find_rule_groups(line: &[u16]) -> Option<((usize, usize), (usize, usize))> {
    // Only the last quote in the line can satisfy `matches_tail`, because any
    // earlier quote has at least one later quote after it and `"` is neither
    // `\s` nor a line terminator.
    let last_quote = line.iter().rposition(|&unit| unit == QUOTE)?;
    if !matches_tail(line, last_quote + 1) {
        return None;
    }
    let min_second_start = line[..last_quote]
        .iter()
        .rposition(|&unit| is_line_terminator(unit))
        .map_or(0, |index| index + 1);

    let mut seg_start = 0;
    while seg_start < line.len() {
        let seg_end = dot_limit(line, seg_start);
        if let Some(rel_start) = line[seg_start..seg_end]
            .iter()
            .position(|&unit| unit == QUOTE)
        {
            let start = seg_start + rel_start;
            for first_end in (start + 1..seg_end).rev() {
                if line[first_end] != QUOTE {
                    continue;
                }
                if let Some(second_start) = arrow(line, first_end + 1)
                    && (min_second_start..=last_quote).contains(&second_start)
                {
                    return Some(((start + 1, first_end), (second_start, last_quote)));
                }
            }
        }
        seg_start = seg_end + 1;
    }
    None
}

/// `Integer.parseInt(text, 16)` of the four units after `\\u`, through the
/// clean-room `crate::java_number` (inventory R29b); its
/// `NumberFormatException` propagates unchanged, message included.
fn parse_hexadecimal(text: &[u16]) -> AnalysisResult<i32> {
    parse_int(text, 16).map_err(|error| {
        match error.message_units() {
            Some(message) => JavaException::with_units(NumberFormatError::CLASS_NAME, message),
            None => JavaException::without_message(NumberFormatError::CLASS_NAME),
        }
        .into()
    })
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
    let Some(((first_start, first_end), (second_start, second_end))) = find_rule_groups(line)
    else {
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

#[cfg(test)]
mod tests {
    use super::super::super::error::AnalysisError;
    use super::{
        QUOTE, arrow, dot_limit, find_rule_groups, matches_tail, parse_hexadecimal, parse_rule,
    };
    use crate::clean_room::{self, Case, Outcome, escape::escape_utf16};

    /// `HexProbe`'s result column: the int, `/`, and the `char` cast as hex.
    fn parse(case: &Case) -> Outcome {
        let units = case.input_utf16().expect("well-formed probe text");
        match parse_hexadecimal(&units) {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "the rule keeps Java's (char) cast"
            )]
            Ok(value) => Outcome::returned(&format!("{value}/{:x}", value as u16)),
            Err(AnalysisError::Java(exception)) => match exception.message_units() {
                Some(message) => Outcome::Threw {
                    class: exception.class_name.clone(),
                    message: escape_utf16(&message),
                },
                None => Outcome::threw_without_message(&exception.class_name),
            },
            Err(other) => Outcome::threw("froe", &other.to_string()),
        }
    }

    /// `Integer.parseInt(text, 16)` over the four units of a `\uXXXX`
    /// escape (inventory R29b): hand-picked, a unit sweep and seeded texts.
    #[test]
    fn unicode_escape_digits_match_the_image() {
        for file in [
            "r29b-mapping-hex/hand.tsv",
            "r29b-mapping-hex/sweep-selected.tsv.gz",
            "r29b-mapping-hex/fuzz-seed-20261211.tsv.gz",
        ] {
            clean_room::load(file).compare(parse).assert_conforms();
        }
    }

    /// Every `*.tsv.gz` in `FROE_R29B_FUZZ_DIRECTORY` (`sweep full`, large
    /// `fuzz` runs): the uncommitted full parity corpus (process.md §4.5).
    #[test]
    #[ignore = "runs the uncommitted full corpus; set FROE_R29B_FUZZ_DIRECTORY"]
    fn full_parity_corpus_matches_the_image() {
        let directory =
            std::env::var("FROE_R29B_FUZZ_DIRECTORY").expect("set FROE_R29B_FUZZ_DIRECTORY");
        let cases = clean_room::compare_directory(&directory, parse);
        eprintln!("{cases} cases conform");
    }

    /// A rule's `\uXXXX` escapes reach the key and the replacement.
    #[test]
    fn rules_decode_unicode_escapes() {
        let line: Vec<u16> = r#""Aé" => "￿\u-001""#.encode_utf16().collect();
        let (key, value) = parse_rule(&line, "mapping.txt").expect("a valid rule");
        assert_eq!(key, [0x41, 0xe9]);
        assert_eq!(value, [0xffff, 0xffff]);
    }

    /// Reference O(L^3) matcher for parity testing against `find_rule_groups`.
    fn reference_find_rule_groups(line: &[u16]) -> Option<((usize, usize), (usize, usize))> {
        (0..line.len())
            .filter(|&start| line[start] == QUOTE)
            .find_map(|start| {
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
            })
    }

    /// Regression test: long invalid rules reject in linear time, and valid
    /// multi-arrow / escaped-quote / multiline rules preserve exact Lucene parity.
    #[test]
    fn parse_rule_linear_on_invalid_rules_and_matches_reference() {
        let invalid = format!("{}{}x", "\"=>\"".repeat(1000), " ".repeat(5000));
        let invalid_units: Vec<u16> = invalid.encode_utf16().collect();
        assert!(parse_rule(&invalid_units, "mapping.txt").is_err());

        // Also test an invalid rule whose tail *does* satisfy `matches_tail`.
        let invalid_with_valid_tail = format!("{}=>\"\n\"", "\"".repeat(2000));
        let invalid_tail_units: Vec<u16> = invalid_with_valid_tail.encode_utf16().collect();
        assert!(parse_rule(&invalid_tail_units, "mapping.txt").is_err());

        // Valid multi-arrow rule with escaped quotes: greedy first group wins.
        let multi_arrow: Vec<u16> =
            r#""a\"=>\"b" => "c\"=>\"d" => "e\"f""#.encode_utf16().collect();
        let (key, value) = parse_rule(&multi_arrow, "mapping.txt").expect("valid multi-arrow rule");
        assert_eq!(String::from_utf16_lossy(&key), r#"a"=>"b" => "c"=>"d"#);
        assert_eq!(String::from_utf16_lossy(&value), r#"e"f"#);

        // Line-terminator, whitespace, and quote parity against reference matcher.
        let tricky = [
            "",
            r#""""#,
            r#""" => """#,
            "\"a\"\n=>\"b\"",
            "\"a\"\r\n=>\n\"b\"\r",
            "\"a\"\u{0085}=>\"b\"",
            "\"a\"=>\"b\"\u{2028}",
            "\"a\"=>\"b\"\n   ",
            "\"a\"=>\"b\"\n\"c\"",
            "x\n\"a\"=>\"b\"\ny",
            "\"a\"\n\"b\"=>\"c\"",
            r#""\"=>\"" => "\"=>\"""#,
            r#""a"=>"b"=>"c""#,
        ];
        for sample in tricky {
            let units: Vec<u16> = sample.encode_utf16().collect();
            assert_eq!(
                find_rule_groups(&units),
                reference_find_rule_groups(&units),
                "mismatch on {sample:?}"
            );
        }
    }
}
