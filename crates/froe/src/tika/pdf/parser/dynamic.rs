//! `COSParser.parseObjectDynamically` and what it reaches: an indirect
//! object at its offset (decrypted when the document is encrypted), or an
//! object stream (`PDFObjectStreamParser`) holding it; and
//! `PDFXrefStreamParser` for xref streams.

use std::collections::BTreeMap;
use std::rc::Rc;

use super::document::CosParser;
use super::lexer::Lexer;
use super::objects::{Parsed, into_object};
use super::resolver::dictionary_int;
use super::source::{InputStreamSource, SequentialSource};
use crate::tika::pdf::cos::{Object, ObjectKey, PdfError, PdfResult, Stream};
use crate::tika::pdf::filter::decode_stream;

/// More xref stream rows than this are refused rather than iterated.
const LARGEST_XREF_STREAM_ROWS: u64 = 2_000_000;
/// Maximum times a single object stream may be re-read across one xref table.
const MAX_OBJECT_STREAM_REREADS: usize = 64;
/// Maximum cumulative decoded bytes across all object stream reads (512 MiB).
pub(super) const MAX_OBJECT_STREAM_DECODED_BYTES: u64 =
    (crate::tika::pdf::filter::MAXIMUM_DECODED as u64) * 2;
/// The image's `MaxHeapSize` (JDK 21 ergonomics: a quarter of its 8 GiB
/// container, measured): no larger array can be allocated. A smaller one
/// is assumed to fit (a fresh JVM allocated 2,071,986,160 bytes); only a
/// heap already nearly full would make it an `OutOfMemoryError` too.
const MAXIMUM_HEAP: usize = 2_074_083_328;

/// The key of `n g` as Java builds it from a `long` and an `int`.
pub(crate) fn object_key(number: i64, generation: i32) -> ObjectKey {
    ObjectKey {
        number: number as u64,
        generation: generation as u32,
    }
}

#[cold]
#[inline(never)]
fn wrong_object_error(key: ObjectKey, number: i64, generation: i32, offset: i64) -> PdfError {
    PdfError::Io(format!(
        "XREF for {}:{} points to wrong object: {number}:{generation} at offset {offset}",
        key.number as i64, key.generation as i32
    ))
}

#[cold]
#[inline(never)]
fn stream_without_dictionary_error(offset: i64) -> PdfError {
    PdfError::Io(format!(
        "Stream not preceded by dictionary (offset: {offset})."
    ))
}

#[cold]
#[inline(never)]
fn compressed_or_missing_error(number: i64, generation: i32) -> PdfError {
    PdfError::Io(format!(
        "Object must be defined and must not be compressed object: {number}:{generation}"
    ))
}

#[cold]
#[inline(never)]
fn recursion_error(number: i64, generation: i32) -> PdfError {
    PdfError::Io(format!(
        "Possible recursion detected when dereferencing object {number} {generation}"
    ))
}

