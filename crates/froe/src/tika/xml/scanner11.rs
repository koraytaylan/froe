//! `XML11EntityScanner`: the scanning methods it overrides once the version
//! detector finds an XML 1.1 document. They add `NEL` (U+0085) and `LSEP`
//! (U+2028) as line ends in external entities, test `XML11Char`'s classes
//! (supplementary name characters included, as surrogate pairs) and differ
//! from the XML 1.0 methods in small ways that are kept: `scanData` steps
//! back one character on a partial delimiter, `skipString` reloads as it
//! goes, and `scanLiteral` never resets the whitespace positions.

use super::chars;
use super::chars11;
use super::limits::Limit;
use super::state::{NameType, Parser, QName};
use super::{Error, Result};

/// What [`Parser::name_start11`] found.
enum NameStart {
    /// A name start: scan the rest from the offset.
    Scan,
    /// No name.
    NoName,
    /// A name of this length, cut short by the end of the entity.
    Ended(usize),
}

const LF: i32 = b'\n' as i32;
const CR: i32 = b'\r' as i32;
const NEL: i32 = 0x85;
const LSEP: i32 = 0x2028;

impl Parser<'_, '_> {
    /// `XML11EntityScanner.peekChar()`.
    pub(super) fn peek_char11(&mut self) -> Result<i32> {
        if self.at_end()? {
            self.load(0, true, true)?;
        }
        let entity = self.cur()?;
        let c = i32::from(entity.at(entity.position)?);
        if self.is_external() && (c == CR || c == NEL || c == LSEP) {
            return Ok(LF);
        }
        Ok(c)
    }

    /// `XML11EntityScanner.scanChar(nt)`.
    pub(super) fn scan_char11(&mut self, nt: Option<NameType>) -> Result<i32> {
        if self.at_end()? {
            self.load(0, true, true)?;
        }
        let mut offset = self.cur()?.position;
        let entity = self.cur_mut()?;
        let mut c = i32::from(entity.at(entity.position)?);
        entity.position += 1;
        let mut external = false;
        if c == LF
            || ((c == CR || c == NEL || c == LSEP) && {
                external = self.is_external();
                external
            })
        {
            if self.at_end()? {
                self.invoke_listeners();
                self.cur_mut()?.set(0, c as u16)?;
                self.load(1, true, false)?;
                offset = 0;
            }
            let entity = self.cur_mut()?;
            if c == CR && external && entity.position < entity.count {
                let next = i32::from(entity.at(entity.position)?);
                entity.position += 1;
                if next != LF && next != NEL {
                    entity.position -= 1;
                }
            }
            c = LF;
        }
        if !self.detecting_version {
            let length = self.cur()?.position - offset;
            self.check_entity_limit(nt, length)?;
        }
        Ok(c)
    }

    /// The buffer move of the name loops when a name reaches the buffer's
    /// end: the name so far goes to the start (a buffer twice as large when
    /// it fills the buffer). Its length.
    fn keep_name(&mut self, offset: usize) -> Result<usize> {
        let length = self.cur()?.position - offset;
        self.invoke_listeners();
        let entity = self.cur_mut()?;
        if offset > 0 {
            entity.copy_within(offset, 0, length)?;
        }
        if entity.ch.len() - length < 2 {
            entity.grow(entity.ch.len() * 2, length);
        }
        Ok(length)
    }

    /// `++position == count`.
    fn advance_to_end(&mut self) -> Result<bool> {
        let entity = self.cur_mut()?;
        entity.position += 1;
        Ok(entity.position == entity.count)
    }

    /// `--position`.
    fn step_back(&mut self) -> Result<()> {
        let entity = self.cur_mut()?;
        entity.position = entity
            .position
            .checked_sub(1)
            .ok_or_else(|| Error::Runtime("ArrayIndexOutOfBoundsException: Index -1".into()))?;
        Ok(())
    }

    /// The character at the current position.
    fn current_char(&self) -> Result<i32> {
        let entity = self.cur()?;
        Ok(i32::from(entity.at(entity.position)?))
    }

    /// Whether the character at the current position is a low surrogate
    /// completing `high` into a character `test` accepts.
    fn pair_is(&self, high: i32, test: fn(i32) -> bool) -> Result<bool> {
        let low = self.current_char()?;
        Ok(chars::is_low_surrogate(low) && test(chars11::supplemental(high, low)))
    }

