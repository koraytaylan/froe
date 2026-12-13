//! `BaseParser`'s object level: `parseDirObject` and the dictionaries,
//! arrays, strings, names and numbers it reads, with `PDFBox`'s recovery
//! from malformed input.

use std::rc::Rc;

use super::lexer::{Lexer, is_end_of_name, is_eol, java_char, latin1};
use super::number::{Number, cos_number};
use super::source::SequentialSource;
use crate::java_charset::Charset;
use crate::tika::pdf::cos::{Dictionary, Object, ObjectKey, PdfError, PdfResult};

/// What `parseDirObject` returns when it is not `null`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Parsed {
    /// An object (`n g R` inside a dictionary already a reference).
    Object(Object),
    /// The `new COSObject(null)` a bare `R` yields, which `parseCOSArray`
    /// turns into a reference.
    Marker,
}

/// `Parsed` → `Object`: the bare-`R` marker becomes a `COSObject` of its
/// own ([`ObjectKey::bare`]).
pub(crate) fn into_object(parsed: Parsed) -> Object {
    match parsed {
        Parsed::Object(object) => object,
        Parsed::Marker => Object::Reference(ObjectKey::bare()),
    }
}

/// `BaseParser.isHexDigit((char) c)`.
fn is_hex_digit(character: i32) -> bool {
    u8::try_from(character).is_ok_and(|byte| byte.is_ascii_hexdigit())
}

/// The value of a hexadecimal digit.
fn hex_value(byte: u8) -> u8 {
    match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        _ => byte - b'A' + 10,
    }
}

/// `BaseParser.decodeBuffer`: strict UTF-8, else windows-1252.
pub(crate) fn decode_name(bytes: &[u8]) -> Rc<str> {
    if let Ok(text) = std::str::from_utf8(bytes) {
        Rc::from(text)
    } else {
        let windows_1252 =
            Charset::for_name("windows-1252").expect("the image's JDK has windows-1252");
        Rc::from(String::from_utf16_lossy(
            &windows_1252.decode_complete(bytes),
        ))
    }
}

impl<S: SequentialSource> Lexer<S> {
    /// `getObjectFromPool(key)`: a reference, or the `IOException` a
    /// parser without a document throws.
    fn reference(&self, number: i64, generation: i32) -> PdfResult<Object> {
        let key = ObjectKey {
            number: number as u64,
            generation: generation as u32,
        };
        if !self.has_document {
            return Err(PdfError::Io(format!(
                "object reference {number} {generation} R at offset {} in content stream",
                self.source.position()
            )));
        }
        Ok(Object::Reference(key))
    }

    /// `parseDirObject()`: `None` for Java's `null`.
    pub(crate) fn parse_dir_object(&mut self) -> PdfResult<Option<Parsed>> {
        self.skip_spaces()?;
        let character = self.peek()?;
        let object = match u8::try_from(character).map(char::from) {
            Ok('<') => {
                let left = self.read()?;
                let next = self.peek()?;
                self.source.unread(left)?;
                if next == i32::from(b'<') {
                    Object::Dictionary(Rc::new(self.parse_cos_dictionary()?))
                } else {
                    self.parse_cos_string()?
                }
            }
            Ok('[') => Object::Array(Rc::new(self.parse_cos_array()?)),
            Ok('(') => self.parse_cos_string()?,
            Ok('/') => Object::Name(self.parse_cos_name()?),
            Ok('n') => {
                self.read_expected_string(b"null")?;
                Object::Null
            }
            Ok('t') => self.parse_keyword(b"true", Object::Boolean(true))?,
            Ok('f') => self.parse_keyword(b"false", Object::Boolean(false))?,
            Ok('R') => {
                self.read()?;
                return Ok(Some(Parsed::Marker));
            }
            Err(_) => return Ok(None),
            Ok(other) if other.is_ascii_digit() || matches!(other, '-' | '+' | '.') => {
                self.parse_cos_number()?.object()
            }
            Ok(other) => return self.parse_unexpected(other),
        };
        Ok(Some(Parsed::Object(object)))
    }

