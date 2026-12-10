//! fontbox 2.0.35's `org.apache.fontbox.afm.AFMParser`, as far as
//! `AdobeFontMetricParser` reads its result: whether the parse throws, the
//! names, the comments, the version and underline thickness, and each
//! character's `WX`.
//!
//! The tokenizer reads one byte at a time: whitespace is space, tab, CR
//! and LF; a token or line always holds at least one `char`, the end of
//! the stream becoming U+FFFF (`(char) -1`), which no keyword equals — so
//! every truncated file ends in "Unknown AFM key". Every exception the
//! parse can throw (`IOException`, `NumberFormatException`,
//! `NoSuchElementException`, `IllegalArgumentException` for a negative
//! count) makes Oak index `TextExtractionError`, so they are one failure
//! here. A huge `StartCharMetrics` count is apart: `new ArrayList(count)`
//! throws `OutOfMemoryError` — an `Error`, which escapes a container's
//! parse where an exception does not — past the JVM's array limit, and
//! below it whatever the heap decides.

use crate::tika::javanum::{parse_float, parse_int};

/// A Java `String` of the parser's `(char) byte`s.
pub(super) type JavaString = Vec<u16>;

/// What `FontMetrics` holds that the Tika parser reads.
#[derive(Debug, Default)]
pub(super) struct FontMetrics {
    pub(super) afm_version: f32,
    pub(super) font_name: Option<JavaString>,
    pub(super) full_name: Option<JavaString>,
    pub(super) family_name: Option<JavaString>,
    pub(super) weight: Option<JavaString>,
    pub(super) font_version: Option<JavaString>,
    pub(super) notice: Option<JavaString>,
    pub(super) underline_thickness: f32,
    pub(super) comments: Vec<JavaString>,
    pub(super) widths: Vec<f32>,
}

impl FontMetrics {
    /// `getAverageCharacterWidth`, in `float` arithmetic.
    pub(super) fn average_character_width(&self) -> f32 {
        let mut total = 0.0f32;
        let mut count = 0.0f32;
        for &width in &self.widths {
            if width > 0.0 {
                total += width;
                count += 1.0;
            }
        }
        if total > 0.0 { total / count } else { 0.0 }
    }
}

/// How the parse failed.
pub(super) enum Failure {
    /// An exception (the message is for diagnostics only).
    Thrown(String),
    /// `new ArrayList(count)` past the JVM's array limit: the pinned
    /// image's `HotSpot` refuses `Object[]` lengths of `Integer.MAX_VALUE -
    /// 1` and more whatever its heap.
    ArrayLimit,
    /// `new ArrayList(count)`, an allocation of this many bytes the
    /// JVM's heap decides.
    Heap(u64),
}

type Parsed<T> = Result<T, Failure>;

/// The longest `Object[]` the pinned image's `HotSpot` allocates: longer
/// fails with `OutOfMemoryError: Requested array size exceeds VM limit`
/// (probed: `Integer.MAX_VALUE - 1` and `Integer.MAX_VALUE` do, `- 2` is
/// left to the heap).
const LONGEST_ARRAY: i32 = i32::MAX - 2;

/// The largest allocation taken to succeed in any heap the image may
/// run with (as `midi::smf` takes it); past it the heap decides.
const ALLOCATION_LIMIT: u64 = 64 << 20;

fn fail<T>(message: impl Into<String>) -> Parsed<T> {
    Err(Failure::Thrown(message.into()))
}

/// The byte stream the parser reads.
pub(super) struct Input<'a> {
    content: &'a [u8],
    position: usize,
    asked_past: bool,
}

impl<'a> Input<'a> {
    pub(super) fn new(content: &'a [u8]) -> Self {
        Self {
            content,
            position: 0,
            asked_past: false,
        }
    }

    /// How far the parse read.
    pub(super) fn position(&self) -> usize {
        self.position
    }

    /// Whether a read asked past the end (and got -1).
    pub(super) fn asked_past(&self) -> bool {
        self.asked_past
    }

    /// `input.read()`: the byte, or -1.
    fn read(&mut self) -> i32 {
        if let Some(&byte) = self.content.get(self.position) {
            self.position += 1;
            i32::from(byte)
        } else {
            self.asked_past = true;
            -1
        }
    }

    /// `readString` (`eol` false) or `readLine` (`eol` true).
    fn token(&mut self, eol: bool) -> JavaString {
        let mut next = self.read();
        while is_whitespace(next) {
            next = self.read();
        }
        let mut buffer = vec![as_char(next)];
        next = self.read();
        while next != -1
            && !(if eol {
                is_eol(next)
            } else {
                is_whitespace(next)
            })
        {
            buffer.push(as_char(next));
            next = self.read();
        }
        buffer
    }

    fn read_string(&mut self) -> JavaString {
        self.token(false)
    }

    fn read_line(&mut self) -> JavaString {
        self.token(true)
    }

    fn read_int(&mut self) -> Parsed<i32> {
        let text = self.read_string();
        parse_int(&text, 10).map_or_else(|| fail("NumberFormatException"), Ok)
    }

