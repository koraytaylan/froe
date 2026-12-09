//! Quantifiers and loops — `docs/analysis/java-regex.md` §5.3 and §5.4.
//!
//! A quantified atom is matched with its own accept terminal: each attempt
//! returns the atom's first way of matching and is never re-entered, so
//! backtracking happens only over the iteration count. Only a quantified
//! non-deterministic group (`Loop`) backtracks into its body.

use super::Matcher;
use crate::regex::RegexError;
use crate::regex::node::{Mode, NodeId, Reading};
use crate::regex::predicate::Predicate;

/// A counted repetition's shape: what repeats and how often.
#[derive(Clone, Copy, Debug)]
pub(super) struct Repetition {
    pub(super) atom: NodeId,
    pub(super) next: NodeId,
    pub(super) minimum: i32,
    pub(super) maximum: i32,
}

/// Where a `GroupCurly` keeps its state: the group's local slot, its span
/// slot, and whether it records the span.
#[derive(Clone, Copy, Debug)]
pub(super) struct GroupState {
    pub(super) local: usize,
    pub(super) slot: usize,
    pub(super) capture: bool,
}

/// A loop's shape: its body, its locals, its bounds and its memo slot.
#[derive(Clone, Copy, Debug)]
pub(super) struct LoopShape {
    pub(super) body: NodeId,
    pub(super) next: NodeId,
    pub(super) count_local: usize,
    pub(super) begin_local: usize,
    pub(super) minimum: i32,
    pub(super) maximum: i32,
    pub(super) memo: Option<usize>,
}

