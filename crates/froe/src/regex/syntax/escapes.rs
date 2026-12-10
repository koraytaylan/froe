//! Escapes after `\` (spec §3.2, §3.7, §3.8), outside and inside classes.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::super::RegexError;
use super::super::charset::{CharSet, Test};
use super::super::properties;
use super::super::unicode_names;
use super::Flags;
use super::parser::{Atom, Parser, is_ascii_digit};
use super::tree::{Anchor, Node};

/// What an escape stands for inside a class.
pub(super) enum ClassEscape {
    Point(u32),
    /// A shorthand or property, and whether it reads a code point.
    Set(CharSet, bool),
}

/// The escapes that stand for one code point, read after the letter.
enum Single {
    Point(u32),
    /// A letter this routine does not handle.
    Other,
}

impl Parser<'_> {
    /// An escape outside a class, after the `\`.
    pub(super) fn escape_atom(&mut self) -> Result<Atom, RegexError> {
        // The character after `\` is read raw, even under `(?x)`; past the
        // end it is the padding U+0000 (see `Parser::parse`).
        let letter = self.point_at(self.at);
        self.at += 1;
        let node = match char::from_u32(letter).unwrap_or('\0') {
            '1'..='9' => return Ok(Atom::Node(self.numbered_backreference(letter))),
            'k' => return Ok(Atom::Node(self.named_backreference()?)),
            'R' => Node::LineBreak,
            'X' => Node::Cluster,
            'A' => Node::Anchor(Anchor::TextStart),
            'z' => Node::Anchor(Anchor::TextEnd),
            'Z' => Node::Anchor(Anchor::TextEndBeforeTerminator {
                unix_lines: self.flags.has(Flags::UNIX_LINES),
            }),
            'G' => Node::Anchor(Anchor::PreviousMatchEnd),
            'b' => self.boundary(false)?,
            'B' => Node::Anchor(Anchor::WordBoundary {
                negated: true,
                unicode: self.flags.has(Flags::UNICODE_CHARACTER_CLASS),
            }),
            _ => {
                return Ok(match self.escape_value(letter)? {
                    ClassEscape::Point(point) => {
                        if (point >= 0x1_0000 || (0xD800..0xE000).contains(&point))
                            && !self.flags.has(Flags::CANON_EQ)
                        {
                            self.steps_by_code_point = true;
                        }
                        Atom::Node(self.literal_node(point))
                    }
                    ClassEscape::Set(set, wide) => {
                        self.note_set(wide);
                        if self.flags.has(Flags::CANON_EQ)
                            && matches!(char::from_u32(letter), Some('D' | 'S' | 'W' | 'H' | 'V'))
                        {
                            // Outside a class these step under `(?c)` too
                            // (probe family `stq`: `(?c)\W` does, `(?c)[\W]`
                            // does not).
                            self.steps_by_code_point = true;
                        }
                        // `(?c)` reaches `\p` and `\P` but not the
                        // shorthands `\d`, `\s`, `\w`, `\h`, `\v` (full
                        // fuzz probe: `(?c)\W` finds `\r` in `\r\n`).
                        let canonical = self.flags.has(Flags::CANON_EQ)
                            && (letter == u32::from('p') || letter == u32::from('P'));
                        Atom::Node(Node::Char {
                            set,
                            wide,
                            canonical,
                        })
                    }
                });
            }
        };
        Ok(Atom::Node(node))
    }

    /// `\b` or `\b{g}`.
    fn boundary(&mut self, negated: bool) -> Result<Node, RegexError> {
        // `\b{g}`; any other `{` after `\b` starts a repetition of `\b`.
        let grapheme = self.peek_is('{')
            && self
                .text
                .get(self.at + 1)
                .is_some_and(|element| !element.quoted && element.point == u32::from('g'));
        if grapheme {
            self.at += 2;
            if self.raw_point() == u32::from('}') {
                return Ok(Node::Anchor(Anchor::GraphemeBoundary));
            }
            return Err(self.error("Illegal/unsupported escape sequence"));
        }
        Ok(Node::Anchor(Anchor::WordBoundary {
            negated,
            unicode: self.flags.has(Flags::UNICODE_CHARACTER_CLASS),
        }))
    }

    /// An escape inside a class, after the `\`.
    pub(super) fn class_escape(&mut self) -> Result<ClassEscape, RegexError> {
        let letter = self.point_at(self.at);
        self.at += 1;
        match char::from_u32(letter).unwrap_or('\0') {
            '1'..='9' | 'k' | 'R' | 'X' | 'A' | 'z' | 'Z' | 'G' | 'b' | 'B' => {
                Err(self.error("Illegal/unsupported escape sequence"))
            }
            _ => self.escape_value(letter),
        }
    }

    /// An escape that stands for a code point or a set.
    fn escape_value(&mut self, letter: u32) -> Result<ClassEscape, RegexError> {
        let unicode = self.flags.has(Flags::UNICODE_CHARACTER_CLASS);
        let set = |test_ascii: Test, test_unicode: Test| {
            if unicode {
                (CharSet::Is(test_unicode), true)
            } else {
                (CharSet::Is(test_ascii), false)
            }
        };
        let (set, wide) = match char::from_u32(letter).unwrap_or('\0') {
            'd' => set(Test::AsciiDigit, Test::Digit),
            's' => set(Test::AsciiSpace, Test::WhiteSpace),
            'w' => set(Test::AsciiWord, Test::UnicodeWord),
            'D' | 'S' | 'W' => {
                let lower = letter + 0x20;
                let ClassEscape::Set(inner, _) = self.escape_value(lower)? else {
                    unreachable!("a shorthand is a set")
                };
                (CharSet::Complement(Box::new(inner)), true)
            }
            'h' => (CharSet::Is(Test::Horizontal), false),
            'H' => (
                CharSet::Complement(Box::new(CharSet::Is(Test::Horizontal))),
                true,
            ),
            'v' => (CharSet::Is(Test::Vertical), false),
            'V' => (
                CharSet::Complement(Box::new(CharSet::Is(Test::Vertical))),
                true,
            ),
            'p' | 'P' => {
                let (set, wide) = self.property(letter == u32::from('P'))?;
                (set, wide)
            }
            _ => {
                return match self.single(letter)? {
                    Single::Point(point) => Ok(ClassEscape::Point(point)),
                    Single::Other => Err(self.error("Illegal/unsupported escape sequence")),
                };
            }
        };
        // Under `(?c)` a `\P`, in a class or not, makes `find` step by code
        // point, unlike every other set (probe families `stp` and `stq`;
        // for `\D`, `\S`, `\W`, `\H` and `\V` outside a class see
        // `escape`).
        if self.flags.has(Flags::CANON_EQ) && letter == u32::from('P') {
            self.steps_by_code_point = true;
        }
        Ok(ClassEscape::Set(set, wide))
    }

    /// The escapes that yield one code point, after the letter.
    fn single(&mut self, letter: u32) -> Result<Single, RegexError> {
        let point = match char::from_u32(letter).unwrap_or('\0') {
            '0' => self.octal()?,
            'x' => self.hexadecimal()?,
            'u' => self.unicode_escape()?,
            'N' => self.character_name()?,
            't' => 0x09,
            'n' => 0x0A,
            'r' => 0x0D,
            'f' => 0x0C,
            'a' => 0x07,
            'e' => 0x1B,
            'c' => {
                if self.at >= self.text.len() {
                    return Err(self.error("Illegal control escape sequence"));
                }
                self.next_point() ^ 0x40
            }
            letter if letter.is_ascii_alphabetic() => return Ok(Single::Other),
            _ => letter,
        };
        Ok(Single::Point(point))
    }

    /// A class range's end after `\`: one code point, or the error Java
    /// gives for a shorthand or property there.
    pub(super) fn range_end_escape(&mut self) -> Result<u32, RegexError> {
        let letter = self.next_point();
        match char::from_u32(letter).unwrap_or('\0') {
            'd' | 'D' | 's' | 'S' | 'w' | 'W' | 'h' | 'H' | 'V' => {
                Err(self.error("Illegal character range"))
            }
            'v' => Ok(0x0B),
            // A back-reference digit cannot end a range (probe family
            // `cde`: `[a-\3]`).
            '1'..='9' => Err(self.error("Illegal/unsupported escape sequence")),
            _ => match self.single(letter)? {
                Single::Point(point) => Ok(point),
                Single::Other => Err(self.error("Illegal/unsupported escape sequence")),
            },
        }
    }

    fn octal(&mut self) -> Result<u32, RegexError> {
        let octal = |point: u32| (u32::from('0')..=u32::from('7')).contains(&point);
        self.skip_ignorable();
        let first = self.point_at(self.at);
        self.at += 1;
        if !octal(first) || self.is_quoted(self.at - 1) {
            return Err(self.error("Illegal octal escape sequence"));
        }
        let mut value = first - u32::from('0');
        for position in 0..2 {
            self.skip_ignorable();
            let next = self.point_at(self.at);
            if !octal(next) || self.is_quoted(self.at) || (position == 1 && first > u32::from('3'))
            {
                break;
            }
            self.at += 1;
            value = value * 8 + (next - u32::from('0'));
        }
        Ok(value)
    }

    /// The next hex digit, consumed, or `None` with the cursor on what is
    /// there instead. Under `(?x)` whitespace and comments before it are
    /// skipped (probe family `flags`).
    fn take_hex_digit(&mut self) -> Option<u32> {
        self.skip_ignorable();
        let point = self.point_at(self.at);
        if self.is_quoted(self.at) {
            return None;
        }
        let digit = char::from_u32(point).and_then(|digit| digit.to_digit(16));
        if digit.is_some() {
            self.at += 1;
        }
        digit
    }

    /// Whether the next element, after `(?x)` skipping, is the unquoted
    /// `wanted`.
    fn next_is(&mut self, wanted: char) -> bool {
        self.skip_ignorable();
        self.point_at(self.at) == u32::from(wanted) && !self.is_quoted(self.at)
    }

    fn hexadecimal(&mut self) -> Result<u32, RegexError> {
        if self.next_is('{') {
            self.at += 1;
            let mut value: u32 = 0;
            let mut digits = 0;
            while let Some(digit) = self.take_hex_digit() {
                digits += 1;
                value = value.saturating_mul(16).saturating_add(digit);
                if value > 0x10_FFFF {
                    return Err(self.error("Hexadecimal codepoint is too big"));
                }
            }
            if digits == 0 {
                return Err(self.error("Illegal hexadecimal escape sequence"));
            }
            if !self.next_is('}') {
                self.at += 1;
                return Err(self.error("Unclosed hexadecimal escape sequence"));
            }
            self.at += 1;
            return Ok(value);
        }
        let Some(high) = self.take_hex_digit() else {
            self.at += 1;
            return Err(self.error("Illegal hexadecimal escape sequence"));
        };
        let Some(low) = self.take_hex_digit() else {
            self.at += 1;
            return Err(self.error("Illegal hexadecimal escape sequence"));
        };
        Ok(high * 16 + low)
    }

    fn four_hex(&mut self) -> Option<u32> {
        let mut value = 0;
        for _ in 0..4 {
            let Some(digit) = self.take_hex_digit() else {
                self.at += 1;
                return None;
            };
            value = value * 16 + digit;
        }
        Some(value)
    }

    /// The text of a `{…}` name up to its `}` (not consumed); under `(?x)`
    /// whitespace and comments before it are skipped, but not within it
    /// (`(?x)\p{ L}` is `L`, `(?x)\p{L }` is unknown).
    fn braced_name(&mut self) -> Vec<u32> {
        let mut name = Vec::new();
        self.skip_ignorable();
        loop {
            match self.text.get(self.at) {
                Some(element) if element.point != u32::from('}') => {
                    name.push(element.point);
                    self.at += 1;
                }
                _ => return name,
            }
        }
    }

    fn unicode_escape(&mut self) -> Result<u32, RegexError> {
        let Some(value) = self.four_hex() else {
            return Err(self.error("Illegal Unicode escape sequence"));
        };
        if !(0xD800..0xDC00).contains(&value) {
            return Ok(value);
        }
        // `\uHIGH\uLOW` is one supplementary code point.
        let saved = self.at;
        if self.point_at(self.at) == u32::from('\\')
            && self.point_at(self.at + 1) == u32::from('u')
            && !self.is_quoted(self.at)
            && !self.is_quoted(self.at + 1)
        {
            self.at += 2;
            if let Some(low) = self.four_hex()
                && (0xDC00..0xE000).contains(&low)
            {
                return Ok(0x1_0000 + ((value - 0xD800) << 10) + (low - 0xDC00));
            }
        }
        self.at = saved;
        Ok(value)
    }

    fn character_name(&mut self) -> Result<u32, RegexError> {
        if self.point_at(self.at) != u32::from('{') || self.is_quoted(self.at) {
            self.at += 1;
            return Err(self.error("Illegal character name escape sequence"));
        }
        self.at += 1;
        let start = self.at;
        // Unlike `\p{…}`, the name is read as written even under `(?x)`.
        while self.at < self.text.len() && self.text[self.at].point != u32::from('}') {
            self.at += 1;
        }
        let name: Vec<u32> = self.text[start..self.at]
            .iter()
            .map(|element| element.point)
            .collect();
        if self.at >= self.text.len() {
            let index = start.max(self.text.len().saturating_sub(1));
            return Err(self.error_at("Unclosed character name escape sequence", index as i64));
        }
        self.at += 1;
        unicode_names::code_point_of(&name).ok_or_else(|| {
            let text: String = name
                .iter()
                .map(|&point| char::from_u32(point).unwrap_or('\u{FFFD}'))
                .collect();
            self.error(format!("Unknown character name [{text}]"))
        })
    }

    /// `\p…` / `\P…` after the letter.
    fn property(&mut self, negated: bool) -> Result<(CharSet, bool), RegexError> {
        let name: Vec<u32> = if self.point_at(self.at) == u32::from('{') && !self.is_quoted(self.at)
        {
            self.at += 1;
            let name = self.braced_name();
            if self.at >= self.text.len() {
                return Err(self.error_at("Unclosed character family", self.text.len() as i64));
            }
            self.at += 1;
            name
        } else {
            let point = self.point_at(self.at);
            self.at += 1;
            vec![point]
        };
        if name.is_empty() {
            return Err(self.error("Empty character family"));
        }
        let (set, wide) = properties::resolve(&name, self.flags)
            .map_err(|description| self.error(description))?;
        if negated {
            return Ok((CharSet::Complement(Box::new(set)), true));
        }
        Ok((set, wide))
    }

    /// `\n…` after the first digit (spec §3.8).
    fn numbered_backreference(&mut self, first: u32) -> Node {
        let mut group = (first - u32::from('0')) as usize;
        while let Some(element) = self.peek() {
            if element.quoted || !is_ascii_digit(element.point) {
                break;
            }
            let longer = group * 10 + (element.point - u32::from('0')) as usize;
            if longer > self.group_count {
                break;
            }
            group = longer;
            self.at += 1;
        }
        self.has_backreference = true;
        Node::BackReference {
            group,
            fold: self.flags.fold(),
        }
    }

    /// `\k<name>` after the `k`.
    fn named_backreference(&mut self) -> Result<Node, RegexError> {
        if self.next_point() != u32::from('<') {
            return Err(self.error("\\k is not followed by '<' for named capturing group"));
        }
        let name = self.group_name()?;
        let Some(&(_, group)) = self.names.iter().find(|(defined, _)| *defined == name) else {
            return Err(self.error(format!("named capturing group <{name}> does not exist")));
        };
        self.has_backreference = true;
        Ok(Node::BackReference {
            group,
            fold: self.flags.fold(),
        })
    }
}
