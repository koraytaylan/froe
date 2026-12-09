//! The JVM's word `BreakIterator`, as far as `String.toLowerCase` asks it
//! whether an offset is a word boundary.
//!
//! `ConditionalSpecialCasing.isFinalCased` bounds "the word" around a `Σ`
//! with `BreakIterator.getWordInstance(locale)`, which in the image's JDK
//! 21.0.10 is `sun.text.RuleBasedBreakIterator` over the same compiled rule
//! data for `de_DE`, `fr_FR`, `nl_NL` and `pt_BR`. Its answers are not a
//! clean segmentation: `isBoundary(offset)` is `following(offset - 1) ==
//! offset`, `following` resynchronises backwards with a separate state
//! table and remembers the last break it found, and an offset may fall
//! inside a surrogate pair. So this is the iterator itself — its state
//! tables and the category of every code point, dumped from the image by
//! `tests/fixtures/lucene-language/stemmers/StemmersJudge.java` into
//! `data/jvm-word-breaks.tsv` — driven by a port of its `handleNext`,
//! `handlePrevious`, `following` and `isBoundary` over a port of
//! `StringCharacterIterator`.

use std::sync::LazyLock;

/// `CharacterIterator.DONE`, which a real U+FFFF also reads as.
const DONE: u32 = 0xffff;
/// `RuleBasedBreakIterator.IGNORE`.
const IGNORE: i16 = -1;
const START_STATE: usize = 1;
const STOP_STATE: usize = 0;

struct Tables {
    categories: usize,
    forward: Vec<usize>,
    backward: Vec<usize>,
    end: Vec<bool>,
    lookahead: Vec<bool>,
    /// (first, last, category), ascending.
    ranges: Vec<(u32, u32, i16)>,
}

static TABLES: LazyLock<Tables> = LazyLock::new(|| {
    let mut tables = Tables {
        categories: 0,
        forward: Vec::new(),
        backward: Vec::new(),
        end: Vec::new(),
        lookahead: Vec::new(),
        ranges: Vec::new(),
    };
    let numbers = |text: &str| -> Vec<usize> {
        text.split(',')
            .map(|value| value.parse().expect("a state"))
            .collect()
    };
    for line in include_str!("data/jvm-word-breaks.tsv").lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields[0] {
            "categories" => tables.categories = fields[1].parse().expect("a count"),
            "forward" => tables.forward = numbers(fields[1]),
            "backward" => tables.backward = numbers(fields[1]),
            "end" => {
                tables.end = numbers(fields[1])
                    .into_iter()
                    .map(|flag| flag == 1)
                    .collect();
            }
            "lookahead" => {
                tables.lookahead = numbers(fields[1])
                    .into_iter()
                    .map(|flag| flag == 1)
                    .collect();
            }
            "category" => tables.ranges.push((
                u32::from_str_radix(fields[1], 16).expect("a hex start"),
                u32::from_str_radix(fields[2], 16).expect("a hex end"),
                fields[3].parse().expect("a category"),
            )),
            _ => {}
        }
    }
    tables
});

fn category(point: u32) -> i16 {
    let ranges = &TABLES.ranges;
    let at = ranges.partition_point(|(_, last, _)| *last < point);
    ranges[at].2
}

fn is_high(unit: u32) -> bool {
    (0xd800..=0xdbff).contains(&unit)
}

fn is_low(unit: u32) -> bool {
    (0xdc00..=0xdfff).contains(&unit)
}

fn combine(high: u32, low: u32) -> u32 {
    0x10000 + ((high - 0xd800) << 10) + (low - 0xdc00)
}

/// One `BreakIterator.getWordInstance(locale)` with its text set.
pub(super) struct WordBreaks<'a> {
    text: &'a [u16],
    /// `StringCharacterIterator`'s position.
    position: usize,
    /// `cachedLastKnownBreak`; `None` is `DONE`.
    cached: Option<usize>,
}

