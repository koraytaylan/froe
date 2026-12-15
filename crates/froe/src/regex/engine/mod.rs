//! The backtracking interpreter (spec §5, §6).
//!
//! Matching is continuation-passing: each construct, once it has matched
//! up to some position, calls the rest of the match with that position and
//! reports whether the whole match succeeded. Backtracking is returning
//! `false`. The order in which a construct tries its ways is Java's
//! (leftmost-first; greedy more first, lazy fewer first; atomic and
//! possessive constructs and lookarounds never re-entered), and the quirks
//! of spec §6.3–§6.9 are reproduced in [`repeat`], [`assertions`] and
//! [`look`].
//!
//! Written clean-room; no JDK or prior-port source consulted.

mod assertions;
mod atoms;
mod look;
mod repeat;

use super::IndexRead;
use super::syntax::Program;
use super::syntax::tree::Node;

/// froe's bound on the backtracking path (spec §9): one unit per construct
/// entered and not yet left. Java overflowed its default stack on
/// `(a|b)*` at about 1 664 characters in the image (several frames per
/// iteration); this bound refuses such matches well before.
pub(super) const DEPTH_LIMIT: usize = 1000;

/// The bound on the caller's own thread. Deeper matches are re-run on a
/// thread with a stack large enough for [`DEPTH_LIMIT`].
const SHALLOW_LIMIT: usize = 96;

/// The stack of the thread a deep match runs on.
const DEEP_STACK_BYTES: usize = 512 << 20;

/// Cap total backtracking memo cells across all slots in a search (~16 MiB).
const MAX_MEMO_CELLS: usize = 4 * 1024 * 1024;

/// Why a match stopped without a verdict.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Abort {
    /// The backtracking path grew past the depth bound in force.
    TooDeep,
    /// Java would have read the input at `index` past its end (spec §6.9).
    Read(IndexRead),
}

pub(super) type Outcome = Result<bool, Abort>;

/// The rest of a match, given the position reached.
pub(super) type Next<'n, 'a> = &'n mut dyn FnMut(&mut Search<'a>, usize) -> Outcome;

/// A capture's span, or `None` when the group did not participate.
pub(super) type Span = Option<(usize, usize)>;

/// What a search needs from, and gives back to, the `Matcher`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Carried {
    /// Where `\G` matches.
    pub(super) previous_end: usize,
    /// The end of the most recent completed sub-match, which `\b{g}`
    /// measures from (spec §6.9).
    pub(super) grapheme_anchor: usize,
}

/// How a search anchors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    /// `find()` from a position.
    Find(usize),
    /// `matches()`: the whole input.
    WholeInput,
    /// `lookingAt()`: anchored at 0, need not reach the end.
    Prefix,
}

/// A successful search: the spans of every group (group 0 first).
pub(super) type Found = Vec<Span>;

/// The state of one search.
pub(super) struct Search<'a> {
    program: &'a Program,
    text: &'a [u16],
    pub(super) groups: Vec<Span>,
    pub(super) carried: Carried,
    depth: usize,
    depth_limit: usize,
    /// Per memo slot, the attempt stamp of each position it failed from.
    memo: Vec<Vec<u32>>,
    memo_cells: usize,
    attempt: u32,
    /// `(lo, hi, base)`: cached `has_base` verdict for marks in `lo..=hi`.
    mark_base_cache: Option<(usize, usize, bool)>,
    /// `(start, end, all_extend)`: cached `grapheme::cluster_end` for `start`.
    grapheme_end_cache: Option<(usize, usize, bool)>,
}

/// Runs a search, first on the caller's thread with a shallow bound and,
/// if that is not enough, again on a thread with a deep stack.
pub(super) fn search(
    program: &Program,
    text: &[u16],
    mode: Mode,
    carried: Carried,
) -> Result<(Option<Found>, Carried), Abort> {
    match search_bounded(program, text, mode, carried, SHALLOW_LIMIT) {
        Err(Abort::TooDeep) => std::thread::scope(|scope| {
            std::thread::Builder::new()
                .name("froe-regex-deep-match".to_owned())
                .stack_size(DEEP_STACK_BYTES)
                .spawn_scoped(scope, || {
                    search_bounded(program, text, mode, carried, DEPTH_LIMIT)
                })
                .map_or(Err(Abort::TooDeep), |handle| {
                    handle.join().unwrap_or(Err(Abort::TooDeep))
                })
        }),
        other => other,
    }
}

