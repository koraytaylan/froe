//! A bounded JSON reader: numbers keep their text, objects their key order.

use std::collections::HashSet;

use super::{Decoded, FormatProblem, Located, MAXIMUM_LINE_BYTES, MAXIMUM_NESTING_DEPTH};

const LINEAR_KEY_LIMIT: usize = 8;

/// A parsed JSON value. Numbers keep their text so a LONG is read exactly;
/// objects keep their key order, which is a node's child order.
#[derive(Debug)]
pub(super) enum Json {
    Null,
    Boolean(bool),
    Number(String),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

struct Reader<'text> {
    bytes: &'text [u8],
    at: usize,
}

impl Reader<'_> {
    fn malformed(&self, details: &'static str) -> Located {
        Located::at(
            "",
            FormatProblem::MalformedJson {
                offset: self.at,
                details,
            },
        )
    }

    fn skip_whitespace(&mut self) {
        while matches!(self.bytes.get(self.at), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.at += 1;
        }
    }

    fn expect(&mut self, byte: u8, details: &'static str) -> Decoded<()> {
        self.skip_whitespace();
        if self.bytes.get(self.at) == Some(&byte) {
            self.at += 1;
            Ok(())
        } else {
            Err(self.malformed(details))
        }
    }

    fn value(&mut self, depth: usize) -> Decoded<Json> {
        if depth > MAXIMUM_NESTING_DEPTH {
            return Err(Located::at("", FormatProblem::TooDeep));
        }
        self.skip_whitespace();
        match self.bytes.get(self.at) {
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => self.string().map(Json::String),
            Some(b't') => self.literal("true", Json::Boolean(true)),
            Some(b'f') => self.literal("false", Json::Boolean(false)),
            Some(b'n') => self.literal("null", Json::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(self.malformed("expected a JSON value")),
        }
    }

    fn literal(&mut self, word: &str, value: Json) -> Decoded<Json> {
        if self.bytes[self.at..].starts_with(word.as_bytes()) {
            self.at += word.len();
            Ok(value)
        } else {
            Err(self.malformed("expected true, false or null"))
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.at;
        while self.bytes.get(self.at).is_some_and(u8::is_ascii_digit) {
            self.at += 1;
        }
        self.at - start
    }

    fn number(&mut self) -> Decoded<Json> {
        let start = self.at;
        if self.bytes[self.at] == b'-' {
            self.at += 1;
        }
        let leading_zero = self.bytes.get(self.at) == Some(&b'0');
        let integral = self.digits();
        if integral == 0 || (leading_zero && integral > 1) {
            return Err(self.malformed("invalid number"));
        }
        if self.bytes.get(self.at) == Some(&b'.') {
            self.at += 1;
            if self.digits() == 0 {
                return Err(self.malformed("invalid number fraction"));
            }
        }
        if matches!(self.bytes.get(self.at), Some(b'e' | b'E')) {
            self.at += 1;
            if matches!(self.bytes.get(self.at), Some(b'+' | b'-')) {
                self.at += 1;
            }
            if self.digits() == 0 {
                return Err(self.malformed("invalid number exponent"));
            }
        }
        // The slice is ASCII by construction.
        let text = String::from_utf8_lossy(&self.bytes[start..self.at]).into_owned();
        Ok(Json::Number(text))
    }

    fn escape(&mut self, text: &mut String) -> Decoded<()> {
        let character = decode_escape(self.at, || {
            let byte = self
                .bytes
                .get(self.at)
                .copied()
                .ok_or_else(|| self.malformed("unterminated escape"))?;
            self.at += 1;
            Ok(byte)
        })?;
        text.push(character);
        Ok(())
    }

    fn string(&mut self) -> Decoded<String> {
        self.at += 1;
        let mut text = String::new();
        loop {
            let run_start = self.at;
            while let Some(&byte) = self.bytes.get(self.at) {
                if byte == b'"' || byte == b'\\' || byte < 0x20 {
                    break;
                }
                self.at += 1;
            }
            // The line was checked to be UTF-8 and the run stops only at
            // ASCII bytes, so it is a whole sequence of characters.
            text.push_str(
                std::str::from_utf8(&self.bytes[run_start..self.at])
                    .map_err(|_| Located::at("", FormatProblem::NotUtf8))?,
            );
            match self.bytes.get(self.at) {
                Some(b'"') => {
                    self.at += 1;
                    return Ok(text);
                }
                Some(b'\\') => {
                    self.at += 1;
                    self.escape(&mut text)?;
                }
                Some(_) => return Err(self.malformed("unescaped control character in string")),
                None => return Err(self.malformed("unterminated string")),
            }
        }
    }

    fn array(&mut self, depth: usize) -> Decoded<Json> {
        self.at += 1;
        let mut items = Vec::new();
        self.skip_whitespace();
        if self.bytes.get(self.at) == Some(&b']') {
            self.at += 1;
            return Ok(Json::Array(items));
        }
        loop {
            items.push(self.value(depth + 1)?);
            self.skip_whitespace();
            match self.bytes.get(self.at) {
                Some(b',') => self.at += 1,
                Some(b']') => {
                    self.at += 1;
                    return Ok(Json::Array(items));
                }
                _ => return Err(self.malformed("expected ',' or ']'")),
            }
        }
    }

    fn object(&mut self, depth: usize) -> Decoded<Json> {
        self.at += 1;
        let mut entries: Vec<(String, Json)> = Vec::new();
        let mut keys = None;
        self.skip_whitespace();
        if self.bytes.get(self.at) == Some(&b'}') {
            self.at += 1;
            return Ok(Json::Object(entries));
        }
        loop {
            self.skip_whitespace();
            if self.bytes.get(self.at) != Some(&b'"') {
                return Err(self.malformed("expected a string key"));
            }
            let key = self.string()?;
            self.expect(b':', "expected ':'")?;
            let value = self.value(depth + 1)?;
            // Small objects can scan their entries without allocating a key index.
            if entries.len() == LINEAR_KEY_LIMIT {
                keys = Some(
                    entries
                        .iter()
                        .map(|(key, _)| key.clone())
                        .collect::<HashSet<_>>(),
                );
            }
            let duplicate = match &mut keys {
                Some(keys) => !keys.insert(key.clone()),
                None => entries.iter().any(|(existing, _)| *existing == key),
            };
            if duplicate {
                return Err(Located::at("", FormatProblem::DuplicateKey(key)));
            }
            entries.push((key, value));
            self.skip_whitespace();
            match self.bytes.get(self.at) {
                Some(b',') => self.at += 1,
                Some(b'}') => {
                    self.at += 1;
                    return Ok(Json::Object(entries));
                }
                _ => return Err(self.malformed("expected ',' or '}'")),
            }
        }
    }
}

/// Decode the bytes after a backslash for both contiguous and buffered JSON.
pub(super) fn decode_escape(offset: usize, mut next: impl FnMut() -> Decoded<u8>) -> Decoded<char> {
    let malformed = |details| Located::at("", FormatProblem::MalformedJson { offset, details });
    let hex4 = |next: &mut dyn FnMut() -> Decoded<u8>| -> Decoded<u32> {
        let mut code = 0;
        for _ in 0..4 {
            let digit = char::from(next()?)
                .to_digit(16)
                .ok_or_else(|| malformed("invalid \\u escape"))?;
            code = code * 16 + digit;
        }
        Ok(code)
    };
    match next()? {
        b'"' => Ok('"'),
        b'\\' => Ok('\\'),
        b'/' => Ok('/'),
        b'b' => Ok('\x08'),
        b'f' => Ok('\x0c'),
        b'n' => Ok('\n'),
        b'r' => Ok('\r'),
        b't' => Ok('\t'),
        b'u' => {
            let high = hex4(&mut next)?;
            let code = if (0xd800..0xdc00).contains(&high) {
                if next()? != b'\\' || next()? != b'u' {
                    return Err(malformed("unpaired surrogate"));
                }
                let low = hex4(&mut next)?;
                if !(0xdc00..0xe000).contains(&low) {
                    return Err(malformed("unpaired surrogate"));
                }
                0x10000 + ((high - 0xd800) << 10) + low - 0xdc00
            } else {
                high
            };
            char::from_u32(code).ok_or_else(|| malformed("unpaired surrogate"))
        }
        _ => Err(malformed("invalid escape")),
    }
}

/// Parses one complete JSON document.
pub(super) fn parse_json(text: &str) -> Decoded<Json> {
    if text.len() > MAXIMUM_LINE_BYTES {
        return Err(Located::at("", FormatProblem::LineTooLong));
    }
    let mut reader = Reader {
        bytes: text.as_bytes(),
        at: 0,
    };
    let value = reader.value(0)?;
    reader.skip_whitespace();
    if reader.at != reader.bytes.len() {
        return Err(reader.malformed("trailing content after the value"));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::{FormatProblem, Json, parse_json};

    #[test]
    fn wide_objects_preserve_order_and_reject_escaped_duplicates() {
        const WIDTH: usize = 100_000;

        let mut text = String::from("{");
        for index in (0..WIDTH).rev() {
            write!(text, "\"key{index:06}\":null,").unwrap();
        }
        text.pop();
        text.push('}');

        let Json::Object(entries) = parse_json(&text).unwrap() else {
            panic!("expected an object");
        };
        assert_eq!(entries.len(), WIDTH);
        for ((key, _), index) in entries.iter().zip((0..WIDTH).rev()) {
            assert_eq!(key, &format!("key{index:06}"));
        }

        text.pop();
        text.push_str(r#", "\u006bey099999": null}"#);
        let error = parse_json(&text).unwrap_err();
        assert!(matches!(error.problem, FormatProblem::DuplicateKey(key) if key == "key099999"));
    }
}
