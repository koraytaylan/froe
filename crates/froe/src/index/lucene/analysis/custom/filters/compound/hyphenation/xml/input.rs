//! The scanner's input: a stack of entities, the document's at the bottom,
//! read one UTF-16 unit at a time with Xerces' line and column counting
//! and end-of-line normalization.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::super::super::super::super::error::JavaException;
use super::chars;
use super::decode::{Decoded, Reader};
use super::dtd::Grammar;
use super::entities::BUNDLED_DTD;
use super::loads::Scan;
use super::namespaces::QualifiedName;
use super::reads::Model;
use super::{DocumentSource, Fatal, Handler, Unsupported, XmlError};

/// `MalformedByteSequenceException`'s class.
const MALFORMED: &str = "com.sun.org.apache.xerces.internal.impl.io.MalformedByteSequenceException";

/// One entity being read.
pub(super) struct Entity {
    /// The entity's name; `None` for the document.
    pub(super) name: Option<Vec<u16>>,
    pub(super) units: Rc<Vec<u16>>,
    at: usize,
    line: i32,
    column: i32,
    system_id: Option<String>,
    /// Xerces' buffer and reader, for an entity Xerces' readers read.
    model: Option<RefCell<Model>>,
    /// Whether the entity is external: line ends are normalized only
    /// there.
    external: bool,
    /// The markup depth when the entity started.
    pub(super) markup_depth: i32,
    /// What the entity is.
    pub(super) kind: EntityKind,
    /// For a file the image's data carries only in part, the refusal at
    /// the end of what it carries.
    truncated: Option<String>,
    /// An external entity's bytes, for the reader a text declaration's
    /// encoding names.
    pub(super) source: Option<Rc<EntitySource>>,
    /// A parameter entity read to its end and left: Xerces leaves it when
    /// a read finds nothing more in it (`endEntity`), not before.
    left: Cell<bool>,
}

/// What an entity is to the scanners.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EntityKind {
    /// The document, `[xml]`.
    Document,
    /// A general entity in content or an attribute value.
    General,
    /// A parameter entity: its end leads back to the entity that
    /// referenced it, which reads on.
    Parameter,
    /// The external subset, `[dtd]`.
    Subset,
}

/// An external entity's bytes past any byte order mark, the offset each
/// unit of its first reader starts at, and the reader's encoding name.
pub(super) struct EntitySource {
    /// The bytes.
    pub(super) bytes: Vec<u8>,
    /// The offsets.
    pub(super) starts: Vec<usize>,
    /// The encoding name.
    pub(super) name: String,
}

/// An external entity ready to read.
pub(super) struct ExternalEntity {
    /// The name (a parameter entity's without `%`), `None` for the
    /// external subset.
    pub(super) name: Option<Vec<u16>>,
    /// What it is.
    pub(super) kind: EntityKind,
    /// Its expanded system identifier.
    pub(super) system_id: String,
    /// Its characters.
    pub(super) decoded: Decoded,
    /// Its bytes.
    pub(super) source: EntitySource,
    /// Its buffer and reader.
    pub(super) model: Option<Model>,
    /// The refusal at the end of the carried bytes, if they are not all.
    pub(super) truncated: Option<String>,
}

/// The prefixes one element binds, an unbinding as `None`.
pub(super) type NamespaceContext = Vec<(Vec<u16>, Option<Vec<u16>>)>;

/// `PrematureEOF` as the DTD driver reports the end of the document met
/// between declarations: the entity is gone, and with it the location.
pub(super) fn dtd_driver_end() -> XmlError {
    XmlError::Fatal(Fatal {
        system_id: None,
        line: -1,
        column: -1,
        message: "Premature end of file.".to_owned(),
        cause: None,
    })
}

/// A name and where its first colon after the first character is.
type NameParts = (Vec<u16>, Option<usize>);

/// What the document type declaration has set.
#[derive(Default)]
pub(super) struct DoctypeState {
    /// Whether the document has a DOCTYPE, and so a DTD grammar: the DTD
    /// validator then binds namespaces.
    pub(super) present: bool,
    /// Whether the DTD driver runs: from the internal subset's `[` to the
    /// DOCTYPE's `>`, where the end of input is a premature end of file.
    pub(super) scanning: bool,
    /// `fSeenExternalPE`: a parameter entity declared external.
    pub(super) external_parameter_entity: bool,
}

