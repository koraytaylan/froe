//! `String.toLowerCase(Locale)` for `fr_FR` and `nl_NL`, the locales the
//! legacy stemmers pass (JDK 21 `StringUTF16.toLowerCase`,
//! `ConditionalSpecialCasing`). Neither locale has special casing rules
//! or break data of its own.
//!
//! Every code point maps through `Character.toLowerCase` but two: `İ`
//! (U+0130) becomes `i` and a combining dot above, and `Σ` (U+03A3)
//! becomes `ς` when `ConditionalSpecialCasing.isFinalCased` holds: a cased
//! code point before it and none after it, neither scan crossing a
//! boundary of `BreakIterator.getWordInstance(locale)` over the whole
//! string — on the image, a `RuleBasedBreakIterator` over the base word
//! rules for both locales ([`WordBreakIterator`]).

use super::super::super::error::{AnalysisError, AnalysisResult};
use super::super::super::filters::WordBreakIterator;
use super::super::super::jdk_character::{
    LOWERCASE_LETTER, TITLECASE_LETTER, UPPERCASE_LETTER, char_count, code_point_at,
    general_category, push_code_point, to_lower_case,
};

/// `Σ`, GREEK CAPITAL LETTER SIGMA.
const CAPITAL_SIGMA: u32 = 0x03a3;
/// `ς`, GREEK SMALL LETTER FINAL SIGMA.
const FINAL_SIGMA: u32 = 0x03c2;
/// `σ`, GREEK SMALL LETTER SIGMA.
const SMALL_SIGMA: u32 = 0x03c3;
/// `İ`, LATIN CAPITAL LETTER I WITH DOT ABOVE.
const CAPITAL_I_WITH_DOT: u32 = 0x0130;

/// `"text".toLowerCase(locale)`.
pub(crate) fn java_lower_case(units: &[u16]) -> AnalysisResult<Vec<u16>> {
    let mut lowered = Vec::with_capacity(units.len());
    let mut at = 0;
    while at < units.len() {
        let point = code_point_at(units, at, units.len());
        match point {
            CAPITAL_I_WITH_DOT => lowered.extend_from_slice(&[0x69, 0x0307]),
            CAPITAL_SIGMA => {
                let mut words = WordBreakIterator::new(units).ok_or_else(|| {
                    AnalysisError::Unsupported(
                        "the JDK's word break rules did not decode".to_owned(),
                    )
                })?;
                let sigma = if is_final_cased(units, at, &mut words) {
                    FINAL_SIGMA
                } else {
                    SMALL_SIGMA
                };
                push_code_point(&mut lowered, sigma);
            }
            _ => push_code_point(&mut lowered, to_lower_case(point)),
        }
        at += char_count(point);
    }
    Ok(lowered)
}

/// `ConditionalSpecialCasing.isCased`.
fn is_cased(point: u32) -> bool {
    matches!(
        general_category(point),
        LOWERCASE_LETTER | UPPERCASE_LETTER | TITLECASE_LETTER
    ) || matches!(
        point,
        0x02b0..=0x02b8
            | 0x02c0..=0x02c1
            | 0x02e0..=0x02e4
            | 0x0345
            | 0x037a
            | 0x1d2c..=0x1d61
            | 0x2160..=0x217f
            | 0x24b6..=0x24e9
    )
}

/// `ConditionalSpecialCasing.isFinalCased(src, index, locale)`, over a
/// fresh word instance per sigma, as Java's `getWordInstance` gives.
fn is_final_cased(units: &[u16], at: usize, words: &mut WordBreakIterator) -> bool {
    let mut index = at;
    while !words.is_boundary(index) {
        let point = code_point_before(units, index);
        if is_cased(point) {
            let mut after = at + char_count(code_point_at(units, at, units.len()));
            while after < units.len() && !words.is_boundary(after) {
                let next = code_point_at(units, after, units.len());
                if is_cased(next) {
                    return false;
                }
                after += char_count(next);
            }
            return true;
        }
        index -= char_count(point);
    }
    false
}

/// `String.codePointBefore(index)`.
fn code_point_before(units: &[u16], index: usize) -> u32 {
    let last = units[index - 1];
    if (0xdc00..0xe000).contains(&last) && index >= 2 {
        let first = units[index - 2];
        if (0xd800..0xdc00).contains(&first) {
            return 0x1_0000 + ((u32::from(first) - 0xd800) << 10) + (u32::from(last) - 0xdc00);
        }
    }
    u32::from(last)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::super::super::super::filters::WordBreakIterator;
    use super::java_lower_case;

    /// One escaped field of `lower-case-sigma.vectors.txt`.
    fn unescape(field: &str) -> Vec<u16> {
        let mut units = Vec::new();
        let mut rest = field;
        while let Some(first) = rest.chars().next() {
            if first == '\\' {
                units.push(u16::from_str_radix(&rest[2..6], 16).unwrap());
                rest = &rest[6..];
            } else {
                units.push(first as u16);
                rest = &rest[1..];
            }
        }
        units
    }

    /// `String.toLowerCase` for `nl_NL` and `fr_FR`, and the word
    /// instance's boundaries, against the image's JDK over capital-sigma
    /// contexts (`WordBreakData.java`, `gen_sigma_inputs.py`).
    #[test]
    fn lower_case_and_word_boundaries_match_the_image() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/lucene-custom-analysis/lower-case-sigma.vectors.txt");
        let text = fs::read_to_string(path).unwrap();
        let mut differences = Vec::new();
        for line in text.lines() {
            let fields: Vec<&str> = line.split('\t').collect();
            let input = unescape(fields[0]);
            let lowered = java_lower_case(&input).unwrap();
            if lowered != unescape(fields[1]) || lowered != unescape(fields[2]) {
                differences.push(format!("lower case of {}", fields[0]));
            }
            let mut words = WordBreakIterator::new(&input).unwrap();
            let boundaries: Vec<String> = (0..=input.len())
                .filter(|&offset| words.is_boundary(offset))
                .map(|offset| offset.to_string())
                .collect();
            if boundaries.join(",") != fields[3] {
                differences.push(format!("boundaries of {}", fields[0]));
            }
        }
        assert!(
            differences.is_empty(),
            "{} differences: {:?}",
            differences.len(),
            &differences[..differences.len().min(20)]
        );
    }
}
