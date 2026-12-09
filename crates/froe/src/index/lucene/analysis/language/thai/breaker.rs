//! The forward half of `sun.text.DictionaryBasedBreakIterator` over its
//! `RuleBasedBreakIterator` base, as JDK 21.0.10 runs them for
//! `BreakIterator.getWordInstance(new Locale("th"))`.
//!
//! The Thai filter only ever calls `setText`, `next()` and `current()`,
//! so this is what is carried: the rule-driven `handleNext`, the
//! dictionary iterator's override that caches the breaks of a whole
//! dictionary run, and the text cursor beneath them — Lucene's
//! `CharArrayIterator`, whose `jreBugWorkaround` is the identity on this
//! JDK (`HAS_BUGGY_BREAKITERATORS` is false in the image).
//!
//! The cursor's quirks are load-bearing and kept: `DONE` is the `char`
//! `U+FFFF`, so a real `U+FFFF` in the text stops a scan exactly as the
//! end does; `getNext` at the last character answers `DONE` *without*
//! moving; surrogate pairs are combined only when well formed.

mod divide;

use super::data;

/// `BreakIterator.DONE`.
pub(super) const DONE: i32 = -1;

/// `CharacterIterator.DONE`, as the `int` the iterator compares with.
const DONE_CHARACTER: u32 = 0xffff;

/// `RuleBasedBreakIterator.START_STATE`.
const START_STATE: i32 = 1;

/// `RuleBasedBreakIterator.STOP_STATE`.
const STOP_STATE: i32 = 0;

/// A word-break iterator over one text.
pub(super) struct Breaker<'a> {
    text: Cursor<'a>,
    /// `cachedBreakPositions`.
    cache: Option<Vec<i32>>,
    /// `positionInCache`.
    position_in_cache: usize,
    /// `dictionaryCharCount`.
    dictionary_characters: u32,
}

impl<'a> Breaker<'a> {
    /// `setText(CharacterIterator)`: the cursor at the start, no cache.
    pub(super) fn new(units: &'a [u16]) -> Self {
        Self {
            text: Cursor { units, index: 0 },
            cache: None,
            position_in_cache: 0,
            dictionary_characters: 0,
        }
    }

    /// `current()`: the cursor's index.
    pub(super) fn current(&self) -> i32 {
        self.text.index as i32
    }

    /// `next()`: `DictionaryBasedBreakIterator.handleNext`.
    pub(super) fn next(&mut self) -> i32 {
        let exhausted = self
            .cache
            .as_ref()
            .is_none_or(|cache| self.position_in_cache == cache.len() - 1);
        if exhausted {
            let start = self.text.index;
            self.dictionary_characters = 0;
            let result = self.rule_next();
            if self.dictionary_characters > 1 && result - start as i32 > 1 {
                let breaks = divide::divide(self, start, result as usize);
                self.cache = Some(breaks);
                self.position_in_cache = 0;
            } else {
                self.cache = None;
                return result;
            }
        }
        let cache = self.cache.as_ref().expect("a cache was just built");
        self.position_in_cache += 1;
        let position = cache[self.position_in_cache];
        self.text.set_index(position as usize);
        position
    }

    /// `RuleBasedBreakIterator.handleNext`, with the dictionary iterator's
    /// `lookupCategory` counting dictionary characters on the way.
    fn rule_next(&mut self) -> i32 {
        let rules = &data().rules;
        if self.text.index == self.text.end() {
            return DONE;
        }
        let mut result = self.text.next_index() as i32;
        let mut lookahead_result = 0;
        let mut state = START_STATE;
        let mut point = self.text.current();
        while point != DONE_CHARACTER && state != STOP_STATE {
            let category = self.category(point);
            if category != super::rules::IGNORE {
                state = rules.next_state(state, category);
            }
            if rules.is_lookahead(state) {
                if rules.is_end(state) {
                    result = lookahead_result;
                } else {
                    lookahead_result = self.text.next_index() as i32;
                }
            } else if rules.is_end(state) {
                result = self.text.next_index() as i32;
            }
            point = self.text.next();
        }
        if point == DONE_CHARACTER && lookahead_result == self.text.end() as i32 {
            result = lookahead_result;
        }
        self.text.set_index(result as usize);
        result
    }

    /// `DictionaryBasedBreakIterator.lookupCategory`.
    fn category(&mut self, point: u32) -> i32 {
        let rules = &data().rules;
        let category = rules.category(point);
        if category != super::rules::IGNORE && rules.is_dictionary_category(category) {
            self.dictionary_characters += 1;
        }
        category
    }
}

/// Lucene's `CharArrayIterator` under `RuleBasedBreakIterator`'s code-point
/// helpers.
struct Cursor<'a> {
    units: &'a [u16],
    index: usize,
}

impl Cursor<'_> {
    fn end(&self) -> usize {
        self.units.len()
    }

    fn set_index(&mut self, index: usize) {
        assert!(index <= self.end(), "Illegal Position: {index}");
        self.index = index;
    }

    /// The code point at the cursor and its width — `getCurrent()` and
    /// `getCurrentCodePointCount()`.
    fn current_with_width(&self) -> (u32, usize) {
        let Some(&first) = self.units.get(self.index) else {
            return (DONE_CHARACTER, 1);
        };
        if let Some(&second) = self.units.get(self.index + 1)
            && (0xd800..0xdc00).contains(&first)
            && (0xdc00..0xe000).contains(&second)
        {
            let point =
                0x1_0000 + ((u32::from(first) - 0xd800) << 10) + (u32::from(second) - 0xdc00);
            return (point, 2);
        }
        (u32::from(first), 1)
    }

    /// `getCurrent()`.
    fn current(&self) -> u32 {
        self.current_with_width().0
    }

    /// `getNext()`: `DONE` without moving when the next character would be
    /// at or past the end.
    fn next(&mut self) -> u32 {
        if self.index == self.end() {
            return DONE_CHARACTER;
        }
        let advanced = self.index + self.current_with_width().1;
        if advanced >= self.end() {
            return DONE_CHARACTER;
        }
        self.index = advanced;
        self.current()
    }

    /// `getNextIndex()`.
    fn next_index(&self) -> usize {
        (self.index + self.current_with_width().1).min(self.end())
    }
}