    /// The `true`/`false` cases of `parseDirObject`.
    fn parse_keyword(&mut self, keyword: &[u8], object: Object) -> PdfResult<Object> {
        let bytes = self.source.read_fully(keyword.len())?;
        if bytes == keyword {
            Ok(object)
        } else {
            Err(PdfError::Io(format!(
                "expected {} actual='{}' at offset {}",
                latin1(keyword),
                latin1(&bytes),
                self.source.position()
            )))
        }
    }

    /// The default case of `parseDirObject` for a non-number.
    fn parse_unexpected(&mut self, character: char) -> PdfResult<Option<Parsed>> {
        let start = self.source.position();
        let bad = self.read_string()?;
        if bad.is_empty() {
            let peek = self.peek()?;
            return Err(PdfError::Io(format!(
                "Unknown dir object c='{character}' cInt={} peek='{peek}' at offset {} (start offset: {start})",
                u32::from(character),
                self.source.position()
            )));
        }
        if bad == b"endobj" || bad == b"endstream" {
            self.source.unread_bytes(&bad)?;
            return Ok(None);
        }
        Ok(if self.stream_parser {
            None
        } else {
            Some(Parsed::Object(Object::Null))
        })
    }

    /// `parseCOSNumber()`.
    pub(crate) fn parse_cos_number(&mut self) -> PdfResult<Number> {
        let mut buffer = Vec::new();
        let mut character = self.read()?;
        while u8::try_from(character).is_ok_and(|byte| {
            byte.is_ascii_digit() || matches!(byte, b'-' | b'+' | b'.' | b'E' | b'e')
        }) {
            buffer.push(character as u8);
            character = self.read()?;
        }
        if character != -1 {
            self.source.unread(character)?;
        }
        if let Some(&last) = buffer.last()
            && (last == b'e' || last == b'E')
        {
            buffer.pop();
            self.source.unread(i32::from(last))?;
        }
        cos_number(&latin1(&buffer))
    }

    /// `parseCOSDictionary()`.
    pub(crate) fn parse_cos_dictionary(&mut self) -> PdfResult<Dictionary> {
        self.enter_container()?;
        let result = self.parse_cos_dictionary_inner();
        self.container_depth -= 1;
        result
    }

    /// Body of [`Self::parse_cos_dictionary`] under the depth guard.
    fn parse_cos_dictionary_inner(&mut self) -> PdfResult<Dictionary> {
        self.read_expected_char(b'<')?;
        self.read_expected_char(b'<')?;
        self.skip_spaces()?;
        let mut dictionary = Dictionary::new();
        loop {
            self.skip_spaces()?;
            let character = self.peek()?;
            if character == i32::from(b'>') {
                break;
            } else if character == i32::from(b'/') {
                let key = self.parse_cos_name()?;
                let value = self.parse_dictionary_value()?;
                self.skip_spaces()?;
                match value {
                    None => return Ok(dictionary),
                    Some((_, true)) => {}
                    Some((object, false)) => dictionary.set(&key, object),
                }
            } else if self.read_until_end_of_dictionary()? {
                return Ok(dictionary);
            }
        }
        match self
            .read_expected_char(b'>')
            .and_then(|()| self.read_expected_char(b'>'))
        {
            Ok(()) | Err(PdfError::Io(_)) => Ok(dictionary),
            Err(error) => Err(error),
        }
    }

    /// `readUntilEndOfCOSDictionary()`: true when `endstream`, `endobj` or
    /// the end was reached.
    fn read_until_end_of_dictionary(&mut self) -> PdfResult<bool> {
        let mut character = self.read()?;
        while character != -1 && character != i32::from(b'/') && character != i32::from(b'>') {
            if character == i32::from(b'e') {
                character = self.read()?;
                if character == i32::from(b'n') {
                    character = self.read()?;
                    if character == i32::from(b'd') && self.read_end_keyword_tail()? {
                        return Ok(true);
                    }
                }
            }
            character = self.read()?;
        }
        if character == -1 {
            return Ok(true);
        }
        self.source.unread(character)?;
        Ok(false)
    }

