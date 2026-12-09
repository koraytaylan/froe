//! `FontBox`'s `Type1Lexer` and `Token`: PostScript tokens of a Type 1
//! font's segments, with `RD`/`-|` binary charstrings.
//!
//! The lexer reads a byte as `(char) buffer.get()`, which sign-extends:
//! bytes from 0x80 become U+FF80–U+FFFF, which are neither whitespace nor
//! digits, and the token texts keep them.

use crate::tika::javanum::{parse_float, parse_int};
use crate::tika::pdf::cos::{PdfError, PdfResult};

/// `Token.Kind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// `STRING`.
    String,
    /// `NAME`.
    Name,
    /// `LITERAL`.
    Literal,
    /// `REAL`.
    Real,
    /// `INTEGER`.
    Integer,
    /// `START_ARRAY`.
    StartArray,
    /// `END_ARRAY`.
    EndArray,
    /// `START_PROC`.
    StartProc,
    /// `END_PROC`.
    EndProc,
    /// `START_DICT`.
    StartDictionary,
    /// `END_DICT`.
    EndDictionary,
    /// `CHARSTRING`.
    CharString,
}

/// A `Token`: a kind with its text, or a charstring's bytes.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Token {
    /// `kind`.
    pub(super) kind: Kind,
    /// `text` (`null` for a charstring).
    pub(super) text: Option<String>,
    /// `data` (a charstring's bytes).
    pub(super) data: Vec<u8>,
}

impl Token {
    /// A token with text.
    fn new(text: impl Into<String>, kind: Kind) -> Self {
        Self {
            kind,
            text: Some(text.into()),
            data: Vec::new(),
        }
    }

    /// `getText().equals(name)` (false for a charstring).
    pub(super) fn is(&self, name: &str) -> bool {
        self.text.as_deref() == Some(name)
    }

    /// `floatValue()`: `Float.parseFloat(text)`; a `NumberFormatException`
    /// (or the `NullPointerException` of a charstring) is runtime.
    pub(super) fn float_value(&self) -> PdfResult<f32> {
        let Some(text) = &self.text else {
            return Err(PdfError::Runtime(
                "NullPointerException: no token text".to_owned(),
            ));
        };
        let units: Vec<u16> = text.encode_utf16().collect();
        parse_float(&units).ok_or_else(|| {
            PdfError::Runtime(format!(
                "NumberFormatException: For input string: \"{text}\""
            ))
        })
    }

    /// `intValue()`: `(int) Float.parseFloat(text)`.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "Java's (int) cast saturates and maps NaN to 0, as Rust's does"
    )]
    pub(super) fn int_value(&self) -> PdfResult<i32> {
        Ok(self.float_value()? as i32)
    }

    /// `booleanValue()`: `text.equals("true")`.
    pub(super) fn boolean_value(&self) -> PdfResult<bool> {
        match &self.text {
            Some(text) => Ok(text == "true"),
            None => Err(PdfError::Runtime(
                "NullPointerException: no token text".to_owned(),
            )),
        }
    }
}

/// `(char) b` of a byte: sign-extended.
fn java_char(byte: u8) -> char {
    let value = if byte < 0x80 {
        u32::from(byte)
    } else {
        0xFF00 | u32::from(byte)
    };
    char::from_u32(value).unwrap_or(char::REPLACEMENT_CHARACTER)
}

/// `Character.isWhitespace` of a lexer char (ASCII or U+FF80–U+FFFF).
fn is_whitespace(character: char) -> bool {
    matches!(character, '\t'..='\r' | '\u{1C}'..='\u{1F}' | ' ')
}

/// `Character.isDigit` of a lexer char.
fn is_digit(character: char) -> bool {
    character.is_ascii_digit()
}

/// An `IOException` with a message.
fn io<T>(message: impl Into<String>) -> PdfResult<T> {
    Err(PdfError::Io(message.into()))
}

