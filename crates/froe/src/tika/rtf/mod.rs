//! Tika 1.28.5's `RTFParser`: the shallow RTF tokenizer of
//! `org.apache.tika.parser.rtf.TextExtractor`.
//!
//! The extractor reads the document byte by byte through a
//! `PushbackInputStream` of two bytes, keeps a stack of group states, and
//! buffers text either as bytes in the current font's charset (plain
//! characters and `\'hh` escapes), decoded when something forces a push,
//! or as UTF-16 units (`\u` escapes and the special-character control
//! words). Everything up to the first paragraph-ish control word is the
//! header, whose text only feeds `\info` metadata. Paragraphs, lists,
//! bold, italic and hyperlinks become XHTML elements, and so the newlines
//! `XHTMLContentHandler` writes after block elements.
//!
//! The port keeps Tika's quirks, since the text depends on them: `\b1`
//! ends bold like `\b0`, `PushbackInputStream.unread(-1)` pushes back the
//! byte `0xFF`, control-word parameters wrap like Java `int`s, and buffered
//! bytes are kept or dropped by the group state current when they are
//! pushed rather than when they were read.

mod codepages;
mod control;
mod embedded;
mod paragraph;
mod reader;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use codepages::{
    ansi_code_page as ansi_code_page_name, font_charset as font_charset_name,
};

use super::Options;
use super::metadata::{Property, PropertyTypeError};
use super::sink::{Document, Halt, Step};
use embedded::Embedded;
use reader::Reader;
use std::rc::Rc;

/// Parses `content` as RTF into `document`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, options: Options<'_>) -> Step {
    // `RTFParser.parse` sets the type before anything else.
    document
        .metadata
        .set_name("Content-Type", "application/rtf");
    let mut extractor = Extractor::new(content, document, options);
    extractor.extract()
}

/// `GroupState`: what an RTF group `{…}` carries.
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors TextExtractor's GroupState fields one to one"
)]
#[derive(Clone, Debug, Default)]
struct GroupState {
    depth: usize,
    bold: bool,
    italic: bool,
    /// Skipping the group's text, as after `\*`.
    ignore: bool,
    /// `\ucN`, 1 until set.
    unicode_skip: i32,
    list: i32,
    list_level: i32,
    font_charset: Option<&'static str>,
    object_data: bool,
    /// 1 in the `\pict` group itself, deeper in its subgroups.
    picture_depth: usize,
    shape_property: bool,
    shape_name: bool,
    shape_value: bool,
    object: bool,
    annotation: bool,
}

impl GroupState {
    /// The root state.
    fn root() -> Self {
        Self {
            unicode_skip: 1,
            ..Self::default()
        }
    }

    /// The state of a group opened inside `self`; object, shape and
    /// annotation flags are not inherited.
    fn child(&self) -> Self {
        Self {
            depth: self.depth + 1,
            bold: self.bold,
            italic: self.italic,
            ignore: self.ignore,
            unicode_skip: self.unicode_skip,
            list: self.list,
            list_level: self.list_level,
            font_charset: self.font_charset,
            picture_depth: if self.picture_depth > 0 {
                self.picture_depth + 1
            } else {
                0
            },
            ..Self::default()
        }
    }
}

/// `ListDescriptor`: one list of the list or list override table.
#[derive(Clone, Debug, Default)]
struct ListDescriptor {
    number_type: [i32; 9],
}

/// `ListDescriptor.NUMBER_TYPE_BULLET`.
const NUMBER_TYPE_BULLET: i32 = 23;

/// Where the extractor is in the font table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FontTable {
    NotSeen,
    Inside,
    Done,
}

/// Which list table `\list` entries go to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ListTableKind {
    Lists,
    Overrides,
}

/// `TextExtractor`'s state.
struct Extractor<'d, 'm, 'c> {
    document: &'d mut Document<'m>,
    reader: Reader<'c>,
    options: Options<'c>,
    group: GroupState,
    groups: Vec<GroupState>,
    in_header: bool,
    /// Header text collected for metadata and field instructions.
    pending_buffer: Vec<u16>,
    pending_bytes: Vec<u8>,
    pending_chars: Vec<u16>,
    control_word: Vec<u8>,
    /// The `\u` shadow: how many ANSI characters still to skip.
    ansi_skip: i32,
    global_charset: &'static str,
    global_default_font: i32,
    current_font: i32,
    font_charsets: std::collections::HashMap<i32, &'static str>,
    font_table: FontTable,
    font_table_depth: usize,
    next_metadata: Option<Property>,
    in_paragraph: bool,
    /// 0 outside a field, 1 in its instruction, 2 with a hyperlink
    /// pending, 3 inside the hyperlink's result.
    field_state: u8,
    pending_list_end: i32,
    lists: Vec<ListDescriptor>,
    list_table: std::collections::HashMap<i32, usize>,
    list_override_table: std::collections::HashMap<i32, usize>,
    current_list_table: Option<ListTableKind>,
    current_list: Option<usize>,
    list_table_level: i32,
    /// `upr` destination state: -1 outside, 0 seen, 1 in its first group.
    upr_state: i8,
    paragraph_stack: Vec<&'static str>,
    embedded: Embedded,
}