    fn read_float(&mut self) -> Parsed<f32> {
        let text = self.read_string();
        parse_float(&text).map_or_else(|| fail("NumberFormatException"), Ok)
    }
}

/// `(char) nextByte`: -1 is U+FFFF.
fn as_char(next: i32) -> u16 {
    u16::try_from(next & 0xFFFF).unwrap_or(0xFFFF)
}

fn is_eol(next: i32) -> bool {
    next == 0x0D || next == 0x0A
}

fn is_whitespace(next: i32) -> bool {
    matches!(next, 0x20 | 0x09 | 0x0D | 0x0A)
}

fn is(text: &[u16], keyword: &str) -> bool {
    text.iter().copied().eq(keyword.encode_utf16())
}

/// `java.util.StringTokenizer` over `text` with `delimiters`.
struct Tokenizer<'a> {
    text: &'a [u16],
    position: usize,
    delimiters: &'static [u8],
}

impl<'a> Tokenizer<'a> {
    fn new(text: &'a [u16], delimiters: &'static [u8]) -> Self {
        Self {
            text,
            position: 0,
            delimiters,
        }
    }

    fn is_delimiter(&self, unit: u16) -> bool {
        self.delimiters
            .iter()
            .any(|&delimiter| u16::from(delimiter) == unit)
    }

    fn skip(&mut self) {
        while self.position < self.text.len() && self.is_delimiter(self.text[self.position]) {
            self.position += 1;
        }
    }

    fn has_more_tokens(&mut self) -> bool {
        self.skip();
        self.position < self.text.len()
    }

    /// `nextToken`, or its `NoSuchElementException`.
    fn next_token(&mut self) -> Parsed<&'a [u16]> {
        self.skip();
        if self.position >= self.text.len() {
            return fail("NoSuchElementException");
        }
        let start = self.position;
        while self.position < self.text.len() && !self.is_delimiter(self.text[self.position]) {
            self.position += 1;
        }
        Ok(&self.text[start..self.position])
    }

    fn next_float(&mut self) -> Parsed<f32> {
        let token = self.next_token()?;
        parse_float(token).map_or_else(|| fail("NumberFormatException"), Ok)
    }

    fn next_int(&mut self, radix: u32) -> Parsed<i32> {
        let token = self.next_token()?;
        parse_int(token, radix).map_or_else(|| fail("NumberFormatException"), Ok)
    }

    /// `verifySemicolon`.
    fn semicolon(&mut self) -> Parsed<()> {
        if !self.has_more_tokens() {
            return fail("CharMetrics is missing a semicolon after a command");
        }
        if is(self.next_token()?, ";") {
            Ok(())
        } else {
            fail("Expected semicolon")
        }
    }
}

/// `AFMParser.parse()` (the full data set).
pub(super) fn parse(input: &mut Input<'_>) -> Parsed<FontMetrics> {
    let mut metrics = FontMetrics::default();
    if !is(&input.read_string(), "StartFontMetrics") {
        return fail("The AFM file should start with StartFontMetrics");
    }
    metrics.afm_version = input.read_float()?;
    loop {
        let command = input.read_string();
        let command = String::from_utf16_lossy(&command);
        match command.as_str() {
            "EndFontMetrics" => return Ok(metrics),
            "FontName" => metrics.font_name = Some(input.read_line()),
            "FullName" => metrics.full_name = Some(input.read_line()),
            "FamilyName" => metrics.family_name = Some(input.read_line()),
            "Weight" => metrics.weight = Some(input.read_line()),
            "Version" => metrics.font_version = Some(input.read_line()),
            "Notice" => metrics.notice = Some(input.read_line()),
            "EncodingScheme" | "CharacterSet" => {
                input.read_line();
            }
            "Comment" => metrics.comments.push(input.read_line()),
            "MappingScheme" | "EscChar" | "Characters" => {
                input.read_int()?;
            }
            "IsBaseFont" | "IsFixedV" | "IsFixedPitch" => {
                // `Boolean.parseBoolean` accepts anything.
                input.read_string();
            }
            "FontBBox" => {
                for _ in 0..4 {
                    input.read_float()?;
                }
            }
            "VVector" | "CharWidth" => {
                input.read_float()?;
                input.read_float()?;
            }
            "CapHeight" | "XHeight" | "Ascender" | "Descender" | "StdHW" | "StdVW"
            | "UnderlinePosition" | "ItalicAngle" => {
                input.read_float()?;
            }
            "UnderlineThickness" => metrics.underline_thickness = input.read_float()?,
            "StartCharMetrics" => {
                let count = input.read_int()?;
                if count < 0 {
                    return fail("IllegalArgumentException: Illegal Capacity");
                }
                // `new ArrayList(count)`: an `Object[count]` of compressed
                // references, before any metric is read.
                if count > LONGEST_ARRAY {
                    return Err(Failure::ArrayLimit);
                }
                let bytes = 16 + 4 * u64::from(count.unsigned_abs());
                if bytes > ALLOCATION_LIMIT {
                    return Err(Failure::Heap(bytes));
                }
                let mut widths = Vec::new();
                for _ in 0..count {
                    widths.push(char_metric(input)?);
                }
                if !is(&input.read_string(), "EndCharMetrics") {
                    return fail("Expected EndCharMetrics");
                }
                metrics.widths = widths;
            }
            "StartComposites" => {
                let count = input.read_int()?;
                for _ in 0..count {
                    composite(input)?;
                }
                if !is(&input.read_string(), "EndComposites") {
                    return fail("Expected EndComposites");
                }
            }
            "StartKernData" => kern_data(input)?,
            _ => return fail(format!("Unknown AFM key '{command}'")),
        }
    }
}