    /// `XML11EntityScanner.scanNmtoken()`.
    pub(super) fn scan_nmtoken11(&mut self) -> Result<Option<String>> {
        if self.at_end()? {
            self.load(0, true, true)?;
        }
        let mut offset = self.cur()?.position;
        loop {
            let ch = self.current_char()?;
            if chars11::is_name(ch) {
                if self.advance_to_end()? {
                    let length = self.keep_name(offset)?;
                    offset = 0;
                    if self.load(length, false, false)? {
                        break;
                    }
                }
            } else if chars11::is_name_high_surrogate(ch) {
                if self.advance_to_end()? {
                    let length = self.keep_name(offset)?;
                    offset = 0;
                    if self.load(length, false, false)? {
                        self.step_back()?;
                        break;
                    }
                }
                if !self.pair_is(ch, chars11::is_name)? {
                    self.step_back()?;
                    break;
                }
                if self.advance_to_end()? {
                    let length = self.keep_name(offset)?;
                    offset = 0;
                    if self.load(length, false, false)? {
                        break;
                    }
                }
            } else {
                break;
            }
        }
        let entity = self.cur()?;
        match entity.position.checked_sub(offset) {
            Some(length) if length > 0 => Ok(Some(String::from_utf16_lossy(
                &entity.slice(offset, length)?,
            ))),
            _ => Ok(None),
        }
    }

    /// The start of `scanName` and `scanQName`: the first character (or
    /// pair) of a name `start` accepts.
    fn name_start11(&mut self, start: fn(i32) -> bool, offset: &mut usize) -> Result<NameStart> {
        let ch = self.ch_at(*offset)?;
        if start(ch) {
            if self.advance_to_end()? {
                self.invoke_listeners();
                self.cur_mut()?.set(0, ch as u16)?;
                *offset = 0;
                if self.load(1, false, false)? {
                    return Ok(NameStart::Ended(1));
                }
            }
            return Ok(NameStart::Scan);
        }
        if !chars11::is_name_high_surrogate(ch) {
            return Ok(NameStart::NoName);
        }
        if self.advance_to_end()? {
            self.invoke_listeners();
            self.cur_mut()?.set(0, ch as u16)?;
            *offset = 0;
            if self.load(1, false, false)? {
                self.step_back()?;
                return Ok(NameStart::NoName);
            }
        }
        let ch2 = self.current_char()?;
        if !self.pair_is(ch, start)? {
            self.step_back()?;
            return Ok(NameStart::NoName);
        }
        if self.advance_to_end()? {
            self.invoke_listeners();
            let entity = self.cur_mut()?;
            entity.set(0, ch as u16)?;
            entity.set(1, ch2 as u16)?;
            *offset = 0;
            if self.load(2, false, false)? {
                return Ok(NameStart::Ended(2));
            }
        }
        Ok(NameStart::Scan)
    }

    /// `XML11EntityScanner.scanName(nt)`.
    pub(super) fn scan_name11(&mut self, nt: NameType) -> Result<Option<String>> {
        if self.at_end()? {
            self.load(0, true, true)?;
        }
        let mut offset = self.cur()?.position;
        match self.name_start11(chars11::is_name_start, &mut offset)? {
            NameStart::Scan => {}
            NameStart::NoName => return Ok(None),
            NameStart::Ended(length) => {
                return Ok(Some(String::from_utf16_lossy(
                    &self.cur()?.slice(0, length)?,
                )));
            }
        }
        loop {
            let ch = self.current_char()?;
            if chars11::is_name(ch) {
                let length = self.check_before_load(offset, Some(offset))?;
                if length > 0 {
                    offset = 0;
                    if self.load(length, false, false)? {
                        break;
                    }
                }
            } else if chars11::is_name_high_surrogate(ch) {
                let length = self.check_before_load(offset, Some(offset))?;
                if length > 0 {
                    offset = 0;
                    if self.load(length, false, false)? {
                        self.step_back()?;
                        break;
                    }
                }
                if !self.pair_is(ch, chars11::is_name)? {
                    self.step_back()?;
                    break;
                }
                let length = self.check_before_load(offset, Some(offset))?;
                if length > 0 {
                    offset = 0;
                    if self.load(length, false, false)? {
                        break;
                    }
                }
            } else {
                break;
            }
        }
        let length = self.cur()?.position - offset;
        if length == 0 {
            return Ok(None);
        }
        self.check_limit(Limit::Name, length)?;
        self.check_entity_limit(Some(nt), length)?;
        let name = self.cur()?.slice(offset, length)?;
        Ok(Some(String::from_utf16_lossy(&name)))
    }

