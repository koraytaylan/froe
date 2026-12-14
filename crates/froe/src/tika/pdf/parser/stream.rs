//! `COSParser.parseCOSStream`: a stream's bytes by its `/Length` when that
//! checks out, else up to `endstream`/`endobj` through
//! `EndstreamOutputStream`, which drops the line break before the keyword.

use std::rc::Rc;

use super::document::CosParser;
use super::lexer::latin1;
use super::source::SequentialSource;
use crate::tika::pdf::cos::{Dictionary, Object, PdfError, PdfResult, Stream};

/// `STRMBUFLEN`.
const BUFFER_LENGTH: usize = 2048;
/// `ENDSTREAM`.
const ENDSTREAM: &[u8] = b"endstream";
/// `ENDOBJ`.
const ENDOBJ: &[u8] = b"endobj";

/// `EndstreamOutputStream`: the bytes written, less a final CR, LF or
/// CR LF.
#[derive(Debug, Default)]
struct EndstreamOutput {
    /// What reached the underlying stream.
    out: Vec<u8>,
    /// A CR is held back.
    has_cr: bool,
    /// An LF is held back.
    has_lf: bool,
    /// `pos`: bytes written.
    position: usize,
    /// Whether line breaks are filtered (decided on the first long write).
    must_filter: bool,
}

impl EndstreamOutput {
    /// A filtering output.
    fn new() -> Self {
        Self {
            must_filter: true,
            ..Self::default()
        }
    }

    /// `write(b, 0, len)`.
    fn write(&mut self, bytes: &[u8]) {
        let mut length = bytes.len();
        if self.position == 0 && length > 10 {
            self.must_filter = bytes[..10]
                .iter()
                .map(|&byte| byte as i8)
                .any(|byte| byte < 0x09 || byte > 0x0A && byte < 0x20 && byte != 0x0D);
        }
        if self.must_filter {
            if self.has_cr {
                self.has_cr = false;
                if !self.has_lf && length == 1 && bytes[0] == b'\n' {
                    return;
                }
                self.out.push(b'\r');
            }
            if self.has_lf {
                self.out.push(b'\n');
                self.has_lf = false;
            }
            if length > 0 {
                if bytes[length - 1] == b'\r' {
                    self.has_cr = true;
                    length -= 1;
                } else if bytes[length - 1] == b'\n' {
                    self.has_lf = true;
                    length -= 1;
                    if length > 0 && bytes[length - 1] == b'\r' {
                        self.has_cr = true;
                        length -= 1;
                    }
                }
            }
        }
        self.out.extend_from_slice(&bytes[..length]);
        self.position += length;
    }

    /// `flush()`: a lone CR is written.
    fn flush(&mut self) {
        if self.has_cr && !self.has_lf {
            self.out.push(b'\r');
            self.position += 1;
        }
        self.has_cr = false;
        self.has_lf = false;
    }
}

#[cold]
#[inline(never)]
fn wrong_length_type_error(other: &Object) -> PdfError {
    PdfError::Io(format!("Wrong type of length object: {}", type_name(other)))
}

