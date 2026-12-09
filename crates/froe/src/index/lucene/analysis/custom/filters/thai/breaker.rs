//! JDK 21's `sun.text.DictionaryBasedBreakIterator` (with the parts of
//! `RuleBasedBreakIterator` it runs) over Lucene's `CharArrayIterator`.
//!
//! Ported from `OpenJDK` `jdk-21.0.10-ga`,
//! `src/java.base/share/classes/sun/text/{RuleBasedBreakIterator,DictionaryBasedBreakIterator}.java`.
//! The text is a UTF-16 array read through `CharacterIterator` semantics:
//! `DONE` is the unit `U+FFFF`, so — exactly as in Java — a real `U+FFFF`
//! in the text reads as the end of the text.

use super::tables::{IGNORE, ThaiBreakData};

/// `BreakIterator.DONE`.
pub(super) const DONE: i32 = -1;

/// `CharacterIterator.DONE`.
const DONE_UNIT: i32 = 0xFFFF;

/// `RuleBasedBreakIterator.START_STATE` and `STOP_STATE`.
const START_STATE: i32 = 1;
const STOP_STATE: i32 = 0;

/// A `DictionaryBasedBreakIterator` cloned from the Thai prototype, with
/// its text: Lucene's `CharArrayIterator` (`HAS_BUGGY_BREAKITERATORS` is
/// false on the image's JDK, so units pass through unchanged).
pub(super) struct ThaiBreakIterator {
    data: &'static ThaiBreakData,
    text: Vec<u16>,
    index: usize,
    cached_last_known_break: i32,
    dictionary_char_count: u32,
    cached_break_positions: Option<Vec<i32>>,
    position_in_cache: usize,
}

impl ThaiBreakIterator {
    pub(super) fn new(data: &'static ThaiBreakData) -> Self {
        Self {
            data,
            text: Vec::new(),
            index: 0,
            cached_last_known_break: DONE,
            dictionary_char_count: 0,
            cached_break_positions: None,
            position_in_cache: 0,
        }
    }

    // ---- CharArrayIterator ------------------------------------------

    fn end_index(&self) -> usize {
        self.text.len()
    }

    fn unit(&self) -> i32 {
        self.text
            .get(self.index)
            .map_or(DONE_UNIT, |&unit| i32::from(unit))
    }

    fn next_unit(&mut self) -> i32 {
        self.index += 1;
        if self.index >= self.text.len() {
            self.index = self.text.len();
            DONE_UNIT
        } else {
            self.unit()
        }
    }

    fn previous_unit(&mut self) -> i32 {
        if self.index == 0 {
            return DONE_UNIT;
        }
        self.index -= 1;
        self.unit()
    }

    /// `setIndex`; every caller passes an index within the text.
    fn set_index(&mut self, position: i32) {
        self.index = usize::try_from(position).unwrap_or(0).min(self.text.len());
    }

    fn position(&self) -> i32 {
        self.index as i32
    }

    // ---- BreakIterator ----------------------------------------------

    /// `setText(CharacterIterator)`: `RuleBasedBreakIterator.setText` then
    /// the dictionary iterator's cache reset.
    pub(super) fn set_text(&mut self, text: &[u16]) {
        self.text.clear();
        self.text.extend_from_slice(text);
        self.index = 0;
        self.cached_last_known_break = DONE;
        self.cached_break_positions = None;
        self.dictionary_char_count = 0;
        self.position_in_cache = 0;
    }

    /// `current()`.
    pub(super) fn current(&self) -> i32 {
        self.position()
    }

    /// `next()`.
    pub(super) fn next(&mut self) -> i32 {
        self.handle_next()
    }

    /// `isBoundary(offset)`, for an offset within the text.
    pub(super) fn is_boundary(&mut self, offset: i32) -> bool {
        offset == 0 || self.following(offset - 1) == offset
    }

    /// `DictionaryBasedBreakIterator.following(offset)`.
    fn following(&mut self, offset: i32) -> i32 {
        let cached = self.cached_break_positions.as_ref().and_then(|positions| {
            let (&first, &last) = (positions.first()?, positions.last()?);
            (offset >= first && offset < last).then(|| {
                positions
                    .iter()
                    .position(|&position| offset < position)
                    .unwrap_or(positions.len() - 1)
            })
        });
        if let Some(found) = cached {
            self.position_in_cache = found;
            let position = self.cached_break_positions.as_ref().map_or(0, |p| p[found]);
            self.set_index(position);
            return self.position();
        }
        self.cached_break_positions = None;
        self.rule_following(offset)
    }