/// The parse: input, handler and the scanner's state.
pub(super) struct Scanner<'handler> {
    entities: Vec<Entity>,
    pub(super) handler: &'handler mut dyn Handler,
    /// `fMarkupDepth`.
    pub(super) markup_depth: i32,
    /// Declarations from the DTD.
    pub(super) grammar: Grammar,
    /// Whether the DOCTYPE named an external subset.
    pub(super) has_external_dtd: bool,
    /// The document type declaration's state.
    pub(super) doctype: DoctypeState,
    /// The XML 1.1 scanner's `fElementQName`: the last start tag's name,
    /// which a tag whose name fails to scan reports.
    pub(super) last_element_name: Option<Vec<u16>>,
    /// Its `fAttributeQName`: the last attribute's name.
    pub(super) last_attribute_name: Option<Vec<u16>>,
    /// `standalone="yes"`.
    pub(super) standalone: bool,
    /// The document's bytes and reader, for a declared encoding.
    pub(super) source: DocumentSource<'handler>,
    /// Whether the document is XML 1.1.
    pub(super) xml11: bool,
    /// The open elements, by qualified name.
    pub(super) elements: Vec<OpenElement>,
    /// The namespace contexts, one per open element.
    pub(super) namespaces: Vec<NamespaceContext>,
    /// `fIncludeSectDepth`: the open conditional sections.
    pub(super) include_depth: i32,
    /// The markup depth between the DTD's declarations: where the DTD
    /// scanner's own `fMarkUpDepth` is 0.
    pub(super) declarations_depth: i32,
    /// The entity scanner's method in progress, for what its loads keep.
    pub(super) scan: Cell<Scan>,
    /// What the `jdk.xml` limits count (`super::limits`).
    pub(super) limits: super::limits::Counts,
}

/// An element whose end tag is pending.
pub(super) struct OpenElement {
    /// The qualified name.
    pub(super) name: Vec<u16>,
    /// The local name.
    pub(super) local_name: Vec<u16>,
    /// Whether the DTD declares element-only content for it.
    pub(super) element_content: bool,
}

/// Whether `unit` is XML whitespace.
pub(super) const fn is_space(unit: u16) -> bool {
    matches!(unit, 0x20 | 0x09 | 0x0A | 0x0D)
}

/// Whether `unit` is a high surrogate.
pub(super) const fn is_high_surrogate(unit: u16) -> bool {
    matches!(unit, 0xD800..=0xDBFF)
}

/// Whether `unit` is a low surrogate.
pub(super) const fn is_low_surrogate(unit: u16) -> bool {
    matches!(unit, 0xDC00..=0xDFFF)
}

impl<'handler> Scanner<'handler> {
    /// A scanner over the decoded document.
    pub(super) fn new(
        decoded: Decoded,
        model: Option<Model>,
        system_id: String,
        source: DocumentSource<'handler>,
        handler: &'handler mut dyn Handler,
    ) -> Self {
        let document = Entity {
            name: None,
            units: Rc::new(decoded.units),
            at: 0,
            line: 1,
            column: 1,
            system_id: Some(system_id),
            model: model.map(RefCell::new),
            external: true,
            markup_depth: 0,
            kind: EntityKind::Document,
            truncated: None,
            source: None,
            left: Cell::new(false),
        };
        Self {
            entities: vec![document],
            handler,
            markup_depth: 0,
            grammar: Grammar::default(),
            has_external_dtd: false,
            doctype: DoctypeState::default(),
            last_element_name: None,
            last_attribute_name: None,
            standalone: false,
            source,
            xml11: false,
            elements: Vec::new(),
            namespaces: Vec::new(),
            include_depth: 0,
            declarations_depth: 0,
            scan: Cell::new(Scan::Char),
            limits: super::limits::Counts::default(),
        }
    }

    /// The entities not left, outermost first.
    fn open_entities(&self) -> impl DoubleEndedIterator<Item = &Entity> {
        self.entities.iter().filter(|entity| !entity.left.get())
    }

    pub(super) fn top(&self) -> &Entity {
        self.open_entities()
            .next_back()
            .unwrap_or_else(|| unreachable!("the document entity is never left"))
    }

