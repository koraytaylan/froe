//! Lookahead and lookbehind (spec §6.5, §6.6).
//!
//! Both are atomic: the body's first way decides. Captures the body makes
//! persist, whichever way the lookaround then decides.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::super::syntax::tree::{Behind, Node};
use super::atoms::code_point_before;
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
            self.code_point_starts(at, i64::from(behind.minimum), i64::from(behind.maximum))
        } else {
            // Java's `int` arithmetic: the window's ends wrap, and the
            // farthest start is bounded below by 0 (spec §6.6).
            let position = at as i32;
            let nearest = position.wrapping_sub(behind.minimum);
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

    /// The starts `minimum` to `maximum` code points before `at`.
    fn code_point_starts(&self, at: usize, minimum: i64, maximum: i64) -> Vec<usize> {
        let mut starts = Vec::new();
        if minimum < 0 || maximum < minimum {
            return starts;
        }
        let mut position = at;
        let mut count = 0_i64;
        loop {
            if count >= minimum {
                starts.push(position);
            }
            if count >= maximum || position == 0 {
                return starts;
            }
            position -= code_point_before(self.text(), position).1;
            count += 1;
        }
    }
}
