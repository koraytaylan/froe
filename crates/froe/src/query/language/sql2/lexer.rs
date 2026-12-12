//! The SQL-2 tokenizer (QL §3) and the syntax-error text (QL §5.1):
//! `SQL2Parser.initialize`, `read`, `readString`, `readDecimal`,
//! `checkLiterals`, `checkRunOver`, `isToken`, `readIf`, `read(String)`
//! and `getSyntaxError` of `oak-core` `query/SQL2Parser.java` (Apache
//! Jackrabbit Oak 1.90.0, read at the tag).
//!
//! Positions are UTF-16 units, as Java's `char` indices are. Every unit
//! gets a type once (`initialize`); `read` then cuts the next token out of
//! the types. Errors raised inside `read` use the `parseIndex` of the
//! previous token, because Oak updates it only once a token is complete,
//! and an empty expected list, because `read` clears it first.

use crate::java::equals_ignore_case_utf16;
use crate::java::unicode::character::is_java_identifier_part;
use crate::java_number::BigDecimal;
use crate::query::QueryError;
use crate::query::model::values::{JavaText, PropertyType, PropertyValue, Value};

/// `java.text.ParseException`.
pub(crate) const PARSE_EXCEPTION: &str = "java.text.ParseException";

/// `CHAR_END`.
const CHAR_END: i8 = -1;
/// `CHAR_IGNORE`.
const CHAR_IGNORE: i8 = 0;
/// `CHAR_VALUE`.
const CHAR_VALUE: i8 = 2;
/// `CHAR_QUOTED`.
const CHAR_QUOTED: i8 = 3;
/// `CHAR_NAME`.
const CHAR_NAME: i8 = 4;
/// `CHAR_SPECIAL_1`.
const CHAR_SPECIAL_1: i8 = 5;
/// `CHAR_SPECIAL_2`.
const CHAR_SPECIAL_2: i8 = 6;
/// `CHAR_STRING`.
const CHAR_STRING: i8 = 7;
/// `CHAR_DECIMAL`.
const CHAR_DECIMAL: i8 = 8;
/// `CHAR_BRACKETED`.
const CHAR_BRACKETED: i8 = 9;

/// The token types of `SQL2Parser`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TokenType {
    /// `KEYWORD`: punctuation and operators.
    Keyword,
    /// `IDENTIFIER`: a name, bare or bracketed (or, in SQL-1, quoted).
    Identifier,
    /// `PARAMETER`: `$`.
    Parameter,
    /// `END`.
    End,
    /// `VALUE`: a number or a string literal.
    Value,
    /// `MINUS`.
    Minus,
    /// `PLUS`.
    Plus,
    /// `OPEN`: `(`.
    Open,
    /// `CLOSE`: `)`.
    Close,
}