    /// `XML11EntityScanner.scanQName(qname, nt)`.
    #[allow(clippy::too_many_lines)]
    pub(super) fn scan_qname11(&mut self, nt: NameType) -> Result<Option<QName>> {
        if self.at_end()? {
            self.load(0, true, true)?;
        }
        let mut offset = self.cur()?.position;
        match self.name_start11(chars11::is_ncname_start, &mut offset)? {
            NameStart::Scan => {}
            NameStart::NoName => return Ok(None),
            NameStart::Ended(length) => {
                let name = String::from_utf16_lossy(&self.cur()?.slice(0, length)?);
                self.check_entity_limit(Some(nt), length)?;
                return Ok(Some(QName {
                    prefix: None,
                    local: name.clone(),
                    raw: name,
                    uri: None,
                }));
            }
        }
        let mut index: Option<usize> = None;
        let mut incomplete_pair = false;
        loop {
            let ch = self.current_char()?;
            if chars11::is_name(ch) {
                if ch == i32::from(b':') {
                    if index.is_some() {
                        break;
                    }
                    let position = self.cur()?.position;
                    index = Some(position);
                    self.check_limit(Limit::Name, position - offset)?;
                }
                let length = self.check_before_load(offset, index)?;
                if length > 0 {
                    if let Some(colon) = index {
                        index = Some(colon - offset);
                    }
                    offset = 0;
                    if self.load(length, false, false)? {
                        break;
                    }
                }
            } else if chars11::is_name_high_surrogate(ch) {
                let length = self.check_before_load(offset, index)?;
                if length > 0 {
                    if let Some(colon) = index {
                        index = Some(colon - offset);
                    }
                    offset = 0;
                    if self.load(length, false, false)? {
                        incomplete_pair = true;
                        self.step_back()?;
                        break;
                    }
                }
                if !self.pair_is(ch, chars11::is_name)? {
                    incomplete_pair = true;
                    self.step_back()?;
                    break;
                }
                let length = self.check_before_load(offset, index)?;
                if length > 0 {
                    if let Some(colon) = index {
                        index = Some(colon - offset);
                    }
                    offset = 0;
                    if self.load(length, false, false)? {
                        break;
                    }
                }
            } else {
                break;
            }
        }
        let length = self.cur()?.position - offset;
        if length == 0 {
            return Ok(None);
        }
        let raw = String::from_utf16_lossy(&self.cur()?.slice(offset, length)?);
        let (prefix, local) = if let Some(colon) = index {
            let prefix_length = colon - offset;
            self.check_limit(Limit::Name, prefix_length)?;
            let local_length = length - prefix_length - 1;
            let start = self.ch_at(colon + 1)?;
            if !chars11::is_ncname_start(start)
                && (!chars11::is_name_high_surrogate(start) || incomplete_pair)
            {
                return Err(Error::Fatal("IllegalQName".into()));
            }
            self.check_limit(Limit::Name, local_length)?;
            let entity = self.cur()?;
            let prefix = String::from_utf16_lossy(&entity.slice(offset, prefix_length)?);
            let local = String::from_utf16_lossy(&entity.slice(colon + 1, local_length)?);
            (Some(prefix), local)
        } else {
            self.check_limit(Limit::Name, length)?;
            (None, raw.clone())
        };
        self.check_entity_limit(Some(nt), length)?;
        Ok(Some(QName {
            prefix,
            local,
            raw,
            uri: None,
        }))
    }

    /// `XML11EntityScanner.scanContent(fTempString)`.
    pub(super) fn scan_content11(&mut self) -> Result<i32> {
        self.keep_last_char()?;
        if let Some(newlines) = self.normalize_newlines(true, false, None)? {
            self.temp_string = newlines;
            return Ok(-1);
        }
        let external = self.is_external();
        loop {
            let entity = self.cur_mut()?;
            if entity.position >= entity.count {
                break;
            }
            let c = i32::from(entity.at(entity.position)?);
            entity.position += 1;
            let stop = if external {
                !chars11::is_content(c) || c == NEL || c == LSEP
            } else {
                !chars11::is_internal_entity_content(c)
            };
            if stop {
                entity.position -= 1;
                break;
            }
        }
        let length = self.cur()?.position - self.offset;
        if !self.counted {
            self.check_entity_limit(None, length)?;
        }
        self.temp_string = self.cur()?.slice(self.offset, length)?;
        let entity = self.cur()?;
        if entity.position == entity.count {
            return Ok(-1);
        }
        let c = i32::from(entity.at(entity.position)?);
        if (c == CR || c == NEL || c == LSEP) && external {
            return Ok(LF);
        }
        Ok(c)
    }