    /// The `stream`/`obj` tail after `end` in `readUntilEndOfCOSDictionary`,
    /// reading as Java's short-circuit `&&` does.
    fn read_end_keyword_tail(&mut self) -> PdfResult<bool> {
        let character = self.read()?;
        let mut is_stream = character == i32::from(b's');
        for &expected in b"tream" {
            if !is_stream {
                break;
            }
            is_stream = self.read()? == i32::from(expected);
        }
        if is_stream {
            return Ok(true);
        }
        let mut is_object = character == i32::from(b'o');
        for &expected in b"bj" {
            if !is_object {
                break;
            }
            is_object = self.read()? == i32::from(expected);
        }
        Ok(is_object)
    }

    /// `parseCOSDictionaryValue()`: a value or `n g R`, with whether it is
    /// an out-of-range `COSInteger` (which the caller skips).
    fn parse_dictionary_value(&mut self) -> PdfResult<Option<(Object, bool)>> {
        self.skip_spaces()?;
        let character = self.peek()?;
        if !u8::try_from(character)
            .is_ok_and(|byte| byte.is_ascii_digit() || matches!(byte, b'-' | b'+' | b'.'))
        {
            let value = self
                .parse_dir_object()?
                .map(|parsed| (into_object(parsed), false));
            self.skip_spaces()?;
            return Ok(value);
        }
        self.parse_dictionary_number_or_reference()
    }

    /// Number or `n g R` inside a dictionary value.
    fn parse_dictionary_number_or_reference(&mut self) -> PdfResult<Option<(Object, bool)>> {
        let number = self.parse_cos_number()?;
        self.skip_spaces()?;
        if !self.next_is_digit()? {
            let invalid = matches!(number, Number::Integer { valid: false, .. });
            return Ok(Some((number.object(), invalid)));
        }
        let generation = self.parse_dir_object()?;
        self.skip_spaces()?;
        self.read_expected_char(b'R')?;
        Ok(Some((
            self.dictionary_reference(&number, generation.as_ref())?,
            false,
        )))
    }

    /// The reference `parseCOSDictionaryValue` builds after reading `R`,
    /// `COSNull` when either part is not a valid integer.
    fn dictionary_reference(
        &self,
        number: &Number,
        generation: Option<&Parsed>,
    ) -> PdfResult<Object> {
        let &Number::Integer {
            value: object_number,
            ..
        } = number
        else {
            return Ok(Object::Null);
        };
        let generation = match generation {
            Some(Parsed::Object(Object::Integer(value))) => *value,
            _ => return Ok(Object::Null),
        };
        if object_number <= 0 {
            return Ok(Object::Null);
        }
        let generation = generation as i32;
        if generation < 0 {
            return Ok(Object::Null);
        }
        self.reference(object_number, generation)
    }
}

impl<S: SequentialSource> Lexer<S> {
    /// `parseCOSArray()`.
    pub(crate) fn parse_cos_array(&mut self) -> PdfResult<Vec<Object>> {
        self.enter_container()?;
        let result = self.parse_cos_array_inner();
        self.container_depth -= 1;
        result
    }

    /// Body of [`Self::parse_cos_array`] under the depth guard.
    fn parse_cos_array_inner(&mut self) -> PdfResult<Vec<Object>> {
        self.read_expected_char(b'[')?;
        let mut elements: Vec<Object> = Vec::new();
        self.skip_spaces()?;
        loop {
            let next = self.peek()?;
            if next <= 0 || next == i32::from(b']') {
                break;
            }
            if let Some(element) = self.parse_array_element(&mut elements)? {
                elements.push(element);
            } else {
                let token = self.read_string()?;
                if token.is_empty() && self.peek()? == i32::from(b'[') {
                    return Ok(elements);
                }
                self.source.unread_bytes(&token)?;
                if token == b"endobj" || token == b"endstream" {
                    return Ok(elements);
                }
            }
            self.skip_spaces()?;
        }
        self.read()?;
        self.skip_spaces()?;
        Ok(elements)
    }

