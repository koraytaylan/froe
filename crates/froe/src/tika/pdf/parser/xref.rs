//! `COSParser`'s cross-reference reading: `startxref`, the `/Prev` chain
//! of xref tables, trailers and xref streams (hybrid `/XRefStm` included),
//! and the lenient checks and fixes of the offsets found.

use std::collections::HashSet;

use super::KeyedHashMap;

use super::document::CosParser;
use super::lexer::{is_digit, is_end_of_name, is_whitespace, latin1};
use super::number::{java_parse_int, java_parse_long};
use super::pages::text_units;
use super::resolver::{dictionary_int, dictionary_long};
use super::source::SequentialSource;
use crate::tika::pdf::cos::{Dictionary, Object, ObjectKey, Objects, PdfError, PdfResult};

/// `COSParser.DEFAULT_TRAIL_BYTECOUNT`.
const TRAIL_BYTE_COUNT: i64 = 2048;
/// `COSParser.MINIMUM_SEARCH_OFFSET`.
pub(crate) const MINIMUM_SEARCH_OFFSET: i64 = 6;

/// `COSParser.lastIndexOf(pattern, buf, endOff)`, its reset quirk kept
/// (a mismatch after a partial match does not retest the byte).
pub(crate) fn last_index_of(pattern: &[u8], buffer: &[u8], end: usize) -> i64 {
    let last = pattern.len() - 1;
    let mut index = end as i64;
    let mut pattern_index = last;
    let mut lookup = pattern[pattern_index];
    loop {
        index -= 1;
        if index < 0 {
            return -1;
        }
        if buffer[index as usize] == lookup {
            if pattern_index == 0 {
                return index;
            }
            pattern_index -= 1;
            lookup = pattern[pattern_index];
        } else if pattern_index < last {
            pattern_index = last;
            lookup = pattern[pattern_index];
        }
    }
}

/// `StringUtil.splitOnSpace` (`Pattern.compile("\\s").split`): a leading
/// empty part kept, trailing ones dropped.
fn split_on_space(line: &[u8]) -> Vec<&[u8]> {
    let mut parts: Vec<&[u8]> = line
        .split(|&byte| matches!(byte, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r'))
        .collect();
    while parts.len() > 1 && parts.last().is_some_and(|part| part.is_empty()) {
        parts.pop();
    }
    if parts.len() == 1 && parts[0].is_empty() && !line.is_empty() {
        parts.clear();
    }
    parts
}

/// `String.trim()` on ISO-8859-1 bytes.
pub(crate) fn java_trim(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|&byte| byte > b' ')
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|&byte| byte > b' ')
        .map_or(start, |index| index + 1);
    &bytes[start..end]
}

/// `getNameAsString(key)` compared with `expected` (a string value by
/// `COSString.getString()`).
pub(crate) fn name_as_string_is(
    objects: &Objects,
    dictionary: &Dictionary,
    key: &str,
    expected: &str,
) -> PdfResult<bool> {
    Ok(match objects.lookup(dictionary, key)? {
        Some(Object::Name(name)) => &*name == expected,
        Some(Object::String(bytes)) => text_units(&bytes).into_iter().eq(expected.encode_utf16()),
        _ => false,
    })
}