fn search_bounded(
    program: &Program,
    text: &[u16],
    mode: Mode,
    carried: Carried,
    depth_limit: usize,
) -> Result<(Option<Found>, Carried), Abort> {
    let mut search = Search {
        program,
        text,
        groups: vec![None; program.group_count + 1],
        carried,
        depth: 0,
        depth_limit,
        memo: vec![Vec::new(); program.memo_slots],
        memo_cells: 0,
        attempt: 0,
        mark_base_cache: None,
        grapheme_end_cache: None,
    };
    // The groups are cleared once per search, not per start position:
    // a capture a failed attempt left behind (inside a repetition that
    // gave its iteration back) is still reported (probe family `fixed`).
    let found = match mode {
        Mode::WholeInput => search.attempt_at(0, true)?,
        Mode::Prefix => search.attempt_at(0, false)?,
        Mode::Find(from) => search.find_from(from)?,
    };
    if let Some(groups) = &found
        && let Some((_, end)) = groups[0]
    {
        search.carried.grapheme_anchor = end;
        search.carried.previous_end = end;
    }
    Ok((found, search.carried))
}

impl<'a> Search<'a> {
    pub(super) fn text(&self) -> &'a [u16] {
        self.text
    }

    fn find_from(&mut self, from: usize) -> Result<Option<Found>, Abort> {
        let mut start = from;
        loop {
            if self.program.anchored_at_start && start > 0 {
                return Ok(None);
            }
            if start.saturating_add(self.program.minimum_length) > self.text.len() {
                // Too close to the end for any match: not attempted.
                return Ok(None);
            }
            if let Some(found) = self.attempt_at(start, false)? {
                return Ok(Some(found));
            }
            if start >= self.text.len() {
                return Ok(None);
            }
            start += if self.program.steps_by_code_point {
                atoms::code_point_at(self.text, start).1
            } else {
                1
            };
        }
    }

    /// One attempt at `start`: the groups if it matched.
    fn attempt_at(&mut self, start: usize, whole_input: bool) -> Result<Option<Found>, Abort> {
        self.attempt = self.attempt.wrapping_add(1);
        let length = self.text.len();
        let mut end = None;
        let root = &self.program.root;
        let matched = self.run(root, start, &mut |_, reached| {
            if whole_input && reached != length {
                return Ok(false);
            }
            end = Some(reached);
            Ok(true)
        })?;
        if !matched {
            return Ok(None);
        }
        let mut groups = self.groups.clone();
        groups[0] = end.map(|end| (start, end));
        Ok(Some(groups))
    }

    /// Matches `node` at `at`, then the rest.
    pub(super) fn run(&mut self, node: &'a Node, at: usize, next: Next<'_, 'a>) -> Outcome {
        self.depth += 1;
        if self.depth > self.depth_limit {
            return Err(Abort::TooDeep);
        }
        let outcome = self.dispatch(node, at, next);
        self.depth -= 1;
        outcome
    }

    fn dispatch(&mut self, node: &'a Node, at: usize, next: Next<'_, 'a>) -> Outcome {
        match node {
            Node::Empty => next(self, at),
            Node::Text {
                points,
                fold,
                by_code_point,
            } => match self.match_text(points, *fold, *by_code_point, at) {
                Some(end) => next(self, end),
                None => Ok(false),
            },
            Node::Char {
                set,
                wide,
                canonical,
            } => {
                if *canonical {
                    return self.run_canonical(set, at, next);
                }
                match self.match_char(set, *wide, at) {
                    Some(end) => next(self, end),
                    None => Ok(false),
                }
            }
            Node::LineBreak => self.run_line_break(at, next),
            Node::Cluster => {
                if at >= self.text.len() {
                    return Ok(false);
                }
                let end = self.cluster_end(at);
                next(self, end)
            }
            Node::Anchor(anchor) => {
                if self.anchor_holds(*anchor, at)? {
                    next(self, at)
                } else {
                    Ok(false)
                }
            }
            Node::BackReference { group, fold } => {
                match self.match_backreference(*group, *fold, at) {
                    Some(end) => next(self, end),
                    None => Ok(false),
                }
            }
            Node::Capture { group, body } => self.run_capture(*group, body, at, next),
            Node::Sequence(items) => self.run_sequence(items, at, next),
            Node::Alternation(branches) => {
                for branch in branches {
                    if self.run(branch, at, &mut *next)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            Node::Repeat(repeat) => self.run_repeat(repeat, at, next),
            Node::LookAhead { body, negated } => self.run_look_ahead(body, *negated, at, next),
            Node::LookBehind(behind) => self.run_look_behind(behind, at, next),
            Node::Atomic(body) => match self.first_way(body, at)? {
                Some(end) => {
                    // A completed sub-match `\b{g}` measures from (§6.9).
                    self.carried.grapheme_anchor = end;
                    next(self, end)
                }
                None => Ok(false),
            },
        }
    }

    fn run_sequence(&mut self, items: &'a [Node], at: usize, next: Next<'_, 'a>) -> Outcome {
        match items.split_first() {
            None => next(self, at),
            Some((first, rest)) => self.run(first, at, &mut |search, reached| {
                search.run_sequence(rest, reached, &mut *next)
            }),
        }
    }

    fn run_capture(
        &mut self,
        group: usize,
        body: &'a Node,
        at: usize,
        next: Next<'_, 'a>,
    ) -> Outcome {
        self.run(body, at, &mut |search, end| {
            let saved = search.groups[group];
            search.groups[group] = Some((at, end));
            let outcome = next(search, end);
            if !matches!(outcome, Ok(true)) {
                search.groups[group] = saved;
            }
            outcome
        })
    }

    /// The end of the first way `node` matches at `at`, the rest of the
    /// match not considered.
    pub(super) fn first_way(&mut self, node: &'a Node, at: usize) -> Result<Option<usize>, Abort> {
        let mut found = None;
        self.run(node, at, &mut |_, end| {
            found = Some(end);
            Ok(true)
        })?;
        Ok(found)
    }

    /// Whether a memo slot already failed from `at` in this attempt.
    pub(super) fn memo_failed(&self, slot: usize, at: usize) -> bool {
        self.memo[slot]
            .get(at)
            .is_some_and(|&stamp| stamp == self.attempt)
    }

    pub(super) fn memo_record(&mut self, slot: usize, at: usize) {
        let stamps = &mut self.memo[slot];
        if stamps.is_empty() {
            let needed = self.text.len() + 1;
            if self.memo_cells.saturating_add(needed) > MAX_MEMO_CELLS {
                return;
            }
            self.memo_cells += needed;
            stamps.resize(needed, 0);
        }
        stamps[at] = self.attempt;
    }

    pub(super) fn cluster_end(&mut self, at: usize) -> usize {
        if let Some((start, end, all_extend)) = self.grapheme_end_cache
            && (at == start || (all_extend && start <= at && at < end))
        {
            return end;
        }
        let (end, all_extend) = super::grapheme::cluster_end_all_extend(self.text, at);
        self.grapheme_end_cache = Some((at, end, all_extend));
        end
    }
}

#[cfg(test)]
mod tests {
    use crate::regex::Pattern;

    #[test]
    fn find_from_saturates_minimum_length_without_overflow() {
        let pattern = Pattern::compile("(((a{2147483647}){2147483647}){4})").expect("compiles");
        let input: Vec<u16> = "a".encode_utf16().collect();
        let mut matcher = pattern.matcher(&input);
        assert_eq!(matcher.find_from(1), Ok(false));
    }

    #[test]
    fn zero_width_huge_minimum_repeat_terminates_immediately() {
        let pattern = Pattern::compile("(?:){2147483647}").expect("compiles");
        assert_eq!(pattern.matcher(&[]).matches(), Ok(true));
    }

    #[test]
    fn look_behind_with_wrapped_minimum_clamps_nearest_to_position() {
        let pattern = Pattern::compile("(?<=a{1100000000,}a{1100000000,}|b)").expect("compiles");
        let input: Vec<u16> = "b".encode_utf16().collect();
        assert_eq!(pattern.matcher(&input).find(), Ok(true));
    }

    #[test]
    fn memo_allocation_is_capped_across_many_slots() {
        use super::{Carried, DEPTH_LIMIT, MAX_MEMO_CELLS, Search};

        let branches = vec!["(?:a|b)*z"; 10_000].join("|");
        let pattern = Pattern::compile(&branches).expect("compiles");
        assert_eq!(pattern.program().memo_slots, 10_000);
        let input = "c".repeat(1_000_000);
        assert_eq!(pattern.matches(&input), Ok(false));

        let units: Vec<u16> = input.encode_utf16().collect();
        let mut search = Search {
            program: pattern.program(),
            text: &units,
            groups: vec![None; pattern.program().group_count + 1],
            carried: Carried::default(),
            depth: 0,
            depth_limit: DEPTH_LIMIT,
            memo: vec![Vec::new(); pattern.program().memo_slots],
            memo_cells: 0,
            attempt: 0,
            mark_base_cache: None,
            grapheme_end_cache: None,
        };
        assert_eq!(search.attempt_at(0, true), Ok(None));
        assert!(search.memo_cells <= MAX_MEMO_CELLS);
        assert_eq!(
            search.memo.iter().filter(|slot| !slot.is_empty()).count(),
            4
        );
    }
}