    /// One `parseDirObject` of `parseCOSArray`, a bare `R` turning the two
    /// integers before it into a reference (`None` for Java's `null`).
    fn parse_array_element(&mut self, elements: &mut Vec<Object>) -> PdfResult<Option<Object>> {
        match self.parse_dir_object()? {
            None => Ok(None),
            Some(Parsed::Object(object)) => Ok(Some(object)),
            Some(Parsed::Marker) => {
                let Some(&Object::Integer(generation)) = elements.last() else {
                    return Ok(None);
                };
                elements.pop();
                let Some(&Object::Integer(number)) = elements.last() else {
                    return Ok(None);
                };
                elements.pop();
                Ok(Some(self.reference(number, generation as i32)?))
            }
        }
    }

    /// `parseCOSName()`.
    pub(crate) fn parse_cos_name(&mut self) -> PdfResult<Rc<str>> {
        self.read_expected_char(b'/')?;
        let mut buffer = Vec::new();
        let mut character = self.read()?;
        while character != -1 {
            if character == i32::from(b'#') {
                let first = self.read()?;
                let second = self.read()?;
                if is_hex_digit(first) && is_hex_digit(second) {
                    buffer.push(hex_value(first as u8) * 16 + hex_value(second as u8));
                    character = self.read()?;
                } else {
                    if second == -1 || first == -1 {
                        character = -1;
                        break;
                    }
                    self.source.unread(second)?;
                    character = first;
                    buffer.push(b'#');
                }
            } else if is_end_of_name(character) {
                break;
            } else {
                buffer.push(character as u8);
                character = self.read()?;
            }
        }
        if character != -1 {
            self.source.unread(character)?;
        }
        Ok(decode_name(&buffer))
    }

    /// `parseCOSString()`: a literal or hexadecimal string.
    pub(crate) fn parse_cos_string(&mut self) -> PdfResult<Object> {
        let first = java_char(self.read()?);
        if first == u16::from(b'<') {
            return self.parse_cos_hex_string();
        }
        if first != u16::from(b'(') {
            return Err(PdfError::Io(format!(
                "parseCOSString string should start with '(' or '<' and not '{}' at offset {}",
                char::from_u32(u32::from(first)).unwrap_or('\u{FFFD}'),
                self.source.position()
            )));
        }
        let mut out = Vec::new();
        let mut braces = 1;
        let mut character = self.read()?;
        while braces > 0 && character != -1 {
            let mut next_character = -2;
            match character as u8 {
                b')' => {
                    braces = self.check_for_end_of_string(braces - 1)?;
                    if braces != 0 {
                        out.push(b')');
                    }
                }
                b'(' => {
                    braces += 1;
                    out.push(b'(');
                }
                b'\\' => {
                    let (new_braces, next) = self.parse_escape(&mut out, braces)?;
                    braces = new_braces;
                    next_character = next;
                }
                byte => out.push(byte),
            }
            character = if next_character == -2 {
                self.read()?
            } else {
                next_character
            };
        }
        if character != -1 {
            self.source.unread(character)?;
        }
        Ok(Object::String(Rc::from(out)))
    }

    /// One `\` escape of a literal string: the new brace count and the
    /// character already read past it (`-2` when none).
    fn parse_escape(&mut self, out: &mut Vec<u8>, braces: i32) -> PdfResult<(i32, i32)> {
        let next = java_char(self.read()?);
        let mut next_character = -2;
        let mut braces = braces;
        match next {
            0x6E => out.push(b'\n'),
            0x72 => out.push(b'\r'),
            0x74 => out.push(b'\t'),
            0x62 => out.push(8),
            0x66 => out.push(12),
            0x29 => {
                braces = self.check_for_end_of_string(braces)?;
                out.push(if braces != 0 { b')' } else { b'\\' });
            }
            0x28 | 0x5C => out.push(next as u8),
            10 | 13 => {
                let mut character = self.read()?;
                while is_eol(character) && character != -1 {
                    character = self.read()?;
                }
                next_character = character;
            }
            0x30..=0x37 => next_character = self.parse_octal(out, next)?,
            other => out.push(other as u8),
        }
        Ok((braces, next_character))
    }

