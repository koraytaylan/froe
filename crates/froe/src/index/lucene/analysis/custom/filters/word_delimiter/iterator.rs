//! `WordDelimiterIterator`: the subword boundaries of one term.

use std::sync::{Arc, LazyLock};

use super::super::super::jdk_character::{self as character};

/// `WordDelimiterFilter.LOWER`.
pub(crate) const LOWER: u8 = 0x01;
/// `WordDelimiterFilter.UPPER`.
pub(crate) const UPPER: u8 = 0x02;
/// `WordDelimiterFilter.DIGIT`.
pub(crate) const DIGIT: u8 = 0x04;
/// `WordDelimiterFilter.SUBWORD_DELIM`.
pub(crate) const SUBWORD_DELIMITER: u8 = 0x08;
/// `WordDelimiterFilter.ALPHA`.
pub(crate) const ALPHA: u8 = 0x03;
/// `WordDelimiterFilter.ALPHANUM`.
pub(crate) const ALPHANUMERIC: u8 = 0x07;

/// `WordDelimiterIterator.DONE`.
pub(crate) const DONE: i32 = -1;

/// `WordDelimiterIterator.DEFAULT_WORD_DELIM_TABLE`: the Latin-1 range by
/// `Character.isLowerCase`, `isUpperCase` and `isDigit`, the rest delimiters.
pub(crate) static DEFAULT_WORD_DELIMITER_TABLE: LazyLock<Arc<Vec<u8>>> = LazyLock::new(|| {
    Arc::new(
        (0..256_u32)
            .map(|point| {
                if character::is_lower_case(point) {
                    LOWER
                } else if character::is_upper_case(point) {
                    UPPER
                } else if character::is_digit(point) {
                    DIGIT
                } else {
                    SUBWORD_DELIMITER
                }
            })
            .collect(),
    )
});

/// `WordDelimiterIterator.getType(ch)`: the type of a character by its
/// general category.
pub(crate) fn type_of(point: u32) -> u8 {
    match character::general_category(point) {
        character::UPPERCASE_LETTER => UPPER,
        character::LOWERCASE_LETTER => LOWER,
        character::TITLECASE_LETTER
        | character::MODIFIER_LETTER
        | character::OTHER_LETTER
        | character::NON_SPACING_MARK
        | character::ENCLOSING_MARK
        | character::COMBINING_SPACING_MARK => ALPHA,
        character::DECIMAL_DIGIT_NUMBER | LETTER_NUMBER | OTHER_NUMBER => DIGIT,
        SURROGATE => ALPHA | DIGIT,
        _ => SUBWORD_DELIMITER,
    }
}

/// `Character.LETTER_NUMBER`.
const LETTER_NUMBER: u8 = 10;
/// `Character.OTHER_NUMBER`.
const OTHER_NUMBER: u8 = 11;
/// `Character.SURROGATE`.
const SURROGATE: u8 = 19;

/// `WordDelimiterFilter.isAlpha`.
pub(crate) const fn is_alpha(word_type: u8) -> bool {
    word_type & ALPHA != 0
}

/// `WordDelimiterFilter.isDigit`.
pub(crate) const fn is_digit(word_type: u8) -> bool {
    word_type & DIGIT != 0
}

/// `WordDelimiterFilter.isSubwordDelim`.
const fn is_subword_delimiter(word_type: u8) -> bool {
    word_type & SUBWORD_DELIMITER != 0
}

/// `WordDelimiterFilter.isUpper`.
const fn is_upper(word_type: u8) -> bool {
    word_type & UPPER != 0
}

/// `WordDelimiterIterator`.
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors the Java iterator's fields one to one"
)]
pub(crate) struct WordDelimiterIterator {
    /// The term being split.
    pub(crate) text: Vec<u16>,
    start_bounds: i32,
    end_bounds: i32,
    /// Start of the current subword.
    pub(crate) current: i32,
    /// End of the current subword, or [`DONE`].
    pub(crate) end: i32,
    has_final_possessive: bool,
    split_on_case_change: bool,
    split_on_numerics: bool,
    stem_english_possessive: bool,
    table: Arc<Vec<u8>>,
    skip_possessive: bool,
}

