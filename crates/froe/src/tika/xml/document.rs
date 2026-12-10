//! `XMLDocumentScannerImpl` and its supers (`XMLDocumentFragmentScannerImpl`,
//! `XMLNSDocumentScannerImpl`) with `XMLVersionDetector`: the drivers that
//! turn the document into events, and `scanDocument`, which hands them on.

use std::collections::HashMap;

use super::chars;
use super::state::{Driver, EntityDecl, Event, NameType, Parser, State};
use super::{Error, Result};

fn fatal<T>(key: &str) -> Result<T> {
    Err(Error::Fatal(key.to_owned()))
}

/// `XMLVersionDetector.fExpectedVersionString`'s fixed start.
const EXPECTED_VERSION: &str = "<?xml version=";

impl Parser<'_, '_> {
    /// `XMLVersionDetector.determineDocVersion`: an XML 1.1 document
    /// switches to the XML 1.1 scanners.
    pub(super) fn determine_doc_version(&mut self) -> Result<()> {
        self.detecting_version = true;
        let result = self.detect_version();
        self.detecting_version = false;
        match result {
            Err(Error::Eof) => fatal("PrematureEOF"),
            other => other,
        }
    }

    fn detect_version(&mut self) -> Result<()> {
        let mut expected: Vec<u16> = EXPECTED_VERSION.encode_utf16().collect();
        expected.resize(19, u16::from(b' '));
        if !self.skip_string("<?xml")? {
            return Ok(());
        }
        if !self.skip_decl_spaces()? {
            return self.fixup_current_entity(&expected, 5);
        }
        if !self.skip_string("version")? {
            return self.fixup_current_entity(&expected, 6);
        }
        self.skip_decl_spaces()?;
        if self.peek_char()? != i32::from(b'=') {
            return self.fixup_current_entity(&expected, 13);
        }
        self.scan_char(None)?;
        self.skip_decl_spaces()?;
        for slot in &mut expected[14..19] {
            *slot = self.scan_char(None)? as u16;
        }
        self.fixup_current_entity(&expected, 19)?;
        if expected[15..18] == [u16::from(b'1'), u16::from(b'.'), u16::from(b'1')] {
            // `startDocumentParsing`: `setScannerVersion(XML_VERSION_1_1)`
            // and the XML 1.1 pipeline.
            self.xml11 = true;
            self.white_space.clear();
        }
        Ok(())
    }

    /// `XMLVersionDetector.fixupCurrentEntity`.
    fn fixup_current_entity(&mut self, scanned: &[u16], length: usize) -> Result<()> {
        let entity = self.cur_mut()?;
        let (position, count) = (entity.position, entity.count);
        if count - position + length > entity.ch.len() {
            let mut grown = vec![0_u16; length + count - position + 1];
            let kept = entity.written.min(entity.ch.len());
            grown[..kept].copy_from_slice(&entity.ch[..kept]);
            entity.ch = grown;
        }
        if position < length {
            entity.copy_within(position, length, count - position)?;
            entity.count += length - position;
        } else {
            for index in length..position {
                entity.set(index, u16::from(b' '))?;
            }
        }
        for (index, unit) in scanned[..length].iter().enumerate() {
            entity.set(index, *unit)?;
        }
        entity.position = 0;
        Ok(())
    }

    /// `startDocumentParsing` and `scanDocument(true)`.
    pub(super) fn scan_document(&mut self) -> Result<()> {
        self.entity_handler = super::state::EntityHandler::Document;
        self.document_start_entity("[xml]", false);
        let mut event = self.next_event()?;
        loop {
            match event {
                Event::Characters => {
                    self.check_node_count()?;
                    let text = self.character_data();
                    self.emit_characters(&text)?;
                }
                Event::EntityReference => self.check_node_count()?,
                Event::Comment => {
                    self.check_node_count()?;
                    self.handler
                        .comment(&self.content_buffer)
                        .map_err(Error::Handler)?;
                }
                Event::ProcessingInstruction => {
                    self.check_node_count()?;
                    let target = self.pi_target.clone();
                    let data = String::from_utf16_lossy(&self.content_buffer);
                    self.handler
                        .processing_instruction(&target, &data)
                        .map_err(Error::Handler)?;
                }
                Event::Cdata => {
                    self.check_node_count()?;
                    if self.cdata_start {
                        self.handler.start_cdata().map_err(Error::Handler)?;
                        self.cdata_start = false;
                        self.in_cdata_section = true;
                    }
                    let text = self.character_data();
                    self.emit_characters(&text)?;
                    if self.cdata_end {
                        self.handler.end_cdata().map_err(Error::Handler)?;
                        self.in_cdata_section = false;
                        self.cdata_end = false;
                    }
                }
                _ => {}
            }
            event = self.next_event()?;
            if event == Event::EndDocument {
                break;
            }
        }
        self.handler.end_document().map_err(Error::Handler)
    }

