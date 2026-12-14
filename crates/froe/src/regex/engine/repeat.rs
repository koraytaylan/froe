//! Repetition (spec §6.3, §6.4).
//!
//! A body with a single way to match iterates by first ways: each
//! iteration takes that way, and backtracking only changes the count, so
//! the iterations run in a loop without growing the backtracking path. A
//! body with choices re-enters earlier iterations, one nesting level per
//! iteration. In both, an iteration that consumes nothing ends the
//! repetition.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::super::syntax::tree::{Greed, Iteration, Node, Repeat};
use super::{Next, Outcome, Search, Span};

impl<'a> Search<'a> {
    pub(super) fn run_repeat(
        &mut self,
        repeat: &'a Repeat,
        at: usize,
        next: Next<'_, 'a>,
    ) -> Outcome {
        match (repeat.iteration, repeat.greed) {
            // A possessive repetition takes each iteration's first way,
            // even when its body has choices: `(?:a|ab){2}+` does not
            // match `abab` (probe family `ps`).
            (Iteration::FirstWay, _) | (Iteration::Backtracking, Greed::Possessive) => {
                self.repeat_first_ways(repeat, at, next)
            }
            (Iteration::Backtracking, greed) => {
                self.backtracking_iteration(repeat, greed, 0, at, next)
            }
        }
    }

    /// One more iteration of a first-way body: where it ended. Each
    /// iteration is a completed sub-match that `\b{g}` measures from,
    /// except in a greedy unbounded repetition of a single atom
    /// (`a*`, `\w+`), which Java runs without recording it (spec §6.9;
    /// probe family `bg`).
    fn one_first_way(
        &mut self,
        repeat: &'a Repeat,
        at: usize,
    ) -> Result<Option<usize>, super::Abort> {
        let end = self.first_way(&repeat.body, at)?;
        // `\X*`, a `(?c)` class's `[a]*` and a zero-width atom's `\b+`
        // record each iteration all
        // the same (probe families `bgy2` and `bga`: `^a\X*\b{g}c` reads
        // past the end, `\b+\b{g}` fails inside the text).
        let unrecorded = !repeat.group
            && repeat.greed == Greed::Greedy
            && repeat.maximum == u32::MAX
            && !matches!(
                repeat.body,
                Node::Cluster
                    | Node::Anchor(_)
                    | Node::Char {
                        canonical: true,
                        ..
                    }
            );
        if let Some(end) = end
            && !unrecorded
        {
            self.carried.grapheme_anchor = end;
        }
        Ok(end)
    }

    /// The group a first-way repetition saves and restores per count:
    /// its body's own capture, if the body is one. Captures nested deeper
    /// keep the latest iteration's spans even when that iteration is
    /// given back (probe family `fixed-capture`).
    fn saved_span(&self, direct: Option<usize>) -> Span {
        direct.and_then(|group| self.groups[group])
    }

    fn restore_span(&mut self, direct: Option<usize>, span: Span) {
        if let Some(group) = direct {
            self.groups[group] = span;
        }
    }

    fn repeat_first_ways(&mut self, repeat: &'a Repeat, at: usize, next: Next<'_, 'a>) -> Outcome {
        let body = &repeat.body;
        let direct = match body {
            Node::Capture { group, .. } => Some(*group),
            _ => None,
        };
        let entry = self.saved_span(direct);
        let mut position = at;
        for _ in 0..repeat.minimum {
            let before_anchor = self.carried.grapheme_anchor;
            let before_span = self.saved_span(direct);
            let Some(end) = self.one_first_way(repeat, position)? else {
                // A possessive repetition keeps what its iterations
                // captured even short of its minimum (probe family
                // `capt`: `(a){2}+z|` on `ab` reports group 1 at 0-1).
                if repeat.greed != Greed::Possessive {
                    self.restore_span(direct, entry);
                }
                return Ok(false);
            };
            if end == position
                && self.carried.grapheme_anchor == before_anchor
                && self.saved_span(direct) == before_span
            {
                break;
            }
            position = end;
        }
        let outcome = match repeat.greed {
            Greed::Lazy => self.lazy_first_ways(repeat, direct, position, next),
            greed => {
                let (ends, spans) = self.extend_first_ways(repeat, direct, position)?;
                if greed == Greed::Possessive {
                    // The groups stay as the iterations left them, an
                    // empty last one included (fuzz probe: `()*+`).
                    next(self, ends[ends.len() - 1])
                } else {
                    self.back_off(direct, &ends, &spans, next)
                }
            }
        };
        // A possessive repetition never gives its iterations back: when
        // the rest fails, its groups stay as it left them (full fuzz
        // probe: `()*+x|` reports group 1 at `0-0`).
        if !matches!(outcome, Ok(true)) && repeat.greed != Greed::Possessive {
            self.restore_span(direct, entry);
        }
        outcome
    }

