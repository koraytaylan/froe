//! The `XPath` tokenizer of `XPathToSQL2Converter` (`initialize`, `read`,
//! `readIf`, `readString`, `readDecimal`, `getSyntaxError`; QL §7.1, §7.10).
//!
//! The statement is read as UTF-16 units, as Java's `char[]`; positions
//! (the `(*)` marker) count units. Tokens compare case-sensitively.

use crate::java::unicode::character;
use crate::java_number::{self, BigDecimal};
use crate::query::QueryError;
use crate::query::model::ast::{QueryOptions, Traversal};

/// `java.lang.IllegalArgumentException`.
pub(super) const ILLEGAL_ARGUMENT_EXCEPTION: &str = "java.lang.IllegalArgumentException";

/// `java.text.ParseException`.
pub(super) const PARSE_EXCEPTION: &str = "java.text.ParseException";

// Character types (`CHAR_*`).
const CHAR_OTHER: i32 = 0;
const CHAR_END: i32 = -1;
const CHAR_VALUE: i32 = 2;
const CHAR_NAME: i32 = 4;
const CHAR_SPECIAL_1: i32 = 5;
const CHAR_SPECIAL_2: i32 = 6;
const CHAR_STRING: i32 = 7;
const CHAR_DECIMAL: i32 = 8;

/// The token types the converter distinguishes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TokenType {
    /// `KEYWORD` (and the `+ - ( )` specials, which nothing tells apart).
    Keyword,
    /// `IDENTIFIER`.
    Identifier,
    /// `END`.
    End,
    /// `VALUE_STRING`.
    String,
    /// `VALUE_NUMBER`.
    Number,
}