    /// `getCharacterData()`.
    fn character_data(&self) -> Vec<u16> {
        if self.use_buffer {
            self.content_buffer.clone()
        } else {
            self.temp_string.clone()
        }
    }

    /// `XMLNSDocumentScannerImpl.next()`.
    fn next_event(&mut self) -> Result<Event> {
        if self.last_event == Some(Event::EndElement) && self.bind_namespaces {
            self.last_event = None;
            self.namespaces.pop();
        }
        let event = match self.driver {
            Driver::XmlDecl => self.xml_decl_driver(),
            Driver::Prolog => self.prolog_driver(),
            Driver::Content => self.content_driver(),
            Driver::TrailingMisc => self.trailing_misc_driver(),
        }?;
        self.last_event = Some(event);
        Ok(event)
    }

    /// `XMLEntityHandler.startEntity` of the document scanner.
    pub(super) fn document_start_entity(&mut self, name: &str, skipped: bool) {
        let _ = (name, skipped);
        if self.entity_markup.len() <= self.entity_depth {
            self.entity_markup.resize(self.entity_depth + 1, 0);
        }
        self.entity_markup[self.entity_depth] = self.markup_depth;
        self.entity_depth += 1;
        self.listening = true;
    }

    /// `XMLEntityHandler.endEntity` of the document scanner.
    pub(super) fn document_end_entity(&mut self, name: &str, skipped: bool) -> Result<()> {
        let _ = skipped;
        if self.entity_depth > 0 {
            self.entity_depth -= 1;
        }
        if self.markup_depth
            != self
                .entity_markup
                .get(self.entity_depth)
                .copied()
                .unwrap_or(0)
        {
            return fatal("MarkupEntityMismatch");
        }
        if name == "[xml]" {
            if self.markup_depth == 0 && self.driver == Driver::TrailingMisc {
                self.state = State::Terminated;
            } else {
                return Err(Error::Eof);
            }
        }
        Ok(())
    }

    /// `XMLDeclDriver.next()`.
    fn xml_decl_driver(&mut self) -> Result<Event> {
        self.state = State::Prolog;
        self.driver = Driver::Prolog;
        let result = (|| {
            if self.skip_string("<?xml")? {
                if chars::is_space(self.peek_char()?) {
                    self.markup_depth += 1;
                    self.scan_document_xml_decl(false)?;
                } else {
                    self.cur_mut()?.position = 0;
                }
            }
            self.cur_mut()?.may_read_chunks = true;
            Ok(Event::StartDocument)
        })();
        match result {
            Err(Error::Eof) => fatal("PrematureEOF"),
            other => other,
        }
    }

    /// `XMLDocumentFragmentScannerImpl.scanXMLDeclOrTextDecl`.
    fn scan_document_xml_decl(&mut self, text_decl: bool) -> Result<()> {
        let (_, encoding, standalone) = self.scan_xml_decl(text_decl)?;
        self.markup_depth -= 1;
        self.standalone = standalone.as_deref() == Some("yes");
        if let Some(encoding) = encoding {
            self.set_encoding(&encoding)?;
        }
        Ok(())
    }

    /// `PrologDriver.next()`.
    fn prolog_driver(&mut self) -> Result<Event> {
        match self.prolog_driver_inner() {
            Err(Error::Eof) => fatal("PrematureEOF"),
            other => other,
        }
    }

