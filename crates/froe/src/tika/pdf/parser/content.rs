//! `PDFStreamParser`: a content stream's operands and operators, read one
//! token at a time as `PDFStreamEngine.processStreamOperators` pulls them
//! (an error ends the page after the operators already processed).
//!
//! The parser reads through an `InputStreamSource` over the decoded
//! stream; a page whose `/Contents` is an array is the
//! `SequenceInputStream` `PDPage.getContents` builds (each stream followed
//! by a one-byte `\n` segment), whose bulk reads stop at segment ends.

use std::rc::Rc;

use super::lexer::{Lexer, is_whitespace, java_char};
use super::number::cos_number;
use super::source::{InputStreamSource, SequentialSource};
use crate::tika::pdf::cos::{Dictionary, Object, PdfError, PdfResult};

/// One token of a content stream.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ContentToken {
    /// An operand (`COSBase`).
    Operand(Object),
    /// An operator other than `BI` (`Operator.getName()`; an `ID` met
    /// outside `BI` comes as `Operator("ID")` without its data).
    Operator(String),
    /// `BI`: the image parameters and the data of the `ID` that ended them
    /// (empty when there was none).
    InlineImage {
        /// `Operator.getImageParameters()`.
        parameters: Dictionary,
        /// `Operator.getImageData()` (`null` as empty).
        data: Vec<u8>,
    },
}

/// A token as `parseNextToken` returns it.
enum Token {
    /// A `COSBase`.
    Object(Object),
    /// An `Operator` with its image data (only `ID` has some).
    Operator(String, Option<Vec<u8>>),
    /// The `BI` operator.
    BeginImage(Dictionary, Option<Vec<u8>>),
}

/// `MAX_BIN_CHAR_TEST_LENGTH`.
const BINARY_TEST_LENGTH: usize = 10;

/// `PDFStreamParser` over a content stream.
#[derive(Debug)]
pub(crate) struct ContentParser<'a> {
    /// The `BaseParser` state.
    lexer: Lexer<InputStreamSource<'a>>,
    /// `inlineImageDepth`.
    inline_image_depth: i32,
}

/// `PDFStreamParser.parse()` over one stream: every token, or the first
/// error (the tokens before it are lost; use [`ContentParser`] to keep
/// them, as `PDFStreamEngine` does).
#[cfg(test)]
pub(crate) fn content_tokens(data: &[u8]) -> PdfResult<Vec<ContentToken>> {
    let mut parser = ContentParser::new(vec![data]);
    let mut tokens = Vec::new();
    while let Some(token) = parser.next_token()? {
        tokens.push(token);
    }
    Ok(tokens)
}

impl<'a> ContentParser<'a> {
    /// A parser over the concatenation of `segments` (one segment for a
    /// single stream; for `PDPage.getContents` of an array: each stream
    /// then `b"\n"`).
    pub(crate) fn new(segments: Vec<&'a [u8]>) -> Self {
        Self {
            lexer: Lexer::new(InputStreamSource::new(segments), false, true),
            inline_image_depth: 0,
        }
    }

    /// `parseNextToken()`: `None` at the end.
    pub(crate) fn next_token(&mut self) -> PdfResult<Option<ContentToken>> {
        Ok(self.parse_next_token()?.map(|token| match token {
            Token::Object(object) => ContentToken::Operand(object),
            Token::Operator(name, _) => ContentToken::Operator(name),
            Token::BeginImage(parameters, data) => ContentToken::InlineImage {
                parameters,
                data: data.unwrap_or_default(),
            },
        }))
    }

    /// `close()`.
    fn close(&mut self) {
        self.lexer.source.close();
    }