    /// The innermost entity, the left ones dropped first.
    fn top_mut(&mut self) -> &mut Entity {
        while self.entities.last().is_some_and(|entity| entity.left.get()) {
            self.entities.pop();
        }
        self.entities
            .last_mut()
            .unwrap_or_else(|| unreachable!("the document entity is never popped"))
    }

    /// How many entities are open, the document counted.
    pub(super) fn entity_depth(&self) -> usize {
        self.open_entities().count()
    }

    fn push(&mut self, entity: Entity) {
        self.top_mut();
        self.entities.push(entity);
    }

    /// Starts reading an entity's replacement text.
    pub(super) fn push_entity(&mut self, name: Vec<u16>, text: Rc<Vec<u16>>) {
        let markup_depth = self.markup_depth;
        self.push(Entity {
            name: Some(name),
            units: text,
            at: 0,
            line: 1,
            column: 1,
            system_id: None,
            model: None,
            external: false,
            markup_depth,
            kind: EntityKind::General,
            truncated: None,
            source: None,
            left: Cell::new(false),
        });
    }

    /// Starts reading an internal parameter entity's replacement text.
    pub(super) fn push_parameter_entity(&mut self, name: Vec<u16>, text: Rc<Vec<u16>>) {
        self.push_entity(name, text);
        self.top_mut().kind = EntityKind::Parameter;
    }

    /// Starts reading an external entity.
    pub(super) fn push_external_entity(&mut self, entity: ExternalEntity) {
        let markup_depth = self.markup_depth;
        self.push(Entity {
            name: entity.name,
            units: Rc::new(entity.decoded.units),
            at: 0,
            line: 1,
            column: 1,
            system_id: Some(entity.system_id),
            model: entity.model.map(RefCell::new),
            external: true,
            markup_depth,
            kind: entity.kind,
            truncated: entity.truncated,
            source: Some(Rc::new(entity.source)),
            left: Cell::new(false),
        });
    }

    /// Leaves the parameter entities a read finds at their end, as
    /// `load` does; `endEntity` then reports a parameter entity begun
    /// between declarations and ended inside one.
    fn leave_finished_parameters(&self) -> Result<(), XmlError> {
        loop {
            let entity = self.top();
            let finished = entity.kind == EntityKind::Parameter
                && entity.truncated.is_none()
                && self.exhausted()?;
            if !finished {
                return Ok(());
            }
            let entity = self.top();
            if entity.markup_depth == self.declarations_depth
                && self.markup_depth > self.declarations_depth
            {
                return Err(self.fatal(format!(
                    "The replacement text of parameter entity \"{}\" must include properly nested declarations when the entity reference is used as a complete declaration.",
                    self.entity_display_name()
                )));
            }
            entity.left.set(true);
        }
    }

    /// Whether the innermost entity is a parameter entity read to its end:
    /// a name scanned to there ends there.
    pub(super) fn at_parameter_end(&self) -> Result<bool, XmlError> {
        if self.top().kind != EntityKind::Parameter {
            return Ok(false);
        }
        self.exhausted()
    }

    /// Whether the innermost entity has nothing more, a load tried at its
    /// buffer's end; a kept reader exception raised.
    fn exhausted(&self) -> Result<bool, XmlError> {
        let entity = self.top();
        let Some(model) = &entity.model else {
            return Ok(entity.at >= entity.units.len());
        };
        let failure = model.borrow_mut().take_failure();
        if let Some(failure) = failure {
            self.raise(failure)?;
        }
        if entity.at < model.borrow().end() {
            return Ok(false);
        }
        Ok(!self.fill()?)
    }

    /// The innermost entity's position and model.
    pub(super) fn top_model(&self) -> (usize, Option<&RefCell<Model>>) {
        let entity = self.top();
        (entity.at, entity.model.as_ref())
    }

    /// Whether the innermost entity's buffer ends at its position: `None`
    /// for an external entity without a model (a stand-in charset's).
    pub(super) fn at_buffer_end(&self) -> Option<bool> {
        let entity = self.top();
        match &entity.model {
            Some(model) => Some(model.borrow().end() == entity.at),
            None if entity.external => None,
            None => Some(entity.at == entity.units.len()),
        }
    }