impl Matcher<'_> {
    /// `Ques` (§5.3).
    pub(super) fn optional(
        &mut self,
        atom: NodeId,
        next: NodeId,
        position: i32,
        mode: Mode,
    ) -> Result<bool, RegexError> {
        match mode {
            Mode::Greedy => {
                if self.match_at(atom, position)? && self.match_at(next, self.last)? {
                    return Ok(true);
                }
                self.match_at(next, position)
            }
            Mode::Lazy => {
                if self.match_at(next, position)? {
                    return Ok(true);
                }
                Ok(self.match_at(atom, position)? && self.match_at(next, self.last)?)
            }
            Mode::Possessive => {
                let after = if self.match_at(atom, position)? {
                    self.last
                } else {
                    position
                };
                self.match_at(next, after)
            }
            Mode::Independent => {
                Ok(self.match_at(atom, position)? && self.match_at(next, self.last)?)
            }
        }
    }

    /// `Curly`: the mandatory iterations, then by mode.
    pub(super) fn repeat(
        &mut self,
        shape: Repetition,
        position: i32,
        mode: Mode,
    ) -> Result<bool, RegexError> {
        let mut position = position;
        for _ in 0..shape.minimum {
            if !self.match_at(shape.atom, position)? {
                return Ok(false);
            }
            position = self.last;
        }
        match mode {
            Mode::Greedy => self.repeat_greedy(shape, position, shape.minimum),
            Mode::Lazy => self.repeat_lazy(shape, position, shape.minimum),
            Mode::Possessive | Mode::Independent => {
                self.repeat_possessive(shape, position, shape.minimum)
            }
        }
    }

    /// `Curly.match0`: as many iterations of one length as possible, then
    /// back off one iteration at a time; an iteration of another length
    /// restarts the count from there.
    fn repeat_greedy(
        &mut self,
        shape: Repetition,
        position: i32,
        count: i32,
    ) -> Result<bool, RegexError> {
        if count >= shape.maximum {
            return self.match_at(shape.next, position);
        }
        let back_limit = count;
        if !self.match_at(shape.atom, position)? {
            return self.match_at(shape.next, position);
        }
        let step = self.last - position;
        if step == 0 {
            return self.match_at(shape.next, position);
        }
        let mut position = self.last;
        let mut count = count + 1;
        while count < shape.maximum {
            if !self.match_at(shape.atom, position)? {
                break;
            }
            if position + step != self.last {
                let restart = self.last;
                if self.nested(|matcher| matcher.repeat_greedy(shape, restart, count + 1))? {
                    return Ok(true);
                }
                break;
            }
            position += step;
            count += 1;
        }
        while count >= back_limit {
            if self.match_at(shape.next, position)? {
                return Ok(true);
            }
            position -= step;
            count -= 1;
        }
        Ok(false)
    }

    /// `Curly.match1`.
    fn repeat_lazy(
        &mut self,
        shape: Repetition,
        position: i32,
        count: i32,
    ) -> Result<bool, RegexError> {
        let mut position = position;
        let mut count = count;
        loop {
            if self.match_at(shape.next, position)? {
                return Ok(true);
            }
            if count >= shape.maximum
                || !self.match_at(shape.atom, position)?
                || position == self.last
            {
                return Ok(false);
            }
            position = self.last;
            count += 1;
        }
    }

    /// `Curly.match2`.
    fn repeat_possessive(
        &mut self,
        shape: Repetition,
        position: i32,
        count: i32,
    ) -> Result<bool, RegexError> {
        let mut position = position;
        let mut count = count;
        while count < shape.maximum {
            if !self.match_at(shape.atom, position)? || position == self.last {
                break;
            }
            position = self.last;
            count += 1;
        }
        self.match_at(shape.next, position)
    }

    /// Runs a helper recursion the JDK makes on its own stack, charging it
    /// to the depth bound like a node call.
    fn nested(
        &mut self,
        run: impl FnOnce(&mut Self) -> Result<bool, RegexError>,
    ) -> Result<bool, RegexError> {
        self.enter()?;
        let result = run(self);
        self.depth -= 1;
        result
    }

    /// `GroupCurly` (§5.4): `Curly` over a deterministic group body, with
    /// the span recorded per iteration.
    pub(super) fn group_repeat(
        &mut self,
        shape: Repetition,
        group: GroupState,
        position: i32,
        mode: Mode,
    ) -> Result<bool, RegexError> {
        let saved_local = self.locals[group.local];
        let saved_span = (self.groups[group.slot], self.groups[group.slot + 1]);
        // Tells the group's tail not to record or continue: this node does.
        self.locals[group.local] = -1;
        let mut position = position;
        let mut matched = true;
        for _ in 0..shape.minimum {
            if !self.match_at(shape.atom, position)? {
                matched = false;
                break;
            }
            self.record_span(group, position, self.last);
            position = self.last;
        }
        if matched {
            matched = match mode {
                Mode::Greedy => self.group_repeat_greedy(shape, group, position, shape.minimum)?,
                Mode::Lazy => self.group_repeat_lazy(shape, group, position, shape.minimum)?,
                Mode::Possessive | Mode::Independent => {
                    self.group_repeat_possessive(shape, group, position, shape.minimum)?
                }
            };
        }
        if !matched {
            self.locals[group.local] = saved_local;
            if group.capture {
                (self.groups[group.slot], self.groups[group.slot + 1]) = saved_span;
            }
        }
        Ok(matched)
    }

    fn record_span(&mut self, group: GroupState, start: i32, end: i32) {
        if group.capture {
            self.groups[group.slot] = start;
            self.groups[group.slot + 1] = end;
        }
    }

    /// `GroupCurly.match0`: never backs off past the count it was entered
    /// with, and finally restores the span and continues there.
    fn group_repeat_greedy(
        &mut self,
        shape: Repetition,
        group: GroupState,
        position: i32,
        count: i32,
    ) -> Result<bool, RegexError> {
        let entered_count = count;
        let saved_span = (self.groups[group.slot], self.groups[group.slot + 1]);
        let mut position = position;
        let mut count = count;
        if count < shape.maximum && self.match_at(shape.atom, position)? {
            let step = self.last - position;
            if step <= 0 {
                self.record_span(group, position, position + step);
                position += step;
            } else {
                loop {
                    self.record_span(group, position, position + step);
                    position += step;
                    count += 1;
                    if count >= shape.maximum || !self.match_at(shape.atom, position)? {
                        break;
                    }
                    if position + step != self.last {
                        if self.nested(|matcher| {
                            matcher.group_repeat_greedy(shape, group, position, count)
                        })? {
                            return Ok(true);
                        }
                        break;
                    }
                }
                while count > entered_count {
                    if self.match_at(shape.next, position)? {
                        self.record_span(group, position - step, position);
                        return Ok(true);
                    }
                    position -= step;
                    self.record_span(group, position - step, position);
                    count -= 1;
                }
            }
        }
        if group.capture {
            (self.groups[group.slot], self.groups[group.slot + 1]) = saved_span;
        }
        self.match_at(shape.next, position)
    }

    /// `GroupCurly.match1`.
    fn group_repeat_lazy(
        &mut self,
        shape: Repetition,
        group: GroupState,
        position: i32,
        count: i32,
    ) -> Result<bool, RegexError> {
        let mut position = position;
        let mut count = count;
        loop {
            if self.match_at(shape.next, position)? {
                return Ok(true);
            }
            if count >= shape.maximum
                || !self.match_at(shape.atom, position)?
                || position == self.last
            {
                return Ok(false);
            }
            self.record_span(group, position, self.last);
            position = self.last;
            count += 1;
        }
    }

    /// `GroupCurly.match2`.
    fn group_repeat_possessive(
        &mut self,
        shape: Repetition,
        group: GroupState,
        position: i32,
        count: i32,
    ) -> Result<bool, RegexError> {
        let mut position = position;
        let mut count = count;
        while count < shape.maximum {
            if !self.match_at(shape.atom, position)? {
                break;
            }
            self.record_span(group, position, self.last);
            if position == self.last {
                break;
            }
            position = self.last;
            count += 1;
        }
        self.match_at(shape.next, position)
    }

    /// `CharPropertyGreedy` (§5.3): consume all, then give back one at a
    /// time down to the minimum.
    pub(super) fn greedy_property(
        &mut self,
        next: NodeId,
        position: i32,
        predicate: &Predicate,
        (minimum, reading): (i32, Reading),
    ) -> Result<bool, RegexError> {
        let mut position = position;
        let mut count: i32 = 0;
        while position < self.to {
            self.charge()?;
            let (point, length) = match reading {
                Reading::Unit => (u32::from(self.unit(position)?), 1),
                Reading::CodePoint => {
                    let point = self.code_point_at(position)?;
                    let length = super::char_count(point);
                    if position + length > self.to {
                        // The region cuts a surrogate pair: test the unit.
                        (u32::from(self.unit(position)?), 1)
                    } else {
                        (point, length)
                    }
                }
            };
            if !predicate.test(point) {
                break;
            }
            position += length;
            count += 1;
        }
        while count >= minimum {
            if self.match_at(next, position)? {
                return Ok(true);
            }
            if count == minimum {
                return Ok(false);
            }
            position = match reading {
                Reading::Unit => position - 1,
                Reading::CodePoint => {
                    (position - super::char_count(self.code_point_before(position)?)).max(0)
                }
            };
            count -= 1;
        }
        Ok(false)
    }

    /// `Prolog`: the loop's first entry (§5.4).
    pub(super) fn loop_entry(
        &mut self,
        loop_node: NodeId,
        position: i32,
    ) -> Result<bool, RegexError> {
        let (shape, mode) = self.loop_shape(loop_node);
        let saved = self.locals[shape.count_local];
        let result = if shape.minimum > 0 {
            self.locals[shape.count_local] = 1;
            self.match_at(shape.body, position)
        } else if mode == Mode::Lazy {
            if self.match_at(shape.next, position)? {
                Ok(true)
            } else if shape.maximum > 0 {
                self.locals[shape.count_local] = 1;
                self.match_at(shape.body, position)
            } else {
                Ok(false)
            }
        } else if shape.maximum > 0 {
            self.locals[shape.count_local] = 1;
            if self.match_at(shape.body, position)? {
                Ok(true)
            } else {
                self.match_at(shape.next, position)
            }
        } else {
            self.match_at(shape.next, position)
        };
        self.locals[shape.count_local] = saved;
        result
    }

    /// `Loop` and `LazyLoop`, reached from the body's end. A zero-length
    /// iteration always continues after the loop, whatever the count.
    pub(super) fn loop_iteration(
        &mut self,
        loop_node: NodeId,
        position: i32,
    ) -> Result<bool, RegexError> {
        let (shape, mode) = self.loop_shape(loop_node);
        if position > self.locals[shape.begin_local] {
            let count = self.locals[shape.count_local];
            if count < shape.minimum {
                return self.loop_body(shape, position, count);
            }
            if mode == Mode::Lazy {
                if self.match_at(shape.next, position)? {
                    return Ok(true);
                }
                return if count < shape.maximum {
                    self.loop_body(shape, position, count)
                } else {
                    Ok(false)
                };
            }
            if count < shape.maximum {
                if shape
                    .memo
                    .is_some_and(|memo| self.memo[memo].contains(&position))
                {
                    return self.match_at(shape.next, position);
                }
                if self.loop_body(shape, position, count)? {
                    return Ok(true);
                }
                if let Some(memo) = shape.memo {
                    self.memo[memo].insert(position);
                }
            }
        }
        self.match_at(shape.next, position)
    }

    /// One more iteration, undoing the count on failure.
    fn loop_body(
        &mut self,
        shape: LoopShape,
        position: i32,
        count: i32,
    ) -> Result<bool, RegexError> {
        self.locals[shape.count_local] = count + 1;
        let matched = self.match_at(shape.body, position)?;
        if !matched {
            self.locals[shape.count_local] = count;
        }
        Ok(matched)
    }
}