impl CosParser<'_> {
    /// `parseObjectDynamically(number, generation, requireExisting...)`:
    /// the pool object afterwards (`None` for Java's `null`).
    pub(crate) fn parse_object_dynamically(
        &mut self,
        number: i64,
        generation: i32,
        require_existing_not_compressed: bool,
    ) -> PdfResult<Option<Object>> {
        if self.object_depth >= super::document::MAX_OBJECT_DEPTH {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::StackDepth,
                "COS object dereferencing exceeds recursion limit".into(),
            ));
        }
        self.object_depth += 1;
        let key = object_key(number, generation);
        if !self.pool.table.contains_key(&key) {
            let mut offset = self.document_xref.get(&key).copied();
            if offset.is_none() {
                match self.bf_lookup_and_cache(key) {
                    Ok(found) => offset = found,
                    Err(error) => {
                        self.object_depth -= 1;
                        return Err(error);
                    }
                }
            }
            if require_existing_not_compressed && offset.is_none_or(|offset| offset <= 0) {
                self.object_depth -= 1;
                return Err(compressed_or_missing_error(number, generation));
            }
            if self.in_progress.contains(&key) {
                self.object_depth -= 1;
                return Err(recursion_error(number, generation));
            }
            self.in_progress.insert(key);
            let outcome = match offset {
                None => {
                    self.pool.table.insert(key, Ok(Object::Null));
                    Ok(())
                }
                Some(offset) if offset > 0 => self.parse_file_object(offset, key),
                Some(offset) => self.parse_object_stream(offset.wrapping_neg() as i32),
            };
            self.in_progress.remove(&key);
            if let Err(error) = outcome {
                self.object_depth -= 1;
                return Err(error);
            }
        }
        self.object_depth -= 1;
        Ok(self
            .pool
            .table
            .get(&key)
            .and_then(|object| object.clone().ok()))
    }

    #[inline(never)]
    fn bf_lookup_and_cache(&mut self, key: ObjectKey) -> PdfResult<Option<i64>> {
        self.bf_search_for_objects()?;
        let offset = self
            .bf_objects
            .as_ref()
            .and_then(|found| found.get(&key).copied());
        if let Some(found) = offset {
            self.document_xref.insert(key, found);
        }
        Ok(offset)
    }

    /// `parseFileObject(offset, key, pdfObject)`.
    fn parse_file_object(&mut self, offset: i64, key: ObjectKey) -> PdfResult<()> {
        self.lexer.source.seek(offset)?;
        let number = self.lexer.read_object_number()?;
        let generation = self.lexer.read_generation_number()?;
        self.lexer.read_expected_string(b"obj")?;
        if number != key.number as i64 || generation != key.generation as i32 {
            return Err(wrong_object_error(key, number, generation, offset));
        }
        self.lexer.skip_spaces()?;
        let parsed = self.lexer.parse_dir_object()?;
        let end = self.lexer.read_string()?;
        let object = if end == b"stream" {
            self.lexer.source.rewind(end.len())?;
            let Some(Parsed::Object(Object::Dictionary(dictionary))) = parsed else {
                return Err(stream_without_dictionary_error(offset));
            };
            let stream = self.parse_cos_stream(&dictionary)?;
            Some(self.finish_file_stream(key, stream)?)
        } else {
            self.finish_file_non_stream(key, parsed)?
        };
        if let Some(object) = object {
            self.pool.table.insert(key, Ok(object));
        }
        Ok(())
    }

    #[inline(never)]
    fn finish_file_stream(&mut self, key: ObjectKey, mut stream: Stream) -> PdfResult<Object> {
        if let Some(security) = &self.security {
            stream = security.decrypt_stream_object(key, &stream, &self.pool)?;
        }
        self.lexer.skip_spaces()?;
        let end = self.lexer.read_line()?;
        if !end.starts_with(b"endobj")
            && end.starts_with(b"endstream")
            && super::xref::java_trim(&end[9..]).is_empty()
        {
            self.lexer.read_line()?;
        }
        Ok(Object::Stream(Rc::new(stream)))
    }

    #[inline(never)]
    fn finish_file_non_stream(
        &mut self,
        key: ObjectKey,
        parsed: Option<Parsed>,
    ) -> PdfResult<Option<Object>> {
        match parsed {
            None => Ok(None),
            Some(parsed) => {
                let object = into_object(parsed);
                Ok(Some(match &self.security {
                    Some(security) => security.decrypt_object(key, &object, &self.pool)?,
                    None => object,
                }))
            }
        }
    }

    /// `parseObjectStream(objstmObjNr)`: the objects of the stream that
    /// the xref places there join the pool. An `IOException` while reading
    /// the stream leaves them all out.
    pub(crate) fn parse_object_stream(&mut self, stream_number: i32) -> PdfResult<()> {
        let Some(Object::Stream(stream)) =
            self.parse_object_dynamically(i64::from(stream_number), 0, true)?
        else {
            return Ok(());
        };
        let reads = self.object_stream_reads.entry(stream_number).or_insert(0);
        *reads += 1;
        if *reads > MAX_OBJECT_STREAM_REREADS {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::WallClock,
                format!(
                    "object stream {stream_number} decoded more than {MAX_OBJECT_STREAM_REREADS} times"
                ),
            ));
        }
        let objects = match self.read_object_stream(&stream) {
            Ok(objects) => objects,
            Err(PdfError::Io(_)) => return Ok(()),
            Err(error) => return Err(error),
        };
        for (number, object) in objects {
            let key = object_key(number, 0);
            let Some(table) = self.resolver.table() else {
                return Err(PdfError::Runtime("NullPointerException".into()));
            };
            if table.get(&key).copied() != Some(-i64::from(stream_number)) {
                continue;
            }
            self.set_pool_object(key, object);
        }
        Ok(())
    }

    /// `new PDFObjectStreamParser(stream, document).parse()`: each
    /// object's number and value (`None` for `null`), in offset order.
    pub(crate) fn read_object_stream(
        &mut self,
        stream: &Stream,
    ) -> PdfResult<Vec<(i64, Option<Object>)>> {
        let decoded = decode_stream(stream, &self.pool)?;
        self.object_stream_decoded_bytes = self
            .object_stream_decoded_bytes
            .saturating_add(decoded.len() as u64);
        if self.object_stream_decoded_bytes > MAX_OBJECT_STREAM_DECODED_BYTES {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::Heap,
                format!("decoded object streams beyond {MAX_OBJECT_STREAM_DECODED_BYTES} bytes"),
            ));
        }
        let count = dictionary_int(&self.pool, &stream.dictionary, "N", -1)?;
        if count == -1 {
            return Err(PdfError::Io("/N entry missing in object stream".into()));
        }
        if count < 0 {
            return Err(PdfError::Io(format!(
                "Illegal /N entry in object stream: {count}"
            )));
        }
        let first = dictionary_int(&self.pool, &stream.dictionary, "First", -1)?;
        if first == -1 {
            return Err(PdfError::Io("/First entry missing in object stream".into()));
        }
        if first < 0 {
            return Err(PdfError::Io(format!(
                "Illegal /First entry in object stream: {first}"
            )));
        }
        let mut lexer = Lexer::new(InputStreamSource::new(vec![&decoded]), true, false);
        let first_position = i64::from(first) - 1;
        let mut offsets = BTreeMap::new();
        for _ in 0..count {
            if lexer.source.position() >= first_position {
                break;
            }
            let number = lexer.read_object_number()?;
            let offset = lexer.read_long()? as i32;
            offsets.insert(offset, number);
        }
        let mut objects = Vec::with_capacity(offsets.len());
        for (offset, number) in offsets {
            let position = lexer.source.position();
            let target = first.wrapping_add(offset);
            if target > 0 && position < i64::from(target) {
                let skip = (target - position as i32) as usize;
                let remaining = decoded.len().saturating_sub(position.max(0) as usize);
                // `readFully` allocates `skip` bytes, reads what is left and
                // throws `EOFException`: the same without the allocation, or
                // the `OutOfMemoryError` of an array larger than the heap.
                if skip > remaining {
                    return Err(if skip > MAXIMUM_HEAP {
                        PdfError::Runtime("java.lang.OutOfMemoryError: Java heap space".into())
                    } else {
                        PdfError::Io("java.io.EOFException".into())
                    });
                }
                lexer.source.read_fully(skip)?;
            }
            let object = lexer.parse_dir_object()?.map(into_object);
            objects.push((number, object));
        }
        Ok(objects)
    }

    /// `PDFXrefStreamParser(stream, document, resolver).parse()`.
    pub(crate) fn parse_xref_stream_entries(&mut self, stream: &Stream) -> PdfResult<()> {
        let decoded = decode_stream(stream, &self.pool)?;
        let widths = self.xref_stream_widths(stream)?;
        let mut numbers = self.xref_stream_index(stream)?;
        let row_length: usize = widths.iter().sum();
        if row_length == 0 && numbers.has_next() {
            return Err(PdfError::Io("Incorrect /W array in XRef: [0, 0, 0]".into()));
        }
        let mut source = InputStreamSource::new(vec![&decoded]);
        let mut row = vec![0_u8; row_length];
        let mut rows = 0_u64;
        while !source.is_eof()? && numbers.has_next() {
            rows += 1;
            if rows > LARGEST_XREF_STREAM_ROWS {
                return Err(PdfError::Undecidable(
                    crate::tika::Undecidable::Heap,
                    "an xref stream with too many rows".into(),
                ));
            }
            source.read_into(&mut row, 0, row_length)?;
            let number = numbers.next_number();
            let kind = if widths[0] == 0 {
                1
            } else {
                field(&row, 0, widths[0]) as i32
            };
            if kind == 0 {
                continue;
            }
            let offset = field(&row, widths[0], widths[1]);
            let generation = if kind == 1 {
                field(&row, widths[0] + widths[1], widths[2]) as i32
            } else {
                0
            };
            let key = object_key(number, generation);
            self.resolver.set_xref(
                key,
                if kind == 1 {
                    offset
                } else {
                    offset.wrapping_neg()
                },
            );
        }
        Ok(())
    }

    /// `/W`: three non-negative widths summing to at most 20.
    fn xref_stream_widths(&self, stream: &Stream) -> PdfResult<[usize; 3]> {
        let Some(Object::Array(array)) = self.pool.lookup(&stream.dictionary, "W")? else {
            return Err(PdfError::Io("/W array is missing in Xref stream".into()));
        };
        if array.len() != 3 {
            return Err(PdfError::Io(
                "Wrong number of values for /W array in XRef: [0, 0, 0]".into(),
            ));
        }
        let mut widths = [0_i32; 3];
        for (width, element) in widths.iter_mut().zip(array.iter()) {
            *width = match element {
                // `COSArray.getInt(index, 0)`: a number's `intValue`.
                number @ (Object::Integer(_) | Object::Real(_)) => number.as_i32().unwrap_or(0),
                _ => 0,
            };
        }
        let text = format!("[{}, {}, {}]", widths[0], widths[1], widths[2]);
        if widths.iter().any(|&width| width < 0)
            || widths.iter().map(|&w| i64::from(w)).sum::<i64>() > 20
        {
            return Err(PdfError::Io(format!("Incorrect /W array in XRef: {text}")));
        }
        Ok(widths.map(|width| width as usize))
    }

    /// `/Index` (default `[0 /Size]`) as `ObjectNumbers`.
    fn xref_stream_index(&self, stream: &Stream) -> PdfResult<ObjectNumbers> {
        let index =
            if let Some(Object::Array(array)) = self.pool.lookup(&stream.dictionary, "Index")? {
                array.to_vec()
            } else {
                let size = dictionary_int(&self.pool, &stream.dictionary, "Size", 0)?;
                vec![Object::Integer(0), Object::Integer(i64::from(size))]
            };
        if index.is_empty() || index.len() % 2 == 1 {
            return Err(PdfError::Io(
                "Wrong number of values for /Index array in XRef: [0, 0, 0]".into(),
            ));
        }
        let mut ranges = Vec::with_capacity(index.len() / 2);
        for pair in index.chunks(2) {
            let (Object::Integer(start), Object::Integer(size)) = (&pair[0], &pair[1]) else {
                return Err(PdfError::Io(
                    "Xref stream must have integer in /Index array".into(),
                ));
            };
            ranges.push((*start, start.wrapping_add(*size)));
        }
        Ok(ObjectNumbers::new(ranges))
    }
}