    /// The innermost entity's refusal past the bytes the image's data
    /// carries.
    pub(super) fn truncation(&self) -> String {
        self.top().truncated.clone().unwrap_or_default()
    }

    /// How many parameter entities are open (`fPEDepth`).
    pub(super) fn parameter_depth(&self) -> usize {
        self.open_entities()
            .filter(|entity| entity.kind == EntityKind::Parameter)
            .count()
    }

    /// The names of the open parameter entities, outermost first.
    pub(super) fn parameter_entity_names(&self) -> Vec<Vec<u16>> {
        self.open_entities()
            .filter(|entity| entity.kind == EntityKind::Parameter)
            .filter_map(|entity| entity.name.clone())
            .collect()
    }

    /// `scanningInternalSubset()`: no external entity of the DTD is open.
    pub(super) fn scanning_internal_subset(&self) -> bool {
        !self.open_entities().any(|entity| {
            entity.external && matches!(entity.kind, EntityKind::Parameter | EntityKind::Subset)
        })
    }

    /// Whether the external subset is being read (`fInExternalSubset`).
    pub(super) fn in_external_subset(&self) -> bool {
        self.open_entities()
            .any(|entity| entity.kind == EntityKind::Subset)
    }

    /// Whether the innermost entity is a file the image's data carries in
    /// part.
    pub(super) fn entity_truncated(&self) -> bool {
        self.top().truncated.is_some()
    }

    /// The innermost entity's name as the entity manager holds it.
    pub(super) fn entity_display_name(&self) -> String {
        let entity = self.top();
        let name = entity.name.as_deref().map(String::from_utf16_lossy);
        match entity.kind {
            EntityKind::Document => "[xml]".to_owned(),
            EntityKind::Subset => "[dtd]".to_owned(),
            EntityKind::Parameter => format!("%{}", name.unwrap_or_default()),
            EntityKind::General => name.unwrap_or_default(),
        }
    }

    /// The kind of the innermost entity.
    pub(super) fn entity_kind(&self) -> EntityKind {
        self.top().kind
    }

    /// The innermost entity's position in its characters, and its bytes.
    pub(super) fn entity_source(&self) -> (usize, Option<Rc<EntitySource>>) {
        let entity = self.top();
        (entity.at, entity.source.clone())
    }

    /// Replaces the innermost entity's characters from its position on:
    /// a declaration's encoding read with its own `reader` from `bytes`,
    /// the buffer kept (`setEncoding`).
    pub(super) fn switch_reader(&mut self, rest: &Decoded, bytes: &[u8], reader: &Reader) {
        let entity = self.top_mut();
        let mut units = entity.units[..entity.at].to_vec();
        units.extend_from_slice(&rest.units);
        entity.units = Rc::new(units);
        let model = entity.model.take().map(RefCell::into_inner);
        entity.model =
            Model::switched(model.as_ref(), bytes, rest, reader, entity.at).map(RefCell::new);
    }

    /// The markup depth when the innermost entity started.
    pub(super) fn entity_markup_depth(&self) -> i32 {
        self.top().markup_depth
    }

    /// Stops reading the innermost entity.
    pub(super) fn pop_entity(&mut self) {
        self.top_mut();
        if self.entities.len() > 1 {
            self.entities.pop();
        }
    }

    /// The names of the open general entities, outermost first.
    pub(super) fn entity_names(&self) -> Vec<Vec<u16>> {
        self.open_entities()
            .filter(|entity| entity.kind == EntityKind::General)
            .filter_map(|entity| entity.name.clone())
            .collect()
    }

    /// A fatal error at the current position.
    pub(super) fn fatal(&self, message: impl Into<String>) -> XmlError {
        let entity = self.top();
        if entity.system_id.as_deref() == Some(BUNDLED_DTD) {
            return XmlError::Unsupported(Unsupported(format!(
                "an error in the bundled hyphenation.dtd, whose system identifier is its bundle URL, holding Felix's random framework UUID: {}",
                message.into()
            )));
        }
        XmlError::Fatal(Fatal {
            system_id: entity.system_id.clone(),
            line: entity.line,
            column: entity.column,
            message: message.into(),
            cause: None,
        })
    }