    fn prolog_driver_inner(&mut self) -> Result<Event> {
        loop {
            match self.state {
                State::Prolog => {
                    self.skip_spaces()?;
                    if self.skip_char(b'<', None)? {
                        self.state = State::StartOfMarkup;
                    } else if self.skip_char(b'&', Some(NameType::Reference))? {
                        self.state = State::Reference;
                    } else {
                        self.state = State::Content;
                    }
                }
                State::StartOfMarkup => {
                    self.markup_depth += 1;
                    let c = self.peek_char()?;
                    if self.is_name_start_or_high_surrogate(c) {
                        self.state = State::RootElement;
                        self.driver = Driver::Content;
                        return self.content_driver();
                    } else if self.skip_char(b'!', None)? {
                        if self.skip_char(b'-', None)? {
                            if !self.skip_char(b'-', None)? {
                                return fatal("InvalidCommentStart");
                            }
                            self.state = State::Comment;
                        } else if self.skip_string("DOCTYPE")? {
                            self.state = State::Doctype;
                        } else {
                            return fatal("MarkupNotRecognizedInProlog");
                        }
                    } else if self.skip_char(b'?', None)? {
                        self.state = State::Pi;
                    } else {
                        return fatal("MarkupNotRecognizedInProlog");
                    }
                }
                _ => break,
            }
        }
        match self.state {
            State::Comment => {
                self.scan_comment()?;
                self.state = State::Prolog;
                Ok(Event::Comment)
            }
            State::Pi => {
                self.scan_document_pi()?;
                self.state = State::Prolog;
                Ok(Event::ProcessingInstruction)
            }
            State::Doctype => {
                if self.seen_doctype {
                    return fatal("AlreadySeenDoctype");
                }
                self.seen_doctype = true;
                if self.scan_doctype_decl()? {
                    self.state = State::DtdInternalDecls;
                    self.driver = Driver::Content;
                    return self.dtd_driver();
                }
                self.refuse_external_dtd()?;
                self.state = State::Prolog;
                Ok(Event::Dtd)
            }
            State::Content => fatal("ContentIllegalInProlog"),
            State::Reference => fatal("ReferenceIllegalInProlog"),
            _ => Err(Error::Runtime("XNIException: prolog scanner state".into())),
        }
    }

    /// `scanDoctypeDecl(supportDTD)`: whether an internal subset follows.
    fn scan_doctype_decl(&mut self) -> Result<bool> {
        if !self.skip_spaces()? {
            return fatal("MSG_SPACE_REQUIRED_BEFORE_ROOT_ELEMENT_TYPE_IN_DOCTYPEDECL");
        }
        let Some(name) = self.scan_name(NameType::Doctype)? else {
            return fatal("MSG_ROOT_ELEMENT_TYPE_REQUIRED");
        };
        let mut system_id = None;
        if self.skip_spaces()? {
            (system_id, _) = self.scan_external_id(false)?;
            self.skip_spaces()?;
        }
        self.has_external_dtd = system_id.is_some();
        self.doctype_name = Some(name);
        // XMLDTDValidator.doctypeDecl: the grammar the validator keeps.
        self.grammar = Some(HashMap::default());
        if !self.skip_char(b'[', None)? {
            self.skip_spaces()?;
            if !self.skip_char(b'>', None)? {
                return fatal("DoctypedeclUnterminated");
            }
            self.markup_depth -= 1;
            return Ok(false);
        }
        Ok(true)
    }

    /// A `StAX` reader loads the external subset after the internal one,
    /// and the image's `accessExternalDTD` refuses every protocol.
    fn refuse_external_dtd(&self) -> Result<()> {
        if self.stax && self.has_external_dtd {
            return fatal("AccessExternalDTD");
        }
        Ok(())
    }

    /// `DTDDriver.next()` for the internal subset.
    fn dtd_driver(&mut self) -> Result<Event> {
        self.entity_handler = super::state::EntityHandler::None;
        let result = (|| {
            self.scan_dtd_internal_subset()?;
            if !self.skip_char(b']', None)? {
                return fatal("DoctypedeclNotClosed");
            }
            self.skip_spaces()?;
            if !self.skip_char(b'>', None)? {
                return fatal("DoctypedeclUnterminated");
            }
            self.markup_depth -= 1;
            self.refuse_external_dtd()?;
            self.state = State::Prolog;
            self.driver = Driver::Prolog;
            Ok(Event::Dtd)
        })();
        self.entity_handler = super::state::EntityHandler::Document;
        self.in_dtd = false;
        match result {
            Err(Error::Eof) => fatal("PrematureEOF"),
            other => other,
        }
    }

    /// `XMLDocumentFragmentScannerImpl.scanComment()`.
    fn scan_comment(&mut self) -> Result<()> {
        self.content_buffer = self.scan_comment_text()?;
        self.use_buffer = true;
        self.markup_depth -= 1;
        Ok(())
    }

    /// `scanPI(fContentBuffer)` with the document scanner's `scanPIData`.
    fn scan_document_pi(&mut self) -> Result<()> {
        self.content_buffer.clear();
        let (target, data) = self.scan_pi()?;
        self.content_buffer = data;
        self.pi_target = target;
        self.markup_depth -= 1;
        Ok(())
    }