    /// `XML11EntityScanner.scanLiteral(quote, content, isNSURI)`, as
    /// [`Self::scan_literal`] returns it. The whitespace positions are not
    /// reset: they pile up over the document.
    pub(super) fn scan_literal11(
        &mut self,
        quote: i32,
        is_ns_uri: bool,
    ) -> Result<(Vec<u16>, i32, usize)> {
        self.keep_last_char()?;
        if let Some(newlines) = self.normalize_newlines(true, true, None)? {
            return Ok((newlines, -1, self.offset));
        }
        let external = self.is_external();
        loop {
            let entity = self.cur_mut()?;
            if entity.position >= entity.count {
                break;
            }
            let c = i32::from(entity.at(entity.position)?);
            entity.position += 1;
            let stop = if external {
                c == quote
                    || c == i32::from(b'%')
                    || !chars11::is_content(c)
                    || c == NEL
                    || c == LSEP
            } else {
                (c == quote && !entity.literal)
                    || c == i32::from(b'%')
                    || !chars11::is_internal_entity_content(c)
                    || c == CR
            };
            if stop {
                entity.position -= 1;
                break;
            }
        }
        let offset = self.offset;
        let length = self.cur()?.position - offset;
        self.check_entity_limit(None, length)?;
        if is_ns_uri {
            self.check_limit(Limit::Name, length)?;
        }
        let value = self.cur()?.slice(offset, length)?;
        let entity = self.cur()?;
        let c = if entity.position == entity.count {
            -1
        } else {
            let c = i32::from(entity.at(entity.position)?);
            if c == quote && entity.literal { -1 } else { c }
        };
        Ok((value, c, offset))
    }