    /// `parseNextToken()`.
    fn parse_next_token(&mut self) -> PdfResult<Option<Token>> {
        if self.lexer.source.is_closed() {
            return Ok(None);
        }
        self.lexer.skip_spaces()?;
        if self.lexer.source.is_eof()? {
            self.close();
            return Ok(None);
        }
        let character = self.lexer.peek()? as u8;
        match character {
            b'<' => self.parse_angle(),
            b'[' => self.recover(|lexer| {
                lexer
                    .parse_cos_array()
                    .map(|array| Object::Array(Rc::new(array)))
            }),
            b'(' => Ok(Some(Token::Object(self.lexer.parse_cos_string()?))),
            b'/' => Ok(Some(Token::Object(Object::Name(
                self.lexer.parse_cos_name()?,
            )))),
            b'n' => {
                let token = self.lexer.read_string()?;
                Ok(Some(if token == b"null" {
                    Token::Object(Object::Null)
                } else {
                    operator(&token)
                }))
            }
            b't' | b'f' => {
                let token = self.lexer.read_string()?;
                Ok(Some(match token.as_slice() {
                    b"true" => Token::Object(Object::Boolean(true)),
                    b"false" => Token::Object(Object::Boolean(false)),
                    _ => operator(&token),
                }))
            }
            b'0'..=b'9' | b'-' | b'+' | b'.' => self.parse_number(character),
            b'B' => self.parse_begin_image(),
            b'I' => self.parse_image_data(),
            b']' => {
                self.lexer.read()?;
                Ok(Some(Token::Object(Object::Null)))
            }
            _ => {
                let name = self.read_operator()?;
                let trimmed = java_trim(&name);
                Ok((!trimmed.is_empty()).then(|| operator(trimmed)))
            }
        }
    }

    /// The `<` case: a dictionary (an `IOException` ends the stream) or a
    /// hexadecimal string.
    fn parse_angle(&mut self) -> PdfResult<Option<Token>> {
        let left = self.lexer.read()?;
        let next = self.lexer.peek()?;
        self.lexer.source.unread(left)?;
        if next == i32::from(b'<') {
            self.recover(|lexer| {
                lexer
                    .parse_cos_dictionary()
                    .map(|dictionary| Object::Dictionary(Rc::new(dictionary)))
            })
        } else {
            Ok(Some(Token::Object(self.lexer.parse_cos_string()?)))
        }
    }