    /// `TrailingMiscDriver.next()`.
    fn trailing_misc_driver(&mut self) -> Result<Event> {
        if self.empty_element {
            self.empty_element = false;
            return Ok(Event::EndElement);
        }
        if self.state == State::Terminated {
            return Ok(Event::EndDocument);
        }
        match self.trailing_misc_inner() {
            Err(Error::Eof) => {
                if self.markup_depth != 0 {
                    return fatal("PrematureEOF");
                }
                self.state = State::Terminated;
                Ok(Event::EndDocument)
            }
            other => other,
        }
    }

    fn trailing_misc_inner(&mut self) -> Result<Event> {
        loop {
            match self.state {
                State::TrailingMisc => {
                    self.skip_spaces()?;
                    if self.state == State::Terminated {
                        return Ok(Event::EndDocument);
                    }
                    if self.skip_char(b'<', None)? {
                        self.state = State::StartOfMarkup;
                    } else {
                        self.state = State::Content;
                    }
                }
                State::StartOfMarkup => {
                    self.markup_depth += 1;
                    if self.skip_char(b'?', None)? {
                        self.state = State::Pi;
                    } else if self.skip_char(b'!', None)? {
                        self.state = State::Comment;
                    } else {
                        return fatal("MarkupNotRecognizedInMisc");
                    }
                }
                _ => break,
            }
        }
        match self.state {
            State::Pi => {
                self.scan_document_pi()?;
                self.state = State::TrailingMisc;
                Ok(Event::ProcessingInstruction)
            }
            State::Comment => {
                if !self.skip_string("--")? {
                    return fatal("InvalidCommentStart");
                }
                self.scan_comment()?;
                self.state = State::TrailingMisc;
                Ok(Event::Comment)
            }
            State::Content => {
                self.peek_char()?;
                fatal("ContentIllegalInTrailingMisc")
            }
            State::Terminated => Ok(Event::EndDocument),
            _ => Err(Error::Runtime(
                "XNIException: trailing scanner state".into(),
            )),
        }
    }

    /// `FragmentContentDriver.next()` with the `ContentDriver` and
    /// `NSContentDriver` hooks.
    fn content_driver(&mut self) -> Result<Event> {
        match self.content_driver_inner() {
            Err(Error::Eof) => fatal("PrematureEOF"),
            other => other,
        }
    }

    fn content_driver_inner(&mut self) -> Result<Event> {
        loop {
            if self.state == State::Content {
                let c = self.peek_char()?;
                if c == i32::from(b'<') {
                    self.scan_char(None)?;
                    self.state = State::StartOfMarkup;
                } else if c == i32::from(b'&') {
                    self.scan_char(Some(NameType::Reference))?;
                    self.state = State::Reference;
                } else {
                    self.state = State::CharacterData;
                }
            }
            if self.state == State::StartOfMarkup {
                self.start_of_markup()?;
            }
            match self.state {
                State::StartElementTag => {
                    self.empty_element = self.scan_start_element()?;
                    self.state = if self.empty_element {
                        State::EndElementTag
                    } else {
                        State::Content
                    };
                    return Ok(Event::StartElement);
                }
                State::CharacterData => return self.character_data_state(),
                State::EndElementTag => {
                    if self.empty_element {
                        self.empty_element = false;
                        self.state = State::Content;
                        if self.markup_depth == 0 {
                            self.element_depth_is_zero();
                        }
                        return Ok(Event::EndElement);
                    }
                    if self.scan_end_element()? == 0 {
                        self.element_depth_is_zero();
                        return Ok(Event::EndElement);
                    }
                    self.state = State::Content;
                    return Ok(Event::EndElement);
                }
                State::Comment => {
                    self.scan_comment()?;
                    self.state = State::Content;
                    return Ok(Event::Comment);
                }
                State::Pi => {
                    self.scan_document_pi()?;
                    self.state = State::Content;
                    return Ok(Event::ProcessingInstruction);
                }
                State::Cdata => {
                    self.content_buffer.clear();
                    self.use_buffer = true;
                    self.scan_cdata_section()?;
                    self.state = if self.cdata_end {
                        State::Content
                    } else {
                        State::Cdata
                    };
                    return Ok(Event::Cdata);
                }
                State::Reference => {
                    if let Some(event) = self.reference_state()? {
                        return Ok(event);
                    }
                }
                State::RootElement => {
                    self.bind_namespaces = self.grammar.is_none();
                    if self.scan_start_element()? {
                        self.state = State::TrailingMisc;
                        self.driver = Driver::TrailingMisc;
                        self.empty_element = true;
                        return Ok(Event::StartElement);
                    }
                    self.state = State::Content;
                    return Ok(Event::StartElement);
                }
                _ => {
                    return Err(Error::Runtime(
                        "XNIException: Scanner State not Recognized".into(),
                    ));
                }
            }
        }
    }

