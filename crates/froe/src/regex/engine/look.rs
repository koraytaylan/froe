//! Lookahead and lookbehind (spec §6.5, §6.6).
//!
//! Both are atomic: the body's first way decides. Captures the body makes
//! persist, whichever way the lookaround then decides.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::super::syntax::tree::{Behind, Node};
use super::atoms::{code_point_at, code_point_before};
use super::{Abort, Next, Outcome, Search};

impl<'a> Search<'a> {
    pub(super) fn run_look_ahead(
        &mut self,
        body: &'a Node,
        negated: bool,
        at: usize,
        next: Next<'_, 'a>,
    ) -> Outcome {
        // Captures the body made stay, even when a negative lookahead
        // fails because of them (probe `java-regex-matcher`, `(?!(a))\w`).
        let matched = self.run(body, at, &mut |search, end| {
            search.carried.grapheme_anchor = end;
            Ok(true)
        })?;
        if matched == negated {
            return Ok(false);
        }
        next(self, at)
    }

    pub(super) fn run_look_behind(
        &mut self,
        behind: &'a Behind,
        at: usize,
        next: Next<'_, 'a>,
    ) -> Outcome {
        let matched = self.look_behind_matches(behind, at)?;
        if matched == behind.negated {
            return Ok(false);
        }
        next(self, at)
    }

    /// Whether the body ends exactly at `at` from one of the window's
    /// starts, tried nearest first.
    fn look_behind_matches(&mut self, behind: &'a Behind, at: usize) -> Result<bool, Abort> {
        let starts: Vec<usize> = if behind.by_code_point {
            self.code_point_starts(at, behind.minimum, behind.maximum)
        } else {
            // Java's `int` arithmetic: the window's ends wrap, and the
            // farthest start is bounded below by 0 (spec §6.6).
            let position = at as i32;
            let nearest = position.wrapping_sub(behind.minimum).min(position);
            let farthest = position.wrapping_sub(behind.maximum).max(0);
            if nearest < farthest {
                Vec::new()
            } else {
                (farthest..=nearest)
                    .rev()
                    .filter_map(|start| usize::try_from(start).ok().filter(|&start| start <= at))
                    .collect()
            }
        };
        for start in starts {
            let matched = self.run(&behind.body, start, &mut |_, end| Ok(end == at))?;
            if matched {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The starts `minimum` to `maximum` code points before `at`, nearest
    /// first, as Java's `int`s give them (probe family `lbx`). Each bound
    /// is turned into units by walking its negation in code points: back
    /// from `at` (to at most the start) when negative, forward (to at most
    /// the end) when it wrapped positive, and not at all for `i32::MIN`,
    /// whose negation is itself. So a maximum that wrapped below 0 reaches
    /// back as far as the rest of the input is long: `(?<=b{2,3}E*)`, with
    /// `E` a supplementary character, matches in `bbbbcc` at 4 but not in
    /// `bbbbc`.
    fn code_point_starts(&self, at: usize, minimum: i32, maximum: i32) -> Vec<usize> {
        let nearest = at as i64 - self.code_point_units(at, minimum.wrapping_neg()) as i64;
        let farthest =
            (at as i64 - self.code_point_units(at, maximum.wrapping_neg()) as i64).max(0);
        let mut starts = Vec::new();
        let mut position = at;
        loop {
            if (position as i64) < farthest {
                return starts;
            }
            if position as i64 <= nearest {
                starts.push(position);
            }
            if position == 0 {
                return starts;
            }
            position -= code_point_before(self.text(), position).1;
        }
    }

    /// The units `count` code points span from `at`: forward when `count`
    /// is positive, back when it is negative (other than `i32::MIN`),
    /// stopping at either end of the input.
    fn code_point_units(&self, at: usize, count: i32) -> usize {
        let text = self.text();
        let mut position = at;
        if count >= 0 {
            for _ in 0..count {
                if position >= text.len() {
                    break;
                }
                position += code_point_at(text, position).1;
            }
            position - at
        } else {
            for _ in 0..count.wrapping_neg().max(0) {
                if position == 0 {
                    break;
                }
                position -= code_point_before(text, position).1;
            }
            at - position
        }
    }
}
