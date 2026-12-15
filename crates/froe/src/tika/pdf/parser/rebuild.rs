//! `COSParser.rebuildTrailer` and the searches it relies on: a trailer
//! dictionary anywhere in the file, the catalog and info dictionaries
//! among all objects, and the objects inside every object stream.

use super::KeyedHashMap;
use super::document::CosParser;
use super::dynamic::{MAX_OBJECT_STREAM_DECODED_BYTES, object_key};
use super::lexer::Lexer;
use super::resolver::dictionary_int;
use super::source::{InputStreamSource, SequentialSource};
use super::xref::MINIMUM_SEARCH_OFFSET;
use crate::tika::pdf::cos::{Dictionary, Object, ObjectKey, PdfError, PdfResult};
use crate::tika::pdf::filter::decode_stream;

/// `isInfo(dictionary)`.
fn is_info(dictionary: &Dictionary) -> bool {
    if ["Parent", "A", "Dest"]
        .iter()
        .any(|key| dictionary.contains(key))
    {
        return false;
    }
    [
        "ModDate",
        "Title",
        "Author",
        "Subject",
        "Keywords",
        "Creator",
        "Producer",
        "CreationDate",
    ]
    .iter()
    .any(|key| dictionary.contains(key))
}

/// `compareCOSObjects(newObject, newOffset, currentObject,
/// currentOffset)` with the offset `searchForTrailerItems` keeps beside
/// the chosen object: a higher generation of the same object number wins,
/// else the larger offset.
fn compare_candidates(
    new: (ObjectKey, i64),
    current: Option<(ObjectKey, i64)>,
) -> (ObjectKey, i64) {
    let Some(current) = current else {
        return new;
    };
    if current.0.number == new.0.number {
        return if (current.0.generation as i32) < (new.0.generation as i32) {
            new
        } else {
            current
        };
    }
    if new.1 > current.1 { new } else { current }
}

