//! `Matcher.matches()` and `find()` on a fresh matcher —
//! `docs/analysis/java-regex.md` §5.
//!
//! Matching walks the node graph recursively, as the JDK does, and the
//! order of attempts is part of the contract: `\b{g}` reads `last`, which
//! every inner accept overwrites (§5.9). Indices are UTF-16 code-unit
//! positions held as Java `int`s; every read goes through an accessor that
//! reports Java's `IndexOutOfBoundsException` instead of panicking, so a
//! read Java would make out of bounds fails the call exactly where Java's
//! does.
//!
//! The recursion is bounded twice (§9): the active node calls may not
//! exceed [`Limits::depth`], conservatively below where the pinned image's
//! JVM overflows its stack, and the node calls of one operation may not
//! exceed [`Limits::steps`]. Either bound is a refusal, not a verdict.

mod assertion;
mod repetition;

use std::collections::HashSet;

use super::node::{Kind, NodeId, Program, Reading, ReferenceCase, SliceCase};
use super::predicate::ascii_lower;
use super::unicode::{to_lower_case, to_upper_case};
use super::{Limit, Limits, RegexError};

/// Which operation runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Operation {
    /// `matches()`: the whole input, from `matchRoot`.
    Matches,
    /// `find()` from index 0, from `root`.
    Find,
}

/// Runs the operation on a fresh matcher over `text`.
pub(super) fn run(
    program: &Program,
    text: &[u16],
    operation: Operation,
    limits: Limits,
) -> Result<bool, RegexError> {
    let to = i32::try_from(text.len()).map_err(|_| RegexError::TooComplex(Limit::Length))?;
    let mut matcher = Matcher {
        program,
        text,
        to,
        groups: vec![-1; program.group_count.max(10) * 2],
        locals: vec![-1; program.local_count],
        memo: vec![HashSet::new(); program.memo_count],
        last: 0,
        old_last: 0,
        lookbehind_to: 0,
        operation,
        depth: 0,
        steps: 0,
        limits,
    };
    let root = match operation {
        Operation::Matches => program.match_root,
        Operation::Find => program.find_root,
    };
    matcher.match_at(root, 0)
}

/// A fresh matcher's state (§5): the region is the whole input, every
/// group and local is unset, `last` and the `\G` position are 0.
struct Matcher<'a> {
    program: &'a Program,
    text: &'a [u16],
    to: i32,
    groups: Vec<i32>,
    locals: Vec<i32>,
    /// The failed positions of each memoised loop (§5.4).
    memo: Vec<HashSet<i32>>,
    last: i32,
    old_last: i32,
    lookbehind_to: i32,
    operation: Operation,
    depth: usize,
    steps: u64,
    limits: Limits,
}

/// Java's `Character.charCount`.
fn char_count(point: u32) -> i32 {
    if point >= 0x1_0000 { 2 } else { 1 }
}

fn is_high_surrogate(unit: u16) -> bool {
    (0xD800..=0xDBFF).contains(&unit)
}

fn is_low_surrogate(unit: u16) -> bool {
    (0xDC00..=0xDFFF).contains(&unit)
}

fn combine(high: u16, low: u16) -> u32 {
    0x1_0000 + ((u32::from(high) - 0xD800) << 10) + (u32::from(low) - 0xDC00)
}