/// A Java string literal's units.
pub(super) fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// `String.trim()`: strips units up to U+0020 from both ends.
pub(super) fn java_trim(text: &[u16]) -> &[u16] {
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

/// Java text as Rust text for an exception message: an unpaired surrogate
/// becomes U+FFFD, as `java_number::NumberFormatError::message` does.
pub(super) fn message_text(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// The tokenizer's state: the statement, its character types and the
/// current token.
pub(super) struct Tokenizer {
    /// The statement (`statement`), without the trailing sentinel.
    statement: Vec<u16>,
    /// `statementChars`: the statement and one trailing space.
    chars: Vec<u16>,
    /// `characterTypes`, with `CHAR_END` at the sentinel.
    types: Vec<i32>,
    /// `parseIndex`.
    pub(super) parse_index: usize,
    /// `currentTokenType`.
    pub(super) token_type: TokenType,
    /// `currentToken`.
    pub(super) token: Vec<u16>,
    /// `currentTokenQuoted`.
    quoted: bool,
    /// `expected`: `None` until `convertToStatement` creates the list (the
    /// union-splitting tokenizer never does).
    pub(super) expected: Option<Vec<&'static str>>,
}

impl Tokenizer {
    /// A tokenizer over nothing, until `initialize` runs.
    pub(super) fn placeholder() -> Self {
        Self {
            statement: Vec::new(),
            chars: vec![u16::from(b' ')],
            types: vec![CHAR_END],
            parse_index: 0,
            token_type: TokenType::End,
            token: Vec::new(),
            quoted: false,
            expected: None,
        }
    }

    /// `initialize(query)`: classifies every unit; an unterminated string
    /// fails with the marker at its opening quote.
    pub(super) fn new(query: &[u16]) -> Result<Self, QueryError> {
        let len = query.len();
        let mut chars = query.to_vec();
        chars.push(u16::from(b' '));
        let mut types = vec![CHAR_OTHER; len + 1];
        let mut tokenizer = Self {
            statement: query.to_vec(),
            chars: Vec::new(),
            types: Vec::new(),
            parse_index: 0,
            token_type: TokenType::End,
            token: Vec::new(),
            quoted: false,
            expected: None,
        };
        let mut i = 0;
        while i < len {
            let c = chars[i];
            let mut kind = CHAR_OTHER;
            match u8::try_from(c).map(char::from) {
                Ok(
                    '@' | '|' | '/' | '-' | '(' | ')' | '{' | '}' | '*' | ',' | ';' | '+' | '%'
                    | '?' | '$' | '[' | ']',
                ) => kind = CHAR_SPECIAL_1,
                Ok('!' | '<' | '>' | '=') => kind = CHAR_SPECIAL_2,
                Ok('.') => kind = CHAR_DECIMAL,
                Ok(quote @ ('\'' | '"')) => {
                    kind = CHAR_STRING;
                    types[i] = CHAR_STRING;
                    let start = i;
                    loop {
                        i += 1;
                        if chars[i] == u16::from(quote as u8) {
                            break;
                        }
                        if i >= len {
                            tokenizer.parse_index = start;
                            return Err(tokenizer.syntax_error(None));
                        }
                    }
                }
                Ok(':' | '_' | 'a'..='z' | 'A'..='Z') => kind = CHAR_NAME,
                Ok('0'..='9') => kind = CHAR_VALUE,
                _ => {
                    if character::is_java_identifier_part(u32::from(c)) {
                        kind = CHAR_NAME;
                    }
                }
            }
            types[i] = kind;
            i += 1;
        }
        types[len] = CHAR_END;
        tokenizer.chars = chars;
        tokenizer.types = types;
        Ok(tokenizer)
    }

    /// The statement's length in units.
    pub(super) fn len(&self) -> usize {
        self.statement.len()
    }

    /// The statement's units from `start` to `end`.
    pub(super) fn slice(&self, start: usize, end: usize) -> &[u16] {
        &self.statement[start..end]
    }

    /// Whether the current token is `token`, unquoted.
    fn token_is(&self, token: &str) -> bool {
        !self.quoted && self.token.iter().copied().eq(token.encode_utf16())
    }

    /// `isToken`: on a miss, `token` joins the expected list.
    pub(super) fn is_token(&mut self, token: &'static str) -> bool {
        if self.token_is(token) {
            return true;
        }
        if let Some(expected) = &mut self.expected {
            expected.push(token);
        }
        false
    }

    /// `readIf`.
    pub(super) fn read_if(&mut self, token: &'static str) -> Result<bool, QueryError> {
        if self.is_token(token) {
            self.read()?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// `read(expected)`.
    pub(super) fn read_expected(&mut self, expected: &'static str) -> Result<(), QueryError> {
        if !self.token_is(expected) {
            return Err(self.syntax_error(Some(expected)));
        }
        self.read()
    }

    /// `readNumber`: the token as a `long`.
    pub(super) fn read_number(&mut self) -> Result<i64, QueryError> {
        if self.token_type == TokenType::Number
            && let Ok(number) = java_number::parse_long(&self.token, 10)
        {
            self.read()?;
            return Ok(number);
        }
        Err(self.syntax_error(Some("[0-9]")))
    }

    /// `readString`.
    pub(super) fn read_string(&mut self) -> Result<Vec<u16>, QueryError> {
        if self.token_type != TokenType::String {
            return Err(self.syntax_error(Some("string value")));
        }
        let result = std::mem::take(&mut self.token);
        self.read()?;
        Ok(result)
    }

    /// `readIdentifier`.
    pub(super) fn read_identifier(&mut self) -> Result<Vec<u16>, QueryError> {
        if self.token_type != TokenType::Identifier {
            return Err(self.syntax_error(Some("identifier")));
        }
        let result = std::mem::take(&mut self.token);
        self.read()?;
        Ok(result)
    }

    /// `read()`: the next token.
    pub(super) fn read(&mut self) -> Result<(), QueryError> {
        self.quoted = false;
        if let Some(expected) = &mut self.expected {
            expected.clear();
        }
        let mut i = self.parse_index;
        let mut kind = self.types[i];
        while kind == CHAR_OTHER {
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
                    if next != CHAR_NAME
                        && next != CHAR_VALUE
                        && self.chars[i] != u16::from(b'-')
                        && self.chars[i] != u16::from(b'.')
                    {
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
                self.token_type = TokenType::Keyword;
                self.parse_index = i;
            }
            CHAR_VALUE => {
                let mut number = i64::from(c - u16::from(b'0'));
                loop {
                    let unit = self.chars[i];
                    if !(u16::from(b'0')..=u16::from(b'9')).contains(&unit) {
                        if unit == u16::from(b'.')
                            || unit == u16::from(b'E')
                            || unit == u16::from(b'e')
                        {
                            self.read_decimal(start, i)?;
                            break;
                        }
                        self.token_type = TokenType::Number;
                        self.token = units(&number.to_string());
                        self.parse_index = i;
                        break;
                    }
                    number = number * 10 + i64::from(unit - u16::from(b'0'));
                    if number > i64::from(i32::MAX) {
                        self.read_decimal(start, i)?;
                        break;
                    }
                    i += 1;
                }
            }
            CHAR_DECIMAL => {
                if self.types[i] == CHAR_VALUE {
                    self.read_decimal(i - 1, i)?;
                } else {
                    self.token_type = TokenType::Keyword;
                    self.token = units(".");
                    self.parse_index = i;
                }
            }
            CHAR_STRING => {
                self.quoted = true;
                let end = self.chars[i - 1];
                self.read_quoted(i, end);
            }
            _ => {
                // CHAR_END: `types[len]`; nothing else is left.
                self.token_type = TokenType::End;
                self.parse_index = i;
            }
        }
        Ok(())
    }

    /// `readString(i, end)`: a doubled delimiter is one delimiter.
    fn read_quoted(&mut self, mut i: usize, end: u16) {
        let mut result: Option<Vec<u16>> = None;
        loop {
            let begin = i;
            while self.chars[i] != end {
                i += 1;
            }
            match &mut result {
                None => result = Some(self.statement[begin..i].to_vec()),
                Some(text) => text.extend_from_slice(&self.statement[begin - 1..i]),
            }
            i += 1;
            if self.chars[i] != end {
                break;
            }
            i += 1;
        }
        self.token = result.unwrap_or_default();
        self.parse_index = i;
        self.token_type = TokenType::String;
    }

    /// `readDecimal(start, i)`: digits and points, then an optional
    /// exponent; the text must be a `BigDecimal`.
    fn read_decimal(&mut self, start: usize, mut i: usize) -> Result<(), QueryError> {
        while matches!(self.types[i], CHAR_DECIMAL | CHAR_VALUE) {
            i += 1;
        }
        if self.chars[i] == u16::from(b'E') || self.chars[i] == u16::from(b'e') {
            i += 1;
            if self.chars[i] == u16::from(b'+') || self.chars[i] == u16::from(b'-') {
                i += 1;
            }
            if self.types[i] != CHAR_VALUE {
                return Err(self.syntax_error_listing_expected());
            }
            i += 1;
            while self.types[i] == CHAR_VALUE {
                i += 1;
            }
        }
        self.parse_index = i;
        let sub = self.statement[start..i].to_vec();
        if let Err(error) = BigDecimal::parse_utf16(&sub) {
            return Err(QueryError::new(
                PARSE_EXCEPTION,
                format!(
                    "Data conversion error converting {} to BigDecimal: {error}",
                    message_text(&sub)
                ),
            ));
        }
        self.token = sub;
        self.token_type = TokenType::Number;
        Ok(())
    }

    /// `option(…)`: items in any order, optionally comma-separated.
    pub(super) fn read_options(&mut self) -> Result<QueryOptions, QueryError> {
        self.read_expected("(")?;
        // The image's automatic query options mapping is empty (QL §4.10).
        let mut options = QueryOptions::default();
        loop {
            if self.read_if("traversal")? {
                let name = to_upper_case_english(&self.read_identifier()?);
                options.traversal = match String::from_utf16_lossy(&name).as_str() {
                    "OK" => Traversal::Ok,
                    "WARN" => Traversal::Warn,
                    "FAIL" => Traversal::Fail,
                    "DEFAULT" => Traversal::Default,
                    _ => {
                        return Err(QueryError::new(
                            ILLEGAL_ARGUMENT_EXCEPTION,
                            format!(
                                "No enum constant org.apache.jackrabbit.oak.query.QueryOptions.Traversal.{}",
                                message_text(&name)
                            ),
                        ));
                    }
                };
            } else if self.read_if("index")? {
                if self.read_if("name")? {
                    options.index_name = Some(message_text(&self.read_identifier()?));
                } else if self.read_if("tag")? {
                    options.index_tag = Some(message_text(&self.read_identifier()?));
                }
            } else if self.read_if("offset")? {
                options.offset = Some(self.read_number()?);
            } else if self.read_if("limit")? {
                options.limit = Some(self.read_number()?);
            } else if self.read_if("prefetches")? {
                // `(int) readNumber()`: the low 32 bits.
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "Java's (int) cast of a long"
                )]
                let count = self.read_number()? as i32;
                options.prefetch_count = Some(count);
            } else if self.read_if("prefetch")? {
                self.read_expected("(")?;
                let mut list = Vec::new();
                loop {
                    list.push(message_text(&self.read_string()?));
                    if !self.read_if(",")? {
                        break;
                    }
                }
                self.read_expected(")")?;
                options.prefetch = list;
            } else {
                break;
            }
            self.read_if(",")?;
        }
        self.read_expected(")")?;
        Ok(options)
    }

    /// `getSyntaxError()`: the expected tokens, comma-separated, if any.
    pub(super) fn syntax_error_listing_expected(&self) -> QueryError {
        match &self.expected {
            Some(expected) if !expected.is_empty() => self.syntax_error(Some(&expected.join(", "))),
            _ => self.syntax_error(None),
        }
    }

    /// `getSyntaxError(expected)`: `Query:\n` + the statement with `(*)`
    /// at the parse index (clamped to the last unit) + `; expected: …`.
    pub(super) fn syntax_error(&self, expected: Option<&str>) -> QueryError {
        let len = self.statement.len();
        let index = self.parse_index.min(len.saturating_sub(1));
        let mut text = units("Query:\n");
        text.extend_from_slice(&self.statement[..index]);
        text.extend(units("(*)"));
        text.extend_from_slice(java_trim(&self.statement[index..]));
        if let Some(expected) = expected {
            text.extend(units("; expected: "));
            text.extend(units(expected));
        }
        QueryError::new(
            PARSE_EXCEPTION,
            crate::query::model::values::JavaText::from_units(&text),
        )
    }
}

/// `String.toUpperCase(Locale.ENGLISH)` of an identifier (BMP units only:
/// a surrogate is never a name character). The special full mappings come
/// from the regex module's casing table, else `Character.toUpperCase`.
fn to_upper_case_english(text: &[u16]) -> Vec<u16> {
    const CASING: &str = include_str!("../../../regex/data/casing.txt");
    let mut out = Vec::with_capacity(text.len());
    for &unit in text {
        let special = CASING.lines().find_map(|line| {
            let mut fields = line
                .split(' ')
                .map(|field| u32::from_str_radix(field, 16).unwrap_or(0));
            (fields.next() == Some(u32::from(unit))).then(|| fields.collect::<Vec<_>>())
        });
        if let Some(mapped) = special {
            out.extend(
                mapped
                    .into_iter()
                    .filter_map(|point| u16::try_from(point).ok()),
            );
        } else {
            let upper = character::to_upper_case(u32::from(unit));
            out.push(u16::try_from(upper).unwrap_or(unit));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(query: &str) -> Result<Vec<(TokenType, String)>, QueryError> {
        let mut tokenizer = Tokenizer::new(&units(query))?;
        let mut all = Vec::new();
        loop {
            tokenizer.read()?;
            if tokenizer.token_type == TokenType::End {
                return Ok(all);
            }
            all.push((
                tokenizer.token_type,
                String::from_utf16(&tokenizer.token).unwrap(),
            ));
        }
    }

    fn texts(query: &str) -> Vec<String> {
        tokens(query)
            .unwrap()
            .into_iter()
            .map(|(_, text)| text)
            .collect()
    }

    #[test]
    fn names_continue_through_hyphens_and_points() {
        assert_eq!(
            texts("fn:lower-case(@jcr:content.x)"),
            ["fn:lower-case", "(", "@", "jcr:content.x", ")"]
        );
        assert_eq!(texts("\u{e9}t\u{e9}"), ["\u{e9}t\u{e9}"]);
    }

    #[test]
    fn two_unit_operators_combine() {
        assert_eq!(
            texts("a!=b<=c>=d<>e=f"),
            ["a", "!=", "b", "<=", "c", ">=", "d", "<>", "e", "=", "f"]
        );
    }

    #[test]
    fn points_are_numbers_only_before_digits() {
        assert_eq!(texts(". .. .5"), [".", ".", ".", ".5"]);
        assert_eq!(tokens(".5").unwrap()[0].0, TokenType::Number);
    }

    #[test]
    fn numbers_are_normalised_or_kept_as_decimals() {
        assert_eq!(
            texts("007 1.50 2e3 1E-2 3000000000"),
            ["7", "1.50", "2e3", "1E-2", "3000000000"]
        );
        assert_eq!(texts("12abc"), ["12", "abc"]);
    }

    #[test]
    fn strings_double_their_delimiter() {
        let all = tokens("'it''s' \"say \"\"hi\"\"\" 'a\"b'").unwrap();
        assert_eq!(
            all,
            [
                (TokenType::String, "it's".to_owned()),
                (TokenType::String, "say \"hi\"".to_owned()),
                (TokenType::String, "a\"b".to_owned()),
            ]
        );
    }

    #[test]
    fn other_characters_and_surrogates_separate_tokens() {
        assert_eq!(texts("a#b\u{1F600}c"), ["a", "b", "c"]);
    }

    #[test]
    fn an_unterminated_string_marks_its_quote() {
        let error = tokens("//*[@a='x]").unwrap_err();
        assert_eq!(error.message, "Query:\n//*[@a=(*)'x]");
    }

    #[test]
    fn a_bad_exponent_is_a_syntax_error() {
        let error = tokens("1e+").unwrap_err();
        assert_eq!(error.message, "Query:\n(*)1e+");
    }

    #[test]
    fn a_bad_decimal_is_a_data_conversion_error() {
        let error = tokens("1.2.3").unwrap_err();
        assert_eq!(error.java_class, PARSE_EXCEPTION);
        assert!(
            error
                .message
                .lossy().starts_with("Data conversion error converting 1.2.3 to BigDecimal: java.lang.NumberFormatException"),
            "{}",
            error.message.lossy()
        );
    }

    #[test]
    fn java_trim_strips_control_units_only() {
        assert_eq!(java_trim(&units("\t a \u{1}")), units("a").as_slice());
        assert_eq!(java_trim(&units("\u{a0}a")), units("\u{a0}a").as_slice());
        assert!(java_trim(&units("  ")).is_empty());
    }

    /// The `ParseException` text the whole conversion raises.
    fn parse_error(xpath: &str) -> String {
        let error = super::super::convert(xpath, &crate::query::model::settings::Settings::IMAGE)
            .expect_err(xpath);
        assert_eq!(error.java_class, PARSE_EXCEPTION, "{xpath}");
        error.message.into_lossy()
    }

    // QL §7.10: the remaining error texts, through the whole converter.
    #[test]
    fn error_texts() {
        assert_eq!(
            parse_error("#"),
            "Query:\n(*)#; expected: the query may not be empty"
        );
        assert_eq!(
            parse_error("//* option(offset x)"),
            "Query:\n//* option(offset x(*)); expected: [0-9]"
        );
        assert_eq!(
            parse_error("//* option(limit 1.5)"),
            "Query:\n//* option(limit 1.5(*)); expected: [0-9]"
        );
        assert_eq!(
            parse_error("//* option(prefetch (x))"),
            "Query:\n//* option(prefetch (x(*))); expected: string value"
        );
        assert_eq!(parse_error("//* x"), "Query:\n//* (*)x; expected: <end>");
        assert_eq!(parse_error("//* x y"), "Query:\n//* x(*)y; expected: <end>");
        assert_eq!(
            parse_error("//*[jcr:deref(@a, '*')]"),
            "Query:\n//*[jcr:deref(@(*)a, '*')]; expected: jcr:deref is not supported"
        );
        assert_eq!(parse_error("//*[@a = 1e]"), "Query:\n//*[@a =(*)1e]");
        assert!(parse_error("//*[@a = 1.2.3]").starts_with(
            "Data conversion error converting 1.2.3 to BigDecimal: java.lang.NumberFormatException"
        ));
    }

    #[test]
    fn a_trailing_supplementary_character_is_split_by_the_marker() {
        // Oak's message holds the two halves of the pair around "(*)".
        assert_eq!(
            parse_error("//*[@a = \u{1F600}"),
            "Query:\n//*[@a = \u{FFFD}(*)\u{FFFD}; expected: @, true, false, $, -, +, *, ., @, ("
        );
    }
}
