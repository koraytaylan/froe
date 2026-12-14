//! The root element and its content: tags with namespace binding,
//! attribute values, character data, references and CDATA sections —
//! `XMLNSDocumentScannerImpl` and its fragment scanner.

use std::rc::Rc;

use super::XmlError;
use super::chars;
use super::dtd::EntityDeclaration;
use super::entities::ExternalReference;
use super::input::{EntityKind, OpenElement, Scanner, is_space};
use super::limits::TextEnd;
use super::loads::Scan;
use super::namespaces::{self, QualifiedName, TagAttribute};

/// What a general entity reference reads.
enum Replacement {
    /// An internal entity's text.
    Internal(Rc<Vec<u16>>),
    /// An external parsed entity: its identifiers and base.
    External {
        public: Option<Vec<u16>>,
        system: Vec<u16>,
        base: String,
    },
}

/// The `xmlns` prefix and attribute name.
const XMLNS: &[u16] = &[0x78, 0x6D, 0x6C, 0x6E, 0x73];

/// `MarkupNotRecognizedInContent`.
const CONTENT_MARKUP: &str =
    "The content of elements must consist of well-formed character data or markup.";

/// Cap on nested entity expansions in `scan_reference` to prevent stack overflow.
const MAX_ENTITY_DEPTH: usize = 64;