    /// `RuleBasedBreakIterator.following(offset)`.
    fn rule_following(&mut self, offset: i32) -> i32 {
        self.set_index(offset);
        if offset == 0 {
            self.cached_last_known_break = self.handle_next();
            return self.cached_last_known_break;
        }
        let mut result = self.cached_last_known_break;
        if result >= offset || result <= DONE {
            result = self.handle_previous();
        } else {
            self.set_index(result);
        }
        while result != DONE && result <= offset {
            result = self.handle_next();
        }
        self.cached_last_known_break = result;
        result
    }

    // ---- RuleBasedBreakIterator internals ----------------------------

    fn current_code_point(&mut self) -> i32 {
        let first = self.unit();
        if is_high(first) && self.index < self.end_index() {
            let second = self.next_unit();
            self.previous_unit();
            if is_low(second) {
                return to_code_point(first, second);
            }
        }
        first
    }

    fn current_code_point_count(&mut self) -> usize {
        let first = self.unit();
        if is_high(first) && self.index < self.end_index() {
            let second = self.next_unit();
            self.previous_unit();
            if is_low(second) {
                return 2;
            }
        }
        1
    }

    fn next_code_point(&mut self) -> i32 {
        let end = self.end_index();
        if self.index == end {
            return DONE_UNIT;
        }
        let index = self.index + self.current_code_point_count();
        if index >= end {
            return DONE_UNIT;
        }
        self.index = index;
        self.current_code_point()
    }

    fn previous_code_point(&mut self) -> i32 {
        let second = self.previous_unit();
        if is_low(second) && self.index > 0 {
            let first = self.previous_unit();
            if is_high(first) {
                return to_code_point(first, second);
            }
            self.next_unit();
        }
        second
    }

    fn next_index(&mut self) -> i32 {
        let index = self.index + self.current_code_point_count();
        index.min(self.end_index()) as i32
    }

    /// `DictionaryBasedBreakIterator.lookupCategory`: the rule category,
    /// counting dictionary characters.
    fn lookup_category(&mut self, point: i32) -> i32 {
        let data = self.data;
        let rules = &data.rules;
        let category = if point < 0x1_0000 {
            i32::from(rules.categories.element_at(point as u16))
        } else {
            rules.supplementary_categories.value(point as u32)
        };
        if category != IGNORE && self.is_dictionary_category(category) {
            self.dictionary_char_count += 1;
        }
        category
    }

    fn is_dictionary_category(&self, category: i32) -> bool {
        usize::try_from(category)
            .ok()
            .and_then(|category| self.data.rules.dictionary_categories.get(category))
            .copied()
            .unwrap_or(false)
    }

    fn lookup_state(&self, state: i32, category: i32, table: &[i16]) -> i32 {
        let cell = i64::from(state) * self.data.rules.category_count as i64 + i64::from(category);
        usize::try_from(cell)
            .ok()
            .and_then(|cell| table.get(cell))
            .map_or(STOP_STATE, |&state| i32::from(state))
    }

    fn flag(table: &[bool], state: i32) -> bool {
        usize::try_from(state)
            .ok()
            .and_then(|state| table.get(state))
            .copied()
            .unwrap_or(false)
    }

    /// `RuleBasedBreakIterator.handleNext()`.
    fn rule_handle_next(&mut self) -> i32 {
        if self.index == self.end_index() {
            return DONE;
        }
        let data = self.data;
        let rules = &data.rules;
        let mut result = self.next_index();
        let mut lookahead_result = 0;
        let mut state = START_STATE;
        let mut point = self.current_code_point();
        while point != DONE_UNIT && state != STOP_STATE {
            let category = self.lookup_category(point);
            if category != IGNORE {
                state = self.lookup_state(state, category, &rules.state_table);
            }
            if Self::flag(&rules.lookahead_states, state) {
                if Self::flag(&rules.end_states, state) {
                    result = lookahead_result;
                } else {
                    lookahead_result = self.next_index();
                }
            } else if Self::flag(&rules.end_states, state) {
                result = self.next_index();
            }
            point = self.next_code_point();
        }
        if point == DONE_UNIT && lookahead_result == self.end_index() as i32 {
            result = lookahead_result;
        }
        self.set_index(result);
        result
    }