impl WordDelimiterIterator {
    /// The iterator over `table` with the three splitting options.
    pub(crate) fn new(
        table: Arc<Vec<u8>>,
        split_on_case_change: bool,
        split_on_numerics: bool,
        stem_english_possessive: bool,
    ) -> Self {
        Self {
            text: Vec::new(),
            start_bounds: 0,
            end_bounds: 0,
            current: 0,
            end: 0,
            has_final_possessive: false,
            split_on_case_change,
            split_on_numerics,
            stem_english_possessive,
            table,
            skip_possessive: false,
        }
    }

    fn unit(&self, at: i32) -> u16 {
        self.text[usize::try_from(at).unwrap_or_default()]
    }

    /// `charType(ch)`.
    fn char_type(&self, unit: u16) -> u8 {
        self.table
            .get(usize::from(unit))
            .copied()
            .unwrap_or_else(|| type_of(u32::from(unit)))
    }

    fn type_at(&self, at: i32) -> u8 {
        self.char_type(self.unit(at))
    }

    /// `next()`: advances to the next subword.
    pub(crate) fn next(&mut self) -> i32 {
        self.current = self.end;
        if self.current == DONE {
            return DONE;
        }
        if self.skip_possessive {
            self.current += 2;
            self.skip_possessive = false;
        }
        let mut last_type = 0;
        while self.current < self.end_bounds {
            last_type = self.type_at(self.current);
            if !is_subword_delimiter(last_type) {
                break;
            }
            self.current += 1;
        }
        if self.current >= self.end_bounds {
            self.end = DONE;
            return DONE;
        }
        self.end = self.current + 1;
        while self.end < self.end_bounds {
            let word_type = self.type_at(self.end);
            if self.is_break(last_type, word_type) {
                break;
            }
            last_type = word_type;
            self.end += 1;
        }
        if self.end < self.end_bounds - 1 && self.ends_with_possessive(self.end + 2) {
            self.skip_possessive = true;
        }
        self.end
    }

    /// `type()`: the type of the current subword.
    pub(crate) fn word_type(&self) -> u8 {
        if self.end == DONE {
            return 0;
        }
        match self.type_at(self.current) {
            LOWER | UPPER => ALPHA,
            other => other,
        }
    }

    /// `setText(text, length)`.
    pub(crate) fn set_text(&mut self, text: Vec<u16>) {
        self.end_bounds = i32::try_from(text.len()).unwrap_or(i32::MAX);
        self.text = text;
        self.current = 0;
        self.start_bounds = 0;
        self.end = 0;
        self.skip_possessive = false;
        self.has_final_possessive = false;
        self.set_bounds();
    }

    fn is_break(&self, last_type: u8, word_type: u8) -> bool {
        if word_type & last_type != 0 {
            return false;
        }
        if !self.split_on_case_change && is_alpha(last_type) && is_alpha(word_type) {
            return false;
        }
        if is_upper(last_type) && is_alpha(word_type) {
            return false;
        }
        let crosses_numbers = (is_alpha(last_type) && is_digit(word_type))
            || (is_digit(last_type) && is_alpha(word_type));
        self.split_on_numerics || !crosses_numbers
    }

    /// `isSingleWord()`: whether the current subword is the whole term
    /// (less a final possessive).
    pub(crate) fn is_single_word(&self) -> bool {
        let end_bounds = if self.has_final_possessive {
            self.end_bounds - 2
        } else {
            self.end_bounds
        };
        self.current == self.start_bounds && self.end == end_bounds
    }

    fn set_bounds(&mut self) {
        let length = self.end_bounds;
        while self.start_bounds < length && is_subword_delimiter(self.type_at(self.start_bounds)) {
            self.start_bounds += 1;
        }
        while self.end_bounds > self.start_bounds
            && is_subword_delimiter(self.type_at(self.end_bounds - 1))
        {
            self.end_bounds -= 1;
        }
        if self.ends_with_possessive(self.end_bounds) {
            self.has_final_possessive = true;
        }
        self.current = self.start_bounds;
    }

    fn ends_with_possessive(&self, position: i32) -> bool {
        self.stem_english_possessive
            && position > 2
            && self.unit(position - 2) == u16::from(b'\'')
            && matches!(self.unit(position - 1), 0x73 | 0x53)
            && is_alpha(self.type_at(position - 3))
            && (position == self.end_bounds || is_subword_delimiter(self.type_at(position)))
    }
}
