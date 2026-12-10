//! The scanning half of `XMLEntityScanner`: characters, names, content,
//! literals, delimited data, spaces and newline normalization, over the
//! current entity's buffer.

use super::chars;
use super::limits::Limit;
use super::state::{NameType, Parser, QName};
use super::{Error, Result};

/// `char` as an `int`.
fn unit(c: i32) -> u16 {
    c as u16
}

impl Parser<'_, '_> {
    /// `position == count`.
    pub(super) fn at_end(&self) -> Result<bool> {
        let entity = self.cur()?;
        Ok(entity.position == entity.count)
    }

    /// `peekChar()`.
    pub(super) fn peek_char(&mut self) -> Result<i32> {
        if self.xml11 {
            return self.peek_char11();
        }
        if self.at_end()? {
            self.load(0, true, true)?;
        }
        let entity = self.cur()?;
        let c = i32::from(entity.at(entity.position)?);
        if self.is_external() && c == i32::from(b'\r') {
            return Ok(i32::from(b'\n'));
        }
        Ok(c)
    }

    /// `scanChar(nt)`.
    pub(super) fn scan_char(&mut self, nt: Option<NameType>) -> Result<i32> {
        if self.xml11 {
            return self.scan_char11(nt);
        }
        if self.at_end()? {
            self.load(0, true, true)?;
        }
        let external = self.is_external();
        self.offset = self.cur()?.position;
        let entity = self.cur_mut()?;
        let mut c = i32::from(entity.at(entity.position)?);
        entity.position += 1;
        if c == i32::from(b'\n') || (c == i32::from(b'\r') && external) {
            if self.at_end()? {
                self.invoke_listeners();
                self.cur_mut()?.set(0, unit(c))?;
                self.load(1, true, false)?;
                self.offset = 0;
            }
            let external = self.is_external();
            let entity = self.cur_mut()?;
            if c == i32::from(b'\r') && external && entity.position < entity.count {
                let next = entity.at(entity.position)?;
                entity.position += 1;
                if next != u16::from(b'\n') {
                    entity.position -= 1;
                }
                c = i32::from(b'\n');
            }
        }
        if !self.detecting_version {
            let length = self.cur()?.position - self.offset;
            self.check_entity_limit(nt, length)?;
        }
        Ok(c)
    }

    /// `checkBeforeLoad(entity, offset, nameOffset)`: the name length kept
    /// when the name reaches the buffer's end, else 0.
    pub(super) fn check_before_load(
        &mut self,
        offset: usize,
        name_offset: Option<usize>,
    ) -> Result<usize> {
        let entity = self.cur_mut()?;
        entity.position += 1;
        if entity.position != entity.count {
            return Ok(0);
        }
        let length = entity.position - offset;
        let name_length = match name_offset {
            Some(index) => length - (index - offset),
            None => length,
        };
        self.check_limit(Limit::Name, name_length)?;
        self.invoke_listeners();
        let entity = self.cur_mut()?;
        if length == entity.ch.len() {
            let mut grown = vec![0_u16; entity.ch.len() * 2];
            grown[..length].copy_from_slice(&entity.slice(offset, length)?);
            entity.ch = grown;
            entity.written = length;
        } else {
            entity.copy_within(offset, 0, length)?;
        }
        Ok(length)
    }

    /// Whether `c` (a `char`) is a name character, as the name loops test.
    fn name_char(c: i32) -> bool {
        chars::is_name(c)
    }

    /// `scanNmtoken()`.
    pub(super) fn scan_nmtoken(&mut self) -> Result<Option<String>> {
        if self.xml11 {
            return self.scan_nmtoken11();
        }
        if self.at_end()? {
            self.load(0, true, true)?;
        }
        self.offset = self.cur()?.position;
        loop {
            let entity = self.cur()?;
            let c = i32::from(entity.at(entity.position)?);
            if !Self::name_char(c) {
                break;
            }
            let entity = self.cur_mut()?;
            entity.position += 1;
            if entity.position == entity.count {
                let length = entity.position - self.offset;
                self.invoke_listeners();
                let offset = self.offset;
                let entity = self.cur_mut()?;
                if length == entity.ch.len() {
                    let mut grown = vec![0_u16; entity.ch.len() * 2];
                    grown[..length].copy_from_slice(&entity.slice(offset, length)?);
                    entity.ch = grown;
                    entity.written = length;
                } else {
                    entity.copy_within(offset, 0, length)?;
                }
                self.offset = 0;
                if self.load(length, false, false)? {
                    break;
                }
            }
        }
        let entity = self.cur()?;
        let length = entity.position - self.offset;
        if length == 0 {
            return Ok(None);
        }
        Ok(Some(String::from_utf16_lossy(
            &entity.slice(self.offset, length)?,
        )))
    }

