//! The tokens Jackrabbit's CND `Lexer` reads: `java.io.StreamTokenizer`
//! with the `Lexer`'s configuration (`:` and `_` word characters, `//` and
//! `/* */` comments, `[ ] > , - + ( ) = <` ordinary), as the pinned image's
//! JDK tokenizes.
//!
//! Spec: `docs/clean-room/spec-java-io-text.md` §2.3. Public references: the
//! Java SE 21 `java.io.StreamTokenizer` Javadoc (character classes,
//! `parseNumbers`, `quoteChar`, `slashStarComments`, `slashSlashComments`,
//! `ordinaryChar`, `wordChars`) and Jackrabbit's `Lexer` (Apache-2.0) for
//! the configuration. Probe corpus:
//! `tests/fixtures/clean-room/wp5-stream-tokenizer/`.
//!
//! Written clean-room; no JDK or prior-port source consulted.
//!
//! Character classes after the configuration:
//!
//! | Class | Units |
//! |---|---|
//! | white space | U+0000–U+0020 |
//! | word | `a`–`z`, `A`–`Z`, `:`, `_`, U+00A0 and above |
//! | numeric | `0`–`9`, `.` |
//! | quote | `"`, `'` |
//! | comment | `/` |
//! | ordinary | every other unit, one token each |
//!
//! Quirks the probes pin, which this module keeps:
//!
//! - a number's digits accumulate as one integer-valued `double`, then
//!   divide once by ten to the number of decimals (itself a product of
//!   tens), so overflowing inputs give `Infinity` or `NaN`;
//! - a quoted string stops before a line terminator; a backslash at the end
//!   of the input stands for U+FFFF;
//! - in a block comment the unit after a line terminator is never examined,
//!   so it cannot close the comment, though it may be the `*` before the
//!   closing `/`;
//! - a lone `/` drops the next unit unexamined, then skips to the end of
//!   the line.

const LINE_FEED: u16 = b'\n' as u16;
const CARRIAGE_RETURN: u16 = b'\r' as u16;
const SLASH: u16 = b'/' as u16;
const STAR: u16 = b'*' as u16;
const BACKSLASH: u16 = b'\\' as u16;
const DOT: u16 = b'.' as u16;

/// The unit a backslash at the end of the input stands for (Java's `-1`
/// narrowed to a `char`).
const END_OF_INPUT_UNIT: u16 = 0xFFFF;

/// One token: `TT_EOF`, `TT_WORD` with `sval`, a quoted string with its
/// `sval`, `TT_NUMBER` with `nval`, or an ordinary character's `ttype`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Token {
    End,
    Word(String),
    /// The quote character (`ttype`) and the text.
    Quoted(u16, String),
    Number(f64),
    Ordinary(u16),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Space,
    Word,
    Numeric,
    Quote,
    Comment,
    Ordinary,
}

fn class(unit: u16) -> Class {
    match unit {
        0..=0x20 => Class::Space,
        0x30..=0x39 | DOT => Class::Numeric,
        0x22 | 0x27 => Class::Quote,
        SLASH => Class::Comment,
        0x41..=0x5A | 0x61..=0x7A | 0x3A | 0x5F | 0xA0.. => Class::Word,
        _ => Class::Ordinary,
    }
}

fn is_line_end(unit: u16) -> bool {
    unit == LINE_FEED || unit == CARRIAGE_RETURN
}

fn is_digit(unit: u16) -> bool {
    (0x30..=0x39).contains(&unit)
}

fn is_octal(unit: u16) -> bool {
    (0x30..=0x37).contains(&unit)
}

/// The tokenizer over a text's UTF-16 units.
pub(crate) struct StreamTokenizer {
    units: Vec<u16>,
    position: usize,
}

impl StreamTokenizer {
    pub(crate) fn new(text: &str) -> Self {
        Self {
            units: text.encode_utf16().collect(),
            position: 0,
        }
    }

    fn peek(&self) -> Option<u16> {
        self.units.get(self.position).copied()
    }

    fn take(&mut self) -> Option<u16> {
        let unit = self.peek()?;
        self.position += 1;
        Some(unit)
    }

