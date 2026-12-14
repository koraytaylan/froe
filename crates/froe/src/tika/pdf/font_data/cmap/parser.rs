//! `FontBox` 2.0.35's `CMapParser` (non-strict, the only mode `PDFBox`
//! 2.0.35 constructs), token by token: its tokenizer over a
//! `PushbackInputStream`, the operators it acts on and the Java
//! exceptions its casts and array accesses throw on malformed input.

use super::super::super::cos::{PdfError, PdfResult};
use super::java_text::{double_to_string, latin1, utf16_be};
use super::{CMap, CodespaceRange, to_int};

/// How deep `[`/`<<` may nest before the port refuses (the Java recurses
/// until its stack overflows, far deeper than any real `CMap`).
const MAX_DEPTH: usize = 256;

/// How many mappings one range line may add before the port refuses (the
/// Java would fill its heap for hours on a hostile range).
const MAX_RANGE_MAPPINGS: i64 = 1 << 21;

/// Maximum distinct codespace ranges accepted per `CMap`.
const MAX_CODESPACE_RANGES: usize = 4_096;

/// `tokenParserByteBuffer.length`: the longest hex string.
const HEX_BUFFER: usize = 512;

/// A token `parseNextToken` returns.
#[derive(Clone, Debug, PartialEq)]
enum Token {
    /// `Operator`.
    Operator(String),
    /// `LiteralName` (`/Name`).
    Name(String),
    /// A Java `String`: a `%` comment line, a `(…)` string, `>>` or `]`.
    Text(String),
    /// A `<…>` hex string (`byte[]`).
    Bytes(Vec<u8>),
    /// An `Integer`.
    Integer(i32),
    /// A `Double`.
    Real(f64),
    /// A `[…]` array (`List<Object>`).
    List(Vec<Token>),
    /// A `<<…>>` dictionary (`Map`): never read, only skipped.
    Dictionary,
}

impl Token {
    /// `Number.intValue()` when the token is a number.
    fn number(&self) -> Option<i32> {
        match self {
            Self::Integer(value) => Some(*value),
            #[expect(
                clippy::cast_possible_truncation,
                reason = "Double.intValue is Java's saturating (int) cast"
            )]
            Self::Real(value) => Some(*value as i32),
            _ => None,
        }
    }

    /// Java's `toString()` of the token, as exception messages show it
    /// (identity hash codes as `@?`).
    fn describe(token: Option<&Token>) -> String {
        match token {
            None => "null".to_owned(),
            Some(Self::Operator(_)) => "org.apache.fontbox.cmap.CMapParser$Operator@?".to_owned(),
            Some(Self::Name(_)) => "org.apache.fontbox.cmap.CMapParser$LiteralName@?".to_owned(),
            Some(Self::Text(text)) => text.clone(),
            Some(Self::Bytes(_)) => "[B@?".to_owned(),
            Some(Self::Integer(value)) => value.to_string(),
            Some(Self::Real(value)) => double_to_string(*value),
            Some(Self::List(items)) => {
                let items: Vec<String> = items
                    .iter()
                    .map(|item| Self::describe(Some(item)))
                    .collect();
                format!("[{}]", items.join(", "))
            }
            Some(Self::Dictionary) => "{?}".to_owned(),
        }
    }
}

/// `PushbackInputStream` (one byte of pushback) over the bytes.
struct Input<'a> {
    /// The stream's bytes.
    data: &'a [u8],
    /// The next byte to read.
    position: usize,
    /// A byte pushed back by `unread`.
    pushed: Option<u8>,
}

impl Input<'_> {
    /// `read()`: a byte, or -1 at the end.
    fn read(&mut self) -> i32 {
        if let Some(byte) = self.pushed.take() {
            return i32::from(byte);
        }
        match self.data.get(self.position) {
            Some(byte) => {
                self.position += 1;
                i32::from(*byte)
            }
            None => -1,
        }
    }

    /// `unread(b)`: pushes back `(byte) b` — so -1 comes back as `0xFF`.
    fn unread(&mut self, byte: i32) -> PdfResult<()> {
        if self.pushed.is_some() {
            return Err(PdfError::Io("Push back buffer is full".to_owned()));
        }
        self.pushed = Some(byte as u8);
        Ok(())
    }
}