/// `parseCharMetric`: the metric's `WX` (0 when it has none).
fn char_metric(input: &mut Input<'_>) -> Parsed<f32> {
    let line = input.read_line();
    let mut tokens = Tokenizer::new(&line, b" \t\n\r\x0c");
    let mut wx = 0.0;
    while tokens.has_more_tokens() {
        let command = String::from_utf16_lossy(tokens.next_token()?);
        match command.as_str() {
            "C" => {
                tokens.next_int(10)?;
            }
            "CH" => {
                tokens.next_int(16)?;
            }
            "WX" => wx = tokens.next_float()?,
            "N" => {
                tokens.next_token()?;
            }
            "B" => {
                for _ in 0..4 {
                    tokens.next_float()?;
                }
            }
            "L" => {
                tokens.next_token()?;
                tokens.next_token()?;
            }
            "W0X" | "W1X" | "WY" | "W0Y" | "W1Y" => {
                tokens.next_float()?;
            }
            "W" | "W0" | "W1" | "VV" => {
                tokens.next_float()?;
                tokens.next_float()?;
            }
            _ => return fail(format!("Unknown CharMetrics command '{command}'")),
        }
        tokens.semicolon()?;
    }
    Ok(wx)
}

/// `parseComposite`.
fn composite(input: &mut Input<'_>) -> Parsed<()> {
    let line = input.read_line();
    let mut tokens = Tokenizer::new(&line, b" ;");
    if !is(tokens.next_token()?, "CC") {
        return fail("Expected CC");
    }
    tokens.next_token()?;
    let parts = tokens.next_int(10)?;
    for _ in 0..parts {
        if !is(tokens.next_token()?, "PCC") {
            return fail("Expected PCC");
        }
        tokens.next_token()?;
        tokens.next_int(10)?;
        tokens.next_int(10)?;
    }
    Ok(())
}

/// `parseKernData`.
fn kern_data(input: &mut Input<'_>) -> Parsed<()> {
    loop {
        let command = String::from_utf16_lossy(&input.read_string());
        match command.as_str() {
            "EndKernData" => return Ok(()),
            "StartTrackKern" => {
                let count = input.read_int()?;
                for _ in 0..count {
                    input.read_int()?;
                    for _ in 0..4 {
                        input.read_float()?;
                    }
                }
                if !is(&input.read_string(), "EndTrackKern") {
                    return fail("Expected EndTrackKern");
                }
            }
            "StartKernPairs" | "StartKernPairs0" | "StartKernPairs1" => {
                let count = input.read_int()?;
                for _ in 0..count {
                    kern_pair(input)?;
                }
                if !is(&input.read_string(), "EndKernPairs") {
                    return fail("Expected EndKernPairs");
                }
            }
            _ => return fail(format!("Unknown kerning data type '{command}'")),
        }
    }
}

/// `parseKernPair`.
fn kern_pair(input: &mut Input<'_>) -> Parsed<()> {
    let command = String::from_utf16_lossy(&input.read_string());
    match command.as_str() {
        "KP" | "KPX" | "KPY" => {
            input.read_string();
            input.read_string();
            input.read_float()?;
            if command == "KP" {
                input.read_float()?;
            }
        }
        "KPH" => {
            hex_to_string(&input.read_string())?;
            hex_to_string(&input.read_string())?;
            input.read_float()?;
            input.read_float()?;
        }
        _ => return fail("Error expected kern pair command"),
    }
    Ok(())
}

/// `hexToString`'s checks: `<…>` around pairs of hex digits.
fn hex_to_string(text: &[u16]) -> Parsed<()> {
    if text.len() < 2 {
        return fail("Expected hex string of length >= 2");
    }
    if text[0] != u16::from(b'<') || text[text.len() - 1] != u16::from(b'>') {
        return fail("String should be enclosed by angle brackets");
    }
    let inner = &text[1..text.len() - 1];
    let mut index = 0;
    while index < inner.len() {
        // `hexString.charAt(i + 1)` past the end throws.
        let Some(pair) = inner.get(index..index + 2) else {
            return fail("StringIndexOutOfBoundsException");
        };
        parse_int(pair, 16).map_or_else(|| fail("NumberFormatException"), |_| Ok(()))?;
        index += 2;
    }
    Ok(())
}
