//! Escape sequences and back-references — `docs/analysis/java-regex.md`
//! §3.3 (the escape table and the numeric escapes) and §3.9.

use super::{Escaped, Flags, Parser, ascii};
use crate::regex::RegexError;
use crate::regex::node::{Kind, Lines, Polarity, ReferenceCase};
use crate::regex::predicate::{Named, Predicate};
use crate::regex::unicode::code_point_of;

/// Whether the escape is read inside a character class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Context {
    Outside,
    InClass,
}

/// Whether a non-literal escape builds its node or predicate (the JDK's
/// `create`); without it, it is only recognised.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Create {
    Yes,
    No,
}

/// Whether the escape is a class range's end or start-before-`-`, where
/// `\v` is the literal U+000B.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RangeEnd {
    Yes,
    No,
}

/// Whether a code point is an ASCII hexadecimal digit, and its value.
fn hex_value(point: u32) -> Option<u32> {
    char::from_u32(point)
        .filter(char::is_ascii_hexdigit)
        .and_then(|digit| digit.to_digit(16))
}

/// Whether a code point is an ASCII digit `0`–`max`.
fn is_digit_up_to(point: u32, max: char) -> bool {
    (ascii('0')..=ascii(max)).contains(&point)
}

impl Parser<'_> {
    /// `escape`: the cursor is on the `\`.
    pub(super) fn escape(
        &mut self,
        context: Context,
        create: Create,
        range: RangeEnd,
    ) -> Result<Escaped, RegexError> {
        let letter = self.skip()?;
        let in_class = context == Context::InClass;
        let Some(character) = char::from_u32(letter) else {
            return Ok(Escaped::Point(letter));
        };
        match character {
            '0' => return self.octal().map(Escaped::Point),
            '1'..='9' if !in_class => {
                if create == Create::No {
                    return Ok(Escaped::Meta);
                }
                let node = self.back_reference(letter - ascii('0'))?;
                return Ok(Escaped::Node(node));
            }
            'a' => return Ok(Escaped::Point(0x07)),
            'e' => return Ok(Escaped::Point(0x1B)),
            'f' => return Ok(Escaped::Point(0x0C)),
            'n' => return Ok(Escaped::Point(0x0A)),
            'r' => return Ok(Escaped::Point(0x0D)),
            't' => return Ok(Escaped::Point(0x09)),
            'c' => return self.control().map(Escaped::Point),
            'u' => return self.unicode_escape().map(Escaped::Point),
            'x' => return self.hexadecimal().map(Escaped::Point),
            'N' => return self.character_name().map(Escaped::Point),
            'v' if range == RangeEnd::Yes => return Ok(Escaped::Point(0x0B)),
            'd' | 'D' | 's' | 'S' | 'w' | 'W' | 'h' | 'H' | 'v' | 'V' => {
                return Ok(self.shorthand(character, context, create));
            }
            'k' if !in_class => return self.named_reference(create),
            'A' | 'B' | 'G' | 'R' | 'X' | 'Z' | 'b' | 'z' if !in_class => {
                if create == Create::Yes {
                    if let Some(node) = self.assertion(character)? {
                        return Ok(Escaped::Node(node));
                    }
                } else {
                    return Ok(Escaped::Meta);
                }
            }
            _ if character.is_ascii_alphanumeric() => {}
            _ => return Ok(Escaped::Point(letter)),
        }
        Err(self.error("Illegal/unsupported escape sequence"))
    }

    /// `\d \s \w \h \v` and their negations, as a node outside a class or
    /// a predicate inside one.
    fn shorthand(&mut self, letter: char, context: Context, create: Create) -> Escaped {
        if create == Create::No {
            return Escaped::Meta;
        }
        let unicode = self.flags.has(Flags::UNICODE_CHARACTER_CLASS);
        let predicate = match (letter.to_ascii_lowercase(), unicode) {
            ('d', false) => Predicate::Named(Named::AsciiDigit),
            ('d', true) => Predicate::Named(Named::Digit),
            ('s', false) => Predicate::Named(Named::AsciiSpace),
            ('s', true) => Predicate::Named(Named::WhiteSpace),
            ('w', false) => Predicate::Named(Named::AsciiWord),
            ('w', true) => Predicate::Named(Named::Word),
            ('h', _) => Predicate::Named(Named::HorizontalWhitespace),
            _ => Predicate::Named(Named::VerticalWhitespace),
        };
        let predicate = if letter.is_ascii_uppercase() {
            predicate.negate()
        } else {
            predicate
        };
        match context {
            Context::InClass => Escaped::Predicate(predicate),
            Context::Outside => Escaped::Node(self.property_node(predicate)),
        }
    }

    /// The zero-width escapes outside a class; `None` for a malformed
    /// `\b{…}`, which is an error.
    fn assertion(&mut self, letter: char) -> Result<Option<usize>, RegexError> {
        let unicode_word = self.flags.has(Flags::UNICODE_CHARACTER_CLASS);
        let kind = match letter {
            'A' => Kind::Begin,
            'B' => Kind::Bound {
                polarity: Polarity::Negative,
                unicode_word,
            },
            'G' => Kind::LastMatch,
            'R' => Kind::LineEnding,
            'X' => Kind::Grapheme,
            'Z' => {
                let lines = if self.flags.has(Flags::UNIX_LINES) {
                    Lines::Unix
                } else {
                    Lines::Any
                };
                Kind::Dollar {
                    lines,
                    multiline: false,
                }
            }
            'z' => Kind::End,
            _ => {
                if self.peek()? == ascii('{') {
                    if self.skip()? == ascii('g') {
                        if self.read()? == ascii('}') {
                            return Ok(Some(self.add(Kind::GraphemeBound)));
                        }
                        return Ok(None);
                    }
                    self.unread()?;
                    self.unread()?;
                }
                Kind::Bound {
                    polarity: Polarity::Positive,
                    unicode_word,
                }
            }
        };
        Ok(Some(self.add(kind)))
    }

    /// `\0…`: one to three octal digits, the third only after `0`–`3`.
    fn octal(&mut self) -> Result<u32, RegexError> {
        let first = self.read()?;
        if !is_digit_up_to(first, '7') {
            return Err(self.error("Illegal octal escape sequence"));
        }
        let second = self.read()?;
        if !is_digit_up_to(second, '7') {
            self.unread()?;
            return Ok(first - ascii('0'));
        }
        let third = self.read()?;
        if is_digit_up_to(third, '7') && is_digit_up_to(first, '3') {
            return Ok((first - ascii('0')) * 64
                + (second - ascii('0')) * 8
                + (third - ascii('0')));
        }
        self.unread()?;
        Ok((first - ascii('0')) * 8 + (second - ascii('0')))
    }

    /// `\cX`: the next code point XOR 0x40.
    fn control(&mut self) -> Result<u32, RegexError> {
        if self.cursor < self.length {
            return Ok(self.read()? ^ 64);
        }
        Err(self.error("Illegal control escape sequence"))
    }

    /// `\xhh` or `\x{h…}`.
    fn hexadecimal(&mut self) -> Result<u32, RegexError> {
        let first = self.read()?;
        if let Some(high) = hex_value(first) {
            if let Some(low) = hex_value(self.read()?) {
                return Ok(high * 16 + low);
            }
        } else if first == ascii('{') && hex_value(self.peek()?).is_some() {
            let mut value: u32 = 0;
            let mut point = self.read()?;
            while let Some(digit) = hex_value(point) {
                value = (value << 4) + digit;
                if value > 0x10_FFFF {
                    return Err(self.error("Hexadecimal codepoint is too big"));
                }
                point = self.read()?;
            }
            if point != ascii('}') {
                return Err(self.error("Unclosed hexadecimal escape sequence"));
            }
            return Ok(value);
        }
        Err(self.error("Illegal hexadecimal escape sequence"))
    }

    /// `\uhhhh`, combining a high surrogate with a directly following
    /// `\u` low surrogate.
    fn unicode_escape(&mut self) -> Result<u32, RegexError> {
        let value = self.four_hex_digits()?;
        if (0xD800..=0xDBFF).contains(&value) {
            let resume = self.cursor;
            if self.read()? == ascii('\\') && self.read()? == ascii('u') {
                let low = self.four_hex_digits()?;
                if (0xDC00..=0xDFFF).contains(&low) {
                    return Ok(0x1_0000 + ((value - 0xD800) << 10) + (low - 0xDC00));
                }
            }
            self.cursor = resume;
        }
        Ok(value)
    }

    fn four_hex_digits(&mut self) -> Result<u32, RegexError> {
        let mut value = 0;
        for _ in 0..4 {
            let Some(digit) = hex_value(self.read()?) else {
                return Err(self.error("Illegal Unicode escape sequence"));
            };
            value = value * 16 + digit;
        }
        Ok(value)
    }

    /// `\N{name}` (§7.4).
    fn character_name(&mut self) -> Result<u32, RegexError> {
        if self.read()? != ascii('{') {
            return Err(self.error("Illegal character name escape sequence"));
        }
        let start = self.cursor;
        while self.read()? != ascii('}') {
            if self.cursor >= self.length {
                return Err(self.error("Unclosed character name escape sequence"));
            }
        }
        let name = self.text[start..self.cursor - 1].to_vec();
        code_point_of(&name).ok_or_else(|| self.error("Unknown character name"))
    }

    /// `\n…`: the group number, extended digit by digit while the groups
    /// opened so far allow (§3.9).
    fn back_reference(&mut self, first_digit: u32) -> Result<usize, RegexError> {
        let mut group = first_digit as usize;
        loop {
            let point = self.peek()?;
            if !is_digit_up_to(point, '9') {
                break;
            }
            let extended = group * 10 + (point - ascii('0')) as usize;
            if self.capturing_groups - 1 < extended {
                break;
            }
            group = extended;
            self.read()?;
        }
        Ok(self.reference_node(group))
    }

    /// `\k<name>`.
    fn named_reference(&mut self, create: Create) -> Result<Escaped, RegexError> {
        if self.read()? != ascii('<') {
            return Err(self.error("\\k is not followed by '<' for named capturing group"));
        }
        let first = self.read()?;
        let name = self.group_name(first)?;
        let Some(&(_, group)) = self
            .named_groups
            .iter()
            .find(|(defined, _)| *defined == name)
        else {
            return Err(self.error(format!("named capturing group <{name}> does not exist")));
        };
        if create == Create::No {
            return Ok(Escaped::Meta);
        }
        Ok(Escaped::Node(self.reference_node(group)))
    }

    /// A back-reference node; any back-reference disables the loop memo.
    fn reference_node(&mut self, group: usize) -> usize {
        self.has_back_reference = true;
        let case = match (
            self.flags.has(Flags::CASE_INSENSITIVE),
            self.flags.has(Flags::UNICODE_CASE),
        ) {
            (false, _) => ReferenceCase::Exact,
            (true, false) => ReferenceCase::Ascii,
            (true, true) => ReferenceCase::Unicode,
        };
        self.add(Kind::BackReference { group, case })
    }

    /// A group name: an ASCII letter, then ASCII letters and digits, then
    /// `>`; read with comment skipping.
    pub(super) fn group_name(&mut self, first: u32) -> Result<String, RegexError> {
        let is_letter = |point: u32| {
            char::from_u32(point).is_some_and(|character| character.is_ascii_alphabetic())
        };
        if !is_letter(first) {
            return Err(self.error("capturing group name does not start with a Latin letter"));
        }
        let mut name = String::new();
        let mut point = first;
        loop {
            name.push(char::from_u32(point).unwrap_or('?'));
            point = self.read()?;
            if !(is_letter(point) || is_digit_up_to(point, '9')) {
                break;
            }
        }
        if point != ascii('>') {
            return Err(self.error("named capturing group is missing trailing '>'"));
        }
        Ok(name)
    }
}
