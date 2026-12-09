//! `PatternParser`: the SAX handler that feeds a grammar's classes,
//! exceptions and patterns to the tree, with its whitespace tokenizing
//! across `characters` calls.

use super::super::super::super::error::JavaException;
use super::super::super::super::jdk_character;
use super::tree::{ExceptionItem, HyphenationTree};
use super::xml::{Attribute, Handler};

/// `ELEM_CLASSES`.
const CLASSES: i32 = 1;
/// `ELEM_EXCEPTIONS`.
const EXCEPTIONS: i32 = 2;
/// `ELEM_PATTERNS`.
const PATTERNS: i32 = 3;
/// `ELEM_HYPHEN`.
const HYPHEN: i32 = 4;

fn is_whitespace(unit: u16) -> bool {
    jdk_character::is_whitespace(u32::from(unit))
}

fn is_digit(unit: u16) -> bool {
    jdk_character::is_digit(u32::from(unit))
}

fn named(local_name: &[u16], name: &str) -> bool {
    local_name.iter().copied().eq(name.encode_utf16())
}

/// `PatternParser` with its consumer.
pub(super) struct PatternParser<'tree> {
    consumer: &'tree mut HyphenationTree,
    current_element: i32,
    token: Vec<u16>,
    exception: Option<Vec<ExceptionItem>>,
    hyphen_char: u16,
}

impl<'tree> PatternParser<'tree> {
    /// A parser feeding `consumer`.
    pub(super) fn new(consumer: &'tree mut HyphenationTree) -> Self {
        Self {
            consumer,
            current_element: 0,
            token: Vec::new(),
            exception: None,
            hyphen_char: u16::from(b'-'),
        }
    }

    /// `readToken(chars)`: the next whitespace-ended word, the unfinished
    /// rest kept in `token` for the next call.
    fn read_token(&mut self, chars: &mut Vec<u16>) -> Option<Vec<u16>> {
        let leading = chars
            .iter()
            .take_while(|&&unit| is_whitespace(unit))
            .count();
        if leading > 0 {
            chars.drain(..leading);
            if !self.token.is_empty() {
                return Some(std::mem::take(&mut self.token));
            }
        }
        let word_end = chars.iter().position(|&unit| is_whitespace(unit));
        let end = word_end.unwrap_or(chars.len());
        self.token.extend(chars.drain(..end));
        if word_end.is_some() {
            return Some(std::mem::take(&mut self.token));
        }
        None
    }

    /// `getPattern(word)`: the word without its digits.
    fn pattern(word: &[u16]) -> Vec<u16> {
        word.iter()
            .copied()
            .filter(|&unit| !is_digit(unit))
            .collect()
    }

    /// `getInterletterValues(pat)`: a digit per letter gap, the digit after
    /// a digit skipped.
    fn interletter_values(pattern: &[u16]) -> Vec<u16> {
        let mut word = pattern.to_vec();
        word.push(u16::from(b'a'));
        let mut values = Vec::new();
        let mut index = 0;
        while index < word.len() {
            let unit = word[index];
            if is_digit(unit) {
                values.push(unit);
                index += 1;
            } else {
                values.push(u16::from(b'0'));
            }
            index += 1;
        }
        values
    }

    /// `normalizeException(ex)`: strings split at the hyphen character.
    fn normalize_exception(&self, items: &[ExceptionItem]) -> Vec<ExceptionItem> {
        let mut out = Vec::new();
        for item in items {
            let ExceptionItem::Text(text) = item else {
                out.push(item.clone());
                continue;
            };
            let mut buffer = Vec::new();
            for &unit in text {
                if unit == self.hyphen_char {
                    out.push(ExceptionItem::Text(std::mem::take(&mut buffer)));
                    out.push(ExceptionItem::Hyphen { no_break: None });
                } else {
                    buffer.push(unit);
                }
            }
            if !buffer.is_empty() {
                out.push(ExceptionItem::Text(buffer));
            }
        }
        out
    }

    /// `getExceptionWord(ex)`: the strings and no-break texts.
    fn exception_word(items: &[ExceptionItem]) -> Vec<u16> {
        let mut word = Vec::new();
        for item in items {
            match item {
                ExceptionItem::Text(text)
                | ExceptionItem::Hyphen {
                    no_break: Some(text),
                } => word.extend_from_slice(text),
                ExceptionItem::Hyphen { no_break: None } => {}
            }
        }
        word
    }

    /// A finished word for the current element.
    fn consume(&mut self, word: Vec<u16>, clear_exception: bool) -> Result<(), JavaException> {
        match self.current_element {
            CLASSES => self.consumer.add_class(&word),
            EXCEPTIONS => {
                let mut exception = self
                    .exception
                    .take()
                    .ok_or_else(JavaException::null_pointer)?;
                exception.push(ExceptionItem::Text(word));
                let normalized = self.normalize_exception(&exception);
                let key = Self::exception_word(&normalized);
                self.consumer.add_exception(key, normalized.clone());
                self.exception = Some(if clear_exception {
                    Vec::new()
                } else {
                    normalized
                });
                Ok(())
            }
            PATTERNS => {
                let pattern = Self::pattern(&word);
                let values = Self::interletter_values(&word);
                self.consumer.add_pattern(&pattern, &values)
            }
            _ => Ok(()),
        }
    }
}

impl Handler for PatternParser<'_> {
    fn start_element(
        &mut self,
        local_name: &[u16],
        attributes: &[Attribute],
    ) -> Result<(), JavaException> {
        let value = |name: &str| {
            attributes
                .iter()
                .find(|attribute| attribute.name.iter().copied().eq(name.encode_utf16()))
                .map(|attribute| attribute.value.clone())
        };
        if named(local_name, "hyphen-char") {
            if let Some(&[hyphen]) = value("value").as_deref() {
                self.hyphen_char = hyphen;
            }
        } else if named(local_name, "classes") {
            self.current_element = CLASSES;
        } else if named(local_name, "patterns") {
            self.current_element = PATTERNS;
        } else if named(local_name, "exceptions") {
            self.current_element = EXCEPTIONS;
            self.exception = Some(Vec::new());
        } else if named(local_name, "hyphen") {
            let exception = self
                .exception
                .as_mut()
                .ok_or_else(JavaException::null_pointer)?;
            if !self.token.is_empty() {
                exception.push(ExceptionItem::Text(self.token.clone()));
            }
            exception.push(ExceptionItem::Hyphen {
                no_break: value("no"),
            });
            self.current_element = HYPHEN;
        }
        self.token.clear();
        Ok(())
    }

    fn end_element(&mut self, _local_name: &[u16]) -> Result<(), JavaException> {
        if !self.token.is_empty() {
            let word = self.token.clone();
            if self.current_element != HYPHEN {
                self.consume(word, false)?;
                self.token.clear();
            }
        }
        self.current_element = if self.current_element == HYPHEN {
            EXCEPTIONS
        } else {
            0
        };
        Ok(())
    }

    fn characters(&mut self, text: &[u16]) -> Result<(), JavaException> {
        let mut chars = text.to_vec();
        while let Some(word) = self.read_token(&mut chars) {
            self.consume(word, true)?;
        }
        Ok(())
    }
}