    /// The expanded system identifier a reference made here resolves
    /// against: the innermost entity's, an internal entity's the
    /// document's.
    pub(super) fn base_system_id(&self) -> String {
        self.entities
            .iter()
            .rev()
            .find_map(|entity| entity.system_id.clone())
            .unwrap_or_default()
    }

    /// An error of the DTD driver after the internal subset: at the end of
    /// input its unlocated premature end.
    pub(super) fn dtd_driver_error(&self, message: String) -> XmlError {
        match self.peek() {
            Ok(None) => dtd_driver_end(),
            Ok(Some(_)) => self.fatal(message),
            Err(error) => error,
        }
    }

    /// The current position, to report an error at later.
    pub(super) fn mark(&self) -> (i32, i32) {
        let entity = self.top();
        (entity.line, entity.column)
    }

    /// The malformed byte sequence, raised where the reader is asked for
    /// the characters after the last good one; in the first five, Xerces
    /// still at the start, looking for `<?xml`.
    pub(super) fn decode_failure(&self, message: &str) -> XmlError {
        let entity = self.top();
        // XML 1.0's `skipString("<?xml")` at an entity's start loads for
        // five characters, meeting the error before any is read; XML
        // 1.1's compares what the buffer holds and reads on.
        let (line, column) = if entity.units.len() < 5 && !self.xml11 {
            (1, 1)
        } else {
            (entity.line, entity.column)
        };
        XmlError::Fatal(Fatal {
            system_id: entity.system_id.clone(),
            line,
            column,
            message: message.to_owned(),
            cause: Some(Box::new(JavaException::new(MALFORMED, message))),
        })
    }

    /// Whether the innermost entity has no more characters (a malformed
    /// sequence next raising instead).
    ///
    /// # Panics
    ///
    /// At the end of a partly carried file without a model, or of an
    /// external subset inside a declaration, neither of which can be: a
    /// partly carried file is read with `UTF8Reader`, which always has one
    /// (`super::decode::decode_carried`), and no external subset ends inside
    /// markup ([`super::subset::EXTERNAL_TEXT`]).
    pub(super) fn at_end(&self) -> Result<bool, XmlError> {
        self.leave_finished_parameters()?;
        if !self.exhausted()? {
            return Ok(false);
        }
        let entity = self.top();
        assert!(
            entity.truncated.is_none() || entity.model.is_some(),
            "a partly carried file is read with UTF8Reader, which has a model"
        );
        assert!(
            entity.kind != EntityKind::Subset || self.markup_depth <= entity.markup_depth,
            "{}",
            super::subset::EXTERNAL_TEXT
        );
        Ok(true)
    }

    /// `peekChar()`: the next unit of the innermost entity, `None` at its end.
    pub(super) fn peek(&self) -> Result<Option<u16>, XmlError> {
        if self.at_end()? {
            return Ok(None);
        }
        if self.line_end_here() {
            return Ok(Some(0x0A));
        }
        Ok(self.peek_at(0))
    }

    /// Whether the next unit starts a line end: `\n` and `\r`, and in an
    /// XML 1.1 document's own text NEL and U+2028 too.
    pub(super) fn line_end_here(&self) -> bool {
        let entity = self.top();
        match entity.unit(entity.at) {
            Some(0x0A | 0x0D) => true,
            Some(0x85 | 0x2028) => entity.external && self.xml11,
            _ => false,
        }
    }

    /// The units of the document read so far, when the scanner is in it.
    pub(super) fn document_position(&self) -> Option<usize> {
        (self.entities.len() == 1).then(|| self.top().at)
    }

    /// Back to the document's start, the line and column kept: the
    /// declaration driver's `position = 0` after `<?xml` and no space.
    pub(super) fn rewind_document(&mut self) {
        self.top_mut().at = 0;
        self.rewind_buffer();
    }

    /// Replaces the document's first units, as the version detector
    /// rewrites what it read.
    pub(super) fn rewrite_document_start(&mut self, replacement: &[u16]) {
        let entity = self.top_mut();
        let mut units = entity.units.as_ref().clone();
        units[..replacement.len()].copy_from_slice(replacement);
        entity.units = Rc::new(units);
        self.rewind_buffer();
    }

    /// The document's units, for the version detector.
    pub(super) fn document_units(&self) -> Rc<Vec<u16>> {
        self.entities[0].units.clone()
    }