    /// An octal escape of up to three digits: the character read past it
    /// (`-2` when three digits were read).
    fn parse_octal(&mut self, out: &mut Vec<u8>, first: u16) -> PdfResult<i32> {
        let mut value = i32::from(first) - 0x30;
        let mut next_character = -2;
        let character = self.read()?;
        if (0x30..=0x37).contains(&java_char(character)) {
            value = value * 8 + character - 0x30;
            let character = self.read()?;
            if (0x30..=0x37).contains(&java_char(character)) {
                value = value * 8 + character - 0x30;
            } else {
                next_character = character;
            }
        } else {
            next_character = character;
        }
        out.push(value as u8);
        Ok(next_character)
    }

    /// `checkForEndOfString(braces)`: 0 when the bytes after a `)` look
    /// like the end of the string (an EOL then `/` or `>`).
    fn check_for_end_of_string(&mut self, braces: i32) -> PdfResult<i32> {
        if braces == 0 {
            return Ok(0);
        }
        let mut next = [0_u8; 3];
        let read = self.source.read_into(&mut next, 0, 3)?;
        if read > 0 {
            self.source.unread_bytes(&next[..read as usize])?;
        }
        if read < 3 {
            return Ok(braces);
        }
        let end = |byte: u8| byte == b'/' || byte == b'>';
        if ((next[0] == 13 || next[0] == 10) && end(next[1]))
            || (next[0] == 13 && next[1] == 10 && end(next[2]))
        {
            return Ok(0);
        }
        Ok(braces)
    }

    /// `parseCOSHexString()` and `COSString.parseHex`.
    fn parse_cos_hex_string(&mut self) -> PdfResult<Object> {
        let mut digits = Vec::new();
        loop {
            let character = self.read()?;
            if is_hex_digit(character) {
                digits.push(character as u8);
            } else if character == i32::from(b'>') {
                break;
            } else if character < 0 {
                return Err(missing_hex_bracket());
            } else if !matches!(character, 0x20 | 0x0A | 0x09 | 0x0D | 0x08 | 0x0C) {
                if digits.len() % 2 != 0 {
                    digits.pop();
                }
                let mut character = self.read()?;
                while character != i32::from(b'>') && character >= 0 {
                    character = self.read()?;
                }
                if character < 0 {
                    return Err(missing_hex_bracket());
                }
                break;
            }
        }
        let bytes = digits
            .chunks(2)
            .map(|pair| hex_value(pair[0]) * 16 + pair.get(1).map_or(0, |&low| hex_value(low)))
            .collect::<Vec<u8>>();
        Ok(Object::String(Rc::from(bytes)))
    }
}

/// The `IOException` of an unterminated hexadecimal string.
fn missing_hex_bracket() -> PdfError {
    PdfError::Io("Missing closing bracket for hex string. Reached EOS.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tika::Undecidable;
    use crate::tika::pdf::parser::source::InputStreamSource;

    #[test]
    fn deeply_nested_arrays_hit_stack_depth_limit() {
        let mut input = vec![b'['; 1_000];
        input.extend(std::iter::repeat_n(b']', 1_000));
        let mut lexer = Lexer::new(InputStreamSource::new(vec![&input]), true, false);
        let err = lexer.parse_dir_object().unwrap_err();
        assert!(
            matches!(err, PdfError::Undecidable(Undecidable::StackDepth, _)),
            "unexpected error: {err:?}"
        );
        assert_eq!(lexer.container_depth, 0);
    }

    #[test]
    fn deeply_nested_dictionaries_hit_stack_depth_limit() {
        let mut input = b"<< /A ".repeat(1_000);
        input.extend_from_slice(b"1");
        input.extend(std::iter::repeat_n(b" >>", 1_000).flat_map(|s| s.iter().copied()));
        let mut lexer = Lexer::new(InputStreamSource::new(vec![&input]), true, false);
        let err = lexer.parse_dir_object().unwrap_err();
        assert!(
            matches!(err, PdfError::Undecidable(Undecidable::StackDepth, _)),
            "unexpected error: {err:?}"
        );
        assert_eq!(lexer.container_depth, 0);
    }
}
