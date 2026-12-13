//! `BaseParser`'s token level: white space, comments, keywords, lines and
//! the integers of object headers and xref tables.
//!
//! Java reads bytes as `int`s (`-1` at the end) and often casts them to
//! `char` (`-1` becoming `U+FFFF`); the port keeps `i32` throughout. Text
//! the parser builds from bytes (`readString`, `readLine`) is kept as the
//! ISO-8859-1 bytes it came from.

use super::number::{java_parse_int, java_parse_long};
use super::source::SequentialSource;
use crate::tika::pdf::cos::{PdfError, PdfResult};

/// `BaseParser.OBJECT_NUMBER_THRESHOLD`.
const OBJECT_NUMBER_THRESHOLD: i64 = 10_000_000_000;
/// `BaseParser.GENERATION_NUMBER_THRESHOLD`.
const GENERATION_NUMBER_THRESHOLD: i32 = 65535;
/// `BaseParser.MAX_LENGTH_LONG`: the digits of `Long.MAX_VALUE`.
const MAX_LENGTH_LONG: usize = 19;
/// Maximum nesting depth of COS dictionaries and arrays.
const MAX_COS_DEPTH: usize = 256;

/// `BaseParser` over a source: the state its subclasses share.
#[derive(Debug)]
pub(crate) struct Lexer<S> {
    /// `seqSource`.
    pub(crate) source: S,
    /// Whether `document` is set: references resolve to the pool rather
    /// than failing (`PDFStreamParser` has none).
    pub(crate) has_document: bool,
    /// Whether this is a `PDFStreamParser` (`parseDirObject` answers
    /// `null` for an unexpected token rather than `COSNull`).
    pub(crate) stream_parser: bool,
    /// Current nesting depth of `parse_cos_dictionary` / `parse_cos_array`.
    pub(crate) container_depth: usize,
}

/// `BaseParser.isEndOfName(int)`.
pub(crate) fn is_end_of_name(character: i32) -> bool {
    matches!(
        character,
        0x20 | 0x0D | 0x0A | 9 | 0x3E | 0x3C | 0x5B | 0x2F | 0x5D | 0x29 | 0x28 | 0 | 0x0C | 0x25
    )
}

/// `BaseParser.isWhitespace(int)`.
pub(crate) fn is_whitespace(character: i32) -> bool {
    matches!(character, 0 | 9 | 12 | 10 | 13 | 32)
}

/// `BaseParser.isDigit(int)`.
pub(crate) fn is_digit(character: i32) -> bool {
    (i32::from(b'0')..=i32::from(b'9')).contains(&character)
}

/// `BaseParser.isEOL(int)`.
pub(crate) fn is_eol(character: i32) -> bool {
    character == 10 || character == 13
}

/// `(char) c` for a byte read as an `int`: `-1` becomes `U+FFFF`.
pub(crate) fn java_char(character: i32) -> u16 {
    character as u16
}

/// The ISO-8859-1 text of `bytes`, for messages.
pub(crate) fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&byte| char::from(byte)).collect()
}

impl<S: SequentialSource> Lexer<S> {
    /// A lexer over `source`.
    pub(crate) fn new(source: S, has_document: bool, stream_parser: bool) -> Self {
        Self {
            source,
            has_document,
            stream_parser,
            container_depth: 0,
        }
    }