fn text(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// A built-in entity's character.
fn built_in(name: &[u16]) -> Option<u16> {
    match text(name).as_str() {
        "amp" => Some(u16::from(b'&')),
        "lt" => Some(u16::from(b'<')),
        "gt" => Some(u16::from(b'>')),
        "quot" => Some(u16::from(b'"')),
        "apos" => Some(u16::from(b'\'')),
        _ => None,
    }
}

impl Scanner<'_> {
    /// The root element, its `<` consumed, through its end tag.
    pub(super) fn scan_root(&mut self) -> Result<(), XmlError> {
        self.scan_start_element()?;
        if self.elements.is_empty() {
            return Ok(());
        }
        self.scan_content()
    }

    /// Content until the root element closes, or until the innermost
    /// entity ends when one is being read.
    fn scan_content(&mut self) -> Result<(), XmlError> {
        let in_entity = !self.in_document_entity();
        loop {
            match self.peek()? {
                None if in_entity => return Ok(()),
                None => return Err(self.unexpected_end()),
                Some(0x3C) => {
                    self.advance();
                    if self.peek_at(0) != Some(u16::from(b'/')) {
                        self.text_ended()?;
                    }
                    self.markup_depth += 1;
                    self.scan_markup()?;
                    if self.elements.is_empty() {
                        return Ok(());
                    }
                }
                Some(0x26) => {
                    if self.text_crossed() {
                        self.text_ended()?;
                    }
                    self.uncounted(|scanner| Ok(scanner.advance()))?;
                    self.text_ended()?;
                    self.markup_depth += 1;
                    self.scan_reference()?;
                }
                Some(_) => self.scan_text()?,
            }
        }
    }

    fn scan_markup(&mut self) -> Result<(), XmlError> {
        self.require()?;
        if self.skip_char(b'?')? {
            return self.scan_processing_instruction();
        }
        if self.skip_char(b'!')? {
            if self.skip_char(b'-')? {
                if !self.skip_char(b'-')? {
                    return Err(self.expected("Comment must start with \"<!--\"."));
                }
                return self.scan_comment();
            }
            if self.skip_string("[CDATA[")? {
                return self.scan_cdata();
            }
            return Err(self.expected(CONTENT_MARKUP));
        }
        if self.skip_char(b'/')? {
            self.text_ended()?;
            return self.scan_end_element();
        }
        if self.name_starts_here() {
            return self.scan_start_element();
        }
        Err(self.fatal(CONTENT_MARKUP))
    }

    /// The content driver's character data: `scanContent` once and, unless
    /// markup or a reference follows or a surrogate pair is taken, once
    /// more — one `characters` call.
    fn scan_text(&mut self) -> Result<(), XmlError> {
        let previous = self.set_scan(Scan::Text);
        if self.text_continues() {
            // The second call of an event whose first ran to the end of
            // the entity inside this one: the event ends here.
            let mut chunk = Vec::new();
            let scanned = self.scan_content_call(&mut chunk);
            self.set_scan(previous);
            scanned?;
            self.text_scanned(&chunk, TextEnd::Second)?;
            return self.deliver(&chunk, true);
        }
        let scanned = self.scan_text_calls();
        self.set_scan(previous);
        let (chunk, ending) = scanned?;
        self.text_scanned(&chunk, ending)?;
        self.deliver(&chunk, true)
    }

    /// The character data, and how its event ended: whether the first
    /// `scanContent` call ran to the entity's end (where the second goes on
    /// in the entity around it), or a second call made it.
    fn scan_text_calls(&mut self) -> Result<(Vec<u16>, TextEnd), XmlError> {
        let mut chunk = Vec::new();
        let stop = self.scan_content_call(&mut chunk)?;
        match self.peek()? {
            None => return Ok((chunk, TextEnd::Crossing)),
            Some(0x3C) => return Ok((chunk, TextEnd::First)),
            Some(_) => {}
        }
        match stop {
            Some(0x5D) => self.scan_brackets(&mut chunk)?,
            Some(0x26) => return Ok((chunk, TextEnd::First)),
            Some(unit) if !self.line_end_here() && !chars::is_content(unit, self.xml11) => {
                self.take_valid(&mut chunk, |code| {
                    format!("An invalid XML character (Unicode: 0x{code}) was found in the element content of the document.")
                })?;
                return Ok((chunk, TextEnd::First));
            }
            _ => {}
        }
        self.scan_content_call(&mut chunk)?;
        Ok((chunk, TextEnd::Second))
    }

    /// `XMLEntityScanner.scanContent`: line ends first, then content
    /// characters up to the buffer's end or another character, returned
    /// (`None` at the buffer's end, or after line ends stopping one short
    /// of it).
    fn scan_content_call(&mut self, chunk: &mut Vec<u16>) -> Result<Option<u16>, XmlError> {
        self.checked_once(|scanner| scanner.scan_content_once(chunk))
    }

    fn scan_content_once(&mut self, chunk: &mut Vec<u16>) -> Result<Option<u16>, XmlError> {
        self.enter_text()?;
        if self.peek()?.is_some() && self.line_end_here() && self.take_line_ends(chunk)? {
            return Ok(None);
        }
        loop {
            if self.buffered() == Some(0) {
                return Ok(None);
            }
            let Some(unit) = self.peek()? else {
                return Ok(None);
            };
            if self.line_end_here() || !chars::is_content(unit, self.xml11) {
                return Ok(Some(unit));
            }
            self.advance();
            chunk.push(unit);
        }
    }

    /// `]` in content: `]]>` is refused.
    fn scan_brackets(&mut self, chunk: &mut Vec<u16>) -> Result<(), XmlError> {
        self.advance();
        chunk.push(u16::from(b']'));
        if self.skip_char(b']')? {
            chunk.push(u16::from(b']'));
            while self.skip_char(b']')? {
                chunk.push(u16::from(b']'));
            }
            if self.skip_char(b'>')? {
                return Err(self.fatal(
                    "The character sequence \"]]>\" must not appear in content unless used to mark the end of a CDATA section.",
                ));
            }
        }
        Ok(())
    }

    /// A CDATA section after `<![CDATA[`.
    fn scan_cdata(&mut self) -> Result<(), XmlError> {
        let mut data = Vec::new();
        self.scan_delimited("]]>", &mut data, &|code| {
            format!("An invalid XML character (Unicode: 0x{code}) was found in the CDATA section.")
        })?;
        self.markup_depth -= 1;
        self.node_made()?;
        self.deliver(&data, false)
    }

    /// A reference in content after `&`.
    fn scan_reference(&mut self) -> Result<(), XmlError> {
        if self.uncounted(|scanner| scanner.skip_char(b'#'))? {
            let value = self.uncounted(Self::scan_character_reference)?;
            self.character_reference_resolved(value.len())?;
            self.markup_depth -= 1;
            self.node_made()?;
            return self.deliver(&value, true);
        }
        let name = self.uncounted(|scanner| scanner.scan_entity_name(false))?;
        if let Some(EntityDeclaration::External { unparsed: true, .. }) = self.grammar.entity(&name)
        {
            return Err(self.fatal(format!(
                "The unparsed entity reference \"&{};\" is not permitted.",
                text(&name)
            )));
        }
        self.markup_depth -= 1;
        if let Some(unit) = built_in(&name) {
            self.reference_resolved(1)?;
            self.deliver(&[unit], true)?;
            return self.node_made();
        }
        let Some(replacement) = self.entity_text(&name, false)? else {
            return Ok(());
        };
        self.check_recursion(&name)?;
        if self.entity_depth() >= MAX_ENTITY_DEPTH {
            return Err(self.fatal(format!(
                "Entity expansion depth exceeded limit ({MAX_ENTITY_DEPTH})."
            )));
        }
        match replacement {
            Replacement::Internal(text) => {
                self.push_entity(name.clone(), text);
                self.entity_started()?;
                self.check_standalone(&name)?;
            }
            Replacement::External {
                public,
                system,
                base,
            } => {
                let reference = ExternalReference {
                    name: Some(name.clone()),
                    kind: EntityKind::General,
                    public: public.as_deref(),
                    system: &system,
                    base: &base,
                };
                self.start_external_entity(reference, "entity")?;
                self.check_standalone(&name)?;
                self.scan_text_declaration(false)?;
            }
        }
        self.scan_content()?;
        if self.entity_markup_depth() != self.markup_depth {
            return Err(
                self.fatal("XML document structures must start and end within the same entity.")
            );
        }
        self.pop_entity();
        Ok(())
    }

    /// An entity reference's name and `;`, the `;` not counted; the name
    /// counted in an attribute value (`counted`).
    fn scan_entity_name(&mut self, counted: bool) -> Result<Vec<u16>, XmlError> {
        let name = if counted {
            self.counted(Self::scan_name)?
        } else {
            self.scan_name()?
        };
        let Some(name) = name else {
            return Err(self.expected(
                "The entity name must immediately follow the '&' in the entity reference.",
            ));
        };
        if !self.skip_char(b';')? {
            return Err(self.expected(format!(
                "The reference to entity \"{}\" must end with the ';' delimiter.",
                text(&name)
            )));
        }
        Ok(name)
    }

    /// `startEntity`'s check in a standalone document: an entity the
    /// external subset declares is not to be referenced.
    fn check_standalone(&self, name: &[u16]) -> Result<(), XmlError> {
        if self.standalone && self.grammar.declared_in_external_subset(name) {
            return Err(self.fatal(format!(
                "The reference to entity \"{}\" declared in an external parsed entity is not permitted in a standalone document.",
                text(name)
            )));
        }
        Ok(())
    }

    /// What a declared entity reads; `None` for an undeclared one Xerces
    /// skips (when it validates that, not checking well-formedness: in the
    /// document with an external subset, in the DTD after an external
    /// parameter entity, unless standalone). An external entity is refused
    /// in an attribute value and read in content.
    fn entity_text(
        &self,
        name: &[u16],
        in_attribute: bool,
    ) -> Result<Option<Replacement>, XmlError> {
        let external = if self.doctype.scanning {
            self.doctype.external_parameter_entity
        } else {
            self.has_external_dtd
        };
        match self.grammar.entity(name) {
            Some(EntityDeclaration::Internal(text)) => {
                Ok(Some(Replacement::Internal(text.clone())))
            }
            Some(EntityDeclaration::External { .. }) if in_attribute => Err(self.fatal(format!(
                "The external entity reference \"&{};\" is not permitted in an attribute value.",
                text(name)
            ))),
            Some(EntityDeclaration::External {
                public,
                system,
                base,
                ..
            }) => Ok(Some(Replacement::External {
                public: public.clone(),
                system: system.clone(),
                base: base.clone(),
            })),
            None if external && !self.standalone => Ok(None),
            None => Err(self.fatal(format!(
                "The entity \"{}\" was referenced, but not declared.",
                text(name)
            ))),
        }
    }

    fn check_recursion(&self, name: &[u16]) -> Result<(), XmlError> {
        let open = self.entity_names();
        let Some(index) = open.iter().rposition(|entity| entity == name) else {
            return Ok(());
        };
        let mut path = text(name);
        if let Some((current, middle)) = open[index..].split_last() {
            for entity in middle.iter().skip(1) {
                path.push_str(" -> ");
                path.push_str(&text(entity));
            }
            path.push_str(" -> ");
            path.push_str(&text(current));
        }
        path.push_str(" -> ");
        path.push_str(&text(name));
        Err(self.fatal(format!(
            "Recursive entity reference \"{}\". (Reference path: {path}),",
            text(name)
        )))
    }

    /// `scanCharReferenceValue` after `&#`: the character, its value
    /// refused unless an XML character.
    pub(super) fn scan_character_reference(&mut self) -> Result<Vec<u16>, XmlError> {
        let hexadecimal = self.skip_char(b'x')?;
        let is_digit = |unit: u16| {
            if hexadecimal {
                char::from_u32(u32::from(unit))
                    .is_some_and(|character| character.is_ascii_hexdigit())
            } else {
                (0x30..=0x39).contains(&unit)
            }
        };
        let mut digits = Vec::new();
        while let Some(unit) = self.peek()? {
            if !is_digit(unit) {
                break;
            }
            self.advance();
            digits.push(unit);
        }
        if digits.is_empty() {
            return Err(self.expected(if hexadecimal {
                "A hexadecimal representation must immediately follow the \"&#x\" in a character reference."
            } else {
                "A decimal representation must immediately follow the \"&#\" in a character reference."
            }));
        }
        if !self.skip_char(b';')? {
            return Err(self.expected("The character reference must end with the ';' delimiter."));
        }
        let written = format!("{}{}", if hexadecimal { "x" } else { "" }, text(&digits));
        let value = i32::from_str_radix(&text(&digits), if hexadecimal { 16 } else { 10 })
            .ok()
            .and_then(|value| u32::try_from(value).ok())
            .filter(|&value| chars::is_valid_reference(value, self.xml11));
        let Some(value) = value else {
            return Err(self.fatal(format!(
                "Character reference \"&#{written}\" is an invalid XML character."
            )));
        };
        let mut out = Vec::new();
        super::super::super::super::super::jdk_character::push_code_point(&mut out, value);
        Ok(out)
    }

    /// `scanStartElement`, the `<` consumed.
    fn scan_start_element(&mut self) -> Result<(), XmlError> {
        let Some(name) = self.scan_qualified_name()? else {
            if self.xml11 && self.peek()? == Some(u16::from(b':')) {
                let stale = self.last_element_name.clone();
                return Err(self.fatal(unterminated(stale.as_deref().unwrap_or(NULL))));
            }
            return Err(self.fatal(CONTENT_MARKUP));
        };
        self.node_made()?;
        self.last_element_name = Some(name.raw.clone());
        let validator = self.doctype.present;
        if !validator {
            self.namespaces.push(Vec::new());
        }
        let mut attributes = Vec::new();
        let mut xmlns_declared = false;
        let empty = loop {
            let saw_space = self.skip_spaces()?;
            let unit = self.require()?;
            if unit == u16::from(b'>') {
                self.advance();
                break false;
            }
            if unit == u16::from(b'/') {
                self.advance();
                if !self.skip_char(b'>')? {
                    return Err(self.expected(unterminated(&name.raw)));
                }
                break true;
            }
            if !saw_space || !self.name_starts_here() {
                return Err(self.fatal(unterminated(&name.raw)));
            }
            let mut attribute = self.scan_attribute(&name.raw, &attributes)?;
            if !validator {
                self.check_namespace_uri(&attribute.name.raw, &attribute.value)?;
                self.declare_while_scanning(&name.raw, &mut attribute, &mut xmlns_declared)?;
            }
            attributes.push(attribute);
            self.check_attribute_count(&name.raw, attributes.len())?;
        };
        if validator {
            for (raw, value) in self.grammar.defaults(&name.raw, &attributes) {
                attributes.push(TagAttribute::new(QualifiedName::split(raw), value));
            }
            self.namespaces.push(Vec::new());
            self.bind_in_validator(&name, &mut attributes)?;
        } else {
            self.bind_after_scanning(&name, &mut attributes)?;
        }
        self.open_element(name, &namespaces::reported(attributes), empty)
    }

    /// The element started for the handler, and ended at once when empty.
    fn open_element(
        &mut self,
        name: QualifiedName,
        attributes: &[super::Attribute],
        empty: bool,
    ) -> Result<(), XmlError> {
        let local_name = name.local().to_vec();
        let element_content = self.grammar.has_element_content(&name.raw);
        self.handler.start_element(&local_name, attributes)?;
        if empty {
            self.markup_depth -= 1;
            self.handler.end_element(&local_name)?;
            self.namespaces.pop();
        } else {
            self.elements.push(OpenElement {
                name: name.raw,
                local_name,
                element_content,
            });
        }
        Ok(())
    }

    /// `scanAttribute`: name, `=`, value. A raw name read twice is refused
    /// where the scanner adds it without binding (with a DOCTYPE): XML 1.1
    /// before the value, XML 1.0 after.
    fn scan_attribute(
        &mut self,
        element: &[u16],
        earlier: &[TagAttribute],
    ) -> Result<TagAttribute, XmlError> {
        let Some(name) = self.scan_qualified_name()? else {
            if self.xml11 && self.peek()? == Some(u16::from(b':')) {
                let stale = self.last_attribute_name.clone();
                return Err(self.fatal(equals_required(element, stale.as_deref().unwrap_or(NULL))));
            }
            return Err(self.fatal(unterminated(element)));
        };
        self.node_made()?;
        self.last_attribute_name = Some(name.raw.clone());
        self.skip_spaces()?;
        if !self.skip_char(b'=')? {
            return Err(self.expected(equals_required(element, &name.raw)));
        }
        self.skip_spaces()?;
        let repeated = self.doctype.present
            && earlier
                .iter()
                .any(|attribute| attribute.name.raw == name.raw);
        if repeated && self.xml11 {
            return Err(self.fatal(repeated_attribute(element, &name.raw)));
        }
        let declares =
            name.prefix() == Some(XMLNS) || (name.prefix().is_none() && name.local() == XMLNS);
        let namespace = !self.doctype.present && declares;
        let value = self.scan_attribute_value(element, &name.raw, namespace)?;
        if repeated {
            return Err(self.fatal(repeated_attribute(element, &name.raw)));
        }
        let value = self.grammar.normalize(element, &name.raw, value);
        Ok(TagAttribute::new(name, value))
    }

    /// `scanAttributeValue`: entity references expanded, line ends and
    /// tabs turned into spaces; for a namespace declaration the scanner
    /// binds (`namespace`), each `scanLiteral` call's characters held to
    /// the name limit.
    pub(super) fn scan_attribute_value(
        &mut self,
        element: &[u16],
        name: &[u16],
        namespace: bool,
    ) -> Result<Vec<u16>, XmlError> {
        let quote = self.require()?;
        if quote != u16::from(b'\'') && quote != u16::from(b'"') {
            return Err(self.fatal(format!(
                "Open quote is expected for attribute \"{}\" associated with an  element type  \"{}\".",
                text(name),
                text(element)
            )));
        }
        self.advance();
        let previous = self.set_scan(Scan::Text);
        let value = self.scan_attribute_literal(quote, element, name, namespace);
        self.set_scan(previous);
        value
    }

    /// The value after its quote: `scanLiteral` calls, and what stops each.
    fn scan_attribute_literal(
        &mut self,
        quote: u16,
        element: &[u16],
        name: &[u16],
        namespace: bool,
    ) -> Result<Vec<u16>, XmlError> {
        let depth = self.entity_depth();
        let mut value = Vec::new();
        let mut entered = false;
        loop {
            if !entered {
                self.enter_text()?;
            }
            entered = false;
            let before = value.len();
            let stop =
                self.checked_once(|scanner| scanner.scan_literal_call(quote, depth, &mut value))?;
            if namespace {
                self.check_name_limit(value.len() - before, None)?;
            }
            let Some(unit) = stop else {
                // The next call's load at the buffer's end, keeping nothing.
                if self.buffered() == Some(0) && self.fill()? {
                    entered = true;
                    continue;
                }
                if self.peek()?.is_some() {
                    continue;
                }
                if self.entity_depth() > depth {
                    self.pop_entity();
                    continue;
                }
                return Err(self.unexpected_end());
            };
            if unit == quote && self.entity_depth() == depth {
                self.advance();
                return Ok(value);
            }
            if !self.line_end_here() {
                self.scan_attribute_unit(unit, element, name, &mut value)?;
            }
        }
    }

    /// `XMLEntityScanner.scanLiteral` in an attribute value: line ends
    /// and tabs as spaces, content characters to the buffer's end or the
    /// quote, `%` or another character, returned (`None` at the buffer's
    /// end, or after line ends stopping one short of it).
    fn scan_literal_call(
        &mut self,
        quote: u16,
        depth: usize,
        value: &mut Vec<u16>,
    ) -> Result<Option<u16>, XmlError> {
        if self.peek()?.is_some() && self.line_end_here() {
            let mut line_ends = Vec::new();
            let returned = self.take_line_ends(&mut line_ends)?;
            value.extend(line_ends.iter().map(|_| 0x20));
            if returned {
                return Ok(None);
            }
        }
        loop {
            if self.buffered() == Some(0) {
                return Ok(None);
            }
            let Some(unit) = self.peek()? else {
                return Ok(None);
            };
            let quoted = unit == quote && self.entity_depth() == depth;
            if quoted
                || unit == 0x25
                || self.line_end_here()
                || !chars::is_content(unit, self.xml11)
            {
                return Ok(Some(unit));
            }
            self.advance();
            value.push(if is_space(unit) { 0x20 } else { unit });
        }
    }

    fn scan_attribute_unit(
        &mut self,
        unit: u16,
        element: &[u16],
        name: &[u16],
        value: &mut Vec<u16>,
    ) -> Result<(), XmlError> {
        if unit == u16::from(b'&') {
            self.uncounted(|scanner| Ok(scanner.advance()))?;
            if self.uncounted(|scanner| scanner.skip_char(b'#'))? {
                let resolved = self.uncounted(Self::scan_character_reference)?;
                self.character_reference_resolved(resolved.len())?;
                value.extend(resolved);
                return Ok(());
            }
            self.note_external_markup();
            let entity = self.uncounted(|scanner| scanner.scan_entity_name(true))?;
            if let Some(unit) = built_in(&entity) {
                // `resolveCharacter` counts `>` and `"` once more.
                if unit == u16::from(b'>') || unit == u16::from(b'"') {
                    self.reference_resolved(1)?;
                }
                self.reference_resolved(1)?;
                value.push(unit);
            } else if let Some(Replacement::Internal(text)) = self.entity_text(&entity, true)? {
                self.check_recursion(&entity)?;
                self.push_entity(entity.clone(), text);
                self.entity_started()?;
                self.check_standalone(&entity)?;
            }
            return Ok(());
        }
        if unit == u16::from(b'<') {
            return Err(self.fatal(format!(
                "The value of attribute \"{}\" associated with an element type \"{}\" must not contain the '<' character.",
                text(name),
                text(element)
            )));
        }
        self.take_valid(value, |code| {
            format!(
                "An invalid XML character (Unicode: 0x{code}) was found in the value of attribute \"{}\" and element is \"{}\".",
                text(name),
                text(element)
            )
        })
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

    /// `scanEndElement` after `</`.
    fn scan_end_element(&mut self) -> Result<(), XmlError> {
        let Some(element) = self.elements.pop() else {
            return Err(self.fatal(CONTENT_MARKUP));
        };
        if !self.skip_units(&element.name)? {
            return Err(self.expected(format!(
                "The element type \"{0}\" must be terminated by the matching end-tag \"</{0}>\".",
                text(&element.name)
            )));
        }
        self.skip_spaces()?;
        if !self.skip_char(b'>')? {
            return Err(self.expected(format!(
                "The end-tag for element type \"{}\" must end with a '>' delimiter.",
                text(&element.name)
            )));
        }
        self.markup_depth -= 2;
        if self.markup_depth < self.entity_markup_depth() {
            return Err(self.fatal(format!(
                "The element \"{}\" must start and end within the same entity.",
                text(&element.name)
            )));
        }
        self.handler.end_element(&element.local_name)?;
        self.namespaces.pop();
        Ok(())
    }
}

/// `ElementUnterminated`.
fn unterminated(name: &[u16]) -> String {
    format!(
        "Element type \"{}\" must be followed by either attribute specifications, \">\" or \"/>\".",
        text(name)
    )
}

/// A name Java prints as `null`: a `QName` nothing was scanned into.
const NULL: &[u16] = &[0x6E, 0x75, 0x6C, 0x6C];

/// `EqRequiredInAttribute`.
fn equals_required(element: &[u16], name: &[u16]) -> String {
    format!(
        "Attribute name \"{}\" associated with an element type \"{}\" must be followed by the ' = ' character.",
        text(name),
        text(element)
    )
}

/// `AttributeNotUnique`.
fn repeated_attribute(element: &[u16], name: &[u16]) -> String {
    format!(
        "Attribute \"{}\" was already specified for element \"{}\".",
        text(name),
        text(element)
    )
}

#[cfg(test)]
mod tests {
    use super::super::super::super::super::super::error::JavaException;
    use super::super::{Attribute, Handler, XmlError, parse, user_directory_uri};
    use crate::java_charset::JdkCharsets;

    struct NoopHandler;
    impl Handler for NoopHandler {
        fn start_element(&mut self, _: &[u16], _: &[Attribute]) -> Result<(), JavaException> {
            Ok(())
        }
        fn end_element(&mut self, _: &[u16]) -> Result<(), JavaException> {
            Ok(())
        }
        fn characters(&mut self, _: &[u16]) -> Result<(), JavaException> {
            Ok(())
        }
    }

    #[test]
    fn deeply_nested_entities_fail_at_depth_cap_without_stack_overflow() {
        use std::fmt::Write as _;
        let mut dtd = String::from("<!DOCTYPE r [\n");
        for i in 1..=70 {
            if i == 70 {
                dtd.push_str("<!ENTITY e70 \"ok\">\n");
            } else {
                let _ = writeln!(dtd, "<!ENTITY e{i} \"&e{};\">", i + 1);
            }
        }
        dtd.push_str("]><r>&e1;</r>");
        let mut handler = NoopHandler;
        let result = parse(
            dtd.as_bytes(),
            None,
            "hyph.xml",
            &user_directory_uri("/opt/sling"),
            &JdkCharsets,
            &mut handler,
        );
        assert!(matches!(result, Err(XmlError::Fatal(_))));
    }
}