impl CosParser<'_> {
    /// `parseCOSStream(dic)`: positioned at `stream`.
    pub(crate) fn parse_cos_stream(&mut self, dictionary: &Dictionary) -> PdfResult<Stream> {
        self.lexer.read_string()?;
        self.lexer.skip_white_spaces()?;
        let is_object_stream = matches!(
            self.pool.lookup(dictionary, "Type")?,
            Some(Object::Name(name)) if &*name == "ObjStm"
        );
        let length_object = self.get_length(dictionary.get("Length"), is_object_stream)?;
        self.finish_cos_stream(dictionary, length_object)
    }

    #[inline(never)]
    fn finish_cos_stream(
        &mut self,
        dictionary: &Dictionary,
        length_object: Option<Object>,
    ) -> PdfResult<Stream> {
        // `createCOSStream`: a new `COSStream` sets `/Length 0` first, so
        // `/Length` leads its keys, then the dictionary's entries follow.
        let mut stream_dictionary = Dictionary::new();
        stream_dictionary.set("Length", Object::Integer(0));
        for (key, value) in dictionary.entries() {
            stream_dictionary.set(key, value.clone());
        }
        let length = length_object.as_ref().and_then(Object::as_i64);
        let data = match length {
            Some(length) if self.validate_stream_length(length)? => {
                let start = self.lexer.source.position() as usize;
                let data = self
                    .lexer
                    .source
                    .slice(start, start + length as usize)
                    .to_vec();
                self.lexer.source.seek((start + data.len()) as i64)?;
                stream_dictionary.set("Length", length_object.unwrap_or(Object::Null));
                data
            }
            _ => {
                let data = self.read_until_end_stream()?;
                stream_dictionary.set("Length", Object::Integer(i64::from(data.len() as i32)));
                if let Some(object) =
                    length_object.filter(|_| length.is_some_and(|length| length > 0))
                {
                    stream_dictionary.set("Length", object);
                }
                data
            }
        };
        self.read_end_of_stream()?;
        Ok(Stream {
            dictionary: stream_dictionary,
            data: Rc::from(data),
        })
    }

    /// The keyword after the data: `endstream`, or (leniently) `endobj` or
    /// `endstream` with more glued to it, which is unread.
    fn read_end_of_stream(&mut self) -> PdfResult<()> {
        let keyword = self.lexer.read_string()?;
        if keyword == ENDOBJ {
            self.lexer.source.rewind(ENDOBJ.len())?;
        } else if keyword.len() > 9 && keyword.starts_with(ENDSTREAM) {
            self.lexer.source.rewind(keyword.len() - 9)?;
        } else if keyword != ENDSTREAM {
            return Err(PdfError::Io(format!(
                "Error reading stream, expected='endstream' actual='{}' at offset {}",
                latin1(&keyword),
                self.lexer.source.position()
            )));
        }
        Ok(())
    }

    /// `getLength(lengthBaseObj, streamType)`: the `COSNumber` (an integer
    /// or a real), or `None` (no `/Length`, or a reference to a missing
    /// object).
    fn get_length(
        &mut self,
        length: Option<&Object>,
        is_object_stream: bool,
    ) -> PdfResult<Option<Object>> {
        let value = match length {
            None => return Ok(None),
            Some(Object::Reference(key)) => {
                let key = *key;
                if !self.pool.table.contains_key(&key) {
                    let position = self.lexer.source.position();
                    let java = key.java_key();
                    self.parse_object_dynamically(
                        java.number as i64,
                        java.generation as i32,
                        is_object_stream,
                    )?;
                    self.lexer.source.seek(position)?;
                }
                match self.pool.table.get(&key) {
                    None => return Err(PdfError::Io("Length object content was not read.".into())),
                    Some(Ok(Object::Null)) => return Ok(None),
                    Some(Ok(object)) => object.clone(),
                    Some(Err(error)) => return Err(error.clone()),
                }
            }
            Some(other) => other.clone(),
        };
        match value {
            number @ (Object::Integer(_) | Object::Real(_)) => Ok(Some(number)),
            other => Err(wrong_length_type_error(&other)),
        }
    }

    /// `validateStreamLength(length)`: whether `endstream` follows the
    /// data (the position is kept).
    fn validate_stream_length(&mut self, length: i64) -> PdfResult<bool> {
        let origin = self.lexer.source.position();
        if length <= 0 {
            return Ok(false);
        }
        let end = origin.wrapping_add(length);
        if end > self.file_length {
            return Ok(false);
        }
        self.lexer.source.seek(end)?;
        self.lexer.skip_spaces()?;
        let found = self.is_string_bytes(ENDSTREAM)?;
        self.lexer.source.seek(origin)?;
        Ok(found)
    }

    /// `readUntilEndStream(new EndstreamOutputStream(out))`, in the same
    /// 2048-byte chunks.
    fn read_until_end_stream(&mut self) -> PdfResult<Vec<u8>> {
        let mut output = EndstreamOutput::new();
        let mut buffer = [0_u8; BUFFER_LENGTH];
        let mut matched = 0;
        let mut keyword = ENDSTREAM;
        loop {
            let read =
                self.lexer
                    .source
                    .read_into(&mut buffer, matched, BUFFER_LENGTH - matched)?;
            if read <= 0 {
                break;
            }
            let size = read as usize + matched;
            let index = scan_for_keyword(&buffer[..size], &mut matched, &mut keyword);
            let content = index.saturating_sub(matched);
            if content > 0 {
                output.write(&buffer[..content]);
            }
            if matched == keyword.len() {
                self.lexer.source.rewind(size - content)?;
                break;
            }
            buffer[..matched].copy_from_slice(&keyword[..matched]);
        }
        output.flush();
        Ok(output.out)
    }
}

/// The inner loop of `readUntilEndStream` over one chunk (bytes before
/// `matched` are an earlier partial match): the index it stopped at.
fn scan_for_keyword(buffer: &[u8], matched: &mut usize, keyword: &mut &'static [u8]) -> usize {
    let size = buffer.len();
    let max_quick_test = size as i64 - 5;
    let mut index = *matched;
    while index < size {
        let quick = index + 5;
        if *matched == 0 && (quick as i64) < max_quick_test {
            let byte = buffer[quick];
            if !(b'a'..=b't').contains(&byte) {
                index = quick + 1;
                continue;
            }
        }
        let byte = buffer[index];
        if byte == keyword[*matched] {
            *matched += 1;
            if *matched == keyword.len() {
                return index + 1;
            }
        } else if *matched == 3 && byte == ENDOBJ[3] {
            *keyword = ENDOBJ;
            *matched += 1;
        } else {
            *matched = if byte == b'e' {
                1
            } else if byte == b'n' && *matched == 7 {
                2
            } else {
                0
            };
            *keyword = ENDSTREAM;
        }
        index += 1;
    }
    index
}

/// `getClass().getSimpleName()` of a COS object.
pub(crate) fn type_name(object: &Object) -> &'static str {
    match object {
        Object::Null => "COSNull",
        Object::Boolean(_) => "COSBoolean",
        Object::Integer(_) => "COSInteger",
        Object::Real(_) => "COSFloat",
        Object::Name(_) => "COSName",
        Object::String(_) => "COSString",
        Object::Array(_) => "COSArray",
        Object::Dictionary(_) => "COSDictionary",
        Object::Stream(_) => "COSStream",
        Object::Reference(_) => "COSObject",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endstream_output_drops_the_final_line_break() {
        let mut output = EndstreamOutput::new();
        output.write(b"abc\r\n");
        output.flush();
        assert_eq!(output.out, b"abc");
        let mut output = EndstreamOutput::new();
        output.write(b"abc\r");
        output.flush();
        assert_eq!(output.out, b"abc\r");
    }
}