/// `TextExtractor.maxStackSize`.
const MAXIMUM_PARAGRAPH_STACK: usize = 1000;

impl<'d, 'm, 'c> Extractor<'d, 'm, 'c> {
    fn new(content: &'c [u8], document: &'d mut Document<'m>, options: Options<'c>) -> Self {
        let past_end = Rc::clone(&document.input.past_end);
        Self {
            document,
            reader: Reader::new(content, past_end),
            options,
            group: GroupState::root(),
            groups: Vec::new(),
            in_header: true,
            pending_buffer: Vec::new(),
            pending_bytes: Vec::new(),
            pending_chars: Vec::new(),
            control_word: Vec::new(),
            ansi_skip: 0,
            global_charset: codepages::WINDOWS_1252,
            global_default_font: -1,
            current_font: -1,
            font_charsets: std::collections::HashMap::new(),
            font_table: FontTable::NotSeen,
            font_table_depth: 0,
            next_metadata: None,
            in_paragraph: false,
            field_state: 0,
            pending_list_end: 0,
            lists: Vec::new(),
            list_table: std::collections::HashMap::new(),
            list_override_table: std::collections::HashMap::new(),
            current_list_table: None,
            current_list: None,
            list_table_level: -1,
            upr_state: -1,
            paragraph_stack: Vec::new(),
            embedded: Embedded::default(),
        }
    }

    /// `extract(PushbackInputStream)`.
    fn extract(&mut self) -> Step {
        loop {
            let byte = self.read();
            match byte {
                -1 => break,
                0x5C => self.parse_control_token()?,
                0x7B => {
                    self.push_text()?;
                    self.process_group_start();
                }
                0x7D => {
                    self.push_text()?;
                    self.process_group_end()?;
                    if self.groups.is_empty() {
                        break;
                    }
                }
                _ if self.group.object_data || self.group.picture_depth == 1 => {
                    self.embedded.write_hex_char(byte);
                }
                _ if byte != 0x0D
                    && byte != 0x0A
                    && (!self.group.ignore
                        || self.next_metadata.is_some()
                        || self.group.shape_name
                        || self.group.shape_value) =>
                {
                    if self.ansi_skip == 0 {
                        self.add_output_byte(byte as u8)?;
                    } else {
                        self.ansi_skip = self.ansi_skip.wrapping_sub(1);
                    }
                }
                _ => {}
            }
        }
        self.end_paragraph(false)?;
        while let Some(tag) = self.paragraph_stack.pop() {
            self.document.end(tag)?;
        }
        self.document.end_document()
    }

    /// Reads one byte, keeping the count `SecureContentHandler` weighs.
    fn read(&mut self) -> i32 {
        let byte = self.reader.read();
        self.document.bytes_read = self.reader.consumed();
        byte
    }

    /// `parseControlToken`.
    fn parse_control_token(&mut self) -> Step {
        let byte = self.read();
        match byte {
            0x27 => self.parse_hex_char(),
            _ if is_alphabetic(byte) => self.parse_control_word(byte as u8),
            0x7B | 0x7D | 0x5C | 0x0D | 0x0A => self.add_output_byte(byte as u8),
            -1 => Ok(()),
            _ => self.process_control_symbol(byte as u8),
        }
    }

    /// `parseHexChar`: `\'hh`.
    fn parse_hex_char(&mut self) -> Step {
        let high = self.read();
        let Some(high_value) = hex_value(high) else {
            self.reader.unread(high);
            return Ok(());
        };
        let low = self.read();
        let Some(low_value) = hex_value(low) else {
            self.reader.unread(low);
            return Ok(());
        };
        if self.ansi_skip == 0 {
            self.add_output_byte(high_value * 16 + low_value)
        } else {
            self.ansi_skip = self.ansi_skip.wrapping_sub(1);
            Ok(())
        }
    }

    /// `parseControlWord`: the letters, an optional signed parameter that
    /// wraps like a Java `int`, and one consumed space.
    fn parse_control_word(&mut self, first: u8) -> Step {
        self.control_word.clear();
        self.control_word.push(first);
        let mut byte = self.read();
        while is_alphabetic(byte) {
            self.control_word.push(byte as u8);
            byte = self.read();
        }
        let mut has_parameter = false;
        let mut negative = false;
        if byte == i32::from(b'-') {
            negative = true;
            has_parameter = true;
            byte = self.read();
        }
        let mut parameter: i32 = 0;
        while (i32::from(b'0')..=i32::from(b'9')).contains(&byte) {
            parameter = parameter
                .wrapping_mul(10)
                .wrapping_add(byte - i32::from(b'0'));
            has_parameter = true;
            byte = self.read();
        }
        if byte != i32::from(b' ') {
            self.reader.unread(byte);
        }
        if has_parameter {
            if negative {
                parameter = parameter.wrapping_neg();
            }
            self.process_control_word_with_parameter(parameter)
        } else {
            self.process_control_word()
        }
    }