/// `PDFXrefStreamParser.parseValue`: big-endian, Java's shift wrapping.
fn field(row: &[u8], start: usize, length: usize) -> i64 {
    let mut value: i64 = 0;
    for index in 0..length {
        let shift = ((length - index - 1) * 8) as u32;
        value = value.wrapping_add(i64::from(row[start + index]).wrapping_shl(shift));
    }
    value
}

/// `PDFXrefStreamParser.ObjectNumbers`.
#[derive(Debug)]
struct ObjectNumbers {
    /// The `(start, end)` of each range.
    ranges: Vec<(i64, i64)>,
    /// `currentRange`.
    range: usize,
    /// `currentNumber`.
    number: i64,
    /// `currentEnd`.
    end: i64,
}

impl ObjectNumbers {
    /// The iterator at the first range's start.
    fn new(ranges: Vec<(i64, i64)>) -> Self {
        let (number, end) = ranges[0];
        Self {
            ranges,
            range: 0,
            number,
            end,
        }
    }

    /// `hasNext()`.
    fn has_next(&self) -> bool {
        if self.ranges.len() == 1 {
            return self.number < self.end;
        }
        self.range < self.ranges.len() - 1 || self.number < self.end
    }

    /// `next()` (only called after `hasNext()`).
    fn next_number(&mut self) -> i64 {
        if self.number >= self.end {
            self.range += 1;
            (self.number, self.end) = self.ranges[self.range];
        }
        let number = self.number;
        self.number = self.number.wrapping_add(1);
        number
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tika::pdf::cos::Dictionary;

    #[test]
    fn xref_stream_widths_overflow_rejected() {
        let parser = CosParser::new(b"%PDF-1.4\n");
        let mut dict = Dictionary::default();
        dict.set(
            "W",
            Object::Array(Rc::new(vec![
                Object::Integer(i64::from(i32::MAX)),
                Object::Integer(i64::from(i32::MAX)),
                Object::Integer(0),
            ])),
        );
        let stream = Stream {
            dictionary: dict,
            data: Rc::from(Vec::new()),
        };
        let err = parser.xref_stream_widths(&stream).unwrap_err();
        assert!(
            matches!(err, PdfError::Io(ref msg) if msg.contains("Incorrect /W array in XRef")),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn xref_zero_width_with_large_size_rejected() {
        let mut parser = CosParser::new(b"%PDF-1.4\n");
        let mut dict = Dictionary::default();
        dict.set(
            "W",
            Object::Array(Rc::new(vec![
                Object::Integer(0),
                Object::Integer(0),
                Object::Integer(0),
            ])),
        );
        dict.set("Size", Object::Integer(50_000_000));
        let stream = Stream {
            dictionary: dict,
            data: Rc::from(vec![0_u8; 4]),
        };
        let err = parser.parse_xref_stream_entries(&stream).unwrap_err();
        assert!(matches!(err, PdfError::Io(_)), "unexpected error: {err:?}");
    }

    #[test]
    fn i64_min_xref_offset_does_not_overflow() {
        let mut parser = CosParser::new(b"%PDF-1.4\n");
        parser.document_xref.insert(object_key(1, 0), i64::MIN);
        let result = parser.parse_object_dynamically(1, 0, false);
        assert!(
            matches!(result, Ok(_) | Err(PdfError::Io(_))),
            "unexpected error: {result:?}"
        );
    }

    #[test]
    fn chained_indirect_stream_length_hits_stack_depth() {
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        let chain_len = 270_i64;
        for id in 1..chain_len {
            offsets.push((id, pdf.len() as i64));
            let body = format!(
                "{id} 0 obj\n<< /Length {} 0 R >>\nstream\n\nendstream\nendobj\n",
                id + 1
            );
            pdf.extend_from_slice(body.as_bytes());
        }
        offsets.push((chain_len, pdf.len() as i64));
        pdf.extend_from_slice(format!("{chain_len} 0 obj\n0\nendobj\n").as_bytes());

        let mut parser = CosParser::new(&pdf);
        for (id, off) in offsets {
            parser.document_xref.insert(object_key(id, 0), off);
        }
        let err = parser.parse_object_dynamically(1, 0, false).unwrap_err();
        assert!(
            matches!(
                err,
                PdfError::Undecidable(crate::tika::Undecidable::StackDepth, _)
            ),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn empty_object_stream_referenced_by_many_keys_hits_reread_limit() {
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let stream_offset = pdf.len() as i64;
        pdf.extend_from_slice(
            b"10 0 obj\n<< /Type /ObjStm /N 0 /First 0 /Length 0 >>\nstream\n\nendstream\nendobj\n",
        );

        let mut parser = CosParser::new(&pdf);
        parser
            .document_xref
            .insert(object_key(10, 0), stream_offset);
        for id in 100..200_i64 {
            parser.document_xref.insert(object_key(id, 0), -10);
        }

        let mut err = None;
        for id in 100..200_i64 {
            if let Err(error) = parser.parse_object_dynamically(id, 0, false) {
                err = Some(error);
                break;
            }
        }
        assert!(
            matches!(
                err,
                Some(PdfError::Undecidable(
                    crate::tika::Undecidable::WallClock,
                    _
                ))
            ),
            "unexpected error: {err:?}"
        );
        assert_eq!(
            parser.object_stream_reads.get(&10).copied(),
            Some(MAX_OBJECT_STREAM_REREADS + 1)
        );
    }
}