impl<'a> WordBreaks<'a> {
    pub(super) fn new(text: &'a [u16]) -> Self {
        Self {
            text,
            position: 0,
            cached: None,
        }
    }

    /// `isBoundary(offset)`.
    pub(super) fn is_boundary(&mut self, offset: usize) -> bool {
        offset == 0 || self.following(offset - 1) == Some(offset)
    }

    fn following(&mut self, offset: usize) -> Option<usize> {
        self.position = offset;
        if offset == 0 {
            self.cached = self.handle_next();
            return self.cached;
        }
        let mut result = match self.cached {
            Some(known) if known < offset => {
                self.position = known;
                Some(known)
            }
            _ => Some(self.handle_previous()),
        };
        while let Some(at) = result {
            if at > offset {
                break;
            }
            result = self.handle_next();
        }
        self.cached = result;
        result
    }

    // `StringCharacterIterator`.

    fn current(&self) -> u32 {
        self.text
            .get(self.position)
            .map_or(DONE, |&unit| u32::from(unit))
    }

    fn next(&mut self) -> u32 {
        if self.position + 1 < self.text.len() {
            self.position += 1;
            u32::from(self.text[self.position])
        } else {
            self.position = self.text.len();
            DONE
        }
    }

    fn previous(&mut self) -> u32 {
        if self.position > 0 {
            self.position -= 1;
            u32::from(self.text[self.position])
        } else {
            DONE
        }
    }

    // `RuleBasedBreakIterator`'s code point steps.

    fn code_point_width(&mut self) -> usize {
        let high = self.current();
        if is_high(high) && self.position < self.text.len() {
            let low = self.next();
            self.previous();
            if is_low(low) {
                return 2;
            }
        }
        1
    }

    fn get_current(&mut self) -> u32 {
        let high = self.current();
        if is_high(high) && self.position < self.text.len() {
            let low = self.next();
            self.previous();
            if is_low(low) {
                return combine(high, low);
            }
        }
        high
    }

    fn get_next(&mut self) -> u32 {
        let end = self.text.len();
        if self.position == end {
            return DONE;
        }
        let index = self.position + self.code_point_width();
        if index >= end {
            return DONE;
        }
        self.position = index;
        self.get_current()
    }

    fn next_index(&mut self) -> usize {
        (self.position + self.code_point_width()).min(self.text.len())
    }

    fn get_previous(&mut self) -> u32 {
        let low = self.previous();
        if is_low(low) && self.position > 0 {
            let high = self.previous();
            if is_high(high) {
                return combine(high, low);
            }
            self.next();
        }
        low
    }

    fn handle_next(&mut self) -> Option<usize> {
        let tables = &*TABLES;
        if self.position == self.text.len() {
            return None;
        }
        let mut result = self.next_index();
        let mut lookahead_result = 0;
        let mut state = START_STATE;
        let mut point = self.get_current();
        while point != DONE && state != STOP_STATE {
            let category = category(point);
            if category != IGNORE {
                state = tables.forward[state * tables.categories + category as usize];
            }
            if tables.lookahead[state] {
                if tables.end[state] {
                    result = lookahead_result;
                } else {
                    lookahead_result = self.next_index();
                }
            } else if tables.end[state] {
                result = self.next_index();
            }
            point = self.get_next();
        }
        if point == DONE && lookahead_result == self.text.len() {
            result = lookahead_result;
        }
        self.position = result;
        Some(result)
    }

    fn handle_previous(&mut self) -> usize {
        let tables = &*TABLES;
        let mut state = START_STATE;
        let mut category = 0;
        let mut last_category;
        let mut point = self.get_current();
        if point == DONE {
            return self.position;
        }
        loop {
            last_category = category;
            category = self::category(point);
            if category != IGNORE {
                state = tables.backward[state * tables.categories + category as usize];
            }
            point = self.get_previous();
            if point == DONE || state == STOP_STATE {
                if point != DONE {
                    self.get_next();
                    if last_category != IGNORE {
                        self.get_next();
                    }
                }
                break;
            }
        }
        self.position
    }
}