/// `Type1Lexer`.
#[derive(Debug)]
pub(super) struct Lexer {
    /// `buffer`'s bytes.
    bytes: Vec<u8>,
    /// `buffer.position()`.
    position: usize,
    /// `buffer.mark()`.
    mark: usize,
    /// `aheadToken`.
    ahead: Option<Token>,
    /// `openParens`: kept across strings.
    open_parens: i32,
}

impl Lexer {
    /// `new Type1Lexer(bytes)`: reads the first token.
    pub(super) fn new(bytes: Vec<u8>) -> PdfResult<Self> {
        let mut lexer = Self {
            bytes,
            position: 0,
            mark: 0,
            ahead: None,
            open_parens: 0,
        };
        lexer.ahead = lexer.read_token(None)?;
        Ok(lexer)
    }

    /// `nextToken()`.
    pub(super) fn next_token(&mut self) -> PdfResult<Option<Token>> {
        let current = self.ahead.take();
        self.ahead = self.read_token(current.as_ref())?;
        Ok(current)
    }

    /// `peekToken()`.
    pub(super) fn peek_token(&self) -> Option<&Token> {
        self.ahead.as_ref()
    }

    /// `peekKind(kind)`.
    pub(super) fn peek_kind(&self, kind: Kind) -> bool {
        self.ahead.as_ref().is_some_and(|token| token.kind == kind)
    }

    /// `buffer.hasRemaining()`.
    fn has_remaining(&self) -> bool {
        self.position < self.bytes.len()
    }

    /// `getChar()`.
    fn get_char(&mut self) -> PdfResult<char> {
        let Some(&byte) = self.bytes.get(self.position) else {
            return io("Premature end of buffer reached");
        };
        self.position += 1;
        Ok(java_char(byte))
    }

    /// `readToken(prevToken)`.
    fn read_token(&mut self, previous: Option<&Token>) -> PdfResult<Option<Token>> {
        while self.has_remaining() {
            let character = self.get_char()?;
            let token = match character {
                '%' => {
                    self.read_comment()?;
                    continue;
                }
                '(' => return self.read_string(),
                ')' => return io("unexpected closing parenthesis"),
                '[' => Token::new("[", Kind::StartArray),
                '{' => Token::new("{", Kind::StartProc),
                ']' => Token::new("]", Kind::EndArray),
                '}' => Token::new("}", Kind::EndProc),
                '/' => match self.read_regular()? {
                    Some(regular) => Token::new(regular, Kind::Literal),
                    None => return self.damaged(),
                },
                '<' | '>' => self.angle(character)?,
                _ if is_whitespace(character) || character == '\0' => continue,
                _ => {
                    self.position -= 1;
                    return self.number_or_name(previous).map(Some);
                }
            };
            return Ok(Some(token));
        }
        Ok(None)
    }

    /// `DamagedFontException("Could not read token at position …")`.
    fn damaged<T>(&self) -> PdfResult<T> {
        io(format!(
            "Could not read token at position {}",
            self.position
        ))
    }

    /// `<<`, `>>`, or a lone `<` or `>` name.
    fn angle(&mut self, character: char) -> PdfResult<Token> {
        let next = self.get_char()?;
        if next == character {
            return Ok(if character == '<' {
                Token::new("<<", Kind::StartDictionary)
            } else {
                Token::new(">>", Kind::EndDictionary)
            });
        }
        self.position -= 1;
        Ok(Token::new(character.to_string(), Kind::Name))
    }

    /// A number, a name, or the charstring after `RD`/`-|`.
    fn number_or_name(&mut self, previous: Option<&Token>) -> PdfResult<Token> {
        if let Some(number) = self.try_read_number()? {
            return Ok(number);
        }
        let Some(name) = self.read_regular()? else {
            return self.damaged();
        };
        if name == "RD" || name == "-|" {
            return match previous {
                Some(token) if token.kind == Kind::Integer => {
                    let length = token.int_value()?;
                    self.read_char_string(length)
                }
                _ => io("expected INTEGER before -| or RD"),
            };
        }
        Ok(Token::new(name, Kind::Name))
    }