    /// The optional iterations, as far as they go: the position after each
    /// count and the direct group's span then. An empty iteration ends the
    /// loop and is not counted.
    fn extend_first_ways(
        &mut self,
        repeat: &'a Repeat,
        direct: Option<usize>,
        start: usize,
    ) -> Result<(Vec<usize>, Vec<Span>), super::Abort> {
        let mut ends = vec![start];
        let mut spans = vec![self.saved_span(direct)];
        let optional = repeat.maximum.saturating_sub(repeat.minimum);
        let mut position = start;
        let mut count = 0;
        while repeat.maximum == u32::MAX || count < optional {
            match self.one_first_way(repeat, position)? {
                Some(end) if end != position => {
                    position = end;
                    ends.push(end);
                    spans.push(self.saved_span(direct));
                    count += 1;
                }
                _ => break,
            }
        }
        Ok((ends, spans))
    }

    /// Greedy: the rest from the most iterations down to the fewest.
    fn back_off(
        &mut self,
        direct: Option<usize>,
        ends: &[usize],
        spans: &[Span],
        next: Next<'_, 'a>,
    ) -> Outcome {
        for index in (0..ends.len()).rev() {
            self.restore_span(direct, spans[index]);
            if next(self, ends[index])? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Lazy: the rest first, then one more iteration at a time.
    fn lazy_first_ways(
        &mut self,
        repeat: &'a Repeat,
        direct: Option<usize>,
        start: usize,
        next: Next<'_, 'a>,
    ) -> Outcome {
        let optional = repeat.maximum.saturating_sub(repeat.minimum);
        let mut position = start;
        let mut count = 0;
        loop {
            let span = self.saved_span(direct);
            if next(self, position)? {
                return Ok(true);
            }
            self.restore_span(direct, span);
            if repeat.maximum != u32::MAX && count >= optional {
                return Ok(false);
            }
            match self.one_first_way(repeat, position)? {
                Some(end) if end != position => {
                    position = end;
                    count += 1;
                }
                // A lazy `??` comes back for the rest after an empty
                // iteration too, which recorded where it ended (probe
                // family `lzb`: `a?\b??a\b{g}` finds `a` in `ab`).
                Some(end) if repeat.maximum == 1 => return next(self, end),
                _ => return Ok(false),
            }
        }
    }

    /// A body with choices: iteration `count` at `at`.
    fn backtracking_iteration(
        &mut self,
        repeat: &'a Repeat,
        greed: Greed,
        count: u32,
        at: usize,
        next: Next<'_, 'a>,
    ) -> Outcome {
        let body = &repeat.body;
        if count < repeat.minimum {
            // A repeated atomic group is one construct repeated, like a
            // repeated character: an empty iteration still counts towards
            // the minimum and the iterations after it are tried all the
            // same (probe family `bgl`: `(?>\b{g}|A){2,}` fails where
            // `\b{g}` alone holds). Any other group goes on to the rest at
            // an empty one (probe family `fixed-empty`; full fuzz:
            // `(||a){1,3}`).
            let atomic = matches!(repeat.body, Node::Atomic(_));
            return self.run(body, at, &mut |search, end| {
                if end == at && !atomic {
                    next(search, end)
                } else {
                    search.backtracking_iteration(repeat, greed, count + 1, end, &mut *next)
                }
            });
        }
        if repeat.maximum != u32::MAX && count >= repeat.maximum {
            return next(self, at);
        }
        let further = count.saturating_add(1);
        if greed == Greed::Lazy {
            if next(self, at)? {
                return Ok(true);
            }
            let look = matches!(body, Node::LookAhead { .. } | Node::LookBehind(_));
            self.run(body, at, &mut |search, end| {
                if end == at {
                    // The rest again, now with the empty iteration's
                    // groups (fuzz probe: a lazy `()??` before `\1`). A
                    // lookaround's iteration is a completed sub-match
                    // ending where it started, as with `?` (probe family
                    // `lzb`: `(?=\w)??\b{g}a` stays inside `ab`).
                    if look {
                        search.carried.grapheme_anchor = end;
                    }
                    next(search, end)
                } else {
                    search.backtracking_iteration(repeat, greed, further, end, &mut *next)
                }
            })
        } else {
            let remembered = repeat.memo.filter(|_| greed == Greed::Greedy);
            if !remembered.is_some_and(|slot| self.memo_failed(slot, at)) {
                let iterated = self.run(body, at, &mut |search, end| {
                    if end == at {
                        next(search, end)
                    } else {
                        search.backtracking_iteration(repeat, greed, further, end, &mut *next)
                    }
                })?;
                if iterated {
                    return Ok(true);
                }
                if let Some(slot) = remembered {
                    self.memo_record(slot, at);
                }
            }
            next(self, at)
        }
    }
}
