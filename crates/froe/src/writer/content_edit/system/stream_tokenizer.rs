//! `java.io.StreamTokenizer` as Jackrabbit's CND `Lexer` configures it
//! (`write-registration-and-blobs.md` §3.7): a port of the JDK's
//! `nextToken` state machine over the text's UTF-16 code units.
//!
//! The configuration is fixed: the default constructor's tables (white
//! space up to U+0020, word characters `a–z`, `A–Z` and U+00A0–U+00FF, `/`
//! a comment character, `"` and `'` quotes, number parsing for `0–9`, `.`
//! and `-`), then the `Lexer`'s changes — `:` and `_` word characters,
//! `//` and `/* */` comments, and `[ ] > , - + ( ) = <` ordinary, which
//! takes `-` out of number parsing. A code unit above U+00FF is a word
//! character. The JDK's quirks are kept: a number is parsed by repeated
//! multiplication and one final division, an unterminated quote ends at a
//! line end, an escape at the end of input yields U+FFFF, and a carriage
//! return inside a `/* */` comment swallows the character after it.

/// `StreamTokenizer.CT_WHITESPACE`.
const WHITESPACE: u8 = 1;
/// `StreamTokenizer.CT_DIGIT`.
const DIGIT: u8 = 2;
/// `StreamTokenizer.CT_ALPHA`.
const ALPHA: u8 = 4;
/// `StreamTokenizer.CT_QUOTE`.
const QUOTE: u8 = 8;
/// `StreamTokenizer.CT_COMMENT`.
const COMMENT: u8 = 16;

/// One token.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Token {
    /// `TT_EOF`.
    End,
    /// `TT_WORD`, with its text.
    Word(String),
    /// `TT_NUMBER`, with its value.
    Number(f64),
    /// A quoted string, with the quote character and the unescaped text.
    Quoted(String),
    /// An ordinary character.
    Ordinary(u16),
}

/// What the next read starts from (`peekc`).
#[derive(Clone, Copy, Debug)]
enum Peek {
    /// `NEED_CHAR`: read a new character.
    NeedCharacter,
    /// A character already read, or `-1` for the end of input.
    Character(i32),
}

/// The tokenizer over one text.
pub(super) struct StreamTokenizer {
    units: Vec<u16>,
    position: usize,
    peek: Peek,
    table: [u8; 256],
}

impl StreamTokenizer {
    /// A tokenizer configured as `Lexer`'s constructor configures one.
    pub(super) fn new(text: &str) -> Self {
        let mut table = [0u8; 256];
        let mut word_characters = |from: u8, to: u8| {
            for character in from..=to {
                table[usize::from(character)] |= ALPHA;
            }
        };
        word_characters(b'a', b'z');
        word_characters(b'A', b'Z');
        word_characters(160, 255);
        for character in 0..=b' ' {
            table[usize::from(character)] = WHITESPACE;
        }
        table[usize::from(b'/')] = COMMENT;
        table[usize::from(b'"')] = QUOTE;
        table[usize::from(b'\'')] = QUOTE;
        for character in b'0'..=b'9' {
            table[usize::from(character)] |= DIGIT;
        }
        table[usize::from(b'.')] |= DIGIT;
        table[usize::from(b'-')] |= DIGIT;
        // The Lexer's own configuration.
        for character in [b':', b'_'] {
            table[usize::from(character)] |= ALPHA;
        }
        for character in [b'[', b']', b'>', b',', b'-', b'+', b'(', b')', b'=', b'<'] {
            table[usize::from(character)] = 0;
        }
        Self {
            units: text.encode_utf16().collect(),
            position: 0,
            peek: Peek::NeedCharacter,
            table,
        }
    }

    /// `Reader.read()`: the next code unit, or `-1`.
    fn read(&mut self) -> i32 {
        match self.units.get(self.position) {
            Some(unit) => {
                self.position += 1;
                i32::from(*unit)
            }
            None => -1,
        }
    }

    fn class_of(&self, character: i32) -> u8 {
        match usize::try_from(character) {
            Ok(index) if index < 256 => self.table[index],
            Ok(_) => ALPHA,
            Err(_) => WHITESPACE,
        }
    }

    /// `nextToken()`, with `eolIsSignificant(false)` and
    /// `lowerCaseMode(false)`. Comments are skipped in a loop where the JDK
    /// recurses.
    pub(super) fn next_token(&mut self) -> Token {
        loop {
            if let Some(token) = self.next_token_or_comment() {
                return token;
            }
        }
    }

