//! Constructs that consume input: literals, sets, `\R`, back-references
//! and `(?c)` sets (spec §6.1, §6.2, §6.7, §6.8).
//!
//! Written clean-room; no JDK or prior-port source consulted.

use crate::java::unicode::normalizer::{self, Form};

use super::super::charset::{CharSet, Fold, ascii_other_case, unicode_case_matches};
use super::super::grapheme;
use super::{Next, Outcome, Search};

/// Strict upper bound on code points inspected in `run_canonical`, above
/// Unicode's maximum single-character canonical decomposition length of 4.
const MAX_CANONICAL_CLUSTER_POINTS: usize = 8;

/// The code point at `at` (a pair read whole) and its length in units.
pub(super) fn code_point_at(text: &[u16], at: usize) -> (u32, usize) {
    grapheme::code_point_at(text, at)
}

/// The code point that ends at `at` (a pair read whole) and its length.
pub(super) fn code_point_before(text: &[u16], at: usize) -> (u32, usize) {
    let unit = u32::from(text[at - 1]);
    if (0xDC00..0xE000).contains(&unit)
        && at >= 2
        && (0xD800..0xDC00).contains(&u32::from(text[at - 2]))
    {
        let high = u32::from(text[at - 2]);
        return (0x1_0000 + ((high - 0xD800) << 10) + (unit - 0xDC00), 2);
    }
    (unit, 1)
}

/// Whether input code point `found` matches literal `wanted` under `fold`.
pub(super) fn literal_matches(wanted: u32, found: u32, fold: Fold) -> bool {
    if wanted == found {
        return true;
    }
    match fold {
        Fold::None => false,
        Fold::Ascii => wanted < 0x80 && found < 0x80 && ascii_other_case(wanted) == found,
        Fold::Unicode => unicode_case_matches(wanted, found),
    }
}

/// The line terminators `\R` accepts as one unit.
fn is_vertical_break(unit: u16) -> bool {
    matches!(unit, 0x0A..=0x0D | 0x85 | 0x2028 | 0x2029)
}

impl<'a> Search<'a> {
    /// A literal run at `at`: where it ends.
    pub(super) fn match_text(
        &self,
        points: &[u32],
        fold: Fold,
        by_code_point: bool,
        at: usize,
    ) -> Option<usize> {
        let text = self.text;
        let mut position = at;
        for &wanted in points {
            if position >= text.len() {
                return None;
            }
            let (found, length) = if by_code_point {
                code_point_at(text, position)
            } else {
                (u32::from(text[position]), 1)
            };
            if !literal_matches(wanted, found, fold) {
                return None;
            }
            position += length;
        }
        Some(position)
    }

    /// One character from `set` at `at`: where it ends.
    pub(super) fn match_char(&self, set: &CharSet, wide: bool, at: usize) -> Option<usize> {
        if at >= self.text.len() {
            return None;
        }
        let (point, length) = if wide {
            code_point_at(self.text, at)
        } else {
            (u32::from(self.text[at]), 1)
        };
        set.contains(point).then_some(at + length)
    }

    /// `\R`: `\r\n`, which can give back its `\n`, or one terminator.
    pub(super) fn run_line_break(&mut self, at: usize, next: Next<'_, 'a>) -> Outcome {
        let text = self.text;
        let Some(&unit) = text.get(at) else {
            return Ok(false);
        };
        if unit == 0x0D && text.get(at + 1) == Some(&0x0A) && next(self, at + 2)? {
            return Ok(true);
        }
        if is_vertical_break(unit) {
            return next(self, at + 1);
        }
        Ok(false)
    }

    /// A back-reference at `at`: where it ends (spec §6.7).
    pub(super) fn match_backreference(&self, group: usize, fold: Fold, at: usize) -> Option<usize> {
        let (start, end) = (*self.groups.get(group)?)?;
        let length = end - start;
        let text = self.text;
        if at + length > text.len() {
            return None;
        }
        if fold == Fold::None {
            return (text[start..end] == text[at..at + length]).then_some(at + length);
        }
        let mut offset = 0;
        while offset < length {
            let (wanted, wanted_length) = code_point_at(&text[..end], start + offset);
            let (found, _) = code_point_at(&text[..at + length], at + offset);
            let same = wanted == found
                || if fold == Fold::Ascii {
                    wanted < 0x80 && found < 0x80 && ascii_other_case(wanted) == found
                } else {
                    use crate::java::unicode::character::{to_lower_case, to_upper_case};
                    to_upper_case(wanted) == to_upper_case(found)
                        || to_lower_case(to_upper_case(wanted))
                            == to_lower_case(to_upper_case(found))
                };
            if !same {
                return None;
            }
            offset += wanted_length;
        }
        Some(at + length)
    }

    /// A class or property under `(?c)` (spec §6.8).
    pub(super) fn run_canonical(
        &mut self,
        set: &'a CharSet,
        at: usize,
        next: Next<'_, 'a>,
    ) -> Outcome {
        let text = self.text;
        if at >= text.len() {
            return Ok(false);
        }
        let (points, ends) = grapheme::cluster_prefix(text, at, MAX_CANONICAL_CLUSTER_POINTS);
        if points.len() == 1 {
            return if set.contains(points[0]) {
                next(self, ends[0])
            } else {
                Ok(false)
            };
        }
        for count in (2..=points.len()).rev() {
            let composed = normalizer::normalize_code_points(&points[..count], Form::Nfc);
            if composed.len() == 1 && set.contains(composed[0]) && next(self, ends[count - 1])? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use crate::java::unicode::normalizer::{self, Form};
    use crate::regex::Pattern;

    use super::MAX_CANONICAL_CLUSTER_POINTS;

    #[test]
    fn canonical_decompositions_fit_within_cluster_prefix_bound() {
        for &point in normalizer::canonically_decomposable() {
            let decomposed = normalizer::normalize_code_points(&[point], Form::Nfd);
            assert!(
                decomposed.len() <= 4 && decomposed.len() < MAX_CANONICAL_CLUSTER_POINTS,
                "U+{point:04X} decomposes to {} code points",
                decomposed.len()
            );
        }
    }

    #[test]
    fn canonical_match_over_huge_combining_run_terminates_quickly() {
        let pattern = Pattern::compile("(?c)[b]").expect("compiles");
        let input = format!("a{}", "\u{0301}".repeat(50_000));
        assert_eq!(pattern.find(&input), Ok(false));
    }
}
