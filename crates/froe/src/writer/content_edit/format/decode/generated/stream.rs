//! JSON token reader for replay. Reports can span arbitrarily many buffer
//! windows on one physical line. Skipped strings are validated in place.

use std::io::BufRead;

use super::{Decoded, FormatProblem, Located};
use crate::writer::content_edit::format::{MAXIMUM_LINE_BYTES, json::decode_escape};

pub(super) struct Stream<R> {
    input: R,
    pub(super) offset: usize,
    /// Budget for duplicate-key tracking across all currently open objects.
    pub(super) key_bytes: usize,
}

impl<R: BufRead> Stream<R> {
    pub(super) fn new(input: R) -> Self {
        Self {
            input,
            offset: 0,
            key_bytes: 0,
        }
    }

    fn window(&mut self) -> Decoded<&[u8]> {
        self.input.fill_buf().map_err(|error| {
            Located::at(
                "",
                FormatProblem::Unreadable {
                    details: error.to_string(),
                },
            )
        })
    }

    pub(super) fn consume(&mut self, length: usize) {
        self.input.consume(length);
        self.offset = self.offset.saturating_add(length);
    }

    pub(super) fn malformed(&self, details: &'static str) -> Located {
        Located::at(
            "",
            FormatProblem::MalformedJson {
                offset: self.offset,
                details,
            },
        )
    }

    pub(super) fn peek(&mut self) -> Decoded<Option<u8>> {
        Ok(self.window()?.first().copied())
    }

    fn next(&mut self) -> Decoded<u8> {
        let byte = self
            .peek()?
            .ok_or_else(|| self.malformed("unexpected end of JSON"))?;
        self.consume(1);
        Ok(byte)
    }

    pub(super) fn whitespace(&mut self) -> Decoded<()> {
        self.run(|b| matches!(b, b' ' | b'\t' | b'\r')).map(|_| ())
    }

    pub(super) fn blank_line(&mut self) -> Decoded<bool> {
        loop {
            if self.offset > MAXIMUM_LINE_BYTES {
                return Err(Located::at("", FormatProblem::LineTooLong));
            }
            match self.peek()? {
                None => return Ok(true),
                Some(b'\n') => {
                    self.consume(1);
                    return Ok(false);
                }
                Some(b' ' | b'\t' | b'\r' | 0x0b | 0x0c) => self.consume(1),
                Some(first) if !first.is_ascii() => {
                    if self.character()?.is_whitespace() {
                        continue;
                    }
                    return Err(expected_object());
                }
                _ => return Err(expected_object()),
            }
        }
    }

    fn run(&mut self, matches: impl Fn(u8) -> bool) -> Decoded<bool> {
        let mut consumed = false;
        loop {
            let window = self.window()?;
            let length = window.iter().take_while(|&&b| matches(b)).count();
            let done = length < window.len() || window.is_empty();
            consumed |= length > 0;
            self.consume(length);
            if done {
                return Ok(consumed);
            }
        }
    }

    pub(super) fn eat(&mut self, byte: u8) -> Decoded<bool> {
        if self.peek()? == Some(byte) {
            self.consume(1);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub(super) fn expect(&mut self, byte: u8, details: &'static str) -> Decoded<()> {
        if self.eat(byte)? {
            Ok(())
        } else {
            Err(self.malformed(details))
        }
    }

    pub(super) fn separator(&mut self, close: u8) -> Decoded<bool> {
        self.whitespace()?;
        if self.eat(close)? {
            return Ok(false);
        }
        self.expect(b',', "expected a comma or closing delimiter")?;
        self.whitespace()?;
        Ok(true)
    }

    pub(super) fn scalar(&mut self) -> Decoded<()> {
        let literal: &[u8] = match self.peek()? {
            Some(b't') => b"true",
            Some(b'f') => b"false",
            Some(b'n') => b"null",
            Some(b'-' | b'0'..=b'9') => return self.number(),
            _ => return Err(self.malformed("expected a JSON value")),
        };
        for &byte in literal {
            self.expect(byte, "invalid JSON literal")?;
        }
        Ok(())
    }

    fn digits(&mut self) -> Decoded<()> {
        if self.run(|b| b.is_ascii_digit())? {
            Ok(())
        } else {
            Err(self.malformed("expected digits"))
        }
    }

    fn number(&mut self) -> Decoded<()> {
        self.eat(b'-')?;
        if !self.eat(b'0')? {
            self.digits()?;
        }
        if self.eat(b'.')? {
            self.digits()?;
        }
        if self.eat(b'e')? || self.eat(b'E')? {
            if !self.eat(b'+')? {
                self.eat(b'-')?;
            }
            self.digits()?;
        }
        Ok(())
    }

    /// Return the text when requested. Keys and individual pin fields are
    /// bounded, while skipped report strings have no size limit.
    pub(super) fn string(&mut self, keep: bool) -> Decoded<String> {
        self.expect(b'"', "expected a string")?;
        let mut text = String::new();
        loop {
            let window = self.window()?;
            let length = window
                .iter()
                .position(|&b| b < 0x20 || matches!(b, b'"' | b'\\'))
                .unwrap_or(window.len());
            match std::str::from_utf8(&window[..length]) {
                Ok(run) => {
                    if keep {
                        append(&mut text, run)?;
                    }
                    self.consume(length);
                }
                Err(error) if error.error_len().is_none() && length == window.len() => {
                    let valid = error.valid_up_to();
                    if keep {
                        append(&mut text, utf8(&window[..valid])?)?;
                    }
                    self.consume(valid);
                    let character = self.character()?;
                    if keep {
                        append(&mut text, character.encode_utf8(&mut [0; 4]))?;
                    }
                    continue;
                }
                Err(_) => return Err(Located::at("", FormatProblem::NotUtf8)),
            }
            match self.peek()? {
                Some(b'"') => {
                    self.consume(1);
                    return Ok(text);
                }
                Some(b'\\') => {
                    self.consume(1);
                    let decoded = self.escape()?;
                    if keep {
                        append(&mut text, decoded.encode_utf8(&mut [0; 4]))?;
                    }
                }
                Some(0..=31) | None => return Err(self.malformed("unterminated or invalid string")),
                _ => {}
            }
        }
    }

    fn character(&mut self) -> Decoded<char> {
        let mut bytes = [0; 4];
        bytes[0] = self.next()?;
        let length = bytes[0].leading_ones() as usize;
        if !(2..=4).contains(&length) {
            return Err(Located::at("", FormatProblem::NotUtf8));
        }
        for byte in &mut bytes[1..length] {
            *byte = self.next()?;
        }
        utf8(&bytes[..length])?
            .chars()
            .next()
            .ok_or_else(|| Located::at("", FormatProblem::NotUtf8))
    }

    fn escape(&mut self) -> Decoded<char> {
        decode_escape(self.offset, || self.next())
    }
}

fn append(text: &mut String, run: &str) -> Decoded<()> {
    if run.len() > MAXIMUM_LINE_BYTES - text.len() {
        return Err(Located::at("", FormatProblem::LineTooLong));
    }
    text.push_str(run);
    Ok(())
}

fn utf8(bytes: &[u8]) -> Decoded<&str> {
    std::str::from_utf8(bytes).map_err(|_| Located::at("", FormatProblem::NotUtf8))
}

fn expected_object() -> Located {
    Located::at(
        "",
        FormatProblem::WrongShape {
            expected: "an object",
        },
    )
}
