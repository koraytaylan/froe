//! `FontBox`'s `Type1Parser`: the cleartext segment's font dictionary and
//! the `eexec`-encrypted segment's `Private` dictionary, `Subrs` and
//! `CharStrings`.

use std::collections::HashMap;

use super::lexer::{Kind, Lexer, Token};
use super::{ProgramEncoding, Type1Program, built_in_order};
use crate::java_hash::JavaHashSet;
use crate::tika::pdf::cos::{PdfError, PdfResult};
use crate::tika::pdf::font::charstring::Number;

/// `EEXEC_KEY`.
const EEXEC_KEY: u32 = 55665;
/// `CHARSTRING_KEY`.
const CHAR_STRING_KEY: u32 = 4330;
/// The largest `Subrs` size the port allocates: `FontBox` fills a list
/// with that many `null`s, which past some size (the heap's) is an
/// `OutOfMemoryError`.
const SUBRS_LIMIT: i32 = 1 << 24;
/// The largest decrypted charstring (with a negative `lenIV`) the port
/// allocates, for the same reason.
const DECRYPTED_LIMIT: i64 = 1 << 26;
/// Maximum nesting depth for `read_value` <-> `read_post_script_wrapper`.
const MAX_WRAPPER_DEPTH: usize = 256;

/// An `IOException`.
fn io<T>(message: impl Into<String>) -> PdfResult<T> {
    Err(PdfError::Io(message.into()))
}

/// The `IndexOutOfBoundsException` of `value.get(0)` on an empty value.
fn first(value: &[Token]) -> PdfResult<&Token> {
    value.first().ok_or_else(|| {
        PdfError::Runtime(
            "IndexOutOfBoundsException: Index 0 out of bounds for length 0".to_owned(),
        )
    })
}

/// `Type1Parser.parse(segment1, segment2)`.
pub(super) fn parse(first_segment: Vec<u8>, second_segment: &[u8]) -> PdfResult<Type1Program> {
    let mut font = Type1Program::empty();
    parse_ascii(first_segment, &mut font).map_err(|error| match error {
        PdfError::Runtime(message) if message.starts_with("NumberFormatException") => {
            PdfError::Io(message)
        }
        error => error,
    })?;
    if !second_segment.is_empty() {
        parse_binary(second_segment, &mut font)?;
    }
    Ok(font)
}

/// `parseASCII(bytes)`.
fn parse_ascii(bytes: Vec<u8>, font: &mut Type1Program) -> PdfResult<()> {
    if bytes.is_empty() {
        return io("ASCII segment of type 1 font is empty");
    }
    if bytes.len() < 2 || (bytes[0] != b'%' && bytes[1] != b'!') {
        return io("Invalid start of ASCII segment of type 1 font");
    }
    let mut parser = Parser {
        lexer: Lexer::new(bytes)?,
        decrypted_bytes: 0,
    };
    let Some(start) = parser.lexer.peek_token() else {
        return Err(PdfError::Runtime(
            "NullPointerException: no token".to_owned(),
        ));
    };
    if start.is("FontDirectory") {
        parser.read_named(Kind::Name, "FontDirectory")?;
        parser.read(Kind::Literal)?;
        parser.read_named(Kind::Name, "known")?;
        parser.read(Kind::StartProc)?;
        parser.read_proc_void()?;
        parser.read(Kind::StartProc)?;
        parser.read_proc_void()?;
        parser.read_named(Kind::Name, "ifelse")?;
    }
    let length = parser.read(Kind::Integer)?.int_value()?;
    parser.read_named(Kind::Name, "dict")?;
    parser.read_maybe(Kind::Name, "dup")?;
    parser.read_named(Kind::Name, "begin")?;
    for _ in 0..length {
        let Some(token) = parser.lexer.peek_token() else {
            break;
        };
        if token.kind == Kind::Name && (token.is("currentdict") || token.is("end")) {
            break;
        }
        let key = parser.read_text(Kind::Literal)?;
        match key.as_str() {
            "FontInfo" | "Fontinfo" => {
                let dictionary = parser.read_simple_dictionary()?;
                read_font_info(&dictionary)?;
            }
            "Metrics" => {
                parser.read_simple_dictionary()?;
            }
            "Encoding" => font.encoding = Some(parser.read_encoding()?),
            _ => {
                let value = parser.read_dictionary_value()?;
                read_simple_value(font, &key, &value)?;
            }
        }
    }
    parser.read_maybe(Kind::Name, "currentdict")?;
    parser.read_named(Kind::Name, "end")?;
    parser.read_named(Kind::Name, "currentfile")?;
    parser.read_named(Kind::Name, "eexec")?;
    Ok(())
}