    /// Enters a COS container, refusing past [`MAX_COS_DEPTH`].
    pub(crate) fn enter_container(&mut self) -> PdfResult<()> {
        if self.container_depth >= MAX_COS_DEPTH {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::StackDepth,
                "COS container nesting exceeds parser stack depth limit".into(),
            ));
        }
        self.container_depth += 1;
        Ok(())
    }

    /// `peek()`.
    pub(crate) fn peek(&mut self) -> PdfResult<i32> {
        self.source.peek()
    }

    /// `read()`.
    pub(crate) fn read(&mut self) -> PdfResult<i32> {
        self.source.read()
    }

    /// `isDigit()`: whether the next byte is a digit.
    pub(crate) fn next_is_digit(&mut self) -> PdfResult<bool> {
        Ok(is_digit(self.peek()?))
    }

    /// `isWhitespace()`: whether the next byte is white space.
    pub(crate) fn next_is_whitespace(&mut self) -> PdfResult<bool> {
        Ok(is_whitespace(self.peek()?))
    }

    /// `skipSpaces()`: white space and `%` comments.
    pub(crate) fn skip_spaces(&mut self) -> PdfResult<()> {
        let mut character = self.read()?;
        while is_whitespace(character) || character == 37 {
            if character == 37 {
                character = self.read()?;
                while !is_eol(character) && character != -1 {
                    character = self.read()?;
                }
            } else {
                character = self.read()?;
            }
        }
        if character != -1 {
            self.source.unread(character)?;
        }
        Ok(())
    }

    /// `skipWhiteSpaces()`: spaces, then one line break. Unreads even `-1`.
    pub(crate) fn skip_white_spaces(&mut self) -> PdfResult<()> {
        let mut whitespace = self.read()?;
        while whitespace == 32 {
            whitespace = self.read()?;
        }
        if !self.skip_linebreak_after(whitespace)? {
            self.source.unread(whitespace)?;
        }
        Ok(())
    }

    /// `skipLinebreak()`.
    pub(crate) fn skip_linebreak(&mut self) -> PdfResult<bool> {
        let whitespace = self.read()?;
        if !self.skip_linebreak_after(whitespace)? {
            self.source.unread(whitespace)?;
            return Ok(false);
        }
        Ok(true)
    }

    /// `skipLinebreak(int)`.
    fn skip_linebreak_after(&mut self, linebreak: i32) -> PdfResult<bool> {
        if linebreak == 13 {
            let next = self.read()?;
            if next != 10 {
                self.source.unread(next)?;
            }
        } else if linebreak != 10 {
            return Ok(false);
        }
        Ok(true)
    }

    /// `readString()`: the next token up to a delimiter.
    pub(crate) fn read_string(&mut self) -> PdfResult<Vec<u8>> {
        self.skip_spaces()?;
        let mut buffer = Vec::new();
        let mut character = self.read()?;
        while !is_end_of_name(i32::from(java_char(character))) && character != -1 {
            buffer.push(character as u8);
            character = self.read()?;
        }
        if character != -1 {
            self.source.unread(character)?;
        }
        Ok(buffer)
    }

    /// `readLine()`: the bytes up to CR, LF or CR LF.
    pub(crate) fn read_line(&mut self) -> PdfResult<Vec<u8>> {
        if self.source.is_eof()? {
            return Err(PdfError::Io(format!(
                "Error: End-of-File, expected line at offset {}",
                self.source.position()
            )));
        }
        let mut buffer = Vec::new();
        let mut character = self.read()?;
        while character != -1 {
            if is_eol(character) {
                break;
            }
            buffer.push(character as u8);
            character = self.read()?;
        }
        if character == 13 && self.peek()? == 10 {
            self.read()?;
        }
        Ok(buffer)
    }

    /// `readExpectedString(char[], boolean)` (the flag is unused: spaces
    /// are skipped before and after).
    pub(crate) fn read_expected_string(&mut self, expected: &[u8]) -> PdfResult<()> {
        self.skip_spaces()?;
        for &character in expected {
            if self.read()? != i32::from(character) {
                return Err(PdfError::Io(format!(
                    "Expected string '{}' but missed at character '{}' at offset {}",
                    latin1(expected),
                    char::from(character),
                    self.source.position()
                )));
            }
        }
        self.skip_spaces()
    }

    /// `readExpectedChar(char)`.
    pub(crate) fn read_expected_char(&mut self, expected: u8) -> PdfResult<()> {
        let character = java_char(self.read()?);
        if character != u16::from(expected) {
            return Err(PdfError::Io(format!(
                "expected='{}' actual='{}' at offset {}",
                char::from(expected),
                char::from_u32(u32::from(character)).unwrap_or('\u{FFFD}'),
                self.source.position()
            )));
        }
        Ok(())
    }

    /// `readStringNumber()`: up to 19 digits.
    fn read_string_number(&mut self) -> PdfResult<Vec<u8>> {
        let mut buffer = Vec::new();
        let mut last = self.read()?;
        while is_digit(last) {
            buffer.push(last as u8);
            if buffer.len() > MAX_LENGTH_LONG {
                return Err(PdfError::Io(format!(
                    "Number '{}' is getting too long, stop reading at offset {}",
                    latin1(&buffer),
                    self.source.position()
                )));
            }
            last = self.read()?;
        }
        if last != -1 {
            self.source.unread(last)?;
        }
        Ok(buffer)
    }

    /// `readLong()`.
    pub(crate) fn read_long(&mut self) -> PdfResult<i64> {
        self.skip_spaces()?;
        let buffer = self.read_string_number()?;
        if let Some(value) = java_parse_long(&latin1(&buffer)) {
            return Ok(value);
        }
        self.source.unread_bytes(&buffer)?;
        Err(PdfError::Io(format!(
            "Error: Expected a long type at offset {}, instead got '{}'",
            self.source.position(),
            latin1(&buffer)
        )))
    }

    /// `readInt()`.
    pub(crate) fn read_int(&mut self) -> PdfResult<i32> {
        self.skip_spaces()?;
        let buffer = self.read_string_number()?;
        if let Some(value) = java_parse_int(&latin1(&buffer)) {
            return Ok(value);
        }
        self.source.unread_bytes(&buffer)?;
        Err(PdfError::Io(format!(
            "Error: Expected an integer type at offset {}, instead got '{}'",
            self.source.position(),
            latin1(&buffer)
        )))
    }

    /// `readObjectNumber()`.
    pub(crate) fn read_object_number(&mut self) -> PdfResult<i64> {
        let value = self.read_long()?;
        if !(0..OBJECT_NUMBER_THRESHOLD).contains(&value) {
            return Err(PdfError::Io(format!(
                "Object Number '{value}' has more than 10 digits or is negative"
            )));
        }
        Ok(value)
    }

    /// `readGenerationNumber()`.
    pub(crate) fn read_generation_number(&mut self) -> PdfResult<i32> {
        let value = self.read_int()?;
        if !(0..=GENERATION_NUMBER_THRESHOLD).contains(&value) {
            return Err(PdfError::Io(format!(
                "Generation Number '{value}' has more than 5 digits"
            )));
        }
        Ok(value)
    }
}