    /// `RuleBasedBreakIterator.handlePrevious()`.
    fn handle_previous(&mut self) -> i32 {
        let data = self.data;
        let rules = &data.rules;
        let mut state = START_STATE;
        let mut category = 0;
        let mut last_category = 0;
        let mut point = self.current_code_point();
        while point != DONE_UNIT && state != STOP_STATE {
            last_category = category;
            category = self.lookup_category(point);
            if category != IGNORE {
                state = self.lookup_state(state, category, &rules.backwards_state_table);
            }
            point = self.previous_code_point();
        }
        if point != DONE_UNIT {
            self.next_code_point();
            if last_category != IGNORE {
                self.next_code_point();
            }
        }
        self.position()
    }

    /// `DictionaryBasedBreakIterator.handleNext()`, or
    /// `RuleBasedBreakIterator.handleNext()` without a dictionary.
    fn handle_next(&mut self) -> i32 {
        if self.data.dictionary.is_none() {
            return self.rule_handle_next();
        }
        let exhausted = self
            .cached_break_positions
            .as_ref()
            .is_none_or(|positions| self.position_in_cache + 1 == positions.len());
        if exhausted {
            let start = self.position();
            self.dictionary_char_count = 0;
            let result = self.rule_handle_next();
            if self.dictionary_char_count > 1 && result - start > 1 {
                self.divide_up_dictionary_range(start, result);
            } else {
                self.cached_break_positions = None;
                return result;
            }
        }
        match &self.cached_break_positions {
            Some(positions) => {
                self.position_in_cache += 1;
                let position = positions[self.position_in_cache];
                self.set_index(position);
                position
            }
            None => -9999,
        }
    }

    /// `DictionaryBasedBreakIterator.divideUpDictionaryRange(start, end)`.
    ///
    /// Java's `currentBreakPositions = bestBreakPositions` makes the two
    /// names share one stack, so the stacks live in an arena and the two
    /// names are indices into it.
    fn divide_up_dictionary_range(&mut self, start: i32, end: i32) {
        let data = self.data;
        let Some(dictionary) = &data.dictionary else {
            return;
        };
        self.set_index(start);
        let mut point = self.current_code_point();
        let mut category = self.lookup_category(point);
        while category == IGNORE || !self.is_dictionary_category(category) {
            if point == DONE_UNIT && self.index == self.end_index() {
                // Unreachable on the JDK's data: the range holds a
                // dictionary character. Java would spin here.
                break;
            }
            point = self.next_code_point();
            category = self.lookup_category(point);
        }

        let mut stacks: Vec<Vec<i32>> = vec![Vec::new()];
        let mut current = 0usize;
        let mut best: Option<usize> = None;
        let mut possible: Vec<i32> = Vec::new();
        let mut wrong: Vec<i32> = Vec::new();
        let mut state = 0;
        let mut farthest = self.position();
        point = self.current_code_point();
        loop {
            if dictionary.next_state(state, 0) == -1 {
                possible.push(self.position());
            }
            state = dictionary.next_state_from_character(state, point as u32);
            if state == -1 {
                stacks[current].push(self.position());
                break;
            } else if state == 0 || self.position() >= end {
                if self.position() > farthest {
                    farthest = self.position();
                    stacks.push(stacks[current].clone());
                    best = Some(stacks.len() - 1);
                }
                while possible.last().is_some_and(|top| wrong.contains(top)) {
                    possible.pop();
                }
                if let Some(temp) = possible.pop() {
                    while stacks[current].last().is_some_and(|&top| temp < top) {
                        if let Some(popped) = stacks[current].pop() {
                            wrong.push(popped);
                        }
                    }
                    stacks[current].push(temp);
                    self.set_index(temp);
                } else if let Some(best) = best {
                    current = best;
                    if farthest < end {
                        self.set_index(farthest + 1);
                    } else {
                        break;
                    }
                } else {
                    let position = self.position();
                    if stacks[current].last() != Some(&position) && position != start {
                        stacks[current].push(position);
                    }
                    self.next_code_point();
                    let position = self.position();
                    stacks[current].push(position);
                }
                point = self.current_code_point();
                if self.position() >= end {
                    break;
                }
            } else {
                point = self.next_code_point();
            }
        }
        let mut breaks = std::mem::take(&mut stacks[current]);
        breaks.pop();
        breaks.push(end);
        let mut positions = Vec::with_capacity(breaks.len() + 1);
        positions.push(start);
        positions.extend(breaks);
        self.cached_break_positions = Some(positions);
        self.position_in_cache = 0;
    }
}

fn is_high(unit: i32) -> bool {
    (0xD800..=0xDBFF).contains(&unit)
}

fn is_low(unit: i32) -> bool {
    (0xDC00..=0xDFFF).contains(&unit)
}

fn to_code_point(high: i32, low: i32) -> i32 {
    ((high - 0xD800) << 10) + (low - 0xDC00) + 0x1_0000
}
