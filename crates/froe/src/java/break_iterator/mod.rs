//! `java.text.BreakIterator.getWordInstance(locale)` of the pinned image
//! (Java SE 21), for the two word iterators froe needs: the base one, which
//! every locale without break data of its own gets (`ROOT`, `fr_FR`,
//! `nl_NL`, …), and the Thai one (`th`), which divides runs of Thai letters
//! with a word list.
//!
//! Spec: `docs/clean-room/spec-java-breakiterator.md`. Public references:
//! the Java SE 21 Javadoc of `java.text.BreakIterator` (`next`, `current`,
//! `isBoundary`, `DONE`); UAX #29 only as a contrast, which these legacy
//! rules do not follow. Probe corpus:
//! `tests/fixtures/clean-room/wp8-break-casing/` (`WordBreakProbe.java`).
//!
//! Written clean-room; no JDK or prior-port source consulted.
//!
//! # How the iterators were recovered
//!
//! Both are black-box models of the image, fitted to what its public
//! `BreakIterator` answers:
//!
//! * Every code point falls in one of a few dozen classes that the word
//!   rules cannot tell apart (`word-break.txt`, `c` and `t` lines). The
//!   classes come from a signature probe: how each code point segments
//!   alone, doubled and next to fifty representatives.
//! * The base iterator's next boundary is the end of the longest prefix a
//!   deterministic automaton over those classes accepts, at least one code
//!   point on. The automaton (`r` lines) was learned from the image by
//!   L*-style queries and checked against random text.
//! * The Thai iterator runs a variant automaton (`h` lines) with a class
//!   for the dictionary letters, then divides the runs it finds with the
//!   word list in `thai-words.txt`; [`thai`] describes the division.
//!
//! The iterators work out every boundary when the text is set and replay
//! them; the texts they see are single terms.

mod dictionary;
mod tables;
mod thai;

#[cfg(test)]
mod tests;

use tables::tables;

/// Which word rules an iterator runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rules {
    /// The base word rules.
    Root,
    /// The `th` word rules with dictionary division.
    Thai,
}

/// A word `BreakIterator` after `setText`: [`next`](Self::next) walks the
/// boundaries after the start, [`is_boundary`](Self::is_boundary) answers
/// for any offset.
#[derive(Clone, Debug)]
pub(crate) struct BreakIterator {
    rules: Rules,
    /// What `next()` answers in turn: ascending UTF-16 offsets after 0,
    /// the last being the text's length. The Thai iterator can answer the
    /// same offset twice running, as the image's does.
    boundaries: Vec<usize>,
    /// How many of [`Self::boundaries`] `next()` has answered.
    taken: usize,
    /// The further offsets `isBoundary` answers true for: see
    /// [`Self::is_boundary`].
    pair_ends: Vec<usize>,
}

impl BreakIterator {
    /// `BreakIterator.DONE`.
    pub(crate) const DONE: i32 = -1;

    /// `BreakIterator.getWordInstance(Locale.ROOT)` after `setText(text)`.
    pub(crate) fn root_words(text: &[u16]) -> Self {
        Self::new(Rules::Root, text)
    }

    /// `BreakIterator.getWordInstance(new Locale("th"))` after
    /// `setText(text)`.
    pub(crate) fn thai_words(text: &[u16]) -> Self {
        Self::new(Rules::Thai, text)
    }

    fn new(rules: Rules, text: &[u16]) -> Self {
        let mut iterator = Self {
            rules,
            boundaries: Vec::new(),
            taken: 0,
            pair_ends: Vec::new(),
        };
        iterator.set_text(text);
        iterator
    }

    /// `setText(text)`: the iterator starts over at offset 0.
    pub(crate) fn set_text(&mut self, text: &[u16]) {
        let text = Text::new(text);
        let boundaries = match self.rules {
            Rules::Root => root_boundaries(&text),
            Rules::Thai => thai::boundaries(&text),
        };
        self.boundaries = boundaries.into_iter().map(|at| text.offsets[at]).collect();
        self.taken = 0;
        self.pair_ends = match self.rules {
            Rules::Root => resynchronised_pair_ends(&text),
            Rules::Thai => Vec::new(),
        };
    }

    /// `next()`: the next boundary, or [`Self::DONE`] past the last.
    pub(crate) fn next(&mut self) -> i32 {
        match self.boundaries.get(self.taken) {
            Some(&offset) => {
                self.taken += 1;
                offset as i32
            }
            None => Self::DONE,
        }
    }

    /// `current()`: the boundary `next()` last answered, 0 before the first.
    pub(crate) fn current(&self) -> i32 {
        self.taken
            .checked_sub(1)
            .map_or(0, |last| self.boundaries[last] as i32)
    }

    /// `isBoundary(offset)` for an offset within the text (0 and its
    /// length included).
    ///
    /// The image answers it as `following(offset - 1) == offset`, which
    /// is whether walking from the start stops there, except for one
    /// thing the base iterator does: asked to follow from the second unit
    /// of a surrogate pair, it answers the end of the pair — unless the
    /// pair starts the text or follows U+FFFF, where it walks as from the
    /// start. So the end of every other surrogate pair is a boundary to
    /// `isBoundary`. The answers do not depend on earlier calls (probed
    /// in ascending, descending and fresh order). For the Thai iterator
    /// only the walk from the start is modelled; froe asks it one
    /// `isBoundary` question (`ThaiWordFilter.DBBI_AVAILABLE`).
    pub(crate) fn is_boundary(&self, offset: usize) -> bool {
        offset == 0
            || self.boundaries.binary_search(&offset).is_ok()
            || self.pair_ends.binary_search(&offset).is_ok()
    }
}

/// A text as code points (an unpaired surrogate is its own), with the
/// UTF-16 offset each starts at.
struct Text {
    points: Vec<u32>,
    /// `offsets[i]` is where `points[i]` starts; one more entry, the
    /// length, closes the last.
    offsets: Vec<usize>,
}

impl Text {
    fn new(units: &[u16]) -> Self {
        let points = super::unicode::code_points(units);
        let mut offsets = Vec::with_capacity(points.len() + 1);
        let mut offset = 0;
        for &point in &points {
            offsets.push(offset);
            offset += if point >= 0x1_0000 { 2 } else { 1 };
        }
        offsets.push(offset);
        Self { points, offsets }
    }
}

/// The UTF-16 ends of the surrogate pairs in `text` that start neither
/// the text nor right after U+FFFF, ascending: what the base iterator's
/// `following` answers from inside each.
fn resynchronised_pair_ends(text: &Text) -> Vec<usize> {
    (0..text.points.len())
        .filter(|&at| text.points[at] >= 0x1_0000 && at > 0 && text.points[at - 1] != 0xFFFF)
        .map(|at| text.offsets[at + 1])
        .collect()
}

/// The base iterator's boundaries, as code point indices: from each
/// boundary the longest prefix the automaton accepts, at least one code
/// point long.
fn root_boundaries(text: &Text) -> Vec<usize> {
    let tables = tables();
    let automaton = &tables.root;
    let points = &text.points;
    let mut boundaries = Vec::new();
    let mut start = 0;
    while start < points.len() {
        let mut state = automaton.start;
        let mut end = start + 1;
        for (at, &point) in points.iter().enumerate().skip(start) {
            state = automaton.step(state, tables.root_class(point));
            if state == automaton.dead {
                break;
            }
            if automaton.accepts(state) {
                end = at + 1;
            }
        }
        boundaries.push(end);
        start = end;
    }
    boundaries
}