/// The statement as Java text.
pub(super) fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// Java text as Rust text, an unpaired surrogate becoming U+FFFD (plan
/// 0013 STATUS: the model's `String`s cannot hold one).
pub(super) fn text(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// `String.trim()`: every unit up to U+0020 stripped from both ends.
fn java_trim(text: &[u16]) -> &[u16] {
    let start = text
        .iter()
        .position(|&unit| unit > 0x20)
        .unwrap_or(text.len());
    let end = text
        .iter()
        .rposition(|&unit| unit > 0x20)
        .map_or(start, |end| end + 1);
    &text[start..end]
}

/// The tokenizer: the statement, its character types and the current
/// token (`SQL2Parser`'s fields of the same names).
pub(super) struct Lexer {
    /// `statement`.
    statement: Vec<u16>,
    /// `statementChars`: the statement and one trailing space.
    chars: Vec<u16>,
    /// `characterTypes`, with `CHAR_END` at the trailing space.
    types: Vec<i8>,
    /// `parseIndex`: just past the current token.
    pub(super) parse_index: usize,
    /// `currentTokenType`.
    pub(super) token_type: TokenType,
    /// `currentToken`: `"0"` for a number, `'` for a string, `""` for a
    /// decimal and at the end.
    pub(super) token: Vec<u16>,
    /// `currentTokenQuoted`: a bracketed or quoted token, which never
    /// matches a keyword.
    pub(super) quoted: bool,
    /// `currentValue`: the last value read (a literal, or a bracketed
    /// name's content), kept across tokens as Oak keeps it.
    pub(super) value: Option<PropertyValue>,
    /// `expected`: the tokens tested since the last `read`; `None` until
    /// `parse` allocates it, so run-over errors carry no list.
    expected: Option<Vec<&'static str>>,
    /// SQL-1: `:` continues an identifier and `"…"` is an identifier.
    sql1: bool,
    /// `allowNumberLiterals` (and `allowTextLiterals`, which
    /// `checkLiterals(false)` never consults).
    allow_literals: bool,
}

impl Lexer {
    /// `initialize(query)`: the character types, or the run-over error of
    /// an unterminated comment, string, quoted name or bracket.
    pub(super) fn new(
        statement: &[u16],
        sql1: bool,
        allow_literals: bool,
    ) -> Result<Self, QueryError> {
        let len = statement.len();
        let mut chars = Vec::with_capacity(len + 1);
        chars.extend_from_slice(statement);
        chars.push(u16::from(b' '));
        let mut lexer = Self {
            statement: statement.to_vec(),
            chars,
            types: vec![CHAR_IGNORE; len + 1],
            parse_index: 0,
            token_type: TokenType::End,
            token: Vec::new(),
            quoted: false,
            value: None,
            expected: None,
            sql1,
            allow_literals,
        };
        lexer.classify()?;
        Ok(lexer)
    }

    /// The loop of `initialize`.
    fn classify(&mut self) -> Result<(), QueryError> {
        let len = self.statement.len();
        let mut i = 0;
        while i < len {
            let c = self.chars[i];
            let kind = match ascii(c) {
                Some(
                    b'-' | b'(' | b')' | b'{' | b'}' | b'*' | b',' | b';' | b'+' | b'%' | b'?'
                    | b'$',
                ) => CHAR_SPECIAL_1,
                Some(b'!' | b'<' | b'>' | b'|' | b'=' | b':') => CHAR_SPECIAL_2,
                Some(b'.') => CHAR_DECIMAL,
                Some(b'/') if ascii(self.chars[i + 1]) != Some(b'*') => CHAR_SPECIAL_1,
                Some(b'/') => {
                    // A comment: every unit up to `*/` is ignored.
                    let start = i;
                    i += 2;
                    self.check_run_over(i, start)?;
                    while ascii(self.chars[i]) != Some(b'*')
                        || ascii(self.chars[i + 1]) != Some(b'/')
                    {
                        i += 1;
                        self.check_run_over(i, start)?;
                    }
                    i += 1;
                    CHAR_IGNORE
                }
                Some(b'[') => {
                    let start = i;
                    loop {
                        i += 1;
                        while ascii(self.chars[i]) != Some(b']') {
                            self.check_run_over(i, start)?;
                            i += 1;
                        }
                        if i + 1 >= len || ascii(self.chars[i + 1]) != Some(b']') {
                            break;
                        }
                        i += 1;
                    }
                    self.types[start] = CHAR_BRACKETED;
                    CHAR_BRACKETED
                }
                Some(quote @ (b'\'' | b'"')) => {
                    let start = i;
                    i += 1;
                    while ascii(self.chars[i]) != Some(quote) {
                        self.check_run_over(i, start)?;
                        i += 1;
                    }
                    let kind = if quote == b'\'' {
                        CHAR_STRING
                    } else {
                        CHAR_QUOTED
                    };
                    self.types[start] = kind;
                    kind
                }
                Some(b'_' | b'a'..=b'z' | b'A'..=b'Z') => CHAR_NAME,
                Some(b'0'..=b'9') => CHAR_VALUE,
                // `Character.isJavaIdentifierPart(char)`: a surrogate unit
                // is not, so a supplementary character is ignored.
                _ if is_java_identifier_part(u32::from(c)) => CHAR_NAME,
                _ => CHAR_IGNORE,
            };
            self.types[i] = kind;
            i += 1;
        }
        self.types[len] = CHAR_END;
        Ok(())
    }

    /// `checkRunOver(i, len, startLoop)`.
    fn check_run_over(&mut self, i: usize, start: usize) -> Result<(), QueryError> {
        if i >= self.statement.len() {
            self.parse_index = start;
            return Err(self.syntax_error_list());
        }
        Ok(())
    }

    /// `parse` allocates the expected list.
    pub(super) fn start_expecting(&mut self) {
        self.expected = Some(Vec::new());
    }

    /// The statement as given.
    pub(super) fn statement(&self) -> &[u16] {
        &self.statement
    }

    /// `read()`: the next token.
    pub(super) fn read(&mut self) -> Result<(), QueryError> {
        if self.parse_index >= self.types.len() {
            return Err(self.syntax_error_list());
        }
        self.quoted = false;
        if let Some(expected) = &mut self.expected {
            expected.clear();
        }
        let mut i = self.parse_index;
        let mut kind = self.types[i];
        while kind == CHAR_IGNORE {
            i += 1;
            kind = self.types[i];
        }
        let start = i;
        let c = self.chars[i];
        i += 1;
        self.token.clear();
        match kind {
            CHAR_NAME => {
                loop {
                    let next = self.types[i];
                    if next != CHAR_NAME && next != CHAR_VALUE {
                        if self.sql1 && ascii(self.chars[i]) == Some(b':') {
                            i += 1;
                            continue;
                        }
                        break;
                    }
                    i += 1;
                }
                self.token = self.statement[start..i].to_vec();
                self.token_type = TokenType::Identifier;
                self.parse_index = i;
            }
            CHAR_SPECIAL_2 => {
                if self.types[i] == CHAR_SPECIAL_2 {
                    i += 1;
                }
                self.token = self.statement[start..i].to_vec();
                self.token_type = TokenType::Keyword;
                self.parse_index = i;
            }
            CHAR_SPECIAL_1 => {
                self.token = self.statement[start..i].to_vec();
                self.token_type = match ascii(c) {
                    Some(b'$') => TokenType::Parameter,
                    Some(b'+') => TokenType::Plus,
                    Some(b'-') => TokenType::Minus,
                    Some(b'(') => TokenType::Open,
                    Some(b')') => TokenType::Close,
                    _ => TokenType::Keyword,
                };
                self.parse_index = i;
            }
            CHAR_VALUE => self.read_number(start, i, c)?,
            CHAR_DECIMAL => {
                if self.types[i] == CHAR_VALUE {
                    self.read_decimal(i - 1, i)?;
                } else {
                    self.token = units(".");
                    self.token_type = TokenType::Keyword;
                    self.parse_index = i;
                }
            }
            CHAR_BRACKETED => {
                self.quoted = true;
                let content = self.read_string(i, b']')?;
                self.token_type = TokenType::Identifier;
                self.token = content;
            }
            CHAR_STRING => {
                self.quoted = true;
                self.read_string(i, b'\'')?;
            }
            CHAR_QUOTED => {
                self.quoted = true;
                let content = self.read_string(i, b'"')?;
                if self.sql1 {
                    // SQL-1: an identifier, as in ANSI SQL (QL §6).
                    self.token_type = TokenType::Identifier;
                    self.token = content;
                }
            }
            CHAR_END => {
                self.token_type = TokenType::End;
                self.parse_index = i;
            }
            _ => return Err(self.syntax_error_list()),
        }
        Ok(())
    }

    /// `read()` for `CHAR_VALUE`: a LONG up to `Integer.MAX_VALUE`, else
    /// (or with a `.` or exponent) a DECIMAL (QL §3.4).
    fn read_number(&mut self, start: usize, mut i: usize, first: u16) -> Result<(), QueryError> {
        let mut number = i64::from(first - u16::from(b'0'));
        loop {
            let c = self.chars[i];
            if !(u16::from(b'0')..=u16::from(b'9')).contains(&c) {
                if matches!(ascii(c), Some(b'.' | b'E' | b'e')) {
                    return self.read_decimal(start, i);
                }
                self.check_literals()?;
                self.value = Some(PropertyValue::single(
                    PropertyType::Long,
                    Value::Long(number),
                ));
                self.token_type = TokenType::Value;
                self.token = units("0");
                self.parse_index = i;
                return Ok(());
            }
            number = number * 10 + i64::from(c - u16::from(b'0'));
            if number > i64::from(i32::MAX) {
                return self.read_decimal(start, i);
            }
            i += 1;
        }
    }

    /// `readDecimal(start, i)`: `new BigDecimal` of the number's text; its
    /// `NumberFormatException` becomes a `ParseException` without the
    /// `Query:` prefix (QL §3.4). The token text stays empty, as Oak leaves
    /// it.
    fn read_decimal(&mut self, start: usize, mut i: usize) -> Result<(), QueryError> {
        while matches!(self.types[i], CHAR_DECIMAL | CHAR_VALUE) {
            i += 1;
        }
        if matches!(ascii(self.chars[i]), Some(b'E' | b'e')) {
            i += 1;
            if matches!(ascii(self.chars[i]), Some(b'+' | b'-')) {
                i += 1;
            }
            if self.types[i] != CHAR_VALUE {
                return Err(self.syntax_error_list());
            }
            i += 1;
            while self.types[i] == CHAR_VALUE {
                i += 1;
            }
        }
        self.parse_index = i;
        let sub = &self.statement[start..i];
        let decimal = BigDecimal::parse_utf16(sub).map_err(|error| {
            QueryError::new(
                PARSE_EXCEPTION,
                format!(
                    "Data conversion error converting {} to BigDecimal: {error}",
                    text(sub)
                ),
            )
        })?;
        self.check_literals()?;
        self.value = Some(PropertyValue::single(
            PropertyType::Decimal,
            Value::Decimal(decimal),
        ));
        self.token_type = TokenType::Value;
        Ok(())
    }

    /// `readString(i, end)`: the content up to the closing `end`, a doubled
    /// `end` standing for one (QL §3.3); a STRING value. Returns the
    /// content.
    fn read_string(&mut self, mut i: usize, end: u8) -> Result<Vec<u16>, QueryError> {
        let end = u16::from(end);
        let mut result: Vec<u16> = Vec::new();
        let mut first = true;
        loop {
            let begin = i;
            while self.chars[i] != end {
                i += 1;
            }
            if first {
                result.extend_from_slice(&self.statement[begin..i]);
                first = false;
            } else {
                result.extend_from_slice(&self.statement[begin - 1..i]);
            }
            i += 1;
            if self.chars[i] != end {
                break;
            }
            i += 1;
        }
        self.token = units("'");
        if end != u16::from(b']') {
            self.check_literals()?;
        }
        self.value = Some(PropertyValue::single(
            PropertyType::String,
            Value::String(JavaText::from_units(&result)),
        ));
        self.parse_index = i;
        self.token_type = TokenType::Value;
        Ok(result)
    }

    /// `checkLiterals(false)` (QL §3.6).
    fn check_literals(&mut self) -> Result<(), QueryError> {
        if self.allow_literals {
            Ok(())
        } else {
            Err(self.syntax_error(Some("bind variable (literals of this type not allowed)")))
        }
    }

    /// `isToken(token)`: the current token is `token`, case-insensitively,
    /// and not quoted; otherwise `token` joins the expected list.
    pub(super) fn is_token(&mut self, token: &'static str) -> bool {
        if !self.quoted && equals_ignore_case_utf16(&units(token), &self.token) {
            return true;
        }
        if let Some(expected) = &mut self.expected {
            expected.push(token);
        }
        false
    }

    /// `readIf(token)`.
    pub(super) fn read_if(&mut self, token: &'static str) -> Result<bool, QueryError> {
        if self.is_token(token) {
            self.read()?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// `read(expected)`: the token must be `expected`.
    pub(super) fn read_expected(&mut self, expected: &str) -> Result<(), QueryError> {
        if self.quoted || !equals_ignore_case_utf16(&units(expected), &self.token) {
            return Err(self.syntax_error(Some(expected)));
        }
        self.read()
    }

    /// `getSyntaxError()`: the expected list joined by `", "`, or nothing.
    pub(super) fn syntax_error_list(&self) -> QueryError {
        match &self.expected {
            Some(expected) if !expected.is_empty() => self.syntax_error(Some(&expected.join(", "))),
            _ => self.syntax_error(None),
        }
    }

    /// `getSyntaxError(expected)` (QL §5.1): the statement with `(*)` at
    /// `parseIndex` (clamped to the last unit), the rest trimmed.
    pub(super) fn syntax_error(&self, expected: Option<&str>) -> QueryError {
        let index = self.parse_index.min(self.statement.len().saturating_sub(1));
        let mut message = units("Query: ");
        message.extend_from_slice(&self.statement[..index]);
        message.extend(units("(*)"));
        message.extend_from_slice(java_trim(&self.statement[index..]));
        if let Some(expected) = expected {
            message.extend(units("; expected: "));
            message.extend(units(expected));
        }
        QueryError::new(PARSE_EXCEPTION, JavaText::from_units(&message))
    }

    /// A `ParseException` with `message` and no `Query:` prefix.
    pub(super) fn parse_exception(message: String) -> QueryError {
        QueryError::new(PARSE_EXCEPTION, message)
    }
}

/// The ASCII byte of a unit, if it is one.
fn ascii(unit: u16) -> Option<u8> {
    u8::try_from(unit).ok().filter(u8::is_ascii)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every token of `statement` as `(type, text)` until the end.
    fn tokens(statement: &str) -> Vec<(TokenType, String)> {
        let mut lexer = Lexer::new(&units(statement), false, true).unwrap();
        lexer.start_expecting();
        let mut out = Vec::new();
        loop {
            lexer.read().unwrap();
            if lexer.token_type == TokenType::End {
                return out;
            }
            out.push((lexer.token_type, text(&lexer.token)));
        }
    }

    #[test]
    fn operators_pair_any_two_special_units() {
        let read = tokens("a=>b !=c <>d ::e");
        let keywords: Vec<&str> = read
            .iter()
            .filter(|(kind, _)| *kind == TokenType::Keyword)
            .map(|(_, token)| token.as_str())
            .collect();
        assert_eq!(keywords, ["=>", "!=", "<>", "::"]);
    }

    #[test]
    fn ignored_units_separate_like_whitespace() {
        let read = tokens("a@b#c\u{1F600}d");
        let names: Vec<&str> = read.iter().map(|(_, token)| token.as_str()).collect();
        assert_eq!(names, ["a", "b", "c", "d"]);
    }

    #[test]
    fn a_decimal_leaves_the_token_text_empty() {
        let read = tokens("1.5 2147483648 7");
        assert_eq!(read[0], (TokenType::Value, String::new()));
        assert_eq!(read[1], (TokenType::Value, String::new()));
        assert_eq!(read[2], (TokenType::Value, "0".to_owned()));
    }

    #[test]
    fn sql1_names_continue_over_colons_and_quotes_are_identifiers() {
        let mut lexer = Lexer::new(&units("nt:base \"x y\""), true, true).unwrap();
        lexer.read().unwrap();
        assert_eq!(text(&lexer.token), "nt:base");
        lexer.read().unwrap();
        assert_eq!(
            (lexer.token_type, text(&lexer.token)),
            (TokenType::Identifier, "x y".to_owned())
        );
    }

    #[test]
    fn the_marker_lands_before_the_last_unit_at_the_end() {
        let mut lexer = Lexer::new(&units("select * fro"), false, true).unwrap();
        lexer.parse_index = 12;
        assert_eq!(
            lexer.syntax_error(Some("FROM")).message,
            "Query: select * fr(*)o; expected: FROM"
        );
        let empty = Lexer::new(&[], false, true).unwrap();
        assert_eq!(empty.syntax_error(None).message, "Query: (*)");
    }
}