    /// `XML11EntityScanner.scanData(delimiter, buffer, 0)`.
    pub(super) fn scan_data11(&mut self, delimiter: &[u16], buffer: &mut Vec<u16>) -> Result<bool> {
        let delim_len = delimiter.len();
        let char_at0 = i32::from(delimiter[0]);
        let external = self.is_external();
        let mut done = false;
        loop {
            if self.at_end()? {
                self.load(0, true, false)?;
            }
            let mut next_entity = false;
            loop {
                let entity = self.cur()?;
                if entity.position + delim_len < entity.count || next_entity {
                    break;
                }
                let (position, count) = (entity.position, entity.count);
                self.cur_mut()?.copy_within(position, 0, count - position)?;
                next_entity = self.load(count - position, false, false)?;
                self.cur_mut()?.position = 0;
            }
            let entity = self.cur()?;
            if entity.position + delim_len >= entity.count {
                let (position, count) = (entity.position, entity.count);
                let length = count - position;
                self.check_entity_limit(Some(NameType::Comment), length)?;
                buffer.extend_from_slice(&self.cur()?.slice(position, length)?);
                self.cur_mut()?.position = count;
                self.load(0, true, false)?;
                return Ok(false);
            }
            if let Some(newlines) = self.normalize_newlines(true, false, Some(NameType::Comment))? {
                buffer.extend_from_slice(&newlines);
                return Ok(true);
            }
            'outer: loop {
                let entity = self.cur_mut()?;
                if entity.position >= entity.count {
                    break;
                }
                let c = i32::from(entity.at(entity.position)?);
                entity.position += 1;
                if c == char_at0 {
                    let delim_offset = entity.position - 1;
                    for (i, expected) in delimiter.iter().enumerate().skip(1) {
                        if entity.position == entity.count {
                            entity.position -= i;
                            break 'outer;
                        }
                        let c = entity.at(entity.position)?;
                        entity.position += 1;
                        if *expected != c {
                            entity.position -= 1;
                            break;
                        }
                    }
                    if entity.position == delim_offset + delim_len {
                        done = true;
                        break;
                    }
                } else if c == LF || (external && (c == CR || c == NEL || c == LSEP)) {
                    entity.position -= 1;
                    break;
                } else if (external && !chars11::is_valid_literal(c))
                    || (!external && !chars11::is_valid(c))
                {
                    entity.position -= 1;
                    let length = entity.position - self.offset;
                    self.check_entity_limit(Some(NameType::Comment), length)?;
                    buffer.extend_from_slice(&self.cur()?.slice(self.offset, length)?);
                    return Ok(true);
                }
            }
            let mut length = self.cur()?.position - self.offset;
            self.check_entity_limit(Some(NameType::Comment), length)?;
            if done {
                length -= delim_len;
            }
            buffer.extend_from_slice(&self.cur()?.slice(self.offset, length)?);
            if done {
                break;
            }
        }
        Ok(!done)
    }

    /// `XML11EntityScanner.skipChar(c, nt)`.
    pub(super) fn skip_char11(&mut self, c: u8, nt: Option<NameType>) -> Result<bool> {
        if self.at_end()? {
            self.load(0, true, true)?;
        }
        let c = i32::from(c);
        let cc = self.current_char()?;
        if cc == c || (c == LF && (cc == LSEP || cc == NEL) && self.is_external()) {
            self.cur_mut()?.position += 1;
            self.check_entity_limit(nt, 1)?;
            return Ok(true);
        }
        Ok(false)
    }

    /// `XML11EntityScanner.skipSpaces()`.
    pub(super) fn skip_spaces11(&mut self) -> Result<bool> {
        if self.at_end()? {
            self.load(0, true, true)?;
        }
        if self.current.is_none() {
            return Ok(false);
        }
        let mut c = self.current_char()?;
        let mut offset = self.cur()?.position.wrapping_sub(1);
        let external = self.is_external();
        let is_space: fn(i32) -> bool = if external {
            chars11::is_space
        } else {
            chars::is_space
        };
        if !is_space(c) {
            return Ok(false);
        }
        loop {
            let mut changed = false;
            let line_end = if external {
                c == LF || c == CR || c == NEL || c == LSEP
            } else {
                c == LF
            };
            if line_end {
                let entity = self.cur()?;
                if entity.position + 1 == entity.count {
                    self.invoke_listeners();
                    self.cur_mut()?.set(0, c as u16)?;
                    changed = self.load(1, true, false)?;
                    if !changed {
                        self.cur_mut()?.position = 0;
                    } else if self.current.is_none() {
                        return Ok(true);
                    }
                }
                if external && c == CR {
                    let entity = self.cur_mut()?;
                    entity.position += 1;
                    let cc = i32::from(entity.at(entity.position)?);
                    if cc != LF && cc != NEL {
                        entity.position -= 1;
                    }
                }
            }
            let length = self.cur()?.position.wrapping_sub(offset);
            self.check_entity_limit(None, length)?;
            offset = self.cur()?.position;
            if !changed {
                self.cur_mut()?.position += 1;
            }
            if self.at_end()? {
                self.load(0, true, true)?;
                if self.current.is_none() {
                    return Ok(true);
                }
            }
            c = self.current_char()?;
            if !is_space(c) {
                return Ok(true);
            }
        }
    }

    /// `XML11EntityScanner.skipString(s)`.
    pub(super) fn skip_string11(&mut self, s: &str) -> Result<bool> {
        if self.at_end()? {
            self.load(0, true, true)?;
        }
        let s: Vec<u16> = s.encode_utf16().collect();
        let length = s.len();
        for (i, expected) in s.iter().enumerate() {
            let entity = self.cur_mut()?;
            let c = entity.at(entity.position)?;
            entity.position += 1;
            if c != *expected {
                entity.position -= i + 1;
                return Ok(false);
            }
            if i < length - 1 && entity.position == entity.count {
                self.invoke_listeners();
                let entity = self.cur_mut()?;
                let count = entity.count;
                entity.copy_within(count - i - 1, 0, i + 1)?;
                if self.load(i + 1, false, false)? {
                    self.cur_mut()?.position -= i + 1;
                    return Ok(false);
                }
            }
        }
        if !self.detecting_version {
            self.check_entity_limit(None, length)?;
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use crate::java_charset::JdkCharsets;
    use crate::tika::sink::Step;
    use crate::tika::xml::sax::{self, Attribute, ContentHandler};

    #[derive(Default)]
    struct RootRecorder {
        elements: Vec<String>,
    }

    impl ContentHandler for RootRecorder {
        fn start_element(&mut self, _: &str, _: &str, qname: &str, _: &[Attribute]) -> Step {
            self.elements.push(qname.to_owned());
            Ok(())
        }

        fn end_element(&mut self, _: &str, _: &str, _: &str) -> Step {
            Ok(())
        }

        fn characters(&mut self, _: &[u16]) -> Step {
            Ok(())
        }
    }

    #[test]
    fn xml11_nmtoken_crossing_8192_boundary_before_supplemental_char() {
        let prefix = "<?xml version=\"1.1\"?>       <!DOCTYPE r [";
        let attlist_head = "<!ATTLIST r a (";
        let nmtoken = format!("{}\u{10000}", "a".repeat(8191));
        for pad in [8192 - 28, 8192 - 27] {
            let xml = format!(
                "{prefix}{}{attlist_head}{nmtoken}) #IMPLIED>]><r/>",
                " ".repeat(pad)
            );
            let mut recorder = RootRecorder::default();
            let result = sax::parse(xml.as_bytes(), &mut recorder, &JdkCharsets);
            assert!(
                result.is_ok(),
                "expected clean parse for pad={pad}, got {result:?}"
            );
            assert_eq!(recorder.elements, vec!["r"]);
        }
    }
}
