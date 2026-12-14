//! `PDFParser.parse` and `COSParser`'s top level: the header, the trailer
//! (from the xref chain or rebuilt), decryption and the initial parse of
//! every object reachable from the catalog and the info dictionary.

use std::collections::{HashMap, HashSet};

use super::KeyedHashMap;
use super::lexer::{Lexer, latin1};
use super::number::java_parse_float;
use super::resolver::XrefTrailerResolver;
use super::source::{RandomAccessSource, SequentialSource};
use crate::tika::pdf::cos::{Dictionary, Object, ObjectKey, Objects, PdfError, PdfResult};
use crate::tika::pdf::crypt::SecurityHandler;

/// Maximum recursion depth for dynamic object parsing and recursive dictionary traversal.
pub(super) const MAX_OBJECT_DEPTH: usize = 256;

/// `COSParser` with the `COSDocument` it fills.
#[derive(Debug)]
pub(crate) struct CosParser<'a> {
    /// `BaseParser` over the file.
    pub(crate) lexer: Lexer<RandomAccessSource<'a>>,
    /// `fileLen`.
    pub(crate) file_length: i64,
    /// The object pool: an object is present once parsed (`getObject()`
    /// not `null`).
    pub(crate) pool: Objects,
    /// Pool objects whose dereferencing started and did not finish.
    pub(crate) in_progress: HashSet<ObjectKey>,
    /// `COSDocument.getXrefTable()`.
    pub(crate) document_xref: HashMap<ObjectKey, i64>,
    /// `COSDocument.getTrailer()`.
    pub(crate) trailer: Option<Dictionary>,
    /// `COSDocument.getVersion()`.
    pub(crate) header_version: f32,
    /// `xrefTrailerResolver`.
    pub(crate) resolver: XrefTrailerResolver,
    /// `bfSearchCOSObjectKeyOffsets`.
    pub(crate) bf_objects: Option<KeyedHashMap<ObjectKey, i64>>,
    /// `lastEOFMarker`.
    pub(crate) last_eof_marker: Option<i64>,
    /// `bfSearchXRefTablesOffsets`.
    pub(crate) bf_xref_tables: Option<Vec<i64>>,
    /// `bfSearchXRefStreamsOffsets`.
    pub(crate) bf_xref_streams: Option<Vec<i64>>,
    /// Whether `encryption` is set.
    pub(crate) encryption_prepared: bool,
    /// `securityHandler`.
    pub(crate) security: Option<SecurityHandler>,
    /// `trailerWasRebuild`.
    pub(crate) trailer_was_rebuilt: bool,
    /// Pool entries an object stream re-read gave a new object
    /// (`COSObject.setObject` over a loaded one): what was held of the old
    /// object stays the old object.
    pub(crate) replaced: HashSet<ObjectKey>,
    /// Bare `R`s that took a pool object in `parseDictObjects`, with the
    /// key of the object they share (until it is replaced).
    pub(crate) bare_aliases: HashMap<ObjectKey, ObjectKey>,
    /// Current recursion depth of `parse_object_dynamically`.
    pub(crate) object_depth: usize,
    /// Current recursion depth of `parse_dictionary_recursive`.
    pub(crate) dictionary_depth: usize,
    /// Number of times each object stream number has been decoded.
    pub(crate) object_stream_reads: HashMap<i32, usize>,
    /// Cumulative decoded bytes across all object stream reads.
    pub(crate) object_stream_decoded_bytes: u64,
}

/// `String.split("-")`: trailing empty parts dropped.
fn split_on_dash(text: &[u8]) -> Vec<&[u8]> {
    let mut parts: Vec<&[u8]> = text.split(|&byte| byte == b'-').collect();
    while parts.last().is_some_and(|part| part.is_empty()) {
        parts.pop();
    }
    parts
}

/// `header.matches(marker + "\\d.\\d")`.
fn matches_version(header: &[u8], marker: &[u8]) -> bool {
    header.len() == marker.len() + 3
        && header.starts_with(marker)
        && header[marker.len()].is_ascii_digit()
        && !matches!(header[marker.len() + 1], b'\n' | b'\r' | 0x85)
        && header[marker.len() + 2].is_ascii_digit()
}