impl CosParser<'_> {
    /// `isString(char[])`: whether the bytes at the position spell
    /// `expected` (the position is kept).
    pub(crate) fn is_string(&mut self, expected: &[u8]) -> PdfResult<bool> {
        let origin = self.lexer.source.position();
        let mut matching = true;
        for &byte in expected {
            if self.lexer.read()? != i32::from(byte) {
                matching = false;
                break;
            }
        }
        self.lexer.source.seek(origin)?;
        Ok(matching)
    }

    /// `isString(byte[])`: the same test, reading in bulk.
    pub(crate) fn is_string_bytes(&mut self, expected: &[u8]) -> PdfResult<bool> {
        if self.lexer.peek()? != i32::from(expected[0]) {
            return Ok(false);
        }
        let mut read = vec![0_u8; expected.len()];
        let mut count = self.lexer.source.read_into(&mut read, 0, expected.len())?;
        while count < expected.len() as i32 {
            let more = self.lexer.source.read_into(
                &mut read,
                count as usize,
                expected.len() - count as usize,
            )?;
            if more < 0 {
                break;
            }
            count += more;
        }
        self.lexer.source.rewind(count as usize)?;
        Ok(read == expected)
    }

    /// `getStartxrefOffset()`: the last `startxref` before the last
    /// `%%EOF` in the file's final 2048 bytes.
    pub(crate) fn get_startxref_offset(&mut self) -> PdfResult<i64> {
        let count = self.file_length.min(TRAIL_BYTE_COUNT);
        let skip = self.file_length - count;
        let buffer = self
            .lexer
            .source
            .slice(skip as usize, self.file_length as usize)
            .to_vec();
        self.lexer.source.seek(0)?;
        let mut end = last_index_of(b"%%EOF", &buffer, buffer.len());
        if end < 0 {
            end = buffer.len() as i64;
        }
        let start = last_index_of(b"startxref", &buffer, end as usize);
        if start < 0 {
            return Err(PdfError::Io("Missing 'startxref' marker.".into()));
        }
        Ok(skip + start)
    }

    /// `parseStartXref()`.
    fn parse_startxref(&mut self) -> PdfResult<i64> {
        if !self.is_string(b"startxref")? {
            return Ok(-1);
        }
        self.lexer.read_string()?;
        self.lexer.skip_spaces()?;
        self.lexer.read_long()
    }

    /// `parseXref(startXRefOffset)`: the whole chain, then the resolved
    /// trailer (also the document's).
    pub(crate) fn parse_xref(&mut self, startxref_position: i64) -> PdfResult<Dictionary> {
        self.lexer.source.seek(startxref_position)?;
        let mut start = self.parse_startxref()?.max(0);
        let fixed = self.check_xref_offset(start)?;
        if fixed > -1 {
            start = fixed;
        }
        let mut previous = start;
        let mut seen = HashSet::new();
        while previous > 0 {
            seen.insert(previous);
            self.lexer.source.seek(previous)?;
            self.lexer.skip_spaces()?;
            seen.insert(self.lexer.source.position());
            previous = if self.lexer.peek()? == i32::from(b'x') {
                self.parse_table_section(previous)?
            } else {
                self.parse_xref_object_stream(previous, true)?
            };
            if previous > 0 {
                let fixed = self.check_xref_offset(previous)?;
                if fixed > -1 && fixed != previous {
                    previous = fixed;
                    if let Some(trailer) = self.resolver.current_trailer() {
                        trailer.set("Prev", Object::Integer(previous));
                    }
                }
            }
            if seen.contains(&previous) {
                return Err(PdfError::Io(format!("/Prev loop at offset {previous}")));
            }
        }
        self.resolver.set_startxref(start, &self.pool)?;
        let trailer = self
            .resolver
            .resolved
            .as_ref()
            .map(|resolved| resolved.trailer.clone())
            .unwrap_or_default();
        self.trailer = Some(trailer.clone());
        self.check_xref_offsets()?;
        if let Some(table) = self.resolver.table() {
            let entries = table.entries();
            self.document_xref.extend(entries);
        }
        Ok(trailer)
    }

    /// One xref table and trailer of the chain, with its `/XRefStm`: the
    /// trailer's `/Prev`.
    fn parse_table_section(&mut self, previous: i64) -> PdfResult<i64> {
        if !self.parse_xref_table(previous)? || !self.parse_trailer()? {
            return Err(PdfError::Io(format!(
                "Expected trailer object at offset {}",
                self.lexer.source.position()
            )));
        }
        let trailer = self.resolver.current_trailer().cloned().unwrap_or_default();
        if trailer.contains("XRefStm") {
            let mut stream_offset = dictionary_int(&self.pool, &trailer, "XRefStm", -1)?;
            let fixed = self.check_xref_offset(i64::from(stream_offset))?;
            if fixed > -1 && fixed != i64::from(stream_offset) {
                stream_offset = fixed as i32;
                if let Some(trailer) = self.resolver.current_trailer() {
                    trailer.set("XRefStm", Object::Integer(i64::from(stream_offset)));
                }
            }
            if stream_offset > 0 {
                self.lexer.source.seek(i64::from(stream_offset))?;
                self.lexer.skip_spaces()?;
                match self.parse_xref_object_stream(previous, false) {
                    Ok(_) | Err(PdfError::Io(_)) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        let trailer = self.resolver.current_trailer().cloned().unwrap_or_default();
        dictionary_long(&self.pool, &trailer, "Prev", -1)
    }

    /// `checkXRefOffset(offset)`: the offset if an xref table or stream is
    /// there, else the nearest one a brute-force search finds (0 when
    /// none), or -1.
    pub(crate) fn check_xref_offset(&mut self, offset: i64) -> PdfResult<i64> {
        self.lexer.source.seek(offset)?;
        self.lexer.skip_spaces()?;
        if self.lexer.peek()? == i32::from(b'x') && self.is_string(b"xref")? {
            return Ok(offset);
        }
        if offset > 0 {
            if self.check_xref_stream_offset(offset)? {
                return Ok(offset);
            }
            return self.calculate_xref_fixed_offset(offset, false);
        }
        Ok(-1)
    }

    /// `checkXRefStreamOffset(offset)`: whether an `/XRef` stream object
    /// starts there (after one white-space byte).
    fn check_xref_stream_offset(&mut self, offset: i64) -> PdfResult<bool> {
        if offset == 0 {
            return Ok(true);
        }
        self.lexer.source.seek(offset - 1)?;
        let previous = self.lexer.read()?;
        if is_whitespace(previous) {
            self.lexer.skip_spaces()?;
            if self.lexer.next_is_digit()? {
                match self.read_xref_stream_head(offset) {
                    Ok(true) => return Ok(true),
                    Ok(false) => {}
                    Err(PdfError::Io(_)) => self.lexer.source.seek(offset)?,
                    Err(error) => return Err(error),
                }
            }
        }
        Ok(false)
    }

    /// The `try` of `checkXRefStreamOffset`.
    fn read_xref_stream_head(&mut self, offset: i64) -> PdfResult<bool> {
        self.lexer.read_object_number()?;
        self.lexer.read_generation_number()?;
        self.lexer.read_expected_string(b"obj")?;
        let dictionary = self.lexer.parse_cos_dictionary()?;
        self.lexer.source.seek(offset)?;
        name_as_string_is(&self.pool, &dictionary, "Type", "XRef")
    }

    /// `calculateXRefFixedOffset(offset, streamsOnly)`.
    pub(crate) fn calculate_xref_fixed_offset(
        &mut self,
        offset: i64,
        streams_only: bool,
    ) -> PdfResult<i64> {
        if offset < 0 {
            return Ok(0);
        }
        let found = self.bf_search_for_xref(offset, streams_only)?;
        Ok(if found > -1 { found } else { 0 })
    }

    /// `parseXrefTable(startByteOffset)`.
    fn parse_xref_table(&mut self, start: i64) -> PdfResult<bool> {
        if self.lexer.peek()? != i32::from(b'x') {
            return Ok(false);
        }
        let keyword = self.lexer.read_string()?;
        if java_trim(&keyword) != b"xref" {
            return Ok(false);
        }
        let next = self.lexer.read_string()?;
        self.lexer.source.unread_bytes(&next)?;
        self.resolver.next_xref_object(start);
        if next.starts_with(b"trailer") {
            return Ok(false);
        }
        loop {
            let line = self.lexer.read_line()?;
            let parts = split_on_space(&line);
            if parts.len() != 2 {
                return Ok(false);
            }
            let Some(mut number) = java_parse_long(&latin1(parts[0])) else {
                return Ok(false);
            };
            let Some(count) = java_parse_int(&latin1(parts[1])) else {
                return Ok(false);
            };
            self.lexer.skip_spaces()?;
            for _ in 0..count.max(0) {
                if !self.parse_xref_entry(&mut number)? {
                    break;
                }
            }
            self.lexer.skip_spaces()?;
            if !self.lexer.next_is_digit()? {
                break;
            }
        }
        Ok(true)
    }

    /// One entry of a subsection: false to stop reading the subsection.
    fn parse_xref_entry(&mut self, number: &mut i64) -> PdfResult<bool> {
        if self.lexer.source.is_eof()? {
            return Ok(false);
        }
        let next = self.lexer.peek()?;
        if is_end_of_name(next) || next == i32::from(b't') {
            return Ok(false);
        }
        let line = self.lexer.read_line()?;
        let parts = split_on_space(&line);
        if parts.len() < 3 {
            return Ok(false);
        }
        if parts[parts.len() - 1] == b"n" {
            let invalid = || {
                PdfError::Io(format!(
                    "java.lang.NumberFormatException: {}",
                    latin1(&line)
                ))
            };
            let offset = java_parse_long(&latin1(parts[0])).ok_or_else(invalid)?;
            if offset > 0 {
                let generation = java_parse_int(&latin1(parts[1])).ok_or_else(invalid)?;
                let key = ObjectKey {
                    number: *number as u64,
                    generation: generation as u32,
                };
                self.resolver.set_xref(key, offset);
            }
        } else if parts[2] != b"f" {
            return Err(PdfError::Io(format!(
                "Corrupt XRefTable Entry - ObjID:{number}"
            )));
        }
        *number = number.wrapping_add(1);
        self.lexer.skip_spaces()?;
        Ok(true)
    }

    /// `parseTrailer()`.
    fn parse_trailer(&mut self) -> PdfResult<bool> {
        let mut next = self.lexer.peek()?;
        while next != i32::from(b't') && is_digit(next) {
            self.lexer.read_line()?;
            next = self.lexer.peek()?;
        }
        if self.lexer.peek()? != i32::from(b't') {
            return Ok(false);
        }
        let position = self.lexer.source.position();
        let line = self.lexer.read_line()?;
        if java_trim(&line) != b"trailer" {
            if line.starts_with(b"trailer") {
                self.lexer.source.seek(position + 7)?;
            } else {
                return Ok(false);
            }
        }
        self.lexer.skip_spaces()?;
        let trailer = self.lexer.parse_cos_dictionary()?;
        self.resolver.set_trailer(trailer);
        self.lexer.skip_spaces()?;
        Ok(true)
    }

    /// `parseXrefObjStream(offset, isStandalone)`: the stream's `/Prev`.
    pub(crate) fn parse_xref_object_stream(
        &mut self,
        offset: i64,
        standalone: bool,
    ) -> PdfResult<i64> {
        self.lexer.read_object_number()?;
        self.lexer.read_generation_number()?;
        self.lexer.read_expected_string(b"obj")?;
        let dictionary = self.lexer.parse_cos_dictionary()?;
        let stream = self.parse_cos_stream(&dictionary)?;
        if standalone {
            self.resolver.next_xref_object(offset);
            self.resolver.set_trailer(stream.dictionary.clone());
        }
        self.parse_xref_stream_entries(&stream)?;
        dictionary_long(&self.pool, &dictionary, "Prev", -1)
    }

    /// `checkXrefOffsets()`: when an offset does not lead to its object,
    /// the brute-force search's offsets replace the table.
    fn check_xref_offsets(&mut self) -> PdfResult<()> {
        if self.validate_xref_offsets()? {
            return Ok(());
        }
        self.bf_search_for_objects()?;
        let found = self.bf_objects.clone().unwrap_or_default();
        if !found.is_empty()
            && let Some(table) = self.resolver.table()
        {
            table.clear();
            table.put_all(&found);
        }
        Ok(())
    }

    /// `validateXrefOffsets(xrefOffset)`.
    fn validate_xref_offsets(&mut self) -> PdfResult<bool> {
        let Some(table) = self.resolver.table() else {
            return Ok(true);
        };
        // The table is not changed while it is iterated.
        let snapshot = table.clone();
        let mut corrected: KeyedHashMap<ObjectKey, ObjectKey> = KeyedHashMap::new();
        let mut valid = HashSet::new();
        for (key, offset) in snapshot.entries() {
            if offset < 0 {
                continue;
            }
            match self.find_object_key(key, offset, &snapshot)? {
                None => return Ok(false),
                Some(found) if found != key => {
                    corrected.insert(key, found);
                }
                Some(_) => {
                    valid.insert(key);
                }
            }
        }
        let mut pointers: KeyedHashMap<ObjectKey, i64> = KeyedHashMap::new();
        for (original, found) in corrected.entries() {
            if !valid.contains(&found)
                && let Some(&offset) = snapshot.get(&original)
            {
                pointers.insert(found, offset);
            }
        }
        if let Some(table) = self.resolver.table() {
            for original in corrected.keys() {
                table.remove(original);
            }
            for (found, offset) in pointers.entries() {
                table.insert(found, offset);
            }
        }
        Ok(true)
    }

    /// `findObjectKey(key, offset, xrefOffset)`: the key of the object at
    /// `offset` (number fixed, or a higher generation), `None` when there
    /// is none.
    fn find_object_key(
        &mut self,
        key: ObjectKey,
        offset: i64,
        table: &KeyedHashMap<ObjectKey, i64>,
    ) -> PdfResult<Option<ObjectKey>> {
        if offset < MINIMUM_SEARCH_OFFSET {
            return Ok(None);
        }
        match self.find_object_key_at(key, offset, table) {
            Ok(found) => Ok(found),
            Err(PdfError::Io(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The `try` of `findObjectKey`.
    fn find_object_key_at(
        &mut self,
        mut key: ObjectKey,
        offset: i64,
        table: &KeyedHashMap<ObjectKey, i64>,
    ) -> PdfResult<Option<ObjectKey>> {
        self.lexer.source.seek(offset)?;
        self.lexer.skip_white_spaces()?;
        if self.lexer.source.position() == offset {
            self.lexer.source.seek(offset - 1)?;
            if self.lexer.next_is_digit()? {
                let mut current = self.lexer.source.position() - 1;
                self.lexer.source.seek(current)?;
                while self.lexer.next_is_digit()? {
                    current -= 1;
                    self.lexer.source.seek(current)?;
                }
                let number = self.lexer.read_object_number()?;
                let generation = self.lexer.read_generation_number()?;
                let found = ObjectKey {
                    number: number as u64,
                    generation: generation as u32,
                };
                if table
                    .get(&found)
                    .is_some_and(|&existing| existing > 0 && (offset - existing).abs() < 10)
                {
                    return Ok(None);
                }
                self.lexer.source.seek(offset)?;
            } else {
                self.lexer.read()?;
            }
        }
        let number = self.lexer.read_object_number()?;
        if key.number as i64 != number {
            key = ObjectKey {
                number: number as u64,
                generation: key.generation,
            };
        }
        let generation = self.lexer.read_generation_number()?;
        self.lexer.read_expected_string(b"obj")?;
        if generation as u32 == key.generation {
            return Ok(Some(key));
        }
        if generation > key.generation as i32 {
            return Ok(Some(ObjectKey {
                number: key.number,
                generation: generation as u32,
            }));
        }
        Ok(None)
    }
}
