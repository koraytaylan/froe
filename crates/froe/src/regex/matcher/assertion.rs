//! Anchors, boundaries, lookaround, graphemes and canonical equivalence —
//! `docs/analysis/java-regex.md` §5.2, §5.5, §5.6, §5.8 and §5.9.

use super::{Matcher, char_count, is_high_surrogate, is_low_surrogate};
use crate::regex::RegexError;
use crate::regex::grapheme::{GraphemeType, grapheme_type, should_break};
use crate::regex::node::{Kind, Lines, NodeId, Polarity, Reading};
use crate::regex::normalization::nfc;
use crate::regex::predicate::{Named, Predicate};
use crate::regex::unicode::{category, general_category};

use super::repetition::{GroupState, LoopShape, Repetition};

/// Whether a code unit ends a line for `^` and `$` (not counting `\r\n`).
fn is_line_terminator(unit: u16) -> bool {
    matches!(unit, 0x0A | 0x0D | 0x85 | 0x2028 | 0x2029)
}

impl Matcher<'_> {
    /// The nodes `dispatch` hands on: anchors, boundaries, lookaround and
    /// canonical equivalence here, quantifiers in `repeated`. Each arm only
    /// calls: a debug build gives a match one frame slot per arm's
    /// temporaries, and this frame is on the stack once per node call.
    pub(super) fn dispatch_composite(
        &mut self,
        node: NodeId,
        position: i32,
    ) -> Result<bool, RegexError> {
        let program = self.program;
        let next = program.nodes[node].next;
        match &program.nodes[node].kind {
            Kind::Begin => self.anchor(next, position, 0),
            Kind::End => self.anchor(next, position, self.to),
            Kind::LastMatch => self.anchor(next, position, self.old_last),
            Kind::Caret { lines } => self.caret(next, position, *lines),
            Kind::Dollar {
                lines: Lines::Any,
                multiline,
            } => self.dollar(next, position, *multiline),
            Kind::Dollar {
                lines: Lines::Unix,
                multiline,
            } => self.unix_dollar(next, position, *multiline),
            Kind::LineEnding => self.line_ending(next, position),
            Kind::Bound {
                polarity,
                unicode_word,
            } => self.bound(next, position, *polarity, *unicode_word),
            Kind::GraphemeBound => self.grapheme_bound(next, position),
            Kind::Grapheme => self.grapheme(next, position),
            Kind::CanonicalProperty { predicate } => {
                self.canonical_property(next, position, predicate)
            }
            Kind::Lookahead { .. } | Kind::Lookbehind { .. } => self.lookaround(node, position),
            _ => self.repeated(node, position),
        }
    }

    fn anchor(&mut self, next: NodeId, position: i32, required: i32) -> Result<bool, RegexError> {
        Ok(position == required && self.match_at(next, position)?)
    }

    /// `\X`.
    fn grapheme(&mut self, next: NodeId, position: i32) -> Result<bool, RegexError> {
        if position >= self.to {
            return Ok(false);
        }
        let end = self.next_boundary(position, self.to)?;
        self.match_at(next, end)
    }

    /// `Pos`, `Neg`, `Behind`, `BehindS`, `NotBehind`, `NotBehindS`.
    fn lookaround(&mut self, node: NodeId, position: i32) -> Result<bool, RegexError> {
        let program = self.program;
        let next = program.nodes[node].next;
        let (matched, polarity) = match &program.nodes[node].kind {
            Kind::Lookahead {
                condition,
                polarity,
            } => (self.match_at(*condition, position)?, *polarity),
            Kind::Lookbehind {
                condition,
                minimum,
                maximum,
                polarity,
                reading,
            } => (
                self.lookbehind(*condition, position, (*minimum, *maximum), *reading)?,
                *polarity,
            ),
            _ => unreachable!("only lookaround reaches here"),
        };
        Ok(matched == (polarity == Polarity::Positive) && self.match_at(next, position)?)
    }

    /// The quantifier nodes.
    fn repeated(&mut self, node: NodeId, position: i32) -> Result<bool, RegexError> {
        let program = self.program;
        let next = program.nodes[node].next;
        match &program.nodes[node].kind {
            Kind::Optional { atom, mode } => self.optional(*atom, next, position, *mode),
            Kind::Repeat {
                atom,
                minimum,
                maximum,
                mode,
            } => self.repeat(
                Repetition {
                    atom: *atom,
                    next,
                    minimum: *minimum,
                    maximum: *maximum,
                },
                position,
                *mode,
            ),
            Kind::GroupRepeat {
                atom,
                minimum,
                maximum,
                mode,
                local,
                slot,
                capture,
            } => self.group_repeat(
                Repetition {
                    atom: *atom,
                    next,
                    minimum: *minimum,
                    maximum: *maximum,
                },
                GroupState {
                    local: *local,
                    slot: *slot,
                    capture: *capture,
                },
                position,
                *mode,
            ),
            Kind::GreedyProperty {
                predicate,
                minimum,
                reading,
            } => self.greedy_property(next, position, predicate, (*minimum, *reading)),
            Kind::LoopEntry { loop_node } => self.loop_entry(*loop_node, position),
            Kind::Loop { .. } => self.loop_iteration(node, position),
            _ => unreachable!("dispatch handles node {node} itself"),
        }
    }

    pub(super) fn loop_shape(&self, loop_node: NodeId) -> (LoopShape, crate::regex::node::Mode) {
        let node = &self.program.nodes[loop_node];
        let Kind::Loop {
            body,
            count_local,
            begin_local,
            minimum,
            maximum,
            memo,
            mode,
        } = node.kind
        else {
            unreachable!("a loop entry always points at its loop");
        };
        let shape = LoopShape {
            body,
            next: node.next,
            count_local,
            begin_local,
            minimum,
            maximum,
            memo,
        };
        (shape, mode)
    }

    // ------------------------------------------------------------------
    // Lines (§5.2)

    /// `Caret` / `UnixCaret`: multiline `^`, never at the very end.
    fn caret(&mut self, next: NodeId, position: i32, lines: Lines) -> Result<bool, RegexError> {
        if position == self.to {
            return Ok(false);
        }
        if position > 0 {
            let before = self.unit(position - 1)?;
            let starts_line = match lines {
                Lines::Unix => before == 0x0A,
                Lines::Any => {
                    is_line_terminator(before) && !(before == 0x0D && self.unit(position)? == 0x0A)
                }
            };
            if !starts_line {
                return Ok(false);
            }
        }
        self.match_at(next, position)
    }

    /// `Dollar` (§5.2): `$`, and `\Z` with `multiline` false.
    fn dollar(&mut self, next: NodeId, position: i32, multiline: bool) -> Result<bool, RegexError> {
        let end = self.to;
        if !multiline {
            if position < end - 2 {
                return Ok(false);
            }
            if position == end - 2
                && (self.unit(position)? != 0x0D || self.unit(position + 1)? != 0x0A)
            {
                return Ok(false);
            }
        }
        if position < end {
            let unit = self.unit(position)?;
            if unit == 0x0A {
                if position > 0 && self.unit(position - 1)? == 0x0D {
                    return Ok(false);
                }
                if multiline {
                    return self.match_at(next, position);
                }
            } else if is_line_terminator(unit) {
                if multiline {
                    return self.match_at(next, position);
                }
            } else {
                return Ok(false);
            }
        }
        self.match_at(next, position)
    }

    /// `UnixDollar`.
    fn unix_dollar(
        &mut self,
        next: NodeId,
        position: i32,
        multiline: bool,
    ) -> Result<bool, RegexError> {
        if position < self.to {
            if self.unit(position)? != 0x0A || !multiline && position != self.to - 1 {
                return Ok(false);
            }
            if multiline {
                return self.match_at(next, position);
            }
        }
        self.match_at(next, position)
    }

    /// `\R`: not atomic on its own — after `\r` it tries `\r\n` first.
    fn line_ending(&mut self, next: NodeId, position: i32) -> Result<bool, RegexError> {
        if position >= self.to {
            return Ok(false);
        }
        let unit = self.unit(position)?;
        if matches!(unit, 0x0A | 0x0B | 0x0C | 0x85 | 0x2028 | 0x2029) {
            return self.match_at(next, position + 1);
        }
        if unit != 0x0D {
            return Ok(false);
        }
        let after = position + 1;
        if after < self.to && self.unit(after)? == 0x0A && self.match_at(next, after + 1)? {
            return Ok(true);
        }
        self.match_at(next, after)
    }

    // ------------------------------------------------------------------
    // Boundaries (§5.2, §5.9)

    /// `\b` / `\B`.
    fn bound(
        &mut self,
        next: NodeId,
        position: i32,
        polarity: Polarity,
        unicode_word: bool,
    ) -> Result<bool, RegexError> {
        let is_word = |point: u32| {
            if unicode_word {
                Predicate::Named(Named::Word).test(point)
            } else {
                point == u32::from(b'_')
                    || u8::try_from(point).is_ok_and(|byte| byte.is_ascii_alphanumeric())
            }
        };
        let mut left = false;
        if position > 0 {
            let point = self.code_point_before(position)?;
            left = is_word(point) || self.is_based_mark(point, position - 1)?;
        }
        let mut right = false;
        if position < self.to {
            let point = self.code_point_at(position)?;
            right = is_word(point) || self.is_based_mark(point, position)?;
        }
        let is_boundary = left != right;
        if is_boundary != (polarity == Polarity::Positive) {
            return Ok(false);
        }
        self.match_at(next, position)
    }

    /// A non-spacing mark with a letter or digit before it, searched one
    /// code unit at a time from `from` down to the start.
    fn is_based_mark(&mut self, point: u32, from: i32) -> Result<bool, RegexError> {
        if general_category(point) != category::NON_SPACING_MARK {
            return Ok(false);
        }
        let mut at = from;
        while at >= 0 {
            self.charge()?;
            let point = self.code_point_at(at)?;
            if Predicate::Named(Named::LetterOrDigit).test(point) {
                return Ok(true);
            }
            if general_category(point) != category::NON_SPACING_MARK {
                return Ok(false);
            }
            at -= 1;
        }
        Ok(false)
    }

    /// `\b{g}`: tests the boundary after `last`, not around the position.
    fn grapheme_bound(&mut self, next: NodeId, position: i32) -> Result<bool, RegexError> {
        if position != 0 && position < self.to {
            let before = self.unit(position - 1)?;
            if is_high_surrogate(before) && is_low_surrogate(self.unit(position)?) {
                return Ok(false);
            }
            if self.next_boundary(self.last, self.to)? > position {
                return Ok(false);
            }
        }
        self.match_at(next, position)
    }

    /// `Grapheme.nextBoundary(seq, offset, limit)` (§7.3); reading the code
    /// point at `offset == length` throws, as Java's does.
    pub(super) fn next_boundary(&mut self, offset: i32, limit: i32) -> Result<i32, RegexError> {
        if offset < 0 || offset > limit || limit > self.length() {
            return Err(RegexError::IndexOutOfBounds(self.read_past(offset)));
        }
        let first = self.code_point_at(offset)?;
        let mut boundary = offset + char_count(first);
        let mut previous = grapheme_type(first);
        let mut regional_indicators = i32::from(previous == GraphemeType::RegionalIndicator);
        let pictographic_sequence = previous == GraphemeType::ExtendedPictographic;
        while boundary < limit {
            self.charge()?;
            let point = self.code_point_at(boundary)?;
            let current = grapheme_type(point);
            let joins_pictographs = pictographic_sequence
                && previous == GraphemeType::ZeroWidthJoiner
                && current == GraphemeType::ExtendedPictographic;
            let pairs_indicators = regional_indicators % 2 == 1
                && previous == GraphemeType::RegionalIndicator
                && current == GraphemeType::RegionalIndicator;
            if !joins_pictographs && !pairs_indicators && should_break(previous, current) {
                break;
            }
            regional_indicators += i32::from(current == GraphemeType::RegionalIndicator);
            previous = current;
            boundary += char_count(point);
        }
        Ok(boundary)
    }

    // ------------------------------------------------------------------
    // Lookbehind (§5.6)

    /// Scans start positions from `position - minimum` down to
    /// `position - maximum`, both wrapping as Java's `int`s do.
    fn lookbehind(
        &mut self,
        condition: NodeId,
        position: i32,
        (minimum, maximum): (i32, i32),
        reading: Reading,
    ) -> Result<bool, RegexError> {
        let saved = self.lookbehind_to;
        self.lookbehind_to = position;
        let (mut start, lowest) = match reading {
            Reading::Unit => (
                position.wrapping_sub(minimum),
                position.wrapping_sub(maximum).max(0),
            ),
            Reading::CodePoint => {
                let farthest = self.count_chars(position, maximum.wrapping_neg())?;
                let nearest = self.count_chars(position, minimum.wrapping_neg())?;
                (position - nearest, (position - farthest).max(0))
            }
        };
        let mut found = false;
        while !found && start >= lowest {
            found = self.match_at(condition, start)?;
            start -= match reading {
                Reading::CodePoint if start > lowest => self.count_chars(start, -1)?,
                _ => 1,
            };
        }
        self.lookbehind_to = saved;
        Ok(found)
    }

    /// `Pattern.countChars`: the units covered by `count` code points
    /// forward from `index` (stopping at the end), or `-count` backward
    /// (stopping at 0). It reads nothing out of bounds: a lookbehind whose
    /// wrapped maximum is `-1` counts forward from the end without throwing.
    fn count_chars(&mut self, index: i32, count: i32) -> Result<i32, RegexError> {
        let length = self.length();
        let mut at = index;
        let mut counted = 0;
        if count >= 0 {
            while at < length && counted < count {
                self.charge()?;
                let unit = self.unit(at)?;
                at += 1;
                if is_high_surrogate(unit) && at < length && is_low_surrogate(self.unit(at)?) {
                    at += 1;
                }
                counted += 1;
            }
            return Ok(at - index);
        }
        if index == 0 {
            return Ok(0);
        }
        let wanted = count.wrapping_neg();
        while at > 0 && counted < wanted {
            self.charge()?;
            at -= 1;
            if is_low_surrogate(self.unit(at)?) && at > 0 && is_high_surrogate(self.unit(at - 1)?) {
                at -= 1;
            }
            counted += 1;
        }
        Ok(index - at)
    }

    // ------------------------------------------------------------------
    // Canonical equivalence (§5.8)

    /// `NFCCharProperty`: the grapheme from here, shortened one code point
    /// at a time, whose NFC is one code point satisfying the predicate.
    fn canonical_property(
        &mut self,
        next: NodeId,
        position: i32,
        predicate: &Predicate,
    ) -> Result<bool, RegexError> {
        if position >= self.to {
            return Ok(false);
        }
        let first = self.code_point_at(position)?;
        let first_end = position + char_count(first);
        let mut end = self.next_boundary(position, self.to)?;
        if first_end == end {
            return Ok(predicate.test(first) && self.match_at(next, end)?);
        }
        while first_end < end {
            let units = &self.text[position as usize..end as usize];
            let points: Vec<u32> = char::decode_utf16(units.iter().copied())
                .map(|decoded| {
                    decoded.map_or_else(|lone| u32::from(lone.unpaired_surrogate()), u32::from)
                })
                .collect();
            self.charge()?;
            if let [single] = nfc(&points)[..]
                && predicate.test(single)
                && self.match_at(next, end)?
            {
                return Ok(true);
            }
            end -= char_count(self.code_point_before(end)?);
        }
        Ok(false)
    }
}