    /// `scanName(nt)`.
    pub(super) fn scan_name(&mut self, nt: NameType) -> Result<Option<String>> {
        if self.xml11 {
            return self.scan_name11(nt);
        }
        if self.at_end()? {
            self.load(0, true, true)?;
        }
        self.offset = self.cur()?.position;
        let first = self.ch_at(self.offset)?;
        if chars::is_name_start(first) {
            let entity = self.cur_mut()?;
            entity.position += 1;
            if entity.position == entity.count {
                self.invoke_listeners();
                let offset = self.offset;
                let entity = self.cur_mut()?;
                let c = entity.at(offset)?;
                entity.set(0, c)?;
                self.offset = 0;
                if self.load(1, false, false)? {
                    let name = self.cur()?.slice(0, 1)?;
                    return Ok(Some(String::from_utf16_lossy(&name)));
                }
            }
            loop {
                let entity = self.cur()?;
                let c = i32::from(entity.at(entity.position)?);
                if !Self::name_char(c) {
                    break;
                }
                let length = self.check_before_load(self.offset, Some(self.offset))?;
                if length > 0 {
                    self.offset = 0;
                    if self.load(length, false, false)? {
                        break;
                    }
                }
            }
        }
        let length = self.cur()?.position - self.offset;
        if length == 0 {
            return Ok(None);
        }
        self.check_limit(Limit::Name, length)?;
        self.check_entity_limit(Some(nt), length)?;
        let name = self.cur()?.slice(self.offset, length)?;
        Ok(Some(String::from_utf16_lossy(&name)))
    }