    /// The unit `offset` places ahead, without reading past the decoded
    /// characters.
    pub(super) fn peek_at(&self, offset: usize) -> Option<u16> {
        let entity = self.top();
        entity.unit(entity.at + offset)
    }

    /// Consumes one character, a line end normalized to `\n`.
    pub(super) fn advance(&mut self) -> Option<u16> {
        let line_end = self.line_end_here();
        let xml11 = self.xml11;
        let entity = self.top_mut();
        let unit = entity.unit(entity.at)?;
        entity.at += 1;
        if !line_end {
            entity.column += 1;
            return Some(unit);
        }
        entity.line += 1;
        entity.column = 1;
        self.keep_line_end();
        if unit == 0x0D {
            let entity = self.top();
            let loaded = entity
                .model
                .as_ref()
                .is_none_or(|model| entity.at < model.borrow().end());
            let next = entity.unit(entity.at).filter(|_| loaded);
            if next == Some(0x0A) || (xml11 && next == Some(0x85)) {
                self.top_mut().at += 1;
            }
        }
        Some(0x0A)
    }

    /// `skipChar(c)`.
    pub(super) fn skip_char(&mut self, expected: u8) -> Result<bool, XmlError> {
        if self.peek()? == Some(u16::from(expected)) {
            self.advance();
            return Ok(true);
        }
        Ok(false)
    }

    /// `skipSpaces()`.
    pub(super) fn skip_spaces(&mut self) -> Result<bool, XmlError> {
        let mut skipped = false;
        while let Some(unit) = self.peek()? {
            if !is_space(unit) {
                break;
            }
            self.advance();
            skipped = true;
        }
        Ok(skipped)
    }

    /// `skipString(s)`: the characters are first made available, which
    /// raises a malformed sequence among them.
    pub(super) fn skip_string(&mut self, expected: &str) -> Result<bool, XmlError> {
        if self.xml11 {
            return self.skip_string_11(expected);
        }
        let length = expected.len();
        if self.available(length)? < length {
            return Ok(false);
        }
        let matches = expected
            .bytes()
            .enumerate()
            .all(|(offset, byte)| self.peek_at(offset) == Some(u16::from(byte)));
        if matches {
            for _ in 0..length {
                self.advance();
            }
        }
        Ok(matches)
    }

    /// `XML11EntityScanner.skipString(s)`: a load at the start only at the
    /// buffer's end (`peekChar`'s), then each character matched in turn, a
    /// buffer end reached before the last keeping the matched ones and
    /// loading; the entity's end there fails the match.
    fn skip_string_11(&mut self, expected: &str) -> Result<bool, XmlError> {
        let expected: Vec<u16> = expected.encode_utf16().collect();
        if self.peek()?.is_none() {
            return Ok(false);
        }
        for (index, &unit) in expected.iter().enumerate() {
            if self.peek_at(index) != Some(unit) {
                return Ok(false);
            }
            if index + 1 < expected.len()
                && self.buffered() == Some(index + 1)
                && !self.load_keeping(index + 1)?
            {
                return Ok(false);
            }
        }
        for _ in 0..expected.len() {
            self.advance();
        }
        Ok(true)
    }

    /// `skipString(name)` for an end tag's expected name.
    pub(super) fn skip_units(&mut self, expected: &[u16]) -> Result<bool, XmlError> {
        if self.available(expected.len())? < expected.len() {
            return Ok(false);
        }
        let matches = expected
            .iter()
            .enumerate()
            .all(|(offset, &unit)| self.peek_at(offset) == Some(unit));
        if matches {
            for _ in 0..expected.len() {
                self.advance();
            }
        }
        Ok(matches)
    }

    /// `arrangeCapacity(length)`: how many of the units `skipString` needs
    /// the buffer holds, loading for them.
    fn available(&self, length: usize) -> Result<usize, XmlError> {
        self.arrange(length)?;
        let (at, model) = self.top_model();
        Ok(match model {
            Some(model) => model.borrow().end() - at,
            None => self.top().units.len() - at,
        })
    }

    /// `scanName()`: a name, or `None` when no name starts here. A
    /// malformed sequence met inside is reported at the name's start, where
    /// Xerces' column still stands.
    pub(super) fn scan_name(&mut self) -> Result<Option<Vec<u16>>, XmlError> {
        Ok(self.scan_name_parts(false)?.map(|(name, _)| name))
    }