    /// `tryReadNumber()`: an integer, a real or a radix number, else
    /// `None` with the position restored.
    fn try_read_number(&mut self) -> PdfResult<Option<Token>> {
        self.mark = self.position;
        let mut text = String::new();
        let mut radix: Option<String> = None;
        let mut character = self.get_char()?;
        let mut has_digit = false;
        if character == '+' || character == '-' {
            text.push(character);
            character = self.get_char()?;
        }
        while is_digit(character) {
            text.push(character);
            character = self.get_char()?;
            has_digit = true;
        }
        if character == '.' {
            text.push(character);
            character = self.get_char()?;
        } else if character == '#' {
            radix = Some(std::mem::take(&mut text));
            character = self.get_char()?;
        } else if text.is_empty() || !has_digit {
            self.position = self.mark;
            return Ok(None);
        } else if character != 'e' && character != 'E' {
            self.position -= 1;
            return Ok(Some(Token::new(text, Kind::Integer)));
        }
        if is_digit(character) {
            text.push(character);
            character = self.get_char()?;
        } else if character != 'e' && character != 'E' {
            self.position = self.mark;
            return Ok(None);
        }
        while is_digit(character) {
            text.push(character);
            character = self.get_char()?;
        }
        if character == 'E' || character == 'e' {
            text.push(character);
            character = self.get_char()?;
            if character == '-' {
                text.push(character);
                character = self.get_char()?;
            }
            if !is_digit(character) {
                self.position = self.mark;
                return Ok(None);
            }
            text.push(character);
            character = self.get_char()?;
            while is_digit(character) {
                text.push(character);
                character = self.get_char()?;
            }
        }
        self.position -= 1;
        match radix {
            Some(radix) => radix_number(&radix, &text).map(Some),
            None => Ok(Some(Token::new(text, Kind::Real))),
        }
    }

    /// `readRegular()`: characters up to a delimiter or whitespace, `None`
    /// when there are none.
    fn read_regular(&mut self) -> PdfResult<Option<String>> {
        let mut text = String::new();
        while self.has_remaining() {
            self.mark = self.position;
            let character = self.get_char()?;
            if is_whitespace(character)
                || matches!(
                    character,
                    '(' | ')' | '<' | '>' | '[' | ']' | '{' | '}' | '/' | '%'
                )
            {
                self.position = self.mark;
                break;
            }
            text.push(character);
        }
        Ok((!text.is_empty()).then_some(text))
    }

    /// `readComment()`: up to and including the line end.
    fn read_comment(&mut self) -> PdfResult<()> {
        while self.has_remaining() {
            let character = self.get_char()?;
            if character == '\r' || character == '\n' {
                break;
            }
        }
        Ok(())
    }

    /// `readString()`: the text up to the closing parenthesis (`None`, the
    /// end of the tokens, when the buffer ends first).
    fn read_string(&mut self) -> PdfResult<Option<Token>> {
        let mut text = String::new();
        while self.has_remaining() {
            let character = self.get_char()?;
            match character {
                '(' => {
                    self.open_parens += 1;
                    text.push('(');
                }
                ')' => {
                    if self.open_parens == 0 {
                        return Ok(Some(Token::new(text, Kind::String)));
                    }
                    text.push(')');
                    self.open_parens -= 1;
                }
                '\\' => self.read_escape(&mut text)?,
                '\r' | '\n' => text.push('\n'),
                _ => text.push(character),
            }
        }
        Ok(None)
    }