    /// `elementDepthIsZeroHook()` of `ContentDriver`.
    fn element_depth_is_zero(&mut self) {
        self.state = State::TrailingMisc;
        self.driver = Driver::TrailingMisc;
    }

    /// `startOfMarkup()`.
    fn start_of_markup(&mut self) -> Result<()> {
        self.markup_depth += 1;
        let c = self.peek_char()?;
        if self.is_name_start_or_high_surrogate(c) {
            self.state = State::StartElementTag;
            return Ok(());
        }
        match u8::try_from(c).unwrap_or(0) {
            b'?' => {
                self.state = State::Pi;
                self.skip_char(b'?', None)?;
            }
            b'!' => {
                self.skip_char(b'!', None)?;
                if self.skip_char(b'-', None)? {
                    if !self.skip_char(b'-', Some(NameType::Comment))? {
                        return fatal("InvalidCommentStart");
                    }
                    self.state = State::Comment;
                } else if self.skip_string("[CDATA[")? {
                    self.cdata_start = true;
                    self.state = State::Cdata;
                } else if self.skip_string("DOCTYPE")? {
                    self.state = State::Doctype;
                } else {
                    return fatal("MarkupNotRecognizedInContent");
                }
            }
            b'/' => {
                self.state = State::EndElementTag;
                self.skip_char(b'/', Some(NameType::ElementEnd))?;
            }
            _ => return fatal("MarkupNotRecognizedInContent"),
        }
        Ok(())
    }

    /// The `SCANNER_STATE_CHARACTER_DATA` case of `next()`.
    fn character_data_state(&mut self) -> Result<Event> {
        self.use_buffer = false;
        self.content_buffer.clear();
        self.temp_string.clear();
        let mut c = self.scan_content()?;
        if self.skip_char(b'<', None)? {
            if self.skip_char(b'/', Some(NameType::ElementEnd))? {
                self.markup_depth += 1;
                self.state = State::EndElementTag;
            } else if chars::is_name_start(self.peek_char()?) {
                self.markup_depth += 1;
                self.state = State::StartElementTag;
            } else {
                self.state = State::StartOfMarkup;
            }
            if self.use_buffer {
                self.buffer_content();
            }
            return Ok(Event::Characters);
        }
        self.buffer_content();
        if c == i32::from(b'\r') {
            self.scan_char(None)?;
            self.use_buffer = true;
            self.content_buffer.push(u16::from(b'\r'));
            c = -1;
        } else if c == i32::from(b']') {
            self.use_buffer = true;
            let scanned = self.scan_char(None)?;
            self.content_buffer.push(scanned as u16);
            if self.skip_char(b']', None)? {
                self.content_buffer.push(u16::from(b']'));
                while self.skip_char(b']', None)? {
                    self.content_buffer.push(u16::from(b']'));
                }
                if self.skip_char(b'>', None)? {
                    return fatal("CDEndInContent");
                }
            }
            c = -1;
        }
        if c == i32::from(b'<') {
            self.scan_char(None)?;
            self.state = State::StartOfMarkup;
        } else if c == i32::from(b'&') {
            self.scan_char(Some(NameType::Reference))?;
            self.state = State::Reference;
        } else if c != -1 && self.is_invalid_literal(c) {
            if chars::is_high_surrogate(c) {
                let mut pair = Vec::new();
                self.scan_surrogates(&mut pair)?;
                self.content_buffer.extend_from_slice(&pair);
                self.state = State::Content;
            } else {
                return fatal("InvalidCharInContent");
            }
        } else {
            self.scan_content_piece()?;
            self.state = State::Content;
        }
        Ok(Event::Characters)
    }

    /// `bufferContent()`.
    fn buffer_content(&mut self) {
        let temp = std::mem::take(&mut self.temp_string);
        self.content_buffer.extend_from_slice(&temp);
        self.use_buffer = true;
    }