impl CosParser<'_> {
    /// `rebuildTrailer()`: the xref replaced by the brute-force search, the
    /// trailer found or assembled.
    pub(crate) fn rebuild_trailer(&mut self) -> PdfResult<Dictionary> {
        self.bf_search_for_objects()?;
        let found = self.bf_objects.clone().unwrap_or_default();
        self.resolver.reset();
        self.object_stream_reads.clear();
        self.resolver.next_xref_object(0);
        for (key, offset) in found.entries() {
            self.resolver.set_xref(key, offset);
        }
        self.resolver.set_startxref(0, &self.pool)?;
        let trailer = self
            .resolver
            .resolved
            .as_ref()
            .map(|resolved| resolved.trailer.clone())
            .unwrap_or_default();
        self.trailer = Some(trailer);
        let mut object_streams_searched = false;
        if !self.bf_search_for_trailer()? && !self.search_for_trailer_items()? {
            self.bf_search_for_object_streams()?;
            object_streams_searched = true;
            self.search_for_trailer_items()?;
        }
        self.prepare_decryption()?;
        if !object_streams_searched {
            self.bf_search_for_object_streams()?;
        }
        self.trailer_was_rebuilt = true;
        Ok(self.trailer.clone().unwrap_or_default())
    }

    /// Sets an entry of the document's trailer.
    fn set_trailer_item(&mut self, key: &str, value: Object) {
        if let Some(trailer) = self.trailer.as_mut() {
            trailer.set(key, value);
        }
    }

    /// `bfSearchForTrailer(trailer)`: the first `trailer` dictionary whose
    /// `/Root` is a catalog and whose `/Info` is an info dictionary.
    fn bf_search_for_trailer(&mut self) -> PdfResult<bool> {
        let origin = self.lexer.source.position();
        self.lexer.source.seek(MINIMUM_SEARCH_OFFSET)?;
        while !self.lexer.source.is_eof()? {
            if self.is_string(b"trailer")? {
                let position = self.lexer.source.position();
                self.lexer.source.seek(position + 7)?;
                match self.try_trailer_here() {
                    Ok(true) => return Ok(true),
                    Ok(false) => {}
                    Err(PdfError::Io(_)) => continue,
                    Err(error) => return Err(error),
                }
            }
            self.lexer.read()?;
        }
        self.lexer.source.seek(origin)?;
        Ok(false)
    }

    /// The `try` of `bfSearchForTrailer`.
    fn try_trailer_here(&mut self) -> PdfResult<bool> {
        self.lexer.skip_spaces()?;
        let candidate = self.lexer.parse_cos_dictionary()?;
        let reference = |key: &str| match candidate.get(key) {
            Some(Object::Reference(key)) => Some(*key),
            _ => None,
        };
        let (root, info) = (reference("Root"), reference("Info"));
        let mut root_found = false;
        if let Some(root) = root
            && let Some(dictionary) = self.retrieve_by_reference(root)?
        {
            root_found = self.is_catalog(&dictionary)?;
        }
        let mut info_found = false;
        if let Some(info) = info
            && let Some(dictionary) = self.retrieve_by_reference(info)?
        {
            info_found = is_info(&dictionary);
        }
        let (Some(root), Some(info)) = (root, info) else {
            return Ok(false);
        };
        if !(root_found && info_found) {
            return Ok(false);
        }
        self.set_trailer_item("Root", Object::Reference(root));
        self.set_trailer_item("Info", Object::Reference(info));
        if candidate.contains("Encrypt")
            && let Some(encrypt) = reference("Encrypt")
            && self.retrieve_by_reference(encrypt)?.is_some()
        {
            self.set_trailer_item("Encrypt", Object::Reference(encrypt));
        }
        if let Some(id @ Object::Array(_)) = candidate.get("ID") {
            self.set_trailer_item("ID", id.clone());
        }
        Ok(true)
    }

    /// `isCatalog(dictionary)`.
    fn is_catalog(&self, dictionary: &Dictionary) -> PdfResult<bool> {
        Ok(matches!(
            self.pool.lookup(dictionary, "Type")?,
            Some(Object::Name(name)) if &*name == "Catalog"
        ))
    }

    /// `retrieveCOSDictionary(COSObject)`: by the brute-force offset, the
    /// position kept.
    fn retrieve_by_reference(&mut self, key: ObjectKey) -> PdfResult<Option<Dictionary>> {
        let key = key.java_key();
        let Some(offset) = self
            .bf_objects
            .as_ref()
            .and_then(|found| found.get(&key).copied())
        else {
            return Ok(None);
        };
        let position = self.lexer.source.position();
        let dictionary = self.retrieve_dictionary(key, offset)?;
        self.lexer.source.seek(position)?;
        Ok(dictionary)
    }

    /// `retrieveCOSDictionary(key, offset)`: a compressed object from the
    /// pool (its object stream parsed if need be), else the dictionary
    /// parsed at the offset (`None` when it is not one or fails to parse).
    fn retrieve_dictionary(
        &mut self,
        key: ObjectKey,
        offset: i64,
    ) -> PdfResult<Option<Dictionary>> {
        if offset < 0 {
            if !self.pool.table.contains_key(&key) {
                self.parse_object_stream(offset.wrapping_neg() as i32)?;
            }
            return Ok(match self.pool.table.get(&key) {
                Some(Ok(object)) => object.as_dictionary().cloned(),
                _ => None,
            });
        }
        self.lexer.source.seek(offset)?;
        self.lexer.read_object_number()?;
        self.lexer.read_generation_number()?;
        self.lexer.read_expected_string(b"obj")?;
        if self.lexer.peek()? != i32::from(b'<') {
            return Ok(None);
        }
        match self.lexer.parse_cos_dictionary() {
            Ok(dictionary) => Ok(Some(dictionary)),
            Err(PdfError::Io(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// `searchForTrailerItems(trailer)`: the catalog and info dictionary
    /// among all objects found; whether a catalog was.
    fn search_for_trailer_items(&mut self) -> PdfResult<bool> {
        // Iterated as the map is when the loop starts: retrieving a
        // dictionary does not change it.
        let entries = self
            .bf_objects
            .as_ref()
            .map(KeyedHashMap::entries)
            .unwrap_or_default();
        let mut root = None;
        let mut info = None;
        for (key, offset) in entries {
            let Some(dictionary) = self.retrieve_dictionary(key, offset)? else {
                continue;
            };
            if self.is_catalog(&dictionary)? {
                root = Some(compare_candidates((key, offset), root));
            } else if is_info(&dictionary) {
                info = Some(compare_candidates((key, offset), info));
            }
        }
        if let Some((root, _)) = root {
            self.set_trailer_item("Root", Object::Reference(root));
        }
        if let Some((info, _)) = info {
            self.set_trailer_item("Info", Object::Reference(info));
        }
        Ok(root.is_some())
    }

    /// `bfSearchForObjStreams()`: every object stream's objects, recorded
    /// as compressed where the stream comes after their other copies.
    pub(crate) fn bf_search_for_object_streams(&mut self) -> PdfResult<()> {
        let origin = self.lexer.source.position();
        let mut streams: KeyedHashMap<i64, ObjectKey> = KeyedHashMap::new();
        self.lexer.source.seek(MINIMUM_SEARCH_OFFSET)?;
        while !self.lexer.source.is_eof()? {
            if self.is_string(b"/ObjStm")? {
                let position = self.lexer.source.position();
                if let Some(start) = self.search_object_start(position)? {
                    let number = self.lexer.read_object_number()?;
                    let generation = self.lexer.read_generation_number()?;
                    streams.insert(start, object_key(number, generation));
                }
                self.lexer.source.seek(position + 7)?;
            }
            self.lexer.read()?;
        }
        for (offset, key) in streams.entries() {
            self.record_object_stream(offset, key)?;
        }
        self.lexer.source.seek(origin)
    }

    /// One object stream of `bfSearchForObjStreams`.
    fn record_object_stream(&mut self, offset: i64, key: ObjectKey) -> PdfResult<()> {
        let found = self
            .bf_objects
            .as_ref()
            .and_then(|found| found.get(&key).copied());
        if found != Some(offset) {
            return Ok(());
        }
        self.lexer.source.seek(offset)?;
        let number = self.lexer.read_object_number()?;
        let generation = self.lexer.read_generation_number()?;
        self.lexer.read_expected_string(b"obj")?;
        let numbers = match self.read_object_stream_numbers(object_key(number, generation)) {
            Ok(Some(numbers)) => numbers,
            Ok(None) | Err(PdfError::Io(_)) => return Ok(()),
            Err(error) => return Err(error),
        };
        for object_number in numbers {
            let object = object_key(object_number, 0);
            let found = self.bf_objects.as_ref().map(|found| {
                let existing = found.get(&object).copied();
                match existing {
                    Some(existing) if existing < 0 => {
                        found.get(&object_key(existing.wrapping_abs(), 0)).copied()
                    }
                    other => other,
                }
            });
            if found.flatten().is_none_or(|existing| offset > existing) {
                if let Some(found) = self.bf_objects.as_mut() {
                    found.insert(object, -(number));
                }
                let Some(table) = self.resolver.table() else {
                    return Err(PdfError::Runtime("NullPointerException".into()));
                };
                table.insert(object, -(number));
            }
        }
        Ok(())
    }

    /// The `try` of `bfSearchForObjStreams` for one stream: the object
    /// numbers its header lists (`None` when `/First` or `/N` is missing).
    fn read_object_stream_numbers(&mut self, key: ObjectKey) -> PdfResult<Option<Vec<i64>>> {
        let dictionary = self.lexer.parse_cos_dictionary()?;
        let first = dictionary_int(&self.pool, &dictionary, "First", -1)?;
        let count = dictionary_int(&self.pool, &dictionary, "N", -1)?;
        if first == -1 || count == -1 {
            return Ok(None);
        }
        let mut stream = self.parse_cos_stream(&dictionary)?;
        if let Some(security) = &self.security {
            stream = security.decrypt_stream_object(key, &stream, &self.pool)?;
        }
        let decoded = decode_stream(&stream, &self.pool)?;
        self.object_stream_decoded_bytes = self
            .object_stream_decoded_bytes
            .saturating_add(decoded.len() as u64);
        if self.object_stream_decoded_bytes > MAX_OBJECT_STREAM_DECODED_BYTES {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::Heap,
                format!("decoded object streams beyond {MAX_OBJECT_STREAM_DECODED_BYTES} bytes"),
            ));
        }
        for (name, value) in [("N", "/N"), ("First", "/First")] {
            let number = dictionary_int(&self.pool, &stream.dictionary, name, -1)?;
            if number == -1 {
                return Err(PdfError::Io(format!(
                    "{value} entry missing in object stream"
                )));
            }
            if number < 0 {
                return Err(PdfError::Io(format!(
                    "Illegal {value} entry in object stream: {number}"
                )));
            }
        }
        let mut lexer = Lexer::new(InputStreamSource::new(vec![&decoded]), true, false);
        let first_position = i64::from(first) - 1;
        let mut numbers = Vec::new();
        for _ in 0..count.max(0) {
            if lexer.source.position() >= first_position {
                break;
            }
            numbers.push(lexer.read_object_number()?);
            lexer.read_long()?;
        }
        Ok(Some(numbers))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup_parser(pdf: &[u8]) -> CosParser<'_> {
        let mut parser = CosParser::new(pdf);
        parser.bf_search_for_objects().unwrap();
        parser.resolver.next_xref_object(0);
        parser.resolver.set_startxref(0, &parser.pool).unwrap();
        parser
    }

    #[test]
    fn first_bounds_object_number_parsing_in_rebuild() {
        let header_and_body = b"10 0 20 0 30 0 \n";
        let pdf = format!(
            "%PDF-1.4\n1 0 obj\n<< /Type /ObjStm /N 1000000 /First 5 /Length {} >>\nstream\n10 0 20 0 30 0 \nendstream\nendobj\n",
            header_and_body.len()
        );
        let mut parser = setup_parser(pdf.as_bytes());
        parser.bf_search_for_object_streams().unwrap();

        let found = parser.bf_objects.as_ref().unwrap();
        assert_eq!(found.get(&object_key(10, 0)), Some(&-1));
        assert_eq!(found.get(&object_key(20, 0)), None);
        assert_eq!(found.get(&object_key(30, 0)), None);
    }

    #[test]
    fn first_zero_with_huge_count_breaks_immediately_in_rebuild() {
        let pdf = b"%PDF-1.4\n1 0 obj\n<< /Type /ObjStm /N 1000000 /First 0 /Length 0 >>\nstream\n\nendstream\nendobj\n";
        let mut parser = setup_parser(pdf);
        parser.bf_search_for_object_streams().unwrap();
        assert!(parser.resolver.table().unwrap().is_empty());
    }

    #[test]
    fn cumulative_objstm_decoded_bytes_exceeding_budget_returns_heap_undecidable() {
        let stream_body = b"100 0 0\n";
        let pdf = format!(
            "%PDF-1.4\n\
             10 0 obj\n<< /Type /ObjStm /N 1 /First 5 /Length {} >>\nstream\n100 0 0\nendstream\nendobj\n\
             20 0 obj\n<< /Type /ObjStm /N 1 /First 5 /Length {} >>\nstream\n100 0 0\nendstream\nendobj\n",
            stream_body.len(),
            stream_body.len()
        );
        let mut parser = setup_parser(pdf.as_bytes());
        parser.object_stream_decoded_bytes = MAX_OBJECT_STREAM_DECODED_BYTES - 10;

        let err = parser.bf_search_for_object_streams().unwrap_err();
        assert!(
            matches!(
                err,
                PdfError::Undecidable(crate::tika::Undecidable::Heap, _)
            ),
            "unexpected error: {err:?}"
        );
        assert!(parser.object_stream_decoded_bytes > MAX_OBJECT_STREAM_DECODED_BYTES);
    }
}