    /// One pass of `nextToken`: `None` when a comment was skipped and the
    /// JDK would call itself again.
    fn next_token_or_comment(&mut self) -> Option<Token> {
        let mut character = match self.peek {
            Peek::Character(character) => character,
            Peek::NeedCharacter => self.read(),
        };
        if character < 0 {
            return Some(Token::End);
        }
        self.peek = Peek::NeedCharacter;
        let mut class = self.class_of(character);
        while class & WHITESPACE != 0 {
            if character == i32::from(b'\r') {
                character = self.read();
                if character == i32::from(b'\n') {
                    character = self.read();
                }
            } else {
                character = self.read();
            }
            if character < 0 {
                return Some(Token::End);
            }
            class = self.class_of(character);
        }
        if class & DIGIT != 0 {
            return Some(self.number(character));
        }
        if class & ALPHA != 0 {
            return Some(self.word(character));
        }
        if class & QUOTE != 0 {
            return Some(self.quoted(character));
        }
        if character == i32::from(b'/') {
            return self.slash();
        }
        if class & COMMENT != 0 {
            self.skip_line();
            return None;
        }
        Some(Token::Ordinary(character as u16))
    }

    fn number(&mut self, first: i32) -> Token {
        let mut character = first;
        let mut negative = false;
        if character == i32::from(b'-') {
            character = self.read();
            if character != i32::from(b'.')
                && !(i32::from(b'0')..=i32::from(b'9')).contains(&character)
            {
                self.peek = Peek::Character(character);
                return Token::Ordinary(u16::from(b'-'));
            }
            negative = true;
        }
        let mut value = 0f64;
        let mut decimal_exponent = 0i32;
        let mut seen_dot = 0i32;
        loop {
            if character == i32::from(b'.') && seen_dot == 0 {
                seen_dot = 1;
            } else if (i32::from(b'0')..=i32::from(b'9')).contains(&character) {
                value = value * 10.0 + f64::from(character - i32::from(b'0'));
                decimal_exponent += seen_dot;
            } else {
                break;
            }
            character = self.read();
        }
        self.peek = Peek::Character(character);
        if decimal_exponent != 0 {
            let mut denominator = 10f64;
            decimal_exponent -= 1;
            while decimal_exponent > 0 {
                denominator *= 10.0;
                decimal_exponent -= 1;
            }
            value /= denominator;
        }
        Token::Number(if negative { -value } else { value })
    }

    fn word(&mut self, first: i32) -> Token {
        let mut units = Vec::new();
        let mut character = first;
        loop {
            units.push(character as u16);
            character = self.read();
            let class = if character < 0 {
                WHITESPACE
            } else {
                self.class_of(character)
            };
            if class & (ALPHA | DIGIT) == 0 {
                break;
            }
        }
        self.peek = Peek::Character(character);
        Token::Word(String::from_utf16_lossy(&units))
    }

    fn quoted(&mut self, quote: i32) -> Token {
        let mut units = Vec::new();
        let mut next = self.read();
        while next >= 0 && next != quote && next != i32::from(b'\n') && next != i32::from(b'\r') {
            let character;
            if next == i32::from(b'\\') {
                let escaped = self.read();
                if (i32::from(b'0')..=i32::from(b'7')).contains(&escaped) {
                    let (value, lookahead) = self.octal(escaped);
                    character = value;
                    next = lookahead;
                } else {
                    character = match u8::try_from(escaped).unwrap_or(0) {
                        b'a' => 0x7,
                        b'b' => 0x8,
                        b'f' => 0xC,
                        b'n' => i32::from(b'\n'),
                        b'r' => i32::from(b'\r'),
                        b't' => i32::from(b'\t'),
                        b'v' => 0xB,
                        _ => escaped,
                    };
                    next = self.read();
                }
            } else {
                character = next;
                next = self.read();
            }
            // `(char) c`: the end of input after a backslash is U+FFFF.
            units.push(character as u16);
        }
        self.peek = if next == quote {
            Peek::NeedCharacter
        } else {
            Peek::Character(next)
        };
        Token::Quoted(String::from_utf16_lossy(&units))
    }