    /// `XMLDocumentFragmentScannerImpl.scanContent(fContentBuffer)`.
    fn scan_content_piece(&mut self) -> Result<i32> {
        self.temp_string.clear();
        let c = self.scan_content()?;
        let temp = std::mem::take(&mut self.temp_string);
        self.content_buffer.extend_from_slice(&temp);
        if c == i32::from(b'\r') || (self.xml11 && (c == 0x85 || c == 0x2028)) {
            self.scan_char(None)?;
            self.content_buffer.push(c as u16);
            return Ok(-1);
        }
        if c == i32::from(b']') {
            let scanned = self.scan_char(None)?;
            self.content_buffer.push(scanned as u16);
            if self.skip_char(b']', None)? {
                self.content_buffer.push(u16::from(b']'));
                while self.skip_char(b']', None)? {
                    self.content_buffer.push(u16::from(b']'));
                }
                if self.skip_char(b'>', None)? {
                    return fatal("CDEndInContent");
                }
            }
            return Ok(-1);
        }
        Ok(c)
    }

    /// `scanCDATASection(fContentBuffer, true)`.
    fn scan_cdata_section(&mut self) -> Result<()> {
        const END: [u16; 3] = [b']' as u16, b']' as u16, b'>' as u16];
        loop {
            let mut buffer = std::mem::take(&mut self.content_buffer);
            let more = self.scan_data(&END, &mut buffer);
            self.content_buffer = buffer;
            if !more? {
                self.cdata_end = true;
                self.markup_depth -= 1;
                return Ok(());
            }
            let c = self.peek_char()?;
            if c != -1 && self.is_invalid_literal(c) {
                if chars::is_high_surrogate(c) {
                    let mut pair = Vec::new();
                    self.scan_surrogates(&mut pair)?;
                    self.content_buffer.extend_from_slice(&pair);
                } else {
                    return fatal("InvalidCharInCDSect");
                }
            } else {
                self.cdata_end = false;
                return Ok(());
            }
        }
    }

    /// The `SCANNER_STATE_REFERENCE` case of `next()`: an event, or none to
    /// go on scanning.
    fn reference_state(&mut self) -> Result<Option<Event>> {
        self.markup_depth += 1;
        self.found_built_in_refs = false;
        self.content_buffer.clear();
        self.use_buffer = true;
        if self.skip_char(b'#', Some(NameType::Reference))? {
            let mut buffer = std::mem::take(&mut self.content_buffer);
            let scanned = self.scan_char_reference_value(&mut buffer);
            self.content_buffer = buffer;
            scanned?;
            self.markup_depth -= 1;
            self.state = State::Content;
            return Ok(Some(Event::Characters));
        }
        self.scan_entity_reference()?;
        if self.state == State::BuiltInRefs {
            self.state = State::Content;
            if self.built_in_handled {
                self.built_in_handled = false;
                return Ok(Some(Event::EntityReference));
            }
            return Ok(Some(Event::Characters));
        }
        self.state = State::Content;
        let declared = self.entities.contains_key(&self.reference_name);
        if declared {
            return Ok(None);
        }
        Ok(Some(Event::EntityReference))
    }

    /// `scanEntityReference(content)`.
    fn scan_entity_reference(&mut self) -> Result<()> {
        let Some(name) = self.scan_name(NameType::Reference)? else {
            return fatal("NameRequiredInReference");
        };
        if !self.skip_char(b';', Some(NameType::Reference))? {
            return fatal("SemicolonRequiredInReference");
        }
        if matches!(
            self.entities.get(&name),
            Some(EntityDecl::External { unparsed: true })
        ) {
            return fatal("ReferenceToUnparsedEntity");
        }
        self.markup_depth -= 1;
        self.reference_name.clone_from(&name);
        let built_in = match name.as_str() {
            "amp" => Some(b'&'),
            "lt" => Some(b'<'),
            "gt" => Some(b'>'),
            "quot" => Some(b'"'),
            "apos" => Some(b'\''),
            _ => None,
        };
        if let Some(c) = built_in {
            self.found_built_in_refs = true;
            let entity = self.cur()?.name.clone();
            self.check_declared_entity_limit(false, &entity, 1)?;
            self.content_buffer.push(u16::from(c));
            self.emit_characters(&[u16::from(c)])?;
            self.built_in_handled = true;
            self.state = State::BuiltInRefs;
            return Ok(());
        }
        if !self.entities.contains_key(&name) && (!self.has_external_dtd || self.standalone) {
            return fatal("EntityNotDeclared");
        }
        if self.entity_reference_nodes {
            return self.handler.entity_reference(&name).map_err(Error::Handler);
        }
        self.start_entity(true, &name, false)
    }
}
