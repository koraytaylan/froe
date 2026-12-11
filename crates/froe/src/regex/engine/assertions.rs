//! Zero-width tests: `^ $ \A \z \Z \G`, `\b \B` and `\b{g}` (spec §6.2,
//! §6.9).
//!
//! Written clean-room; no JDK or prior-port source consulted.

use crate::java::unicode::character::{self, category};

use super::super::IndexRead;
use super::super::charset::is_unicode_word;
use super::super::grapheme;
use super::super::syntax::tree::Anchor;
use super::atoms::{code_point_at, code_point_before};
use super::{Abort, Search};

const NEWLINE: u16 = 0x0A;
const CARRIAGE_RETURN: u16 = 0x0D;

fn is_line_terminator(unit: u16, unix_lines: bool) -> bool {
    if unix_lines {
        unit == NEWLINE
    } else {
        matches!(unit, 0x0A | 0x0D | 0x85 | 0x2028 | 0x2029)
    }
}

impl Search<'_> {
    pub(super) fn anchor_holds(&mut self, anchor: Anchor, at: usize) -> Result<bool, Abort> {
        let text = self.text;
        Ok(match anchor {
            Anchor::TextStart => at == 0,
            Anchor::TextEnd => at == text.len(),
            Anchor::PreviousMatchEnd => at == self.carried.previous_end,
            Anchor::LineStart { unix_lines } => line_start(text, at, unix_lines),
            Anchor::LineEnd { unix_lines } => line_end(text, at, unix_lines),
            Anchor::TextEndBeforeTerminator { unix_lines } => {
                text_end_before_terminator(text, at, unix_lines)
            }
            Anchor::WordBoundary { negated, unicode } => {
                let boundary =
                    word_side_before(text, at, unicode) != word_side_after(text, at, unicode);
                boundary != negated
            }
            Anchor::GraphemeBoundary => self.grapheme_boundary(at)?,
        })
    }

    /// `\b{g}` as Java 21 answers it: measured from the end of the most
    /// recent sub-match, not from `at` (spec §6.9).
    fn grapheme_boundary(&self, at: usize) -> Result<bool, Abort> {
        let text = self.text;
        if at == 0 || at == text.len() {
            return Ok(true);
        }
        let high = (0xD800..0xDC00).contains(&text[at - 1]);
        let low = (0xDC00..0xE000).contains(&text[at]);
        if high && low {
            return Ok(false);
        }
        let anchor = self.carried.grapheme_anchor;
        if anchor >= text.len() {
            let length = text.len() as i64;
            return Err(Abort::Read(IndexRead::new(anchor as i64, length)));
        }
        Ok(grapheme::cluster_end(text, anchor) <= at)
    }
}

/// `^` under `m`.
fn line_start(text: &[u16], at: usize, unix_lines: bool) -> bool {
    if at == text.len() {
        return false;
    }
    if at == 0 {
        return true;
    }
    let before = text[at - 1];
    if !is_line_terminator(before, unix_lines) {
        return false;
    }
    !(before == CARRIAGE_RETURN && text[at] == NEWLINE && !unix_lines)
}

/// `$` under `m`.
fn line_end(text: &[u16], at: usize, unix_lines: bool) -> bool {
    let Some(&unit) = text.get(at) else {
        return true;
    };
    if !is_line_terminator(unit, unix_lines) {
        return false;
    }
    unix_lines || !(unit == NEWLINE && at > 0 && text[at - 1] == CARRIAGE_RETURN)
}

/// `$` without `m`, and `\Z`.
fn text_end_before_terminator(text: &[u16], at: usize, unix_lines: bool) -> bool {
    let length = text.len();
    if at == length {
        return true;
    }
    if unix_lines {
        return at + 1 == length && text[at] == NEWLINE;
    }
    if at + 2 == length && text[at] == CARRIAGE_RETURN && text[at + 1] == NEWLINE {
        return true;
    }
    at + 1 == length
        && is_line_terminator(text[at], false)
        && !(text[at] == NEWLINE && at > 0 && text[at - 1] == CARRIAGE_RETURN)
}

fn is_word(point: u32, unicode: bool) -> bool {
    if unicode {
        is_unicode_word(point)
    } else {
        point < 0x80
            && (char::from_u32(point).is_some_and(|letter| letter.is_ascii_alphanumeric())
                || point == 0x5F)
    }
}

/// Whether the non-spacing mark starting at `mark` follows a letter or
/// digit, scanning back one unit at a time over marks.
fn has_base(text: &[u16], mark: usize) -> bool {
    let mut at = mark;
    while at > 0 {
        at -= 1;
        let unit = u32::from(text[at]);
        if character::general_category(unit) != category::NON_SPACING_MARK {
            return character::is_letter_or_digit(unit);
        }
    }
    false
}

fn word_side_before(text: &[u16], at: usize, unicode: bool) -> bool {
    if at == 0 {
        return false;
    }
    let (point, length) = code_point_before(text, at);
    is_word(point, unicode)
        || (character::general_category(point) == category::NON_SPACING_MARK
            && has_base(text, at - length))
}

fn word_side_after(text: &[u16], at: usize, unicode: bool) -> bool {
    if at >= text.len() {
        return false;
    }
    let (point, _) = code_point_at(text, at);
    is_word(point, unicode)
        || (character::general_category(point) == category::NON_SPACING_MARK && has_base(text, at))
}