/// Where `needle` first occurs in `haystack`.
fn index_of(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

impl<'a> CosParser<'a> {
    /// `new PDFParser(source, "")` over the file's bytes.
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self {
            lexer: Lexer::new(RandomAccessSource::new(bytes), true, false),
            file_length: bytes.len() as i64,
            pool: Objects::default(),
            in_progress: HashSet::new(),
            document_xref: HashMap::new(),
            trailer: None,
            header_version: 1.4,
            resolver: XrefTrailerResolver::default(),
            bf_objects: None,
            last_eof_marker: None,
            bf_xref_tables: None,
            bf_xref_streams: None,
            encryption_prepared: false,
            security: None,
            trailer_was_rebuilt: false,
            replaced: HashSet::new(),
            bare_aliases: HashMap::new(),
            object_depth: 0,
            dictionary_depth: 0,
            object_stream_reads: HashMap::new(),
            object_stream_decoded_bytes: 0,
        }
    }

    /// `PDFParser.parse()`.
    pub(crate) fn parse(&mut self) -> PdfResult<()> {
        if !self.parse_header(b"%PDF-", b"1.4")? {
            self.parse_header(b"%FDF-", b"1.0")?;
        }
        self.initial_parse()
    }

    /// `parseHeader(marker, defaultVersion)`.
    fn parse_header(&mut self, marker: &[u8], default_version: &[u8]) -> PdfResult<bool> {
        let mut header = self.lexer.read_line()?;
        if index_of(&header, marker).is_none() {
            header = self.lexer.read_line()?;
            while index_of(&header, marker).is_none() {
                if header.first().is_some_and(u8::is_ascii_digit) {
                    break;
                }
                header = self.lexer.read_line()?;
            }
        }
        let Some(start) = index_of(&header, marker) else {
            self.lexer.source.seek(0)?;
            return Ok(false);
        };
        header.drain(..start);
        if !matches_version(&header, marker) {
            if header.len() < marker.len() + 3 {
                header = [marker, default_version].concat();
            } else {
                let garbage = header.len() - (marker.len() + 3) + 1;
                header.truncate(marker.len() + 3);
                self.lexer.source.rewind(garbage)?;
            }
        }
        let parts = split_on_dash(&header);
        let mut version = -1.0;
        if parts.len() == 2 {
            let text = latin1(parts[1]);
            if text.trim_matches(|character: char| character <= ' ') == "NaN" {
                version = f32::NAN;
            } else if let Some(parsed) = java_parse_float(&text) {
                version = parsed;
            }
        }
        if version < 0.0 {
            version = 1.7;
        }
        self.header_version = version;
        self.lexer.source.seek(0)?;
        Ok(true)
    }

    /// `PDFParser.initialParse()`.
    fn initial_parse(&mut self) -> PdfResult<()> {
        let trailer = self.retrieve_trailer()?;
        let root = self.parse_trailer_values(&trailer)?;
        let Some(root_key) = root.filter(|&key| {
            self.pool.table.get(&key).is_some_and(
                |object| matches!(object, Ok(found) if found.as_dictionary().is_some()),
            )
        }) else {
            return Err(PdfError::Io(
                "Expected root dictionary, but got this: null".into(),
            ));
        };
        self.add_catalog_type(root_key);
        let root = self.pooled(root_key);
        self.replaced.clear();
        self.parse_dict_objects(&root)?;
        let trailer = self.trailer.clone().unwrap_or_default();
        if let Some(info) = self.pool.lookup(&trailer, "Info")?
            && info.as_dictionary().is_some()
        {
            self.parse_dict_objects(&info)?;
        }
        // `initialParse` holds the catalog object itself: when a re-read
        // object stream replaced the pool entry, it goes on with the old one.
        let detached = self.replaced.contains(&root_key).then_some(root);
        let root = self
            .check_pages(root_key, detached)?
            .unwrap_or_else(|| self.pooled(root_key));
        let pages = root
            .as_dictionary()
            .map(|dictionary| self.pool.lookup(dictionary, "Pages"))
            .transpose()?
            .flatten();
        if pages.as_ref().and_then(Object::as_dictionary).is_none() {
            return Err(PdfError::Io("Page tree root must be a dictionary".into()));
        }
        Ok(())
    }

    /// A parsed pool object (`null` as [`Object::Null`]).
    pub(crate) fn pooled(&self, key: ObjectKey) -> Object {
        match self.pool.table.get(&key) {
            Some(Ok(object)) => object.clone(),
            _ => Object::Null,
        }
    }

    /// In lenient mode a catalog without `/Type` gets `/Type /Catalog`.
    fn add_catalog_type(&mut self, root_key: ObjectKey) {
        if let Some(Ok(root)) = self.pool.table.get_mut(&root_key) {
            let dictionary = match root {
                Object::Dictionary(dictionary) => std::rc::Rc::make_mut(dictionary),
                Object::Stream(stream) => &mut std::rc::Rc::make_mut(stream).dictionary,
                _ => return,
            };
            if !dictionary.contains("Type") {
                dictionary.set("Type", Object::Name("Catalog".into()));
            }
        }
    }

    /// `retrieveTrailer()`.
    fn retrieve_trailer(&mut self) -> PdfResult<Dictionary> {
        let mut trailer = None;
        let mut rebuild = false;
        match self.get_startxref_offset() {
            Ok(offset) if offset > -1 => match self.parse_xref(offset) {
                Ok(parsed) => trailer = Some(parsed),
                Err(PdfError::Io(_)) => rebuild = true,
                Err(error) => return Err(error),
            },
            Ok(_) | Err(PdfError::Io(_)) => rebuild = true,
            Err(error) => return Err(error),
        }
        if trailer
            .as_ref()
            .is_some_and(|trailer| trailer.get("Root").is_none())
        {
            rebuild = true;
        }
        if rebuild {
            return self.rebuild_trailer();
        }
        self.prepare_decryption()?;
        if self
            .bf_objects
            .as_ref()
            .is_some_and(|found| !found.is_empty())
        {
            self.bf_search_for_object_streams()?;
        }
        Ok(trailer.unwrap_or_default())
    }

    /// `parseTrailerValuesDynamically`: every reference in the trailer is
    /// parsed; the root's key (`getCOSObject(ROOT)`) comes back.
    fn parse_trailer_values(&mut self, trailer: &Dictionary) -> PdfResult<Option<ObjectKey>> {
        let references: Vec<ObjectKey> = trailer
            .entries()
            .filter_map(|(_, value)| match value {
                Object::Reference(key) => Some(*key),
                _ => None,
            })
            .collect();
        for key in references {
            let key = key.java_key();
            self.parse_object_dynamically(key.number as i64, key.generation as i32, false)?;
        }
        match trailer.get("Root") {
            Some(Object::Reference(key)) => Ok(Some(*key)),
            _ => Err(PdfError::Io(
                "Missing root object specification in trailer.".into(),
            )),
        }
    }

    /// `prepareDecryption()`.
    pub(crate) fn prepare_decryption(&mut self) -> PdfResult<()> {
        if self.encryption_prepared {
            return Ok(());
        }
        let trailer = self.trailer.clone().unwrap_or_default();
        let encrypt = match trailer.get("Encrypt") {
            None | Some(Object::Null) => return Ok(()),
            Some(Object::Reference(key)) => {
                self.parse_dictionary_recursive(*key)?;
                self.pooled(*key)
            }
            Some(other) => other.clone(),
        };
        self.encryption_prepared = true;
        let Some(encrypt) = encrypt.as_dictionary() else {
            return Err(PdfError::Io(
                "Error (NullPointerException) while creating security handler for decryption"
                    .into(),
            ));
        };
        SecurityHandler::check_filter(encrypt, &self.pool)?;
        let document_id = match self.pool.lookup(&trailer, "ID")? {
            Some(Object::Array(array)) => Some(array),
            _ => None,
        };
        let handler = SecurityHandler::with_document_id(
            encrypt,
            &self.pool,
            document_id.as_deref().map(Vec::as_slice),
        )?;
        self.security = Some(handler);
        Ok(())
    }

    /// `parseDictionaryRecursive`: the encryption dictionary and the
    /// unparsed references in it, recursively.
    fn parse_dictionary_recursive(&mut self, key: ObjectKey) -> PdfResult<()> {
        if self.dictionary_depth >= MAX_OBJECT_DEPTH {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::StackDepth,
                "COS dictionary traversal exceeds recursion limit".into(),
            ));
        }
        self.dictionary_depth += 1;
        let result = self.parse_dictionary_recursive_inner(key);
        self.dictionary_depth -= 1;
        result
    }

    /// Inner implementation of [`Self::parse_dictionary_recursive`].
    fn parse_dictionary_recursive_inner(&mut self, key: ObjectKey) -> PdfResult<()> {
        let java = key.java_key();
        self.parse_object_dynamically(java.number as i64, java.generation as i32, true)?;
        let object = self.pooled(key);
        let Some(dictionary) = object.as_dictionary() else {
            return Err(PdfError::Io(format!(
                "Dictionary object expected at offset {}",
                self.lexer.source.position()
            )));
        };
        for (_, value) in dictionary.entries() {
            if let Object::Reference(inner) = value
                && !self.pool.table.contains_key(inner)
            {
                self.parse_dictionary_recursive(*inner)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tika::pdf::parser::dynamic::object_key;

    #[test]
    fn chained_indirect_encrypt_dictionaries_hit_stack_depth() {
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        let chain_len = 270_i64;
        for id in 1..chain_len {
            offsets.push((id, pdf.len() as i64));
            let body = format!("{id} 0 obj\n<< /Next {} 0 R >>\nendobj\n", id + 1);
            pdf.extend_from_slice(body.as_bytes());
        }
        offsets.push((chain_len, pdf.len() as i64));
        pdf.extend_from_slice(format!("{chain_len} 0 obj\n<< >>\nendobj\n").as_bytes());

        let mut parser = CosParser::new(&pdf);
        for (id, off) in offsets {
            parser.document_xref.insert(object_key(id, 0), off);
        }
        let mut trailer = Dictionary::new();
        trailer.set("Encrypt", Object::Reference(object_key(1, 0)));
        parser.trailer = Some(trailer);
        let err = parser.prepare_decryption().unwrap_err();
        assert!(
            matches!(
                err,
                PdfError::Undecidable(crate::tika::Undecidable::StackDepth, _)
            ),
            "unexpected error: {err:?}"
        );
    }
}