/// `readSimpleValue(key)`: the font dictionary entries `FontBox` keeps.
fn read_simple_value(font: &mut Type1Program, key: &str, value: &[Token]) -> PdfResult<()> {
    match key {
        "FontName" | "FID" => {
            first(value)?;
        }
        "PaintType" | "FontType" | "UniqueID" => {
            first(value)?.int_value()?;
        }
        "StrokeWidth" => {
            first(value)?.float_value()?;
        }
        "FontMatrix" => font.font_matrix = array_to_numbers(value)?,
        "FontBBox" => font.font_bounding_box = array_to_numbers(value)?,
        _ => {}
    }
    Ok(())
}

/// `arrayToNumbers(value)`: the tokens between the first and the last.
fn array_to_numbers(value: &[Token]) -> PdfResult<Vec<Number>> {
    let mut numbers = Vec::new();
    let inner = value
        .get(1..value.len().saturating_sub(1))
        .unwrap_or_default();
    for (offset, token) in inner.iter().enumerate() {
        let index = offset + 1;
        match token.kind {
            Kind::Real => numbers.push(Number::Float(token.float_value()?)),
            Kind::Integer => numbers.push(Number::Integer(token.int_value()?)),
            _ => {
                return io(format!(
                    "Expected INTEGER or REAL but got {token:?} at array position {index}"
                ));
            }
        }
    }
    Ok(numbers)
}