impl Matcher<'_> {
    // ------------------------------------------------------------------
    // Reading the input as Java's `CharSequence` does

    /// `charAt(index)`.
    fn unit(&self, index: i32) -> Result<u16, RegexError> {
        usize::try_from(index)
            .ok()
            .and_then(|index| self.text.get(index).copied())
            .ok_or(RegexError::IndexOutOfBounds)
    }

    /// `Character.codePointAt(seq, index)`: combines with the next unit
    /// even past `to`.
    fn code_point_at(&self, index: i32) -> Result<u32, RegexError> {
        let high = self.unit(index)?;
        if is_high_surrogate(high)
            && let Ok(low) = self.unit(index + 1)
            && is_low_surrogate(low)
        {
            return Ok(combine(high, low));
        }
        Ok(u32::from(high))
    }

    /// `Character.codePointBefore(seq, index)`.
    fn code_point_before(&self, index: i32) -> Result<u32, RegexError> {
        let low = self.unit(index - 1)?;
        if is_low_surrogate(low) && index - 1 > 0 {
            let high = self.unit(index - 2)?;
            if is_high_surrogate(high) {
                return Ok(combine(high, low));
            }
        }
        Ok(u32::from(low))
    }

    fn length(&self) -> i32 {
        self.to
    }

    // ------------------------------------------------------------------
    // Dispatch

    /// `node.match(matcher, i, seq)`, charged to both bounds.
    fn match_at(&mut self, node: NodeId, position: i32) -> Result<bool, RegexError> {
        self.charge()?;
        self.enter()?;
        let result = self.dispatch(node, position);
        self.depth -= 1;
        result
    }

    /// Charges one unit of work: a node call, or one input position a node
    /// examines without calling another.
    fn charge(&mut self) -> Result<(), RegexError> {
        self.steps += 1;
        if self.steps > self.limits.steps {
            return Err(RegexError::TooComplex(Limit::Steps));
        }
        Ok(())
    }

    /// Enters one level of the JDK's recursion; the caller leaves it.
    fn enter(&mut self) -> Result<(), RegexError> {
        self.depth += 1;
        if self.depth > self.limits.depth {
            return Err(RegexError::TooComplex(Limit::Depth));
        }
        Ok(())
    }

    fn dispatch(&mut self, node: NodeId, position: i32) -> Result<bool, RegexError> {
        let program = self.program;
        let next = program.nodes[node].next;
        match &program.nodes[node].kind {
            Kind::Accept => {
                self.last = position;
                Ok(true)
            }
            Kind::Last => Ok(self.accept_last(position)),
            Kind::LookbehindEnd => Ok(position == self.lookbehind_to),
            Kind::Start {
                minimum_length,
                reading,
            } => self.start(next, position, *minimum_length, *reading),
            Kind::Property { predicate, reading } => {
                self.property(next, position, predicate, *reading)
            }
            Kind::Slice {
                text,
                case,
                reading,
            } => self.slice(next, position, text, (*case, *reading)),
            Kind::BackReference { group, case } => {
                self.back_reference(next, position, *group, *case)
            }
            Kind::GroupHead { local } => self.group_head(next, position, *local),
            Kind::GroupTail { local, slot } => self.group_tail(next, position, *local, *slot),
            Kind::Branch { alternatives, join } => {
                self.branch(alternatives, program.nodes[*join].next, position)
            }
            Kind::BranchJoin => self.match_at(next, position),
            _ => self.dispatch_composite(node, position),
        }
    }

    /// `LastNode`: under `matches()` only at the end of the input.
    fn accept_last(&mut self, position: i32) -> bool {
        if self.operation == Operation::Matches && position != self.to {
            return false;
        }
        self.last = position;
        true
    }

    // ------------------------------------------------------------------
    // Characters and literals (§5.2)

    /// `Start` / `StartS` (§5.1).
    fn start(
        &mut self,
        next: NodeId,
        from: i32,
        minimum_length: i32,
        reading: Reading,
    ) -> Result<bool, RegexError> {
        let guard = self.to.wrapping_sub(minimum_length);
        let mut position = from;
        while position <= guard {
            if self.match_at(next, position)? {
                return Ok(true);
            }
            if reading == Reading::CodePoint {
                if position == guard {
                    break;
                }
                let unit = self.unit(position)?;
                position += 1;
                if is_high_surrogate(unit)
                    && position < self.length()
                    && is_low_surrogate(self.unit(position)?)
                {
                    position += 1;
                }
            } else {
                position += 1;
            }
        }
        Ok(false)
    }

    /// A single-character node, reading a unit or a code point.
    fn property(
        &mut self,
        next: NodeId,
        position: i32,
        predicate: &super::predicate::Predicate,
        reading: Reading,
    ) -> Result<bool, RegexError> {
        if position >= self.to {
            return Ok(false);
        }
        let (point, after) = match reading {
            Reading::Unit => (u32::from(self.unit(position)?), position + 1),
            Reading::CodePoint => {
                let point = self.code_point_at(position)?;
                (point, position + char_count(point))
            }
        };
        if after > self.to || !predicate.test(point) {
            return Ok(false);
        }
        self.match_at(next, after)
    }

    /// A literal run (§5.2, §6.4).
    fn slice(
        &mut self,
        next: NodeId,
        position: i32,
        text: &[u32],
        (case, reading): (SliceCase, Reading),
    ) -> Result<bool, RegexError> {
        let fold = |point: u32| match case {
            SliceCase::Exact => point,
            SliceCase::Ascii => ascii_lower(point),
            SliceCase::Unicode => to_lower_case(to_upper_case(point)),
        };
        let mut at = position;
        for &expected in text {
            self.charge()?;
            if at >= self.to {
                return Ok(false);
            }
            let point = match reading {
                Reading::Unit => u32::from(self.unit(at)?),
                Reading::CodePoint => self.code_point_at(at)?,
            };
            if expected != point && expected != fold(point) {
                return Ok(false);
            }
            at += match reading {
                Reading::Unit => 1,
                Reading::CodePoint => char_count(point),
            };
            if at > self.to {
                return Ok(false);
            }
        }
        self.match_at(next, at)
    }

    /// `BackRef` / `CIBackRef` (§5.7).
    fn back_reference(
        &mut self,
        next: NodeId,
        position: i32,
        group: usize,
        case: ReferenceCase,
    ) -> Result<bool, RegexError> {
        let start = self.groups[group * 2];
        let end = self.groups[group * 2 + 1];
        let length = end.wrapping_sub(start);
        if start < 0 {
            return Ok(false);
        }
        if position.wrapping_add(length) > self.to {
            return Ok(false);
        }
        if case == ReferenceCase::Exact {
            for offset in 0..length {
                self.charge()?;
                if self.unit(position + offset)? != self.unit(start + offset)? {
                    return Ok(false);
                }
            }
        } else if !self.caseless_reference(position, start, length, case)? {
            return Ok(false);
        }
        self.match_at(next, position + length)
    }

    /// `CIBackRef`'s comparison, code point by code point.
    fn caseless_reference(
        &mut self,
        position: i32,
        start: i32,
        length: i32,
        case: ReferenceCase,
    ) -> Result<bool, RegexError> {
        let mut here = position;
        let mut there = start;
        let mut index = 0;
        while index < length {
            self.charge()?;
            let first = self.code_point_at(here)?;
            let second = self.code_point_at(there)?;
            if first != second {
                let equal = if case == ReferenceCase::Unicode {
                    let first_upper = to_upper_case(first);
                    let second_upper = to_upper_case(second);
                    first_upper == second_upper
                        || to_lower_case(first_upper) == to_lower_case(second_upper)
                } else {
                    ascii_lower(first) == ascii_lower(second)
                };
                if !equal {
                    return Ok(false);
                }
            }
            here += char_count(first);
            there += char_count(second);
            if first >= 0x1_0000 {
                index += 1;
            }
            index += 1;
        }
        Ok(true)
    }

    // ------------------------------------------------------------------
    // Groups and alternation (§5.4)

    fn group_head(
        &mut self,
        next: NodeId,
        position: i32,
        local: usize,
    ) -> Result<bool, RegexError> {
        let saved = self.locals[local];
        self.locals[local] = position;
        let result = self.match_at(next, position);
        self.locals[local] = saved;
        result
    }

    fn group_tail(
        &mut self,
        next: NodeId,
        position: i32,
        local: usize,
        slot: usize,
    ) -> Result<bool, RegexError> {
        let start = self.locals[local];
        if start < 0 {
            // Inside a `GroupCurly` iteration, which records the span itself.
            self.last = position;
            return Ok(true);
        }
        let saved = (self.groups[slot], self.groups[slot + 1]);
        self.groups[slot] = start;
        self.groups[slot + 1] = position;
        if self.match_at(next, position)? {
            return Ok(true);
        }
        (self.groups[slot], self.groups[slot + 1]) = saved;
        Ok(false)
    }

    fn branch(
        &mut self,
        alternatives: &[Option<NodeId>],
        after: NodeId,
        position: i32,
    ) -> Result<bool, RegexError> {
        for alternative in alternatives {
            if self.match_at(alternative.unwrap_or(after), position)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