    /// A string's escape after the backslash.
    fn read_escape(&mut self, text: &mut String) -> PdfResult<()> {
        let escaped = self.get_char()?;
        match escaped {
            'n' | 'r' => text.push('\n'),
            't' => text.push('\t'),
            'b' => text.push('\u{8}'),
            'f' => text.push('\u{c}'),
            '\\' | '(' | ')' => text.push(escaped),
            _ => {}
        }
        if is_digit(escaped) {
            let digits = [escaped, self.get_char()?, self.get_char()?];
            let units: Vec<u16> = digits.iter().collect::<String>().encode_utf16().collect();
            let Some(code) = parse_int(&units, 8) else {
                return io("NumberFormatException in an octal escape");
            };
            let code = u32::try_from(code).unwrap_or(0);
            text.push(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
        }
        Ok(())
    }

    /// `readCharString(length)`: a space, then `length` bytes.
    fn read_char_string(&mut self, length: i32) -> PdfResult<Token> {
        if i64::from(length) > i64::try_from(self.bytes.len()).unwrap_or(i64::MAX) {
            return io(format!("String length {length} is larger than input"));
        }
        if !self.has_remaining() {
            return io("Premature end of buffer reached");
        }
        self.position += 1;
        let Ok(length) = usize::try_from(length) else {
            return Err(PdfError::Runtime(format!(
                "NegativeArraySizeException: {length}"
            )));
        };
        let Some(data) = self.bytes.get(self.position..self.position + length) else {
            return io("Premature end of buffer reached");
        };
        let data = data.to_vec();
        self.position += length;
        Ok(Token {
            kind: Kind::CharString,
            text: None,
            data,
        })
    }
}

/// `Integer.parseInt(text, Integer.parseInt(radix))` as an `INTEGER`
/// token; a `NumberFormatException` is an `IOException`.
fn radix_number(radix: &str, text: &str) -> PdfResult<Token> {
    let units = |value: &str| value.encode_utf16().collect::<Vec<u16>>();
    let value = parse_int(&units(radix), 10)
        .and_then(|radix| u32::try_from(radix).ok())
        .filter(|radix| (2..=36).contains(radix))
        .and_then(|radix| parse_int(&units(text), radix));
    match value {
        Some(value) => Ok(Token::new(value.to_string(), Kind::Integer)),
        None => io(format!("Invalid number '{text}'")),
    }
}

#[cfg(test)]
mod tests {
    use super::{Kind, Lexer};
    use crate::tika::pdf::cos::PdfError;

    fn tokens(text: &[u8]) -> Vec<(Kind, String)> {
        let mut lexer = Lexer::new(text.to_vec()).unwrap();
        let mut list = Vec::new();
        while let Some(token) = lexer.next_token().unwrap() {
            list.push((token.kind, token.text.unwrap_or_default()));
        }
        list
    }

    #[test]
    fn numbers_names_and_strings() {
        assert_eq!(
            tokens(b"/A 12 -3.5 1e5 16#1F 8#e (a\\(b) [<<>> x"),
            vec![
                (Kind::Literal, "A".to_owned()),
                (Kind::Integer, "12".to_owned()),
                (Kind::Real, "-3.5".to_owned()),
                (Kind::Real, "1e5".to_owned()),
                (Kind::Integer, "1".to_owned()),
                (Kind::Name, "F".to_owned()),
                (Kind::Name, "8#e".to_owned()),
                (Kind::String, "a(b".to_owned()),
                (Kind::StartArray, "[".to_owned()),
                (Kind::StartDictionary, "<<".to_owned()),
                (Kind::EndDictionary, ">>".to_owned()),
                (Kind::Name, "x".to_owned()),
            ]
        );
    }

    #[test]
    fn trailing_number_and_charstrings() {
        assert!(matches!(Lexer::new(b"12".to_vec()), Err(PdfError::Io(_))));
        let mut lexer = Lexer::new(b"3 RD abc ND".to_vec()).unwrap();
        lexer.next_token().unwrap();
        let token = lexer.next_token().unwrap().unwrap();
        assert_eq!(
            (token.kind, token.data),
            (Kind::CharString, b"abc".to_vec())
        );
        assert!(matches!(
            Lexer::new(b"-1 RD x".to_vec()).unwrap().next_token(),
            Err(PdfError::Runtime(_))
        ));
    }
}