/// `readFontInfo(fontInfo)`: each entry in the `HashMap`'s order, for the
/// exceptions its conversions throw.
fn read_font_info(dictionary: &[(String, Vec<Token>)]) -> PdfResult<()> {
    let mut order = JavaHashSet::new();
    let mut values: HashMap<&str, &[Token]> = HashMap::new();
    for (key, value) in dictionary {
        order.insert(key.as_str());
        values.insert(key, value);
    }
    for key in order.iter() {
        let value = values.get(key).copied().unwrap_or_default();
        match key {
            "version" | "Notice" | "FullName" | "FamilyName" | "Weight" => {
                first(value)?;
            }
            "ItalicAngle" | "UnderlinePosition" | "UnderlineThickness" => {
                first(value)?.float_value()?;
            }
            "isFixedPitch" => {
                first(value)?.boolean_value()?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// `parseBinary(bytes)`.
fn parse_binary(bytes: &[u8], font: &mut Type1Program) -> PdfResult<()> {
    let decrypted = if is_binary(bytes) {
        decrypt(bytes, EEXEC_KEY, 4)?
    } else {
        decrypt(&hex_to_binary(bytes), EEXEC_KEY, 4)?
    };
    let mut parser = Parser {
        lexer: Lexer::new(decrypted)?,
        decrypted_bytes: 0,
    };
    loop {
        match parser.lexer.peek_token() {
            None => return io("/Private token not found"),
            Some(token) if token.is("Private") => break,
            Some(_) => {
                parser.lexer.next_token()?;
            }
        }
    }
    parser.read_named(Kind::Literal, "Private")?;
    let length = parser.read(Kind::Integer)?.int_value()?;
    parser.read_named(Kind::Name, "dict")?;
    parser.read_maybe(Kind::Name, "dup")?;
    parser.read_named(Kind::Name, "begin")?;
    let mut length_iv = 4;
    for _ in 0..length {
        if !parser.lexer.peek_kind(Kind::Literal) {
            break;
        }
        let key = parser.read_text(Kind::Literal)?;
        match key.as_str() {
            "Subrs" => parser.read_subrs(font, length_iv)?,
            "OtherSubrs" => parser.read_other_subrs()?,
            "lenIV" => length_iv = first(&parser.read_dictionary_value()?)?.int_value()?,
            "ND" | "NP" | "RD" => parser.read_procedure_definition(&key)?,
            _ => {
                let value = parser.read_dictionary_value()?;
                read_private(&key, &value)?;
            }
        }
    }
    loop {
        if parser
            .lexer
            .peek_token()
            .is_some_and(|token| token.kind == Kind::Literal && token.is("CharStrings"))
        {
            break;
        }
        if parser.lexer.next_token()?.is_none() {
            return io("Missing 'CharStrings' dictionary in type 1 font");
        }
    }
    parser.read_named(Kind::Literal, "CharStrings")?;
    parser.read_char_strings(font, length_iv)
}

/// `readPrivate(key, value)`: parsed for its exceptions, then dropped.
fn read_private(key: &str, value: &[Token]) -> PdfResult<()> {
    match key {
        "BlueValues" | "OtherBlues" | "FamilyBlues" | "FamilyOtherBlues" | "StdHW" | "StdVW"
        | "StemSnapH" | "StemSnapV" => {
            array_to_numbers(value)?;
        }
        "BlueScale" => {
            first(value)?.float_value()?;
        }
        "BlueShift" | "BlueFuzz" | "LanguageGroup" => {
            first(value)?.int_value()?;
        }
        "ForceBold" => {
            first(value)?.boolean_value()?;
        }
        _ => {}
    }
    Ok(())
}

/// `isBinary(bytes)`: whether the first four bytes are not all hex digits
/// or whitespace.
fn is_binary(bytes: &[u8]) -> bool {
    if bytes.len() < 4 {
        return true;
    }
    bytes[..4]
        .iter()
        .any(|byte| !matches!(byte, b'\n' | b'\r' | b' ' | b'\t') && !byte.is_ascii_hexdigit())
}

/// `hexToBinary(bytes)`: the hex digits in pairs (a last odd digit is
/// dropped).
fn hex_to_binary(bytes: &[u8]) -> Vec<u8> {
    let digits: Vec<u8> = bytes
        .iter()
        .filter_map(|byte| char::from(*byte).to_digit(16))
        .filter_map(|digit| u8::try_from(digit).ok())
        .collect();
    digits
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| pair[0] * 16 + pair[1])
        .collect()
}

/// `decrypt(cipherBytes, r, n)`: the eexec/charstring decryption,
/// dropping the first `n` bytes (a negative `n` other than -1 pads with
/// zeros instead).
pub(super) fn decrypt(cipher: &[u8], key: u32, skip: i32) -> PdfResult<Vec<u8>> {
    let mut total = 0_i64;
    decrypt_with_total(cipher, key, skip, &mut total)
}

/// Shared `decrypt` implementation that tracks cumulative decrypted bytes in
/// `total_decrypted` against [`DECRYPTED_LIMIT`].
fn decrypt_with_total(
    cipher: &[u8],
    key: u32,
    skip: i32,
    total_decrypted: &mut i64,
) -> PdfResult<Vec<u8>> {
    if skip == -1 {
        *total_decrypted =
            total_decrypted.saturating_add(i64::try_from(cipher.len()).unwrap_or(i64::MAX));
        if *total_decrypted > DECRYPTED_LIMIT {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::Heap,
                "Type 1 decrypted data exceeds what the port allocates".to_owned(),
            ));
        }
        return Ok(cipher.to_vec());
    }
    let length = i32::try_from(cipher.len()).unwrap_or(i32::MAX);
    if cipher.is_empty() || skip > length {
        return Ok(Vec::new());
    }
    let size = length.wrapping_sub(skip);
    if size < 0 {
        return Err(PdfError::Runtime(format!(
            "NegativeArraySizeException: {size}"
        )));
    }
    *total_decrypted = total_decrypted.saturating_add(i64::from(size));
    if *total_decrypted > DECRYPTED_LIMIT {
        return Err(PdfError::Undecidable(
            crate::tika::Undecidable::Heap,
            "a Type 1 charstring padded beyond what the port allocates".to_owned(),
        ));
    }
    let mut plain = vec![0_u8; usize::try_from(size).unwrap_or(0)];
    let mut state = key;
    for (index, &byte) in cipher.iter().enumerate() {
        let index = i64::try_from(index).unwrap_or(i64::MAX);
        let cipher_value = u32::from(byte);
        let plain_value = cipher_value ^ (state >> 8);
        if index >= i64::from(skip) {
            let target = usize::try_from(index - i64::from(skip)).unwrap_or(usize::MAX);
            if let Some(slot) = plain.get_mut(target) {
                *slot = plain_value.to_le_bytes()[0];
            }
        }
        state = (cipher_value + state)
            .wrapping_mul(52845)
            .wrapping_add(22719)
            & 0xFFFF;
    }
    Ok(plain)
}

/// The token reader `Type1Parser`'s methods share.
struct Parser {
    /// `lexer`.
    lexer: Lexer,
    /// Cumulative decrypted bytes across `Subrs` and `CharStrings`.
    decrypted_bytes: i64,
}

impl Parser {
    /// `read(kind)`.
    fn read(&mut self, kind: Kind) -> PdfResult<Token> {
        match self.lexer.next_token()? {
            Some(token) if token.kind == kind => Ok(token),
            token => io(format!("Found {token:?} but expected {kind:?}")),
        }
    }

    /// `read(kind).getText()` (a charstring has none, which is null).
    fn read_text(&mut self, kind: Kind) -> PdfResult<String> {
        self.read(kind)?
            .text
            .ok_or_else(|| PdfError::Runtime("NullPointerException: no token text".to_owned()))
    }

    /// `read(kind, name)`.
    fn read_named(&mut self, kind: Kind, name: &str) -> PdfResult<()> {
        let token = self.read(kind)?;
        if token.is(name) {
            return Ok(());
        }
        io(format!("Found {token:?} but expected {name}"))
    }

    /// `readMaybe(kind, name)`.
    fn read_maybe(&mut self, kind: Kind, name: &str) -> PdfResult<Option<Token>> {
        if self.peek_is(kind, name) {
            return self.lexer.next_token();
        }
        Ok(None)
    }

    /// `peekKind(kind) && peekToken().getText().equals(name)`.
    fn peek_is(&self, kind: Kind, name: &str) -> bool {
        self.lexer
            .peek_token()
            .is_some_and(|token| token.kind == kind && token.is(name))
    }

    /// `readEncoding()`.
    fn read_encoding(&mut self) -> PdfResult<ProgramEncoding> {
        if self.lexer.peek_kind(Kind::Name) {
            let name = self.lexer.next_token()?.and_then(|token| token.text);
            if name.as_deref() != Some("StandardEncoding") {
                return io(format!("Unknown encoding: {name:?}"));
            }
            self.read_maybe(Kind::Name, "readonly")?;
            self.read_named(Kind::Name, "def")?;
            return Ok(ProgramEncoding::Standard);
        }
        self.read(Kind::Integer)?.int_value()?;
        self.read_maybe(Kind::Name, "array")?;
        while !(self.peek_is(Kind::Name, "dup")
            || self.peek_is(Kind::Name, "readonly")
            || self.peek_is(Kind::Name, "def"))
        {
            if self.lexer.next_token()?.is_none() {
                return io("Incomplete data while reading encoding of type 1 font");
            }
        }
        let mut names = HashMap::new();
        let mut order = Vec::new();
        while self.peek_is(Kind::Name, "dup") {
            self.read_named(Kind::Name, "dup")?;
            let code = self.read(Kind::Integer)?.int_value()?;
            let name = self.read_text(Kind::Literal)?;
            self.read_named(Kind::Name, "put")?;
            if names.insert(code, name).is_none() {
                order.push(code);
            }
        }
        let encoding = built_in_order(&names, &order);
        self.read_maybe(Kind::Name, "readonly")?;
        self.read_named(Kind::Name, "def")?;
        Ok(encoding)
    }

    /// `readSimpleDict()`: the entries in the order read (a repeated key
    /// keeps its first place and takes the last value).
    fn read_simple_dictionary(&mut self) -> PdfResult<Vec<(String, Vec<Token>)>> {
        let mut dictionary: Vec<(String, Vec<Token>)> = Vec::new();
        let length = self.read(Kind::Integer)?.int_value()?;
        self.read_named(Kind::Name, "dict")?;
        self.read_maybe(Kind::Name, "dup")?;
        if self.read_maybe(Kind::Name, "def")?.is_some() {
            return Ok(dictionary);
        }
        self.read_named(Kind::Name, "begin")?;
        let mut slots: HashMap<String, usize> = HashMap::new();
        for _ in 0..length {
            if self.lexer.peek_token().is_none() {
                break;
            }
            if self.lexer.peek_kind(Kind::Name) && !self.peek_is(Kind::Name, "end") {
                self.read(Kind::Name)?;
            }
            if self.lexer.peek_token().is_none() || self.peek_is(Kind::Name, "end") {
                break;
            }
            let key = self.read_text(Kind::Literal)?;
            let value = self.read_dictionary_value()?;
            if let Some(&slot) = slots.get(&key) {
                dictionary[slot].1 = value;
            } else {
                let slot = dictionary.len();
                slots.insert(key.clone(), slot);
                dictionary.push((key, value));
            }
        }
        self.read_named(Kind::Name, "end")?;
        self.read_maybe(Kind::Name, "readonly")?;
        self.read_named(Kind::Name, "def")?;
        Ok(dictionary)
    }

    /// `readDictValue()`.
    fn read_dictionary_value(&mut self) -> PdfResult<Vec<Token>> {
        let value = self.read_value()?;
        self.read_def()?;
        Ok(value)
    }

    /// `readValue()`.
    fn read_value(&mut self) -> PdfResult<Vec<Token>> {
        self.read_value_with_depth(0)
    }

    /// `readValue()` with wrapper recursion depth tracking.
    fn read_value_with_depth(&mut self, depth: usize) -> PdfResult<Vec<Token>> {
        if depth >= MAX_WRAPPER_DEPTH {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::StackDepth,
                "Type 1 PostScript wrapper nested deeper than limit".to_owned(),
            ));
        }
        let mut value = Vec::new();
        let token = self.lexer.next_token()?;
        let Some(token) = token.filter(|_| self.lexer.peek_token().is_some()) else {
            return Ok(value);
        };
        let kind = token.kind;
        value.push(token);
        match kind {
            Kind::StartArray => {
                let mut open = 1;
                loop {
                    if self.lexer.peek_token().is_none() {
                        return Ok(value);
                    }
                    if self.lexer.peek_kind(Kind::StartArray) {
                        open += 1;
                    }
                    let Some(token) = self.lexer.next_token()? else {
                        return Ok(value);
                    };
                    let end = token.kind == Kind::EndArray;
                    value.push(token);
                    if end {
                        open -= 1;
                        if open == 0 {
                            break;
                        }
                    }
                }
            }
            Kind::StartProc => value.extend(self.read_proc()?),
            Kind::StartDictionary => {
                self.read(Kind::EndDictionary)?;
                return Ok(value);
            }
            _ => {}
        }
        self.read_post_script_wrapper(&mut value, depth)?;
        Ok(value)
    }

    /// `readPostScriptWrapper(value)`: the `systemdict /internaldict known
    /// {…} {…} ifelse {pop <value>} if` wrapper some fonts put around a
    /// value.
    fn read_post_script_wrapper(&mut self, value: &mut Vec<Token>, depth: usize) -> PdfResult<()> {
        let Some(token) = self.lexer.peek_token() else {
            return io("Missing start token for the system dictionary");
        };
        if token.is("systemdict") {
            self.read_named(Kind::Name, "systemdict")?;
            self.read_named(Kind::Literal, "internaldict")?;
            self.read_named(Kind::Name, "known")?;
            self.read(Kind::StartProc)?;
            self.read_proc_void()?;
            self.read(Kind::StartProc)?;
            self.read_proc_void()?;
            self.read_named(Kind::Name, "ifelse")?;
            self.read(Kind::StartProc)?;
            self.read_named(Kind::Name, "pop")?;
            value.clear();
            let inner = self.read_value_with_depth(depth + 1)?;
            value.extend(inner);
            self.read(Kind::EndProc)?;
            self.read_named(Kind::Name, "if")?;
        }
        Ok(())
    }

    /// `readProc()`: the tokens up to the matching `}` (and an
    /// `executeonly`).
    fn read_proc(&mut self) -> PdfResult<Vec<Token>> {
        let mut value = Vec::new();
        let mut open = 1;
        loop {
            if self.lexer.peek_token().is_none() {
                return io("Malformed procedure: missing token");
            }
            if self.lexer.peek_kind(Kind::StartProc) {
                open += 1;
            }
            let Some(token) = self.lexer.next_token()? else {
                return io("Malformed procedure: missing token");
            };
            let end = token.kind == Kind::EndProc;
            value.push(token);
            if end {
                open -= 1;
                if open == 0 {
                    break;
                }
            }
        }
        if let Some(token) = self.read_maybe(Kind::Name, "executeonly")? {
            value.push(token);
        }
        Ok(value)
    }

    /// `readProcVoid()`.
    fn read_proc_void(&mut self) -> PdfResult<()> {
        self.read_proc().map(|_| ())
    }

    /// The `/ND`, `/NP` and `/RD` procedure definitions of the `Private`
    /// dictionary.
    fn read_procedure_definition(&mut self, key: &str) -> PdfResult<()> {
        self.read(Kind::StartProc)?;
        if key == "RD" {
            self.read_proc_void()?;
            self.read_maybe(Kind::Name, "bind")?;
        } else {
            self.read_maybe(Kind::Name, "noaccess")?;
            if key == "ND" {
                self.read_named(Kind::Name, "def")?;
            } else {
                self.read(Kind::Name)?;
            }
            self.read(Kind::EndProc)?;
        }
        self.read_maybe(Kind::Name, "executeonly")?;
        self.read_maybe(Kind::Name, "readonly")?;
        self.read_named(Kind::Name, "def")
    }

    /// Decrypts a `Subrs` or `CharStrings` entry against the cumulative
    /// [`DECRYPTED_LIMIT`].
    fn decrypt_entry(&mut self, data: &[u8], length_iv: i32) -> PdfResult<Vec<u8>> {
        decrypt_with_total(data, CHAR_STRING_KEY, length_iv, &mut self.decrypted_bytes)
    }

    /// `readSubrs(lenIV)`.
    fn read_subrs(&mut self, font: &mut Type1Program, length_iv: i32) -> PdfResult<()> {
        let length = self.read(Kind::Integer)?.int_value()?;
        if length > SUBRS_LIMIT {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::Heap,
                "a Subrs array larger than the port allocates".to_owned(),
            ));
        }
        let size = usize::try_from(length).unwrap_or(0);
        font.subrs.size += size;
        self.read_named(Kind::Name, "array")?;
        for _ in 0..length {
            if self.lexer.peek_token().is_none() || !self.peek_is(Kind::Name, "dup") {
                break;
            }
            self.read_named(Kind::Name, "dup")?;
            let index = self.read(Kind::Integer)?.int_value()?;
            self.read(Kind::Integer)?;
            let data = self.read(Kind::CharString)?.data;
            if let Ok(index) = usize::try_from(index) {
                if index < font.subrs.size {
                    let decrypted = self.decrypt_entry(&data, length_iv)?;
                    font.subrs.entries.insert(index, decrypted);
                }
            } else {
                // `subrs.set(j, decrypt(…))`: the argument first, then the
                // index check.
                self.decrypt_entry(&data, length_iv)?;
                return Err(PdfError::Runtime(format!(
                    "IndexOutOfBoundsException: Index {index} out of bounds"
                )));
            }
            self.read_put()?;
        }
        self.read_def()
    }

    /// `readOtherSubrs()`: skipped.
    fn read_other_subrs(&mut self) -> PdfResult<()> {
        if self.lexer.peek_token().is_none() {
            return io("Missing start token of OtherSubrs procedure");
        }
        if self.lexer.peek_kind(Kind::StartArray) {
            self.read_value()?;
            return self.read_def();
        }
        let length = self.read(Kind::Integer)?.int_value()?;
        self.read_named(Kind::Name, "array")?;
        for _ in 0..length {
            self.read_named(Kind::Name, "dup")?;
            self.read(Kind::Integer)?;
            self.read_value()?;
            self.read_put()?;
        }
        self.read_def()
    }

    /// `readCharStrings(lenIV)`.
    fn read_char_strings(&mut self, font: &mut Type1Program, length_iv: i32) -> PdfResult<()> {
        let length = self.read(Kind::Integer)?.int_value()?;
        self.read_named(Kind::Name, "dict")?;
        self.read_named(Kind::Name, "dup")?;
        self.read_named(Kind::Name, "begin")?;
        for _ in 0..length {
            if self.lexer.peek_token().is_none() || self.peek_is(Kind::Name, "end") {
                break;
            }
            let name = self.read_text(Kind::Literal)?;
            self.read(Kind::Integer)?;
            let data = self.read(Kind::CharString)?.data;
            let decrypted = self.decrypt_entry(&data, length_iv)?;
            font.char_strings.insert(name, decrypted);
            self.read_def()?;
        }
        self.read_named(Kind::Name, "end")
    }

    /// `readDef()`: `def`, `ND`, `|-` or `noaccess def` (after `readonly`
    /// and `noaccess`).
    fn read_def(&mut self) -> PdfResult<()> {
        self.read_maybe(Kind::Name, "readonly")?;
        self.read_maybe(Kind::Name, "noaccess")?;
        let mut token = self.read(Kind::Name)?;
        if token.is("ND") || token.is("|-") {
            return Ok(());
        }
        if token.is("noaccess") {
            token = self.read(Kind::Name)?;
        }
        if token.is("def") {
            return Ok(());
        }
        io(format!("Found {token:?} but expected ND"))
    }

    /// `readPut()`: `put`, `NP`, `|` or `noaccess put` (after `readonly`).
    fn read_put(&mut self) -> PdfResult<()> {
        self.read_maybe(Kind::Name, "readonly")?;
        let mut token = self.read(Kind::Name)?;
        if token.is("NP") || token.is("|") {
            return Ok(());
        }
        if token.is("noaccess") {
            token = self.read(Kind::Name)?;
        }
        if token.is("put") {
            return Ok(());
        }
        io(format!("Found {token:?} but expected NP"))
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::{EEXEC_KEY, parse};
    use crate::tika::Undecidable;
    use crate::tika::pdf::cos::PdfError;

    fn eexec_hex(plain: &[u8]) -> Vec<u8> {
        let mut state = EEXEC_KEY;
        let mut hex = String::new();
        for &byte in [0_u8; 4].iter().chain(plain.iter()) {
            let cipher = (u32::from(byte) ^ (state >> 8)) & 0xFF;
            state = (cipher + state).wrapping_mul(52845).wrapping_add(22719) & 0xFFFF;
            write!(hex, "{cipher:02X}").unwrap();
        }
        hex.into_bytes()
    }

    #[test]
    fn nested_systemdict_wrappers_hit_stack_depth() {
        let mut ascii = b"%!FontType1-1.0\n1 dict dup begin\n/FontType 0 ".to_vec();
        for _ in 0..270 {
            ascii.extend_from_slice(b"systemdict /internaldict known {} {} ifelse {pop 0 ");
        }
        for _ in 0..270 {
            ascii.extend_from_slice(b"} if ");
        }
        ascii.extend_from_slice(b"def\nend\ncurrentfile eexec\n");
        let err = parse(ascii, &[]).unwrap_err();
        assert!(
            matches!(err, PdfError::Undecidable(Undecidable::StackDepth, _)),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn negative_len_iv_across_subrs_and_charstrings_hits_cumulative_limit() {
        let ascii = b"%!FontType1-1.0\n0 dict dup begin\nend\ncurrentfile eexec\n".to_vec();
        let binary = eexec_hex(
            b"/Private 2 dict dup begin /lenIV -35000000 def /Subrs 1 array dup 0 1 RD X put def end /CharStrings 1 dict dup begin /a 1 RD X def end",
        );
        let err = parse(ascii, &binary).unwrap_err();
        assert!(
            matches!(err, PdfError::Undecidable(Undecidable::Heap, _)),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn large_font_info_dictionary_preserves_order_and_overwrites_in_linear_time() {
        use super::{Lexer, Parser};

        let mut dict = String::from("50003 dict dup begin\n/ItalicAngle (bad) def\n");
        for index in 0..50_000 {
            writeln!(dict, "/k{index} {index} def").unwrap();
        }
        dict.push_str("/ItalicAngle 12.5 def\n/k0 999999 def\nend readonly def\n");

        let mut parser = Parser {
            lexer: Lexer::new(dict.as_bytes().to_vec()).unwrap(),
            decrypted_bytes: 0,
        };
        let entries = parser.read_simple_dictionary().unwrap();
        assert_eq!(entries.len(), 50_001);
        assert_eq!(entries[0].0, "ItalicAngle");
        assert_eq!(
            entries[0].1[0].float_value().unwrap().to_bits(),
            12.5_f32.to_bits()
        );
        assert_eq!(entries[1].0, "k0");
        assert_eq!(entries[1].1[0].int_value().unwrap(), 999_999);
        assert_eq!(entries[50_000].0, "k49999");
        assert_eq!(entries[50_000].1[0].int_value().unwrap(), 49_999);

        // Also parse through full Type 1 ASCII segment with /FontInfo.
        let mut ascii = b"%!FontType1-1.0\n1 dict dup begin\n/FontInfo ".to_vec();
        ascii.extend_from_slice(dict.as_bytes());
        ascii.extend_from_slice(b"end\ncurrentfile eexec\n");
        parse(ascii, &[]).unwrap();
    }
}