    /// `processControlSymbol`.
    fn process_control_symbol(&mut self, symbol: u8) -> Step {
        match symbol {
            b'~' => self.add_output_char(0x00A0),
            b'-' => self.add_output_char(0x00AD),
            b'_' => self.add_output_char(0x2011),
            _ => Ok(()),
        }
    }

    /// Whether the control word being processed is `name`.
    fn is(&self, name: &str) -> bool {
        self.control_word == name.as_bytes()
    }

    /// `addOutputByte`: buffers a byte in the current charset.
    fn add_output_byte(&mut self, byte: u8) -> Step {
        if !self.pending_chars.is_empty() {
            self.push_chars()?;
        }
        if self.group.picture_depth > 0 {
            // `writeMetadataChar((char) b)`: the picture's own properties.
            self.embedded.write_metadata_char(u16::from(byte));
            return Ok(());
        }
        self.pending_bytes.push(byte);
        Ok(())
    }

    /// `addOutputChar`: buffers a UTF-16 unit.
    fn add_output_char(&mut self, unit: u16) -> Step {
        if !self.pending_bytes.is_empty() {
            self.push_bytes()?;
        }
        if self.in_header || self.field_state == 1 {
            self.pending_buffer.push(unit);
        } else if self.group.shape_name || self.group.shape_value {
            self.embedded.write_metadata_char(unit);
        } else {
            self.pending_chars.push(unit);
        }
        Ok(())
    }

    /// `pushText`.
    fn push_text(&mut self) -> Step {
        if self.pending_bytes.is_empty() {
            self.push_chars()
        } else {
            self.push_bytes()
        }
    }

    /// `pushChars`.
    fn push_chars(&mut self) -> Step {
        if !self.pending_chars.is_empty() {
            self.lazy_start_paragraph()?;
            let units = std::mem::take(&mut self.pending_chars);
            self.document.characters(&units)?;
        }
        Ok(())
    }

    /// `pushBytes`: decodes the buffered bytes, if the group current now
    /// keeps text.
    fn push_bytes(&mut self) -> Step {
        let bytes = std::mem::take(&mut self.pending_bytes);
        if bytes.is_empty() || (self.group.ignore && self.next_metadata.is_none()) {
            return Ok(());
        }
        let charset = self.charset();
        let units = super::charsets::decode_fixed(charset, &bytes);
        if units.is_empty() {
            return Ok(());
        }
        if self.in_header || self.field_state == 1 {
            self.pending_buffer.extend_from_slice(&units);
            Ok(())
        } else {
            self.lazy_start_paragraph()?;
            self.document.characters(&units)
        }
    }

    /// `getCharset`: the font's, else the default font's out of the
    /// header, else the document's.
    fn charset(&self) -> &'static str {
        if let Some(charset) = self.group.font_charset {
            return charset;
        }
        if self.global_default_font != -1
            && !self.in_header
            && let Some(charset) = self.font_charsets.get(&self.global_default_font)
        {
            return charset;
        }
        self.global_charset
    }

    /// `processGroupStart`.
    fn process_group_start(&mut self) {
        self.ansi_skip = 0;
        let child = self.group.child();
        self.groups.push(std::mem::replace(&mut self.group, child));
        if self.upr_state == 0 {
            self.upr_state = 1;
            self.group.ignore = true;
        }
        let next = self.read();
        if next == i32::from(b'\\') {
            let after = self.read();
            if after == i32::from(b'*') {
                self.group.ignore = true;
            }
            self.reader.unread(after);
        }
        self.reader.unread(next);
    }

    /// Records a metadata value, as `Metadata.add` would.
    fn add_metadata(&mut self, property: &Property, value: &str) -> Step {
        self.document
            .metadata
            .add(property, value)
            .map_err(|PropertyTypeError { name }| {
                Halt::failed(format!("PropertyTypeException: {name}"))
            })
    }
}

/// `isAlpha`, for the `int`s the reader returns.
fn is_alphabetic(byte: i32) -> bool {
    u8::try_from(byte).is_ok_and(|byte| byte.is_ascii_alphabetic())
}

/// `isHexChar` and `hexValue`.
fn hex_value(byte: i32) -> Option<u8> {
    let byte = u8::try_from(byte).ok()?;
    (byte as char).to_digit(16).map(|value| value as u8)
}