    /// `nextToken`.
    pub(crate) fn next_token(&mut self) -> Token {
        loop {
            let Some(unit) = self.take() else {
                return Token::End;
            };
            match class(unit) {
                Class::Space => {}
                Class::Word => return Token::Word(self.word()),
                Class::Numeric => return Token::Number(self.number(unit)),
                Class::Quote => return Token::Quoted(unit, self.quoted(unit)),
                Class::Comment => match self.take() {
                    None => return Token::End,
                    Some(STAR) => {
                        if !self.skip_block_comment() {
                            return Token::End;
                        }
                    }
                    // `//`, or `/` and a unit it drops: the rest of the line.
                    Some(_) => self.skip_line(),
                },
                Class::Ordinary => return Token::Ordinary(unit),
            }
        }
    }

    /// The word whose first unit was just taken.
    fn word(&mut self) -> String {
        let start = self.position - 1;
        while self
            .peek()
            .is_some_and(|unit| matches!(class(unit), Class::Word | Class::Numeric))
        {
            self.position += 1;
        }
        String::from_utf16_lossy(&self.units[start..self.position])
    }

    fn number(&mut self, first: u16) -> f64 {
        let mut value = 0.0_f64;
        let mut seen_dot = false;
        let mut decimals = 0_u32;
        let mut unit = first;
        loop {
            if unit == DOT {
                seen_dot = true;
            } else {
                value = value * 10.0 + f64::from(unit - 0x30);
                if seen_dot {
                    decimals += 1;
                }
            }
            match self.peek() {
                Some(next) if is_digit(next) || (next == DOT && !seen_dot) => {
                    self.position += 1;
                    unit = next;
                }
                _ => break,
            }
        }
        if decimals > 0 {
            let mut scale = 10.0_f64;
            for _ in 1..decimals {
                scale *= 10.0;
            }
            value /= scale;
        }
        value
    }

    fn quoted(&mut self, quote: u16) -> String {
        let mut text = Vec::new();
        while let Some(unit) = self.peek() {
            if unit == quote {
                self.position += 1;
                break;
            }
            if is_line_end(unit) {
                break;
            }
            self.position += 1;
            if unit != BACKSLASH {
                text.push(unit);
                continue;
            }
            let Some(escaped) = self.take() else {
                text.push(END_OF_INPUT_UNIT);
                break;
            };
            if is_octal(escaped) {
                let mut value = escaped - 0x30;
                if let Some(second) = self.peek().filter(|unit| is_octal(*unit)) {
                    self.position += 1;
                    value = value * 8 + (second - 0x30);
                    if escaped <= 0x33
                        && let Some(third) = self.peek().filter(|unit| is_octal(*unit))
                    {
                        self.position += 1;
                        value = value * 8 + (third - 0x30);
                    }
                }
                text.push(value);
            } else {
                text.push(match escaped {
                    0x61 => 0x07, // \a
                    0x62 => 0x08, // \b
                    0x66 => 0x0C, // \f
                    0x6E => 0x0A, // \n
                    0x72 => 0x0D, // \r
                    0x74 => 0x09, // \t
                    0x76 => 0x0B, // \v
                    other => other,
                });
            }
        }
        String::from_utf16_lossy(&text)
    }

    /// Skips to the next line terminator, leaving it for the caller.
    fn skip_line(&mut self) {
        while self.peek().is_some_and(|unit| !is_line_end(unit)) {
            self.position += 1;
        }
    }

    /// Skips a block comment after its `/*`; `false` when the input ends
    /// first.
    fn skip_block_comment(&mut self) -> bool {
        let mut previous = 0_u16;
        loop {
            let Some(mut unit) = self.take() else {
                return false;
            };
            if unit == SLASH && previous == STAR {
                return true;
            }
            if is_line_end(unit) {
                if unit == CARRIAGE_RETURN && self.peek() == Some(LINE_FEED) {
                    self.position += 1;
                }
                // The unit after a line end is taken without a look.
                let Some(after) = self.take() else {
                    return false;
                };
                unit = after;
            }
            previous = unit;
        }
    }
}

#[cfg(test)]
mod tests;