/// `isWhitespaceOrEOF`.
fn is_whitespace_or_eof(byte: i32) -> bool {
    matches!(byte, -1 | 0x20 | 0x0D | 0x0A)
}

/// `isDelimiter`.
fn is_delimiter(byte: i32) -> bool {
    matches!(
        u8::try_from(byte),
        Ok(b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
    )
}

/// `Character.isDigit` of a byte value (only ASCII digits in 0–255).
fn is_digit(byte: i32) -> bool {
    (i32::from(b'0')..=i32::from(b'9')).contains(&byte)
}

/// `(char) b` for a byte value read from the stream (never -1 here).
fn character(byte: i32) -> char {
    char::from(byte as u8)
}

/// `new CMapParser().parse(input)` over the bytes.
pub(super) fn parse(data: &[u8]) -> PdfResult<CMap> {
    let mut parser = Parser {
        input: Input {
            data,
            position: 0,
            pushed: None,
        },
        mappings: 0,
    };
    parser.parse()
}

/// The parser's state: its input stream and cumulative mapping count.
struct Parser<'a> {
    /// The `PushbackInputStream`.
    input: Input<'a>,
    /// Cumulative number of mappings added across all sections.
    mappings: i64,
}

impl Parser<'_> {
    /// `parse(InputStream)`: tokens until the end or `endcmap`; an operator
    /// acts on the token before it.
    fn parse(&mut self) -> PdfResult<CMap> {
        let mut result = CMap::default();
        let mut previous: Option<Token> = None;
        while let Some(token) = self.next_token(0)? {
            match &token {
                Token::Operator(operator) => {
                    if operator == "endcmap" {
                        break;
                    }
                    if let Some(previous) = &previous {
                        self.operator(operator, previous, &mut result)?;
                    }
                }
                Token::Name(name) => self.literal_name(name, &mut result)?,
                _ => {}
            }
            previous = Some(token);
        }
        Ok(result)
    }

    /// The operator dispatch of `parse`.
    fn operator(&mut self, operator: &str, previous: &Token, result: &mut CMap) -> PdfResult<()> {
        if operator == "usecmap" {
            if let Token::Name(name) = previous {
                let used = super::predefined::external_cmap(name)?;
                result.use_cmap(used);
            }
            return Ok(());
        }
        let Some(count) = previous.number() else {
            return Ok(());
        };
        match operator {
            "begincodespacerange" => self.codespace_ranges(count, result),
            "beginbfchar" => self.base_font_chars(count, result),
            "beginbfrange" => self.base_font_ranges(count, result),
            "begincidchar" => self.cid_chars(count, result),
            "begincidrange" if matches!(previous, Token::Integer(_)) => {
                self.cid_ranges(count, result)
            }
            _ => Ok(()),
        }
    }

    /// `parseLiteralName`: the `CMap`'s properties, each from the next token
    /// when it has the right type (the token is consumed either way).
    fn literal_name(&mut self, name: &str, result: &mut CMap) -> PdfResult<()> {
        if !matches!(
            name,
            "WMode"
                | "CMapName"
                | "CMapVersion"
                | "CMapType"
                | "Registry"
                | "Ordering"
                | "Supplement"
        ) {
            return Ok(());
        }
        let next = self.next_token(0)?;
        match (name, next) {
            ("WMode", Some(Token::Integer(value))) => result.wmode = value,
            ("CMapName", Some(Token::Name(value))) => result.name = Some(value),
            ("CMapVersion", Some(Token::Integer(value))) => {
                result.version = Some(value.to_string());
            }
            ("CMapVersion", Some(Token::Real(value))) => {
                result.version = Some(double_to_string(value));
            }
            ("CMapVersion", Some(Token::Text(value))) => result.version = Some(value),
            ("CMapType", Some(Token::Integer(value))) => result.cmap_type = value,
            ("Registry", Some(Token::Text(value))) => result.registry = Some(value),
            ("Ordering", Some(Token::Text(value))) => result.ordering = Some(value),
            ("Supplement", Some(Token::Integer(value))) => result.supplement = value,
            _ => {}
        }
        Ok(())
    }

    /// `parseBegincodespacerange`.
    fn codespace_ranges(&mut self, count: i32, result: &mut CMap) -> PdfResult<()> {
        for _ in 0..count.max(0) {
            let token = self.next_token(0)?;
            if let Some(Token::Operator(operator)) = &token {
                check_operator(operator, "endcodespacerange", "codespacerange")?;
                break;
            }
            let Some(Token::Bytes(start)) = token else {
                return Err(PdfError::Io("start range missing".to_owned()));
            };
            let end = match self.next_token(0)? {
                Some(Token::Bytes(end)) => end,
                None => return Err(null_pointer()),
                Some(_) => return Err(class_cast()),
            };
            self.account_mappings(1, "codespace_ranges")?;
            result.add_codespace_range(CodespaceRange::new(&start, &end)?);
            if result.codespace_ranges.len() > MAX_CODESPACE_RANGES {
                return Err(PdfError::Undecidable(
                    crate::tika::Undecidable::Heap,
                    format!("CMap codespace_ranges exceeds {MAX_CODESPACE_RANGES} limit"),
                ));
            }
        }
        Ok(())
    }

    /// Adds `count` to the cumulative mapping budget, failing with
    /// `Undecidable::Heap` once [`MAX_RANGE_MAPPINGS`] is exceeded.
    fn account_mappings(&mut self, count: i64, context: &str) -> PdfResult<()> {
        if count <= 0 {
            return Ok(());
        }
        self.mappings = self.mappings.saturating_add(count);
        if self.mappings > MAX_RANGE_MAPPINGS {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::Heap,
                format!("CMap {context} exceeds mapping limit"),
            ));
        }
        Ok(())
    }

    /// `parseBeginbfchar`.
    fn base_font_chars(&mut self, count: i32, result: &mut CMap) -> PdfResult<()> {
        for _ in 0..count.max(0) {
            let token = self.next_token(0)?;
            if let Some(Token::Operator(operator)) = &token {
                check_operator(operator, "endbfchar", "bfchar")?;
                break;
            }
            let Some(Token::Bytes(code)) = token else {
                return Err(PdfError::Io("input code missing".to_owned()));
            };
            match self.next_token(0)? {
                Some(Token::Bytes(bytes)) => {
                    self.account_mappings(1, "bfchar")?;
                    result.add_char_mapping(&code, string_from_bytes(&bytes))?;
                }
                Some(Token::Name(name)) => {
                    self.account_mappings(1, "bfchar")?;
                    result.add_char_mapping(&code, name)?;
                }
                other => {
                    return Err(PdfError::Io(format!(
                        "Error parsing CMap beginbfchar, expected{{COSString or COSName}} and not {}",
                        Token::describe(other.as_ref())
                    )));
                }
            }
        }
        Ok(())
    }

    /// `parseBegincidrange` (only after an `Integer` count).
    fn cid_ranges(&mut self, count: i32, result: &mut CMap) -> PdfResult<()> {
        for _ in 0..count.max(0) {
            let token = self.next_token(0)?;
            if let Some(Token::Operator(operator)) = &token {
                check_operator(operator, "endcidrange", "cidrange")?;
                break;
            }
            let Some(Token::Bytes(mut start_code)) = token else {
                return Err(PdfError::Io("start range missing".to_owned()));
            };
            let start = int_from_bytes(&start_code)?;
            let end_code = match self.next_token(0)? {
                Some(Token::Bytes(end)) => end,
                None => return Err(null_pointer()),
                Some(_) => return Err(class_cast()),
            };
            let end = int_from_bytes(&end_code)?;
            let mapped = self.integer_token()?;
            if start_code.len() <= 2 && end_code.len() <= 2 {
                self.account_mappings(1, "cidrange")?;
                if end == start {
                    result.add_cid_mapping(mapped, start);
                } else {
                    result.add_cid_range(start as u16, end as u16, mapped);
                }
            } else {
                self.long_cid_range(&mut start_code, start, end, mapped, result)?;
            }
        }
        Ok(())
    }

    /// `parseBegincidchar`.
    fn cid_chars(&mut self, count: i32, result: &mut CMap) -> PdfResult<()> {
        for _ in 0..count.max(0) {
            let token = self.next_token(0)?;
            if let Some(Token::Operator(operator)) = &token {
                check_operator(operator, "endcidchar", "cidchar")?;
                break;
            }
            let Some(Token::Bytes(code)) = token else {
                return Err(PdfError::Io("start code missing".to_owned()));
            };
            let mapped = self.integer_token()?;
            let cid = int_from_bytes(&code)?;
            self.account_mappings(1, "cidchar")?;
            result.add_cid_mapping(mapped, cid);
        }
        Ok(())
    }

    /// `(Integer) parseNextToken(…)` unboxed to an `int`.
    fn integer_token(&mut self) -> PdfResult<i32> {
        match self.next_token(0)? {
            Some(Token::Integer(value)) => Ok(value),
            None => Err(null_pointer()),
            Some(_) => Err(class_cast()),
        }
    }

    /// `parseBeginbfrange`.
    fn base_font_ranges(&mut self, count: i32, result: &mut CMap) -> PdfResult<()> {
        for _ in 0..count.max(0) {
            let token = self.next_token(0)?;
            if let Some(Token::Operator(operator)) = &token {
                check_operator(operator, "endbfrange", "bfrange")?;
                break;
            }
            let Some(Token::Bytes(mut start_code)) = token else {
                return Err(PdfError::Io("start code missing".to_owned()));
            };
            let token = self.next_token(0)?;
            if let Some(Token::Operator(operator)) = &token {
                check_operator(operator, "endbfrange", "bfrange")?;
                break;
            }
            let Some(Token::Bytes(end_code)) = token else {
                return Err(PdfError::Io("end code missing".to_owned()));
            };
            let start = to_int(&start_code, start_code.len());
            let end = to_int(&end_code, end_code.len());
            if end < start {
                // PDFBOX-4550: likely corrupt stream.
                break;
            }
            match self.next_token(0)? {
                Some(Token::List(items)) => {
                    let size = i32::try_from(items.len()).unwrap_or(i32::MAX);
                    if !items.is_empty() && size >= end.wrapping_sub(start) {
                        self.range_from_list(result, &mut start_code, &items)?;
                    }
                }
                Some(Token::Bytes(mut value)) if !value.is_empty() => {
                    self.range_from_value(result, &mut start_code, start, end, &mut value)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// `parseNextToken`; `depth` counts the arrays and dictionaries it is
    /// inside.
    fn next_token(&mut self, depth: usize) -> PdfResult<Option<Token>> {
        let mut byte = self.input.read();
        while matches!(byte, 0x09 | 0x20 | 0x0D | 0x0A) {
            byte = self.input.read();
        }
        if byte == -1 {
            return Ok(None);
        }
        let token = match byte as u8 {
            b'%' => {
                let mut text = String::from('%');
                self.read_until_end_of_line(&mut text);
                Token::Text(text)
            }
            b'(' => {
                let mut text = String::new();
                let mut next = self.input.read();
                while next != -1 && next != i32::from(b')') {
                    text.push(character(next));
                    next = self.input.read();
                }
                Token::Text(text)
            }
            b'>' => {
                if self.input.read() != i32::from(b'>') {
                    return Err(PdfError::Io(
                        "Error: expected the end of a dictionary.".to_owned(),
                    ));
                }
                Token::Text(">>".to_owned())
            }
            b']' => Token::Text("]".to_owned()),
            b'[' => self.array(depth)?,
            b'<' => self.angle(depth)?,
            b'/' => self.literal()?,
            b'0'..=b'9' => self.number(byte)?,
            _ => self.operator_token(byte)?,
        };
        Ok(Some(token))
    }

    /// `readUntilEndOfLine`: up to (and swallowing) CR, LF or the end.
    fn read_until_end_of_line(&mut self, text: &mut String) {
        let mut next = self.input.read();
        while next != -1 && next != 0x0D && next != 0x0A {
            text.push(character(next));
            next = self.input.read();
        }
    }

    /// `[`: tokens up to the end or a `"]"` string (which a `(])` also is).
    fn array(&mut self, depth: usize) -> PdfResult<Token> {
        if depth >= MAX_DEPTH {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::StackDepth,
                "CMap tokens nested too deeply".to_owned(),
            ));
        }
        let mut items = Vec::new();
        while let Some(token) = self.next_token(depth + 1)? {
            if token == Token::Text("]".to_owned()) {
                break;
            }
            items.push(token);
        }
        Ok(Token::List(items))
    }

    /// `<`: a `<<` dictionary (name/value pairs until a key that is not a
    /// name) or a hex string.
    fn angle(&mut self, depth: usize) -> PdfResult<Token> {
        let next = self.input.read();
        if next == i32::from(b'<') {
            if depth >= MAX_DEPTH {
                return Err(PdfError::Undecidable(
                    crate::tika::Undecidable::StackDepth,
                    "CMap tokens nested too deeply".to_owned(),
                ));
            }
            while let Some(Token::Name(_)) = self.next_token(depth + 1)? {
                self.next_token(depth + 1)?;
            }
            return Ok(Token::Dictionary);
        }
        self.hex(next)
    }

    /// A hex string: pairs of hex digits (an odd last digit is a high
    /// nibble); space, CR and LF are skipped; anything else throws.
    fn hex(&mut self, mut next: i32) -> PdfResult<Token> {
        let mut bytes: Vec<u8> = Vec::new();
        let mut high = true;
        while next != -1 && next != i32::from(b'>') {
            let value = match u8::try_from(next) {
                Ok(digit @ b'0'..=b'9') => digit - b'0',
                Ok(digit @ b'A'..=b'F') => digit - b'A' + 10,
                Ok(digit @ b'a'..=b'f') => digit - b'a' + 10,
                _ if is_whitespace_or_eof(next) => {
                    next = self.input.read();
                    continue;
                }
                _ => {
                    return Err(PdfError::Io(format!(
                        "Error: expected hex character and not {}:{next}",
                        character(next)
                    )));
                }
            };
            if high {
                if bytes.len() >= HEX_BUFFER {
                    return Err(PdfError::Io(format!(
                        "cmap token ist larger than buffer size {HEX_BUFFER}"
                    )));
                }
                bytes.push(value << 4);
            } else if let Some(last) = bytes.last_mut() {
                *last = last.wrapping_add(value);
            }
            high = !high;
            next = self.input.read();
        }
        Ok(Token::Bytes(bytes))
    }

    /// `/Name`: bytes up to whitespace or a delimiter (pushed back).
    fn literal(&mut self) -> PdfResult<Token> {
        let mut name = String::new();
        let mut next = self.input.read();
        while !is_whitespace_or_eof(next) && !is_delimiter(next) {
            name.push(character(next));
            next = self.input.read();
        }
        if is_delimiter(next) {
            self.input.unread(next)?;
        }
        Ok(Token::Name(name))
    }

    /// A number: digits and points; the byte after it is always pushed
    /// back (the end of the stream as `0xFF`).
    fn number(&mut self, first: i32) -> PdfResult<Token> {
        let mut text = String::from(character(first));
        let mut next = self.input.read();
        while !is_whitespace_or_eof(next) && (is_digit(next) || next == i32::from(b'.')) {
            text.push(character(next));
            next = self.input.read();
        }
        self.input.unread(next)?;
        let parsed = if text.contains('.') {
            text.parse::<f64>().ok().map(Token::Real)
        } else {
            text.parse::<i32>().ok().map(Token::Integer)
        };
        parsed.ok_or_else(|| PdfError::Io(format!("Invalid number '{text}'")))
    }

    /// Any other byte starts an operator, which runs to whitespace, a
    /// delimiter or a digit (the latter two pushed back).
    fn operator_token(&mut self, first: i32) -> PdfResult<Token> {
        let mut text = String::from(character(first));
        let mut next = self.input.read();
        while !is_whitespace_or_eof(next) && !is_delimiter(next) && !is_digit(next) {
            text.push(character(next));
            next = self.input.read();
        }
        if is_delimiter(next) || is_digit(next) {
            self.input.unread(next)?;
        }
        Ok(Token::Operator(text))
    }
}

/// `checkExpectedOperator`.
fn check_operator(operator: &str, expected: &str, range: &str) -> PdfResult<()> {
    if operator == expected {
        Ok(())
    } else {
        Err(PdfError::Io(format!(
            "Error : ~{range} contains an unexpected operator : {operator}"
        )))
    }
}

/// A `NullPointerException` (a missing token cast and used).
fn null_pointer() -> PdfError {
    PdfError::Runtime("java.lang.NullPointerException".to_owned())
}

/// A `ClassCastException` (a token of the wrong type cast).
fn class_cast() -> PdfError {
    PdfError::Runtime("java.lang.ClassCastException".to_owned())
}

/// `createIntFromBytes`: the first byte, or the first two when there are
/// exactly two.
fn int_from_bytes(bytes: &[u8]) -> PdfResult<i32> {
    let Some(first) = bytes.first() else {
        return Err(super::index_out_of_bounds(0, 0));
    };
    let mut value = i32::from(*first);
    if bytes.len() == 2 {
        value = (value << 8) + i32::from(bytes[1]);
    }
    Ok(value)
}

/// `createStringFromBytes`: one byte as ISO-8859-1, two (or none, which
/// `CMapStrings` reads as entry 0, `"\0"`) as one UTF-16BE unit, longer
/// as UTF-16BE.
fn string_from_bytes(bytes: &[u8]) -> String {
    match bytes.len() {
        0 => "\0".to_owned(),
        1 => latin1(bytes),
        _ => utf16_be(bytes),
    }
}

/// `increment(data, position, false)`: adds one at `position`, carrying
/// into earlier bytes; the first byte wraps.
fn increment(data: &mut [u8], position: usize) -> PdfResult<()> {
    if data.is_empty() {
        return Err(super::index_out_of_bounds(-1, 0));
    }
    let mut position = position;
    while position > 0 && data[position] == 0xFF {
        data[position] = 0;
        position -= 1;
    }
    data[position] = data[position].wrapping_add(1);
    Ok(())
}

/// The last position of a non-empty code (`length - 1`).
fn last(data: &[u8]) -> usize {
    data.len().saturating_sub(1)
}

impl Parser<'_> {
    /// `parseBegincidrange` for codes longer than two bytes: one mapping per
    /// CID, keyed by `createIntFromBytes` of the advancing start code.
    fn long_cid_range(
        &mut self,
        start_code: &mut [u8],
        start: i32,
        end: i32,
        mut mapped: i32,
        result: &mut CMap,
    ) -> PdfResult<()> {
        let end_of_mappings = mapped.wrapping_add(end).wrapping_sub(start);
        let count = i64::from(end_of_mappings) - i64::from(mapped) + 1;
        if end_of_mappings == i32::MAX || count > MAX_RANGE_MAPPINGS {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::Heap,
                "CMap cidrange too large".to_owned(),
            ));
        }
        self.account_mappings(count, "cidrange")?;
        while mapped <= end_of_mappings {
            let cid = int_from_bytes(start_code)?;
            result.add_cid_mapping(mapped, cid);
            mapped += 1;
            increment(start_code, last(start_code))?;
        }
        Ok(())
    }

    /// `addMappingFrombfrange(cmap, startCode, List<byte[]>)`.
    fn range_from_list(
        &mut self,
        result: &mut CMap,
        start_code: &mut [u8],
        items: &[Token],
    ) -> PdfResult<()> {
        self.account_mappings(i64::try_from(items.len()).unwrap_or(i64::MAX), "bfrange")?;
        for item in items {
            let Token::Bytes(bytes) = item else {
                return Err(class_cast());
            };
            result.add_char_mapping(start_code, string_from_bytes(bytes))?;
            increment(start_code, last(start_code))?;
        }
        Ok(())
    }

    /// The single-value form of a `bfrange` line, with PDFBOX-4720's special
    /// case: `<0000> <FFFF> <0000>` maps the whole two-byte range to itself.
    fn range_from_value(
        &mut self,
        result: &mut CMap,
        start_code: &mut [u8],
        start: i32,
        end: i32,
        value: &mut [u8],
    ) -> PdfResult<()> {
        if value.len() == 2 && start == 0 && end == 0xFFFF && value[0] == 0 && value[1] == 0 {
            if start_code.len() < 2 {
                // `startCode[0] = …; startCode[1] = 0;` on a shorter code.
                return Err(super::index_out_of_bounds(
                    start_code.len() as i64,
                    start_code.len(),
                ));
            }
            for high in 0..=255u8 {
                start_code[0] = high;
                start_code[1] = 0;
                value[0] = high;
                value[1] = 0;
                self.range_from_count(result, start_code, 256, value)?;
            }
            return Ok(());
        }
        let values = end.wrapping_sub(start).wrapping_add(1);
        if i64::from(values) > MAX_RANGE_MAPPINGS {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::Heap,
                "CMap bfrange too large".to_owned(),
            ));
        }
        self.range_from_count(result, start_code, values, value)
    }

    /// `addMappingFrombfrange(cmap, startCode, values, tokenBytes)`.
    fn range_from_count(
        &mut self,
        result: &mut CMap,
        start_code: &mut [u8],
        values: i32,
        value: &mut [u8],
    ) -> PdfResult<()> {
        self.account_mappings(i64::from(values.max(0)), "bfrange")?;
        for _ in 0..values.max(0) {
            result.add_char_mapping(start_code, string_from_bytes(value))?;
            increment(value, last(value))?;
            increment(start_code, last(start_code))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::parse;
    use crate::tika::Undecidable;
    use crate::tika::pdf::cos::PdfError;

    #[test]
    fn repeated_bfrange_lines_hit_cumulative_mapping_limit() {
        let mut cmap = b"1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n".to_vec();
        // Each line maps 65,536 codes (1 << 16), well below the per-line limit
        // of MAX_RANGE_MAPPINGS (1 << 21), so 33 lines exceed 1 << 21 cumulatively.
        cmap.extend_from_slice(b"33 beginbfrange\n");
        for _ in 0..33 {
            cmap.extend_from_slice(b"<0000> <FFFF> <0001>\n");
        }
        cmap.extend_from_slice(b"endbfrange\nendcmap\n");

        let err = parse(&cmap).unwrap_err();
        assert!(
            matches!(err, PdfError::Undecidable(Undecidable::Heap, _)),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn many_codespace_ranges_indexed_in_o1_and_budgeted() {
        use std::fmt::Write as _;

        // 1. Thousands of codespace ranges (including duplicates and lengths 1..=4)
        //    must deduplicate cleanly and read codes in O(N).
        let mut cmap = String::from("10000 begincodespacerange\n");
        // 5,000 identical 1-byte ranges for 0x00..=0x0F.
        for _ in 0..5_000 {
            cmap.push_str("<00> <0F>\n");
        }
        // Distinct 2-, 3-, and 4-byte ranges indexed by first byte.
        for index in 0..5_000_u16 {
            let first = ((index % 200) + 0x20) as u8;
            match index % 3 {
                0 => writeln!(cmap, "<{first:02X}10> <{first:02X}1F>").unwrap(),
                1 => writeln!(cmap, "<{first:02X}2000> <{first:02X}20FF>").unwrap(),
                _ => writeln!(cmap, "<{first:02X}300000> <{first:02X}3000FF>").unwrap(),
            }
        }
        cmap.push_str("endcodespacerange\nendcmap\n");

        let parsed = parse(cmap.as_bytes()).unwrap();
        // 1 deduplicated 1-byte range + 600 distinct 2/3/4-byte ranges (200 * 3).
        assert_eq!(parsed.codespace_ranges.len(), 601);

        // Build a stream of 10,000 1-, 2-, 3-, and 4-byte codes.
        let mut stream = Vec::with_capacity(25_000);
        for _ in 0..2_500 {
            stream.extend_from_slice(&[
                0x05, // 1-byte match
                0x20, 0x15, // 2-byte match
                0x21, 0x20, 0x42, // 3-byte match
                0x22, 0x30, 0x00, 0x7F, // 4-byte match
            ]);
        }
        let mut pos = 0;
        for _ in 0..2_500 {
            assert_eq!(parsed.read_code(&stream, &mut pos).unwrap(), 0x05);
            assert_eq!(parsed.read_code(&stream, &mut pos).unwrap(), 0x2015);
            assert_eq!(parsed.read_code(&stream, &mut pos).unwrap(), 0x21_2042);
            assert_eq!(parsed.read_code(&stream, &mut pos).unwrap(), 0x2230_007F);
        }
        assert_eq!(pos, stream.len());

        // 2. Excess codespace_ranges after exhausting MAX_RANGE_MAPPINGS hit Undecidable::Heap.
        let mut over = b"32 beginbfrange\n".to_vec();
        for _ in 0..32 {
            over.extend_from_slice(b"<0000> <FFFF> <0001>\n");
        }
        over.extend_from_slice(
            b"endbfrange\n1 begincodespacerange\n<00> <FF>\nendcodespacerange\n",
        );
        let err = parse(&over).unwrap_err();
        assert!(
            matches!(err, PdfError::Undecidable(Undecidable::Heap, _)),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn codespace_ranges_exceeding_max_return_undecidable_heap() {
        use std::fmt::Write as _;

        let mut cmap = String::from("4097 begincodespacerange\n");
        for index in 0..4_097_u16 {
            writeln!(cmap, "<{index:04X}> <{index:04X}>").unwrap();
        }
        cmap.push_str("endcodespacerange\nendcmap\n");

        let err = parse(cmap.as_bytes()).unwrap_err();
        assert!(
            matches!(err, PdfError::Undecidable(Undecidable::Heap, _)),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn four_thousand_wide_codespace_ranges_parse_and_match_accurately() {
        use std::fmt::Write as _;

        // 4,000 distinct wide ranges with full 0x00..=0xFF first-byte span,
        // plus a 1-byte range so `read_code` distinguishes 4-byte matches from fallback.
        let mut cmap = String::from("4001 begincodespacerange\n<00> <00>\n");
        for index in 0..4_000_u16 {
            let tail = index * 2;
            writeln!(cmap, "<0000{tail:04X}> <FF0F{tail:04X}>").unwrap();
        }
        cmap.push_str("endcodespacerange\nendcmap\n");

        let parsed = parse(cmap.as_bytes()).unwrap();
        assert_eq!(parsed.codespace_ranges.len(), 4_001);

        let mut pos = 0;
        // Matches 1-byte <00> <00> first.
        assert_eq!(
            parsed
                .read_code(&[0x00, 0x05, 0x00, 0x04], &mut pos)
                .unwrap(),
            0x00
        );
        assert_eq!(pos, 1);

        // Matches 4-byte wide range at tail = 0x0004.
        pos = 0;
        assert_eq!(
            parsed
                .read_code(&[0xAB, 0x05, 0x00, 0x04], &mut pos)
                .unwrap(),
            0xAB05_0004_u32.cast_signed()
        );
        assert_eq!(pos, 4);

        // Odd tail does not match any 4-byte range; falls back to minCodeLength (1).
        pos = 0;
        assert_eq!(
            parsed
                .read_code(&[0xAB, 0x05, 0x00, 0x05], &mut pos)
                .unwrap(),
            0xAB
        );
        assert_eq!(pos, 1);
    }
}
