//! `COSParser`'s brute-force searches over the whole file: every `n g obj`
//! header, the last meaningful `%%EOF`, xref tables and xref streams.

use super::document::CosParser;
use super::dynamic::object_key;
use super::java_map::JavaHashMap;
use super::lexer::{is_digit, is_whitespace};
use super::source::SequentialSource;
use super::xref::MINIMUM_SEARCH_OFFSET;
use crate::tika::pdf::cos::{PdfError, PdfResult};

/// The state of `bfSearchForObjects`' scan.
struct ObjectScan {
    /// `currentOffset`.
    offset: i64,
    /// `lastObjectId`.
    last_number: i64,
    /// `lastGenID`.
    last_generation: i32,
    /// `lastObjOffset`.
    last_offset: i64,
    /// `endOfObjFound`.
    end_of_object: bool,
}

impl CosParser<'_> {
    /// `bfSearchForObjects()`: once, every `n g obj` header's offset (an
    /// object counts once a later header or the end confirms it). The map
    /// exists from the start, so an exception leaves it partly filled.
    pub(crate) fn bf_search_for_objects(&mut self) -> PdfResult<()> {
        if self.bf_objects.is_some() {
            return Ok(());
        }
        self.bf_search_for_last_eof_marker()?;
        self.bf_objects = Some(JavaHashMap::new());
        let origin = self.lexer.source.position();
        let mut scan = ObjectScan {
            offset: MINIMUM_SEARCH_OFFSET,
            last_number: i64::MIN,
            last_generation: i32::MIN,
            last_offset: i64::MIN,
            end_of_object: false,
        };
        let last_eof = self.last_eof_marker.unwrap_or(i64::MAX);
        loop {
            self.lexer.source.seek(scan.offset)?;
            let next = self.lexer.read()?;
            scan.offset += 1;
            if is_whitespace(next) && self.is_string(b"obj")? {
                self.bf_object_header(&mut scan)?;
            } else if next == i32::from(b'e') && self.is_string(b"ndo")? {
                scan.offset += 3;
                self.lexer.source.seek(scan.offset)?;
                if self.lexer.source.is_eof()? {
                    scan.end_of_object = true;
                } else if self.is_string(b"bj")? {
                    scan.offset += 2;
                    scan.end_of_object = true;
                }
            }
            if scan.offset >= last_eof || self.lexer.source.is_eof()? {
                break;
            }
        }
        if (last_eof < i64::MAX || scan.end_of_object) && scan.last_offset > 0 {
            self.bf_put(scan.last_number, scan.last_generation, scan.last_offset);
        }
        self.lexer.source.seek(origin)
    }

    /// Records `n g` at `offset` in `bfSearchCOSObjectKeyOffsets`.
    fn bf_put(&mut self, number: i64, generation: i32, offset: i64) {
        if let Some(found) = self.bf_objects.as_mut() {
            found.put(object_key(number, generation), offset);
        }
    }

    /// The `obj` branch of `bfSearchForObjects`: a one-digit generation,
    /// white space and an object number before it.
    fn bf_object_header(&mut self, scan: &mut ObjectScan) -> PdfResult<()> {
        let mut position = scan.offset - 2;
        self.lexer.source.seek(position)?;
        let generation = self.lexer.peek()?;
        if !is_digit(generation) {
            return Ok(());
        }
        position -= 1;
        self.lexer.source.seek(position)?;
        if !self.lexer.next_is_whitespace()? {
            return Ok(());
        }
        while position > MINIMUM_SEARCH_OFFSET && self.lexer.next_is_whitespace()? {
            position -= 1;
            self.lexer.source.seek(position)?;
        }
        let mut found = false;
        while position > MINIMUM_SEARCH_OFFSET && self.lexer.next_is_digit()? {
            position -= 1;
            self.lexer.source.seek(position)?;
            found = true;
        }
        if !found {
            return Ok(());
        }
        self.lexer.read()?;
        let number = self.lexer.read_object_number()?;
        if scan.last_offset > 0 {
            self.bf_put(scan.last_number, scan.last_generation, scan.last_offset);
        }
        scan.last_number = number;
        scan.last_generation = generation - 48;
        scan.last_offset = position + 1;
        scan.offset += 2;
        scan.end_of_object = false;
        Ok(())
    }

    /// `bfSearchForLastEOFMarker()`: the last `%%EOF` not followed by
    /// `xref` or an object header (else `Long.MAX_VALUE`).
    fn bf_search_for_last_eof_marker(&mut self) -> PdfResult<()> {
        if self.last_eof_marker.is_some() {
            return Ok(());
        }
        let origin = self.lexer.source.position();
        self.lexer.source.seek(MINIMUM_SEARCH_OFFSET)?;
        while !self.lexer.source.is_eof()? {
            if self.is_string(b"%%EOF")? {
                let marker = self.lexer.source.position();
                self.lexer.source.seek(marker + 5)?;
                match self.followed_by_content() {
                    Ok(()) => {}
                    Err(PdfError::Io(_)) => self.last_eof_marker = Some(marker),
                    Err(error) => return Err(error),
                }
            }
            self.lexer.read()?;
        }
        self.lexer.source.seek(origin)?;
        if self.last_eof_marker.is_none() {
            self.last_eof_marker = Some(i64::MAX);
        }
        Ok(())
    }

    /// The `try` of `bfSearchForLastEOFMarker`.
    fn followed_by_content(&mut self) -> PdfResult<()> {
        self.lexer.skip_spaces()?;
        if !self.is_string(b"xref")? {
            self.lexer.read_object_number()?;
            self.lexer.read_generation_number()?;
        }
        Ok(())
    }

    /// `bfSearchForXRef(offset, streamsOnly)`: the found xref table or
    /// stream nearest `offset` (taken out of the candidates), or -1.
    pub(crate) fn bf_search_for_xref(&mut self, offset: i64, streams_only: bool) -> PdfResult<i64> {
        if !streams_only {
            self.bf_search_for_xref_tables()?;
        }
        self.bf_search_for_xref_streams()?;
        let table = if streams_only {
            -1
        } else {
            self.bf_xref_tables
                .as_deref()
                .map_or(-1, |values| nearest(values, offset))
        };
        let stream = self
            .bf_xref_streams
            .as_deref()
            .map_or(-1, |values| nearest(values, offset));
        let take_stream = if table > -1 && stream > -1 {
            (offset - table).abs() > (offset - stream).abs()
        } else {
            stream > -1
        };
        if take_stream {
            remove_value(self.bf_xref_streams.as_mut(), stream);
            Ok(stream)
        } else if table > -1 {
            remove_value(self.bf_xref_tables.as_mut(), table);
            Ok(table)
        } else {
            Ok(-1)
        }
    }

    /// `bfSearchForXRefTables()`: every `xref` preceded by white space.
    fn bf_search_for_xref_tables(&mut self) -> PdfResult<()> {
        if self.bf_xref_tables.is_some() {
            return Ok(());
        }
        let mut found = Vec::new();
        let origin = self.lexer.source.position();
        self.lexer.source.seek(MINIMUM_SEARCH_OFFSET)?;
        while !self.lexer.source.is_eof()? {
            if self.is_string(b"xref")? {
                let position = self.lexer.source.position();
                self.lexer.source.seek(position - 1)?;
                if self.lexer.next_is_whitespace()? {
                    found.push(position);
                }
                self.lexer.source.seek(position + 4)?;
            }
            self.lexer.read()?;
        }
        self.lexer.source.seek(origin)?;
        self.bf_xref_tables = Some(found);
        Ok(())
    }

    /// `bfSearchForXRefStreams()`: the object start before every `/XRef`.
    fn bf_search_for_xref_streams(&mut self) -> PdfResult<()> {
        if self.bf_xref_streams.is_some() {
            return Ok(());
        }
        let mut found = Vec::new();
        let origin = self.lexer.source.position();
        self.lexer.source.seek(MINIMUM_SEARCH_OFFSET)?;
        while !self.lexer.source.is_eof()? {
            if self.is_string(b"/XRef")? {
                let position = self.lexer.source.position();
                let start = self.search_object_start(position)?;
                if let Some(start) = start {
                    found.push(start);
                }
                self.lexer.source.seek(position + 5)?;
            }
            self.lexer.read()?;
        }
        self.lexer.source.seek(origin)?;
        self.bf_xref_streams = Some(found);
        Ok(())
    }

    /// The backward search `bfSearchForXRefStreams` and
    /// `bfSearchForObjStreams` share: the first ` obj` within 400 bytes
    /// before `position` (in steps of ten), and, when a digit, a space and
    /// digits precede it, the offset of those digits (the position after
    /// reading them, where the object number starts); `None` for -1.
    pub(crate) fn search_object_start(&mut self, position: i64) -> PdfResult<Option<i64>> {
        for step in 1..40 {
            let mut current = position - step * 10;
            if current <= 0 {
                continue;
            }
            self.lexer.source.seek(current)?;
            for _ in 0..10 {
                if self.is_string(b" obj")? {
                    return self.object_start_before(current);
                }
                current += 1;
                self.lexer.read()?;
            }
        }
        Ok(None)
    }

    /// After ` obj` was found at `current`: the start of `n g` before it.
    fn object_start_before(&mut self, current: i64) -> PdfResult<Option<i64>> {
        let mut position = current - 1;
        self.lexer.source.seek(position)?;
        if !self.lexer.next_is_digit()? {
            return Ok(None);
        }
        position -= 1;
        self.lexer.source.seek(position)?;
        if self.lexer.peek()? != i32::from(b' ') {
            return Ok(None);
        }
        let mut length = 0;
        position -= 1;
        self.lexer.source.seek(position)?;
        while position > MINIMUM_SEARCH_OFFSET && self.lexer.next_is_digit()? {
            position -= 1;
            self.lexer.source.seek(position)?;
            length += 1;
        }
        if length == 0 {
            return Ok(None);
        }
        self.lexer.read()?;
        Ok(Some(self.lexer.source.position()))
    }
}

/// `searchNearestValue(values, offset)`: the first value at the smallest
/// distance, or -1.
fn nearest(values: &[i64], offset: i64) -> i64 {
    let mut best: Option<(i64, usize)> = None;
    for (index, &value) in values.iter().enumerate() {
        let difference = offset - value;
        if best.is_none_or(|(current, _)| current.abs() > difference.abs()) {
            best = Some((difference, index));
        }
    }
    best.map_or(-1, |(_, index)| values[index])
}

/// `List.remove(Long)`: the first equal value.
fn remove_value(values: Option<&mut Vec<i64>>, value: i64) {
    if let Some(values) = values
        && let Some(index) = values.iter().position(|&candidate| candidate == value)
    {
        values.remove(index);
    }
}