    /// A parse whose `IOException` closes the stream and answers `null`.
    fn recover(
        &mut self,
        parse: impl FnOnce(&mut Lexer<InputStreamSource<'a>>) -> PdfResult<Object>,
    ) -> PdfResult<Option<Token>> {
        match parse(&mut self.lexer) {
            Ok(object) => Ok(Some(Token::Object(object))),
            Err(PdfError::Io(_)) => {
                self.close();
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    /// The number case: digits, one `.`, `-` signs skipped after the first
    /// character.
    fn parse_number(&mut self, first: u8) -> PdfResult<Option<Token>> {
        let mut buffer = vec![first];
        self.lexer.read()?;
        if first == b'-' && self.lexer.peek()? == i32::from(b'-') {
            self.lexer.read()?;
        }
        let mut dot_not_read = first != b'.';
        loop {
            let next = java_char(self.lexer.peek()?);
            let is_digit = (0x30..=0x39).contains(&next);
            if !(is_digit || dot_not_read && next == 0x2E || next == 0x2D) {
                break;
            }
            if next != 0x2D {
                buffer.push(next as u8);
            }
            self.lexer.read()?;
            if dot_not_read && next == 0x2E {
                dot_not_read = false;
            }
        }
        if buffer == b"+" {
            return Ok(Some(Token::Object(Object::Null)));
        }
        let text: String = buffer.iter().map(|&byte| char::from(byte)).collect();
        Ok(Some(Token::Object(cos_number(&text)?.object())))
    }

    /// The `B` case: `BI` and its parameters, or another operator.
    fn parse_begin_image(&mut self) -> PdfResult<Option<Token>> {
        let name = self.lexer.read_string()?;
        if name != b"BI" {
            return Ok(Some(operator(&name)));
        }
        self.inline_image_depth += 1;
        if self.inline_image_depth > 1 {
            self.inline_image_depth -= 1;
            return Err(PdfError::Io(format!(
                "Nested 'BI' operator not allowed at offset {}",
                self.lexer.source.position()
            )));
        }
        let result = self.parse_begin_image_body();
        self.inline_image_depth -= 1;
        result
    }

    /// Reads the parameters and image data of one `BI` operator.
    fn parse_begin_image_body(&mut self) -> PdfResult<Option<Token>> {
        let mut parameters = Dictionary::new();
        let mut next = self.parse_next_token()?;
        while let Some(Token::Object(Object::Name(key))) = &next {
            let key = key.clone();
            if let Some(Token::Object(value)) = self.parse_next_token()? {
                parameters.set(&key, value);
            } else {
                next = None;
                break;
            }
            next = self.parse_next_token()?;
        }
        let data = match next {
            Some(Token::Operator(_, data) | Token::BeginImage(_, data)) => data,
            _ => None,
        };
        Ok(Some(Token::BeginImage(parameters, data)))
    }

    /// The `I` case: `ID` and the image data up to `EI`.
    fn parse_image_data(&mut self) -> PdfResult<Option<Token>> {
        let first = java_char(self.lexer.read()?);
        let second = java_char(self.lexer.read()?);
        if first != u16::from(b'I') || second != u16::from(b'D') {
            let position = self.lexer.source.position();
            self.close();
            return Err(PdfError::Io(format!(
                "Error: Expected operator 'ID' actual='{}{}' at stream offset {position}",
                char::from_u32(u32::from(first)).unwrap_or('\u{FFFD}'),
                char::from_u32(u32::from(second)).unwrap_or('\u{FFFD}')
            )));
        }
        let mut data = Vec::new();
        if !self.lexer.skip_linebreak()? && self.lexer.next_is_whitespace()? {
            self.lexer.read()?;
        }
        let mut last = self.lexer.read()?;
        let mut current = self.lexer.read()?;
        while !self.is_image_end(last, current)? && !self.lexer.source.is_eof()? {
            data.push(last as u8);
            last = current;
            current = self.lexer.read()?;
        }
        Ok(Some(Token::Operator("ID".into(), Some(data))))
    }

    /// `lastByte == 'E' && currentByte == 'I' && hasNextSpaceOrReturn() &&
    /// hasNoFollowingBinData()`, short-circuiting as Java does.
    fn is_image_end(&mut self, last: i32, current: i32) -> PdfResult<bool> {
        if last != i32::from(b'E') || current != i32::from(b'I') {
            return Ok(false);
        }
        if !matches!(self.lexer.peek()?, 10 | 13 | 32) {
            return Ok(false);
        }
        self.has_no_following_binary_data()
    }

    /// `hasNoFollowingBinData`: whether the bytes after `EI` look like
    /// content rather than image data.
    fn has_no_following_binary_data(&mut self) -> PdfResult<bool> {
        let mut test = [0_u8; BINARY_TEST_LENGTH];
        let read = self
            .lexer
            .source
            .read_into(&mut test, 0, BINARY_TEST_LENGTH)?;
        if read <= 0 {
            return Ok(true);
        }
        let bytes = &test[..read as usize];
        let result = classify_following_bytes(bytes, read as usize == BINARY_TEST_LENGTH);
        self.lexer.source.unread_bytes(bytes)?;
        Ok(result)
    }

    /// `readOperator()`.
    fn read_operator(&mut self) -> PdfResult<Vec<u8>> {
        self.lexer.skip_spaces()?;
        let mut buffer = Vec::new();
        let mut next = self.lexer.peek()?;
        while next != -1
            && !is_whitespace(next)
            && next != i32::from(b']')
            && !matches!(
                u8::try_from(next),
                Ok(b'[' | b'<' | b'(' | b'/' | b'%' | b'0'..=b'9')
            )
        {
            let current = self.lexer.read()? as u8;
            next = self.lexer.peek()?;
            buffer.push(current);
            if current == b'd' && (next == i32::from(b'0') || next == i32::from(b'1')) {
                buffer.push(self.lexer.read()? as u8);
                next = self.lexer.peek()?;
            }
        }
        Ok(buffer)
    }
}

/// `Operator.getOperator(name)` as a token.
fn operator(name: &[u8]) -> Token {
    Token::Operator(name.iter().map(|&byte| char::from(byte)).collect(), None)
}

/// `String.trim()`: characters up to U+0020 off both ends.
fn java_trim(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|&byte| byte > b' ')
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|&byte| byte > b' ')
        .map_or(start, |index| index + 1);
    &bytes[start..end]
}

/// `s.matches("^\\d*\\.?\\d*$")`.
fn is_plain_number(text: &[u8]) -> bool {
    let digits = text.iter().take_while(|byte| byte.is_ascii_digit()).count();
    let rest = &text[digits..];
    let rest = rest.strip_prefix(b".").unwrap_or(rest);
    rest.iter().all(u8::is_ascii_digit)
}

/// The body of `hasNoFollowingBinData` over the bytes read (`full` when
/// all ten were).
fn classify_following_bytes(bytes: &[u8], full: bool) -> bool {
    let is_space = |byte: u8| matches!(byte, 0 | 9 | 0x20 | 0x0A | 0x0D);
    let mut start = None;
    let mut end = None;
    for (index, &byte) in bytes.iter().enumerate() {
        let signed = byte as i8;
        if signed != 0 && signed < 0x09 || signed > 0x0A && signed < 0x20 && signed != 0x0D {
            return false;
        }
        if start.is_none() && !is_space(byte) {
            start = Some(index);
        } else if start.is_some() && end.is_none() && is_space(byte) {
            end = Some(index);
        }
    }
    let mut operator: &[u8] = &[];
    if let (Some(start), Some(end)) = (start, end) {
        operator = &bytes[start..end];
        if operator != b"Q" && operator != b"EMC" && operator != b"S" && !is_plain_number(operator)
        {
            return false;
        }
    }
    if let Some(start) = start
        && full
    {
        let end = end.unwrap_or_else(|| {
            operator = &bytes[start..BINARY_TEST_LENGTH];
            BINARY_TEST_LENGTH
        });
        if end - start > 3 && !is_plain_number(operator) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn operand(object: Object) -> ContentToken {
        ContentToken::Operand(object)
    }

    fn op(name: &str) -> ContentToken {
        ContentToken::Operator(name.into())
    }

    #[test]
    fn simple_text() {
        let tokens = content_tokens(b"BT /F1 12 Tf 1 0 0 1 72.5 700 Tm (Hi) Tj ET").unwrap();
        assert_eq!(tokens[0], op("BT"));
        assert_eq!(tokens[1], operand(Object::Name("F1".into())));
        assert_eq!(tokens[2], operand(Object::Integer(12)));
        assert_eq!(tokens[3], op("Tf"));
        assert_eq!(
            tokens[8],
            operand(Object::Real(crate::tika::pdf::cos::Real::from_f32(72.5)))
        );
        assert_eq!(tokens[11], operand(Object::String(Rc::from(&b"Hi"[..]))));
        assert_eq!(tokens.last(), Some(&op("ET")));
    }

    #[test]
    fn inline_image() {
        let tokens = content_tokens(b"q BI /W 2 /H 1 ID \x01\x02EI Q").unwrap();
        let ContentToken::InlineImage { parameters, data } = &tokens[1] else {
            panic!("{tokens:?}");
        };
        assert_eq!(parameters.get("W"), Some(&Object::Integer(2)));
        assert_eq!(data, &[1, 2]);
        assert_eq!(tokens[2], op("Q"));
    }

    #[test]
    fn references_end_the_stream() {
        let tokens = content_tokens(b"/P << /MCID 1 0 R >> BDC").unwrap();
        assert_eq!(tokens, vec![operand(Object::Name("P".into()))]);
    }

    #[test]
    fn nested_inline_image_rejected() {
        let mut stream = b"BI /A 1 ".repeat(100);
        stream.extend_from_slice(b"ID \x01EI Q");
        let err = content_tokens(&stream).unwrap_err();
        assert!(
            matches!(err, PdfError::Io(ref msg) if msg.contains("Nested 'BI' operator not allowed")),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn consecutive_parameterless_inline_images_parse() {
        let tokens = content_tokens(b"BI ID abEI Q BI ID cdEI Q").unwrap();
        assert_eq!(tokens.len(), 4);
        assert!(matches!(
            &tokens[0],
            ContentToken::InlineImage { parameters, data }
                if parameters.is_empty() && data == b"ab"
        ));
        assert_eq!(tokens[1], op("Q"));
        assert!(matches!(
            &tokens[2],
            ContentToken::InlineImage { parameters, data }
                if parameters.is_empty() && data == b"cd"
        ));
        assert_eq!(tokens[3], op("Q"));
    }

    #[test]
    fn inline_image_with_three_params_still_rejects_nested_bi() {
        let err = content_tokens(b"BI /A 1 /B 2 /C 3 BI /D 4 ID \x01EI Q").unwrap_err();
        assert!(
            matches!(err, PdfError::Io(ref msg) if msg.contains("Nested 'BI' operator not allowed")),
            "unexpected error: {err:?}"
        );
    }
}