    /// `scanQName()`: a name that a second colon ends, split at its first
    /// colon after the first character; a local part that cannot start a
    /// name is `IllegalQName`, reported after the name.
    pub(super) fn scan_qualified_name(&mut self) -> Result<Option<QualifiedName>, XmlError> {
        if self.xml11 && self.peek()? == Some(u16::from(b':')) {
            return Ok(None);
        }
        let Some((raw, colon)) = self.scan_name_parts(true)? else {
            return Ok(None);
        };
        let name = QualifiedName { raw, colon };
        let illegal = colon.is_some_and(|_| {
            name.local()
                .first()
                .is_none_or(|&unit| !chars::is_local_name_start(unit, self.xml11))
        });
        if illegal {
            return Err(self.fatal(format!(
                "Element or attribute \"{}\" do not match QName production: QName::=(NCName:)?NCName.",
                String::from_utf16_lossy(&name.raw)
            )));
        }
        if let Some(colon) = colon {
            self.check_name_limit(name.raw.len() - colon - 1, None)?;
        }
        Ok(Some(name))
    }

    /// A name and, when `qualified`, where its first colon after the first
    /// character is; a second colon ends a qualified name.
    fn scan_name_parts(&mut self, qualified: bool) -> Result<Option<NameParts>, XmlError> {
        let previous = self.set_scan(Scan::Name(self.top().at));
        let parts = self.scan_name_units(qualified);
        self.set_scan(previous);
        parts
    }

    /// [`Scanner::scan_name_parts`] with the name's loads keeping it.
    fn scan_name_units(&mut self, qualified: bool) -> Result<Option<NameParts>, XmlError> {
        let start = self.mark();
        let relocate = |scanner: &Self, error: XmlError| match error {
            XmlError::Fatal(mut fatal)
                if fatal.cause.is_some() && scanner.top().units.len() >= 5 =>
            {
                fatal.line = start.0;
                fatal.column = start.1;
                XmlError::Fatal(fatal)
            }
            other => other,
        };
        let first = match self.peek() {
            Ok(Some(unit)) => unit,
            Ok(None) => return Ok(None),
            Err(error) => return Err(relocate(self, error)),
        };
        let mut length = chars::name_start_length(first, self.peek_at(1), self.xml11);
        if length == 0 || self.line_end_here() {
            return Ok(None);
        }
        let mut name = Vec::new();
        let mut colon = None;
        loop {
            for _ in 0..length {
                if let Some(unit) = self.advance() {
                    name.push(unit);
                }
            }
            let so_far = name.len() - colon.unwrap_or(0);
            self.check_name_before_load(so_far, start)?;
            match self.at_parameter_end() {
                Ok(true) => break,
                Ok(false) => {}
                Err(error) => return Err(relocate(self, error)),
            }
            let unit = match self.peek() {
                Ok(Some(unit)) => unit,
                Ok(None) => break,
                Err(error) => return Err(relocate(self, error)),
            };
            if qualified && unit == u16::from(b':') {
                if colon.is_some() {
                    break;
                }
                colon = Some(name.len());
                self.check_name_limit(name.len(), Some(start))?;
            }
            length = chars::name_length(unit, self.peek_at(1), self.xml11);
            if length == 0 || self.line_end_here() {
                break;
            }
        }
        self.check_name_limit(colon.unwrap_or(name.len()), None)?;
        Ok(Some((name, colon)))
    }

    /// Whether a name starts at the next character.
    pub(super) fn name_starts_here(&self) -> bool {
        let entity = self.top();
        entity.unit(entity.at).is_some_and(|unit| {
            !self.line_end_here() && chars::name_start_length(unit, self.peek_at(1), self.xml11) > 0
        })
    }

    /// Whether the innermost entity is the document.
    pub(super) fn in_document_entity(&self) -> bool {
        self.entities.len() == 1
    }

    /// The end of the innermost entity reached inside markup: for the
    /// document a premature end, for an entity unbalanced markup.
    pub(super) fn unexpected_end(&self) -> XmlError {
        if self.doctype.scanning || self.in_document_entity() && self.markup_depth == 0 {
            return self.fatal("Premature end of file.");
        }
        self.fatal("XML document structures must start and end within the same entity.")
    }

