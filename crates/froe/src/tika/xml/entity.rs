//! `XMLEntityManager` and the reading half of `XMLEntityScanner`: the
//! entity stack, buffer loads, readers, encoding changes and the
//! `jdk.xml` limits.

use super::chars;
use super::decoder::{self, BufferedReader, StreamDecoder};
use super::input::{BUFFER_SIZE, JavaReader, ReadContext, Reader};
use super::state::{
    ENTITY_EXPANSION_LIMIT, ENTITY_REPLACEMENT_LIMIT, Entity, EntityDecl, EntityHandler,
    MAX_NAME_LIMIT, NameType, PARAMETER_ENTITY_SIZE_LIMIT, Parser, TOTAL_ENTITY_SIZE_LIMIT,
};
use super::{Error, Result};
use super::{encodings, jdk_charsets};

/// `Entity.ScannedEntity.DEFAULT_INTERNAL_BUFFER_SIZE`.
const INTERNAL_BUFFER_SIZE: usize = 1024;
/// `XMLEntityManager.DEFAULT_XMLDECL_BUFFER_SIZE`: the load size while
/// chunks may not be read.
const XMLDECL_LOAD: usize = 64;

/// A limit `checkLimit` adds to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Limit {
    /// `GENERAL_ENTITY_SIZE_LIMIT` (no limit, but it adds to the total).
    General,
    /// `MAX_NAME_LIMIT`.
    Name,
    /// `ENTITY_REPLACEMENT_LIMIT`.
    Replacement,
}

impl Parser<'_, '_> {
    /// `fCurrentEntity`.
    pub(super) fn cur(&self) -> Result<&Entity> {
        self.current
            .as_ref()
            .ok_or_else(|| Error::Runtime("NullPointerException: no current entity".into()))
    }

    /// `fCurrentEntity`, to change.
    pub(super) fn cur_mut(&mut self) -> Result<&mut Entity> {
        self.current
            .as_mut()
            .ok_or_else(|| Error::Runtime("NullPointerException: no current entity".into()))
    }