    /// `scanQName(qname, nt)`.
    pub(super) fn scan_qname(&mut self, nt: NameType) -> Result<Option<QName>> {
        if self.xml11 {
            return self.scan_qname11(nt);
        }
        if self.at_end()? {
            self.load(0, true, true)?;
        }
        self.offset = self.cur()?.position;
        let first = self.ch_at(self.offset)?;
        if !chars::is_name_start(first) {
            return Ok(None);
        }
        let entity = self.cur_mut()?;
        entity.position += 1;
        if entity.position == entity.count {
            self.invoke_listeners();
            let offset = self.offset;
            let entity = self.cur_mut()?;
            let c = entity.at(offset)?;
            entity.set(0, c)?;
            self.offset = 0;
            if self.load(1, false, false)? {
                let name = String::from_utf16_lossy(&self.cur()?.slice(0, 1)?);
                self.check_entity_limit(Some(nt), 1)?;
                return Ok(Some(QName {
                    prefix: None,
                    local: name.clone(),
                    raw: name,
                    uri: None,
                }));
            }
        }
        let mut index: Option<usize> = None;
        loop {
            let entity = self.cur()?;
            let c = i32::from(entity.at(entity.position)?);
            if !Self::name_char(c) {
                break;
            }
            if c == i32::from(b':') {
                if index.is_some() {
                    break;
                }
                let position = entity.position;
                index = Some(position);
                self.check_limit(Limit::Name, position - self.offset)?;
            }
            let length = self.check_before_load(self.offset, index)?;
            if length > 0 {
                if let Some(colon) = index {
                    index = Some(colon - self.offset);
                }
                self.offset = 0;
                if self.load(length, false, false)? {
                    break;
                }
            }
        }
        let length = self.cur()?.position - self.offset;
        if length == 0 {
            return Ok(None);
        }
        let raw = String::from_utf16_lossy(&self.cur()?.slice(self.offset, length)?);
        let (prefix, local) = if let Some(colon) = index {
            let prefix_length = colon - self.offset;
            self.check_limit(Limit::Name, prefix_length)?;
            let local_length = length - prefix_length - 1;
            let start = self.ch_at(colon + 1)?;
            if !chars::is_ncname_start(start) {
                return Err(Error::Fatal("IllegalQName".into()));
            }
            self.check_limit(Limit::Name, local_length)?;
            let entity = self.cur()?;
            let prefix = String::from_utf16_lossy(&entity.slice(self.offset, prefix_length)?);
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

    /// `normalizeNewlines(version, buffer, append, storeWS, nt)` (`v11`
    /// for `XML_VERSION_1_1`, which adds `NEL` and `LSEP`): the newlines
    /// to set or append when it returns true.
    pub(super) fn normalize_newlines(
        &mut self,
        v11: bool,
        store_ws: bool,
        nt: Option<NameType>,
    ) -> Result<Option<Vec<u16>>> {
        let external = self.is_external();
        self.offset = self.cur()?.position;
        let c = self.ch_at(self.offset)?;
        self.newlines = 0;
        self.counted = false;
        let line_end_11 = |c: i32| v11 && (c == 0x85 || c == 0x2028);
        if c != i32::from(b'\n') && c != i32::from(b'\r') && !(line_end_11(c) && external) {
            return Ok(None);
        }
        loop {
            let entity = self.cur_mut()?;
            let c = i32::from(entity.at(entity.position)?);
            entity.position += 1;
            if c == i32::from(b'\n') || c == i32::from(b'\r') || line_end_11(c) {
                self.newlines += 1;
                if self.at_end()? {
                    let newlines = self.newlines;
                    self.check_entity_limit(nt, newlines)?;
                    self.offset = 0;
                    self.cur_mut()?.position = newlines;
                    if self.load(newlines, false, true)? {
                        self.counted = true;
                        break;
                    }
                }
                if c == i32::from(b'\r') && external {
                    let entity = self.cur_mut()?;
                    let next = entity.at(entity.position)?;
                    if next == u16::from(b'\n') || (v11 && next == 0x85) {
                        entity.position += 1;
                        self.offset += 1;
                    } else {
                        self.newlines += 1;
                    }
                }
            } else {
                self.cur_mut()?.position -= 1;
                break;
            }
            let entity = self.cur()?;
            if entity.position + 1 >= entity.count {
                break;
            }
        }
        let offset = self.offset;
        let position = self.cur()?.position;
        for index in offset..position {
            self.cur_mut()?.set(index, u16::from(b'\n'))?;
            if store_ws {
                self.white_space.push(index);
            }
        }
        let length = position - offset;
        let entity = self.cur()?;
        if entity.count > 0 && entity.position == entity.count - 1 {
            self.check_entity_limit(nt, length)?;
            return Ok(Some(self.cur()?.slice(offset, length)?));
        }
        Ok(None)
    }

    /// The `position == count - 1` preamble of `scanContent` and
    /// `scanLiteral`.
    pub(super) fn keep_last_char(&mut self) -> Result<()> {
        if self.at_end()? {
            self.load(0, true, true)?;
        } else {
            let entity = self.cur()?;
            if entity.position + 1 == entity.count {
                self.invoke_listeners();
                let entity = self.cur_mut()?;
                let last = entity.at(entity.count - 1)?;
                entity.set(0, last)?;
                self.load(1, false, false)?;
                self.cur_mut()?.position = 0;
            }
        }
        Ok(())
    }

    /// `scanContent(fTempString)`: the content goes to `temp_string`.
    pub(super) fn scan_content(&mut self) -> Result<i32> {
        if self.xml11 {
            return self.scan_content11();
        }
        self.keep_last_char()?;
        if let Some(newlines) = self.normalize_newlines(false, false, None)? {
            self.temp_string = newlines;
            return Ok(-1);
        }
        loop {
            let entity = self.cur_mut()?;
            if entity.position >= entity.count {
                break;
            }
            let c = i32::from(entity.at(entity.position)?);
            entity.position += 1;
            if !chars::is_content(c) {
                entity.position -= 1;
                break;
            }
        }
        let length = self.cur()?.position - self.offset;
        if !self.counted {
            self.check_entity_limit(None, length)?;
        }
        self.temp_string = self.cur()?.slice(self.offset, length)?;
        let external = self.is_external();
        let entity = self.cur()?;
        if entity.position != entity.count {
            let c = i32::from(entity.at(entity.position)?);
            if c == i32::from(b'\r') && external {
                return Ok(i32::from(b'\n'));
            }
            return Ok(c);
        }
        Ok(-1)
    }

    /// `scanLiteral(quote, content, isNSURI)`: the literal, and the
    /// character after it (-1 at the closing quote of a literal entity).
    /// The whitespace positions are left in `white_space`, relative to
    /// the literal's start in `literal_start`.
    pub(super) fn scan_literal(
        &mut self,
        quote: i32,
        is_ns_uri: bool,
    ) -> Result<(Vec<u16>, i32, usize)> {
        if self.xml11 {
            return self.scan_literal11(quote, is_ns_uri);
        }
        self.keep_last_char()?;
        self.white_space.clear();
        if let Some(newlines) = self.normalize_newlines(false, true, None)? {
            return Ok((newlines, -1, self.offset));
        }
        let external = self.is_external();
        loop {
            let entity = self.cur()?;
            if entity.position >= entity.count {
                break;
            }
            let c = i32::from(entity.at(entity.position)?);
            if (c == quote && (!entity.literal || external))
                || c == i32::from(b'%')
                || !chars::is_content(c)
                || (c == i32::from(b'\r') && !external)
            {
                break;
            }
            if c == i32::from(b'\t') {
                let position = entity.position;
                self.white_space.push(position);
            }
            self.cur_mut()?.position += 1;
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

    /// `scanData(delimiter, buffer, 0)`: whether the delimiter is still to
    /// come.
    pub(super) fn scan_data(&mut self, delimiter: &[u16], buffer: &mut Vec<u16>) -> Result<bool> {
        if self.xml11 {
            return self.scan_data11(delimiter, buffer);
        }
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
                if entity.position + delim_len <= entity.count || next_entity {
                    break;
                }
                let (position, count) = (entity.position, entity.count);
                self.cur_mut()?.copy_within(position, 0, count - position)?;
                next_entity = self.load(count - position, false, false)?;
                self.cur_mut()?.position = 0;
            }
            let entity = self.cur()?;
            if entity.position + delim_len > entity.count {
                let (position, count) = (entity.position, entity.count);
                let length = count - position;
                self.check_entity_limit(Some(NameType::Comment), length)?;
                buffer.extend_from_slice(&self.cur()?.slice(position, length)?);
                self.cur_mut()?.position = count;
                self.load(0, true, false)?;
                return Ok(false);
            }
            if let Some(newlines) =
                self.normalize_newlines(false, false, Some(NameType::Comment))?
            {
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
                            entity.position -= i;
                            break;
                        }
                    }
                    if entity.position == delim_offset + delim_len {
                        done = true;
                        break;
                    }
                } else if c == i32::from(b'\n') || (external && c == i32::from(b'\r')) {
                    entity.position -= 1;
                    break;
                } else if chars::is_invalid(c) {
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

    /// `skipChar(c, nt)`.
    pub(super) fn skip_char(&mut self, c: u8, nt: Option<NameType>) -> Result<bool> {
        if self.xml11 {
            return self.skip_char11(c, nt);
        }
        if self.at_end()? {
            self.load(0, true, true)?;
        }
        self.offset = self.cur()?.position;
        let entity = self.cur_mut()?;
        if entity.at(entity.position)? == u16::from(c) {
            entity.position += 1;
            self.check_entity_limit(nt, 1)?;
            return Ok(true);
        }
        Ok(false)
    }

    /// `skipSpaces()`.
    pub(super) fn skip_spaces(&mut self) -> Result<bool> {
        if self.xml11 {
            return self.skip_spaces11();
        }
        if self.at_end()? {
            self.load(0, true, true)?;
        }
        let mut c = self.ch_at(self.cur()?.position)?;
        self.offset = self.cur()?.position.wrapping_sub(1);
        if !chars::is_space(c) {
            return Ok(false);
        }
        loop {
            let external = self.is_external();
            let mut changed = false;
            if c == i32::from(b'\n') || (external && c == i32::from(b'\r')) {
                let entity = self.cur()?;
                if entity.position + 1 == entity.count {
                    self.invoke_listeners();
                    self.cur_mut()?.set(0, unit(c))?;
                    changed = self.load(1, true, false)?;
                    if !changed {
                        self.cur_mut()?.position = 0;
                    } else if self.current.is_none() {
                        return Ok(true);
                    }
                }
                if c == i32::from(b'\r') && external {
                    let entity = self.cur_mut()?;
                    entity.position += 1;
                    if entity.at(entity.position)? != u16::from(b'\n') {
                        entity.position -= 1;
                    }
                }
            }
            let length = self.cur()?.position.wrapping_sub(self.offset);
            self.check_entity_limit(None, length)?;
            self.offset = self.cur()?.position;
            if !changed {
                self.cur_mut()?.position += 1;
            }
            if self.at_end()? {
                self.load(0, true, true)?;
            }
            c = self.ch_at(self.cur()?.position)?;
            if !chars::is_space(c) {
                return Ok(true);
            }
        }
    }

    /// `arrangeCapacity(length, false)`.
    fn arrange_capacity(&mut self, length: usize) -> Result<bool> {
        let entity = self.cur()?;
        if entity.count - entity.position >= length {
            return Ok(true);
        }
        loop {
            let entity = self.cur()?;
            if entity.count - entity.position >= length {
                break;
            }
            if entity.ch.len() - entity.position < length {
                self.invoke_listeners();
                let entity = self.cur_mut()?;
                let (position, count) = (entity.position, entity.count);
                entity.copy_within(position, 0, count - position)?;
                entity.count = count - position;
                entity.position = 0;
            }
            let entity = self.cur()?;
            if entity.count - entity.position < length {
                let (position, count) = (entity.position, entity.count);
                self.invoke_listeners();
                let changed = self.load(count, false, false)?;
                self.cur_mut()?.position = position;
                if changed {
                    break;
                }
            }
        }
        let entity = self.cur()?;
        Ok(entity.count - entity.position >= length)
    }

    /// `skipString(s)`.
    pub(super) fn skip_string(&mut self, s: &str) -> Result<bool> {
        if self.xml11 {
            return self.skip_string11(s);
        }
        let s: Vec<u16> = s.encode_utf16().collect();
        let length = s.len();
        if !self.arrange_capacity(length)? {
            return Ok(false);
        }
        let entity = self.cur()?;
        let before = entity.position;
        for (index, expected) in s.iter().enumerate().rev() {
            if entity.at(before + index)? != *expected {
                return Ok(false);
            }
        }
        self.cur_mut()?.position += length;
        if !self.detecting_version {
            self.check_entity_limit(None, length)?;
        }
        Ok(true)
    }

    /// `skipDeclSpaces()`.
    pub(super) fn skip_decl_spaces(&mut self) -> Result<bool> {
        if self.at_end()? {
            self.load(0, true, false)?;
        }
        let mut c = self.ch_at(self.cur()?.position)?;
        if !chars::is_space(c) {
            return Ok(false);
        }
        let external = self.is_external();
        loop {
            let mut changed = false;
            if c == i32::from(b'\n') || (external && c == i32::from(b'\r')) {
                let entity = self.cur()?;
                if entity.position + 1 == entity.count {
                    self.cur_mut()?.set(0, unit(c))?;
                    changed = self.load(1, true, false)?;
                    if !changed {
                        self.cur_mut()?.position = 0;
                    }
                }
                if c == i32::from(b'\r') && external {
                    let entity = self.cur_mut()?;
                    entity.position += 1;
                    if entity.at(entity.position)? != u16::from(b'\n') {
                        entity.position -= 1;
                    }
                }
            }
            if !changed {
                self.cur_mut()?.position += 1;
            }
            if self.at_end()? {
                self.load(0, true, false)?;
            }
            c = self.ch_at(self.cur()?.position)?;
            if !chars::is_space(c) {
                return Ok(true);
            }
        }
    }
}