    /// The next character inside markup, the end of input an error.
    pub(super) fn require(&self) -> Result<u16, XmlError> {
        self.peek()?.ok_or_else(|| self.unexpected_end())
    }

    /// A missing piece of markup: at the end of input the end's error, as
    /// Xerces meets the end while looking.
    pub(super) fn expected(&self, message: impl Into<String>) -> XmlError {
        match self.at_end() {
            Ok(true) => self.unexpected_end(),
            Ok(false) => self.fatal(message),
            Err(error) => error,
        }
    }

    /// Consumes a valid character, a surrogate pair whole; an invalid one
    /// fails with `message` given its hexadecimal value.
    pub(super) fn take_valid(
        &mut self,
        out: &mut Vec<u16>,
        message: impl Fn(&str) -> String,
    ) -> Result<(), XmlError> {
        let unit = self.require()?;
        if self.line_end_here() {
            return self.take_line_ends(out).map(|_| ());
        }
        if chars::is_valid_literal(unit, self.xml11) || self.internal_control(unit) {
            if let Some(unit) = self.advance() {
                out.push(unit);
            }
            return Ok(());
        }
        if is_high_surrogate(unit) {
            self.advance();
            match self.peek()? {
                Some(low) if is_low_surrogate(low) => {
                    self.advance();
                    out.push(unit);
                    out.push(low);
                    return Ok(());
                }
                _ => return Err(self.fatal(message(&hex(unit)))),
            }
        }
        Err(self.fatal(message(&hex(unit))))
    }

    /// A run of line ends as `normalizeNewlines` reads one in the
    /// document entity: each becomes `\n`, and a lone `\r` is counted
    /// twice among the newlines Xerces takes off the run's length when it
    /// adds the length to the column, so each costs the line a column.
    ///
    /// In `scanContent`, `scanLiteral` and `scanData` the run stops at the
    /// buffer's end, and one short of it, where the scan returns before
    /// counting the columns: `true` then.
    pub(super) fn take_line_ends(&mut self, out: &mut Vec<u16>) -> Result<bool, XmlError> {
        let external = self.top().external;
        let text = self.scan.get() == Scan::Text;
        let mut lone = 0;
        while self.peek()?.is_some() && self.line_end_here() {
            let unit = self.peek_at(0);
            let next = self.peek_at(1);
            if unit == Some(0x0D) && next != Some(0x0A) && !(self.xml11 && next == Some(0x85)) {
                lone += 1;
            }
            self.advance();
            out.push(0x0A);
            match self.buffered().filter(|_| text) {
                Some(1) => return Ok(true),
                Some(0) => break,
                _ => {}
            }
        }
        if external {
            self.top_mut().column -= lone;
        }
        Ok(false)
    }

    /// Hands `text` to `characters`, unless it is whitespace in
    /// element-only content, which Xerces reports as ignorable.
    pub(super) fn deliver(
        &mut self,
        text: &[u16],
        ignorable_candidate: bool,
    ) -> Result<(), XmlError> {
        if text.is_empty() {
            return Ok(());
        }
        let in_element_content = self
            .elements
            .last()
            .is_some_and(|element| element.element_content);
        if ignorable_candidate && in_element_content && text.iter().all(|&unit| is_space(unit)) {
            return Ok(());
        }
        self.handler.characters(text).map_err(XmlError::Handler)
    }
}

impl Entity {
    /// The unit at `index`, a UCS-2 odd byte's once its last read made it.
    fn unit(&self, index: usize) -> Option<u16> {
        if let Some((tail, unit)) = self.model.as_ref().and_then(|model| model.borrow().tail())
            && tail == index
        {
            return Some(unit);
        }
        self.units.get(index).copied()
    }
}

impl Scanner<'_> {
    /// A restricted control an XML 1.1 internal entity carries from a
    /// character reference in its value.
    fn internal_control(&self, unit: u16) -> bool {
        self.xml11 && !self.top().external && chars::is_valid_reference(u32::from(unit), true)
    }
}

/// `Integer.toString(c, 16)` for an invalid character's message.
pub(super) fn hex(unit: u16) -> String {
    format!("{unit:x}")
}
