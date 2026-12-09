//! `DictionaryBasedBreakIterator.divideUpDictionaryRange`: splitting one
//! rule-level word into dictionary words by walking the trie, backing up
//! to earlier possible word ends on a dead end, and — when every
//! combination fails — "blessing" the breaks that got farthest and
//! starting again one character past the failure.
//!
//! Two JDK details shape this port. The trie state is **not** reset when
//! the walk backs up: a walk that stopped at the end of the range keeps
//! its state into the next round. And blessing makes the current-breaks
//! stack *the same object* as the best-breaks stack, so later pushes
//! change both until the next copy; the stacks live in an arena here, and
//! [`Walk::best`] and [`Walk::current`] are indices into it, so that
//! aliasing is kept exactly.

use super::Breaker;
use crate::index::lucene::analysis::language::thai::data;

/// The walk's stacks.
struct Walk {
    /// Every stack the walk has created; `Stack.clone()` adds one.
    stacks: Vec<Vec<i32>>,
    /// `currentBreakPositions`.
    current: usize,
    /// `bestBreakPositions`, once there is one.
    best: Option<usize>,
    /// `possibleBreakPositions`.
    possible: Vec<i32>,
    /// `wrongBreakPositions`.
    wrong: Vec<i32>,
    /// `farthestEndPoint`.
    farthest: i32,
}

impl Walk {
    fn current(&mut self) -> &mut Vec<i32> {
        &mut self.stacks[self.current]
    }
}

/// Divides `start..end` and answers the cache: `start`, then every break
/// up to and including `end`.
pub(super) fn divide(breaker: &mut Breaker<'_>, start: usize, end: usize) -> Vec<i32> {
    let dictionary = &data().dictionary;
    let end_index = end as i32;
    seek_first_dictionary_character(breaker, start);

    let mut walk = Walk {
        stacks: vec![Vec::new()],
        current: 0,
        best: None,
        possible: Vec::new(),
        wrong: Vec::new(),
        farthest: breaker.text.index as i32,
    };
    let mut state = 0;
    let mut point = breaker.text.current();
    loop {
        let here = breaker.text.index as i32;
        if dictionary.next_state(state, 0) == -1 {
            walk.possible.push(here);
        }
        state = dictionary.next_state_for(state, point);
        if state == -1 {
            walk.current().push(here);
            break;
        }
        if state == 0 || here >= end_index {
            if !recover(breaker, &mut walk, start, end_index) {
                break;
            }
            point = breaker.text.current();
            if breaker.text.index as i32 >= end_index {
                break;
            }
        } else {
            point = breaker.text.next();
        }
    }

    let mut breaks = std::mem::take(walk.current());
    breaks.pop();
    breaks.push(end_index);
    let mut cache = Vec::with_capacity(breaks.len() + 1);
    cache.push(start as i32);
    cache.extend(breaks);
    cache
}

/// Moves from `start` to the first character of a dictionary category.
fn seek_first_dictionary_character(breaker: &mut Breaker<'_>, start: usize) {
    breaker.text.set_index(start);
    let mut point = breaker.text.current();
    loop {
        let category = breaker.category(point);
        if category != super::super::rules::IGNORE && data().rules.is_dictionary_category(category)
        {
            return;
        }
        point = breaker.text.next();
    }
}

/// The dead-end branch: record how far this attempt got, then either back
/// up to the latest untried possible break or, with none left, bless the
/// farthest attempt and skip a character. Answers `false` where the JDK
/// breaks out of the walk from inside this branch.
fn recover(breaker: &mut Breaker<'_>, walk: &mut Walk, start: usize, end_index: i32) -> bool {
    let here = breaker.text.index as i32;
    if here > walk.farthest {
        walk.farthest = here;
        let copy = walk.stacks[walk.current].clone();
        walk.stacks.push(copy);
        walk.best = Some(walk.stacks.len() - 1);
    }
    while walk
        .possible
        .last()
        .is_some_and(|position| walk.wrong.contains(position))
    {
        walk.possible.pop();
    }
    if let Some(position) = walk.possible.pop() {
        back_up(breaker, walk, position);
        return true;
    }
    if let Some(best) = walk.best {
        walk.current = best;
        if walk.farthest < end_index {
            breaker.text.set_index(walk.farthest as usize + 1);
            return true;
        }
        return false;
    }
    let here = breaker.text.index as i32;
    let current = walk.current();
    if current.last().is_none_or(|&last| last != here) && here != start as i32 {
        current.push(here);
    }
    // `getNext()` answers `DONE` without moving at the last character; the
    // push below then repeats the position, as it does in the JDK.
    breaker.text.next();
    let here = breaker.text.index as i32;
    walk.current().push(here);
    true
}

/// Promotes a possible break: every current break after it is wrong, and
/// the walk restarts from it.
fn back_up(breaker: &mut Breaker<'_>, walk: &mut Walk, position: i32) {
    while let Some(&last) = walk.stacks[walk.current].last() {
        if position >= last {
            break;
        }
        walk.current().pop();
        walk.wrong.push(last);
    }
    walk.current().push(position);
    breaker.text.set_index(position as usize);
}