    /// An octal escape after its first digit: up to three digits, the
    /// third only when the first is at most `3`. Returns the value and the
    /// lookahead character.
    fn octal(&mut self, first: i32) -> (i32, i32) {
        let mut value = first - i32::from(b'0');
        let second = self.read();
        if !(i32::from(b'0')..=i32::from(b'7')).contains(&second) {
            return (value, second);
        }
        value = (value << 3) + (second - i32::from(b'0'));
        let third = self.read();
        if (i32::from(b'0')..=i32::from(b'7')).contains(&third) && first <= i32::from(b'3') {
            value = (value << 3) + (third - i32::from(b'0'));
            (value, self.read())
        } else {
            (value, third)
        }
    }

    /// A `/`: a `/* */` or `//` comment (both enabled), or — `/` being a
    /// comment character — a comment to the end of the line.
    fn slash(&mut self) -> Option<Token> {
        let character = self.read();
        if character == i32::from(b'*') {
            let mut previous = 0;
            loop {
                let mut current = self.read();
                if current == i32::from(b'/') && previous == i32::from(b'*') {
                    return None;
                }
                if current == i32::from(b'\r') {
                    current = self.read();
                    if current == i32::from(b'\n') {
                        current = self.read();
                    }
                } else if current == i32::from(b'\n') {
                    current = self.read();
                }
                if current < 0 {
                    return Some(Token::End);
                }
                previous = current;
            }
        }
        if character == i32::from(b'/') {
            self.skip_line();
            return None;
        }
        // `ct['/']` is `CT_COMMENT`: the JDK discards the character just
        // read — a line end included — and skips to the next line end.
        self.skip_line();
        None
    }

    /// Skips to the end of the line, leaving the line end as the next
    /// character.
    fn skip_line(&mut self) {
        loop {
            let character = self.read();
            if character == i32::from(b'\n') || character == i32::from(b'\r') || character < 0 {
                self.peek = Peek::Character(character);
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{StreamTokenizer, Token};

    fn tokens(text: &str) -> Vec<Token> {
        let mut tokenizer = StreamTokenizer::new(text);
        let mut all = Vec::new();
        loop {
            let token = tokenizer.next_token();
            if token == Token::End {
                return all;
            }
            all.push(token);
        }
    }

    fn word(text: &str) -> Token {
        Token::Word(text.to_owned())
    }

    fn ordinary(character: char) -> Token {
        Token::Ordinary(character as u16)
    }

    #[test]
    fn names_keep_colons_digits_and_dots_but_not_dashes() {
        assert_eq!(
            tokens("[my:type1.v2] > nt:base"),
            vec![
                ordinary('['),
                word("my:type1.v2"),
                ordinary(']'),
                ordinary('>'),
                word("nt:base"),
            ]
        );
        assert_eq!(tokens("a-b"), vec![word("a"), ordinary('-'), word("b")]);
    }

    #[test]
    fn numbers_are_parsed_as_the_jdk_does() {
        assert_eq!(tokens("12"), vec![Token::Number(12.0)]);
        assert_eq!(tokens("1.5x"), vec![Token::Number(1.5), word("x")]);
        // `-` is ordinary in the Lexer, so it never starts a number.
        assert_eq!(tokens("-1"), vec![ordinary('-'), Token::Number(1.0)]);
        // A lone dot is the number 0.0; a second dot starts a new one.
        assert_eq!(
            tokens(". 1.2.3"),
            vec![Token::Number(0.0), Token::Number(1.2), Token::Number(0.3)]
        );
    }

    #[test]
    fn quotes_unescape_and_stop_at_line_ends() {
        assert_eq!(
            tokens(r"'a\'b\n\101\0777' x"),
            vec![Token::Quoted("a'b\nA\u{3f}7".to_owned()), word("x")]
        );
        assert_eq!(
            tokens("'open\nnext"),
            vec![Token::Quoted("open".to_owned()), word("next")]
        );
        assert_eq!(tokens("'\\"), vec![Token::Quoted("\u{ffff}".to_owned())]);
    }

    #[test]
    fn comments_of_every_kind_are_skipped() {
        assert_eq!(
            tokens("a // one\nb /* two\n */ c / three\nd"),
            vec![word("a"), word("b"), word("c"), word("d")]
        );
        // The character after a lone `/` is discarded unexamined, even a
        // line end, so the next line is a comment too.
        assert_eq!(tokens("a /\nb\nc"), vec![word("a"), word("c")]);
        assert_eq!(tokens("a /* never closed"), vec![word("a")]);
    }

    #[test]
    fn other_characters_are_ordinary_and_wide_ones_are_words() {
        assert_eq!(
            tokens("! * ? é€"),
            vec![ordinary('!'), ordinary('*'), ordinary('?'), word("é€")]
        );
    }
}