    /// `XMLEntityScanner.isExternal`.
    pub(super) fn is_external(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|entity| entity.is_external)
    }

    /// `ch[position]` of the current entity.
    pub(super) fn ch_at(&self, index: usize) -> Result<i32> {
        Ok(i32::from(self.cur()?.at(index)?))
    }

    /// Tells the stream's progress to the handler.
    pub(super) fn report_bytes(&mut self) {
        if self.stream.total != self.bytes_reported {
            self.bytes_reported = self.stream.total;
            self.handler.bytes_read(self.stream.total);
        }
    }

    /// `invokeListeners(loadPos)`: the document scanner's `refresh`.
    pub(super) fn invoke_listeners(&mut self) {
        if self.listening && self.state == super::state::State::CharacterData {
            let temp = std::mem::take(&mut self.temp_string);
            self.content_buffer.extend_from_slice(&temp);
            self.use_buffer = true;
        }
    }

    /// `load(offset, changeEntity, notify)`.
    pub(super) fn load(
        &mut self,
        offset: usize,
        change_entity: bool,
        notify: bool,
    ) -> Result<bool> {
        if notify {
            self.invoke_listeners();
        }
        let entity = self
            .current
            .as_mut()
            .ok_or_else(|| Error::Runtime("NullPointerException: no current entity".into()))?;
        if offset > entity.ch.len() {
            return Err(Error::Runtime("IndexOutOfBoundsException in load".into()));
        }
        let mut length = entity.ch.len() - offset;
        if !entity.may_read_chunks && length > XMLDECL_LOAD {
            length = XMLDECL_LOAD;
        }
        let mut context = ReadContext {
            stream: &mut self.stream,
            may_read_chunks: entity.may_read_chunks,
            xml_decl_chunk_read: &mut entity.xml_decl_chunk_read,
        };
        let count = entity
            .reader
            .read(&mut context, &mut entity.ch, offset, length)?;
        if count > 0 {
            entity.written = entity.written.max(offset + count as usize);
        }
        self.report_bytes();
        let entity = self.cur_mut()?;
        let mut changed = false;
        if count == -1 {
            entity.count = offset;
            entity.position = offset;
            changed = true;
            if change_entity {
                self.end_entity()?;
                if self.current.is_none() {
                    return Err(Error::Eof);
                }
                let entity = self.cur()?;
                if entity.position == entity.count {
                    self.load(0, true, false)?;
                }
            }
        } else if count != 0 {
            entity.count = count as usize + offset;
            entity.position = offset;
        }
        Ok(changed)
    }

    /// `checkLimit(limit, entity, offset, length)`.
    pub(super) fn check_limit(&mut self, limit: Limit, length: usize) -> Result<()> {
        match limit {
            Limit::General => self.limits.total_entity_size += length as i64,
            Limit::Name => {
                if length > MAX_NAME_LIMIT {
                    return Err(Error::Fatal("MaxXMLNameLimit".into()));
                }
            }
            Limit::Replacement => {
                self.limits.entity_replacement += length as i64;
                if self.limits.entity_replacement > ENTITY_REPLACEMENT_LIMIT {
                    return Err(Error::Fatal("EntityReplacementLimit".into()));
                }
            }
        }
        if self.limits.total_entity_size > TOTAL_ENTITY_SIZE_LIMIT {
            return Err(Error::Fatal("TotalEntitySizeLimit".into()));
        }
        Ok(())
    }

    /// `XMLScanner.checkEntityLimit(isPEDecl, name, len)`.
    pub(super) fn check_declared_entity_limit(
        &mut self,
        parameter: bool,
        name: &str,
        length: usize,
    ) -> Result<()> {
        if parameter {
            let size = self
                .limits
                .parameter_sizes
                .entry(format!("%{name}"))
                .or_insert(0);
            *size += length as i64;
            let size = *size;
            self.limits.parameter_max = self.limits.parameter_max.max(size);
            self.limits.total_entity_size += length as i64;
            if self.limits.parameter_max > PARAMETER_ENTITY_SIZE_LIMIT {
                return Err(Error::Fatal("MaxEntitySizeLimit".into()));
            }
        } else {
            self.limits.total_entity_size += length as i64;
        }
        if self.limits.total_entity_size > TOTAL_ENTITY_SIZE_LIMIT {
            return Err(Error::Fatal("TotalEntitySizeLimit".into()));
        }
        Ok(())
    }

    /// `checkEntityLimit(nt, entity, offset, length)`.
    pub(super) fn check_entity_limit(&mut self, nt: Option<NameType>, length: usize) -> Result<()> {
        if !self.current.as_ref().is_some_and(|entity| entity.is_ge) {
            return Ok(());
        }
        if nt != Some(NameType::Reference) {
            self.check_limit(Limit::General, length)?;
        }
        if matches!(nt, Some(NameType::ElementStart | NameType::AttributeName)) {
            self.check_node_count()?;
        }
        Ok(())
    }

    /// `checkNodeCount(fCurrentEntity)`.
    pub(super) fn check_node_count(&mut self) -> Result<()> {
        if self.current.as_ref().is_some_and(|entity| entity.is_ge) {
            self.check_limit(Limit::Replacement, 1)?;
        }
        Ok(())
    }

    /// Pushes `entity` as the current one (`setupCurrentEntity`'s end).
    fn push_entity(&mut self, entity: Entity) {
        if let Some(current) = self.current.take() {
            self.entity_stack.push(current);
        }
        self.current = Some(entity);
    }

    /// `startEntity(isGE, name, literal)` for a declared or undeclared
    /// entity reference.
    pub(super) fn start_entity(&mut self, is_ge: bool, name: &str, literal: bool) -> Result<()> {
        let Some(decl) = self.entities.get(name).cloned() else {
            self.handler_start_entity(name, true);
            return self.handler_end_entity(name, true, false);
        };
        let text = match decl {
            EntityDecl::External { .. } => {
                // External entities are never read: Tika turns off
                // external general and parameter entities.
                self.handler_start_entity(name, true);
                return self.handler_end_entity(name, true, false);
            }
            EntityDecl::Internal(text) => text,
        };
        let recursive = self
            .current
            .iter()
            .chain(self.entity_stack.iter())
            .any(|entity| entity.name == name);
        if recursive {
            return Err(Error::Fatal("RecursiveReference".into()));
        }
        self.push_entity(Entity {
            name: name.to_owned(),
            ch: vec![0; INTERNAL_BUFFER_SIZE],
            written: 0,
            position: 0,
            count: 0,
            reader: Reader::Text { text, position: 0 },
            is_external: false,
            is_ge,
            literal,
            may_read_chunks: false,
            xml_decl_chunk_read: false,
            encoding: None,
        });
        self.limits.expansion += 1;
        if self.limits.expansion > ENTITY_EXPANSION_LIMIT {
            return Err(Error::Fatal("EntityExpansionLimit".into()));
        }
        self.handler_start_entity(name, false);
        Ok(())
    }

    /// `endEntity()`.
    pub(super) fn end_entity(&mut self) -> Result<()> {
        let parent = self.entity_stack.pop();
        let name = self.cur()?.name.clone();
        let last = parent.is_none();
        self.handler_end_entity(&name, false, last)?;
        self.current = parent;
        Ok(())
    }

    /// `fEntityHandler.startEntity(name, ..., augs)`.
    fn handler_start_entity(&mut self, name: &str, skipped: bool) {
        match self.entity_handler {
            EntityHandler::None => {}
            EntityHandler::Document => self.document_start_entity(name, skipped),
            EntityHandler::Dtd => self.dtd_start_entity(name),
        }
    }

    /// `fEntityHandler.endEntity(name, augs)`.
    fn handler_end_entity(&mut self, name: &str, skipped: bool, last: bool) -> Result<()> {
        match self.entity_handler {
            EntityHandler::None => Ok(()),
            EntityHandler::Document => self.document_end_entity(name, skipped),
            EntityHandler::Dtd => self.dtd_end_entity(name, last),
        }
    }

    /// `setupCurrentEntity` for the document: the four-byte encoding
    /// detection and the reader it chooses.
    pub(super) fn setup_document_entity(&mut self) -> Result<()> {
        let mut b4 = [0_u8; 4];
        for byte in &mut b4 {
            *byte = self.stream.read_and_buffer()? as u8;
        }
        self.report_bytes();
        let (encoding, reader) = match b4 {
            [0xFE, 0xFF, ..] => {
                self.stream.reset();
                self.stream.skip(2);
                ("UTF-16BE", Reader::Utf16 { big_endian: true })
            }
            [0xFF, 0xFE, ..] => {
                self.stream.reset();
                self.stream.skip(2);
                ("UTF-16LE", Reader::Utf16 { big_endian: false })
            }
            [0xEF, 0xBB, 0xBF, _] => {
                self.stream.reset();
                self.stream.skip(3);
                ("UTF-8", Reader::utf8())
            }
            [0x00, 0x00, 0x00, 0x3C] => {
                self.stream.reset();
                ("ISO-10646-UCS-4", Reader::ucs(true, true))
            }
            [0x3C, 0x00, 0x00, 0x00] => {
                self.stream.reset();
                ("ISO-10646-UCS-4", Reader::ucs(true, false))
            }
            [0x00, 0x00, 0x3C, 0x00] | [0x00, 0x3C, 0x00, 0x00] => {
                return Err(Error::Fatal("EncodingByteOrderUnsupported".into()));
            }
            [0x00, 0x3C, 0x00, 0x3F] => {
                self.stream.reset();
                ("UTF-16BE", Reader::Utf16 { big_endian: true })
            }
            [0x3C, 0x00, 0x3F, 0x00] => {
                self.stream.reset();
                ("UTF-16LE", Reader::Utf16 { big_endian: false })
            }
            [0x4C, 0x6F, 0xA7, 0x94] => {
                // `EncodingInfo.EBCDIC`: `XMLEntityManager.createReader`
                // reads "CP037" through a `BufferedReader` around an
                // `InputStreamReader`.
                self.stream.reset();
                let charset = encodings::iana_to_java("CP037")
                    .ok_or_else(|| Error::Runtime("UnsupportedEncodingException: CP037".into()))?;
                ("CP037", self.java_reader(charset, "CP037", true)?)
            }
            _ => {
                self.stream.reset();
                ("UTF-8", Reader::utf8())
            }
        };
        self.push_entity(Entity {
            name: "[xml]".into(),
            ch: vec![0; BUFFER_SIZE],
            written: 0,
            position: 0,
            count: 0,
            reader,
            is_external: true,
            is_ge: false,
            literal: false,
            may_read_chunks: false,
            xml_decl_chunk_read: false,
            encoding: Some(encoding.into()),
        });
        Ok(())
    }

    /// `XMLEntityScanner.setEncoding(encoding)`.
    pub(super) fn set_encoding(&mut self, encoding: &str) -> Result<()> {
        let entity = self.cur()?;
        if !entity.is_external || entity.encoding.as_deref() == Some(encoding) {
            return Ok(());
        }
        let current = entity.encoding.clone().unwrap_or_default();
        let upper = encoding.to_ascii_uppercase();
        if current.starts_with("UTF-16") {
            if upper == "UTF-16" {
                return Ok(());
            }
            if upper == "ISO-10646-UCS-4" || upper == "ISO-10646-UCS-2" {
                let four = upper == "ISO-10646-UCS-4";
                self.cur_mut()?.reader = Reader::ucs(four, current == "UTF-16BE");
                return Ok(());
            }
        }
        let reader = self.create_reader(encoding)?;
        let entity = self.cur_mut()?;
        entity.reader = reader;
        entity.encoding = Some(encoding.to_owned());
        Ok(())
    }

    /// `XMLEntityScanner.createReader(stream, encoding, null)`.
    fn create_reader(&self, encoding: &str) -> Result<Reader> {
        let upper = encoding.to_ascii_uppercase();
        match upper.as_str() {
            "UTF-8" => return Ok(Reader::utf8()),
            "US-ASCII" => return Ok(Reader::Ascii),
            "ISO-10646-UCS-4" | "ISO-10646-UCS-2" => {
                return Err(Error::Fatal("EncodingByteOrderUnsupported".into()));
            }
            _ => {}
        }
        // `fAllowJavaEncodings` is on in the image: a name EncodingMap does
        // not know goes to `InputStreamReader` as written.
        // (`isValidJavaEncoding` accepts every valid IANA name.)
        if !chars::is_valid_iana_encoding(encoding) {
            return Err(Error::Fatal("EncodingDeclInvalid".into()));
        }
        let charset = match encodings::iana_to_java(&upper) {
            Some(charset) => charset,
            None => jdk_charsets::java_charset(encoding).unwrap_or(encodings::JavaCharset {
                java: "-",
                canonical: None,
                single_byte: false,
            }),
        };
        if charset.java == "ASCII" {
            return Ok(Reader::Ascii);
        }
        self.java_reader(charset, encoding, false)
    }

    /// `new InputStreamReader(stream, javaEncoding)`, inside a
    /// `BufferedReader` when `buffered`.
    fn java_reader(
        &self,
        charset: encodings::JavaCharset,
        encoding: &str,
        buffered: bool,
    ) -> Result<Reader> {
        let Some(canonical) = charset.canonical else {
            return Err(Error::Runtime(format!(
                "UnsupportedEncodingException: {encoding}"
            )));
        };
        let decoder = decoder::jdk_decoder(canonical, charset.single_byte, self.charsets)?;
        Ok(Reader::Java(Box::new(JavaReader {
            decoder: StreamDecoder::new(decoder),
            buffered: buffered.then(BufferedReader::new),
        })))
    }
}
