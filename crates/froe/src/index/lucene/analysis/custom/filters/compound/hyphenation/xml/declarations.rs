//! The DTD as `XMLDTDScannerImpl` scans it: `scanDecls` and the element,
//! attribute-list, entity and notation declarations, with its fatal
//! errors. A parameter entity reference between declarations is skipped
//! when undeclared and read otherwise; outside the internal subset one in a
//! declaration is read too (`skipSeparator`).

use std::rc::Rc;

use super::XmlError;
use super::chars;
use super::dtd::{EntityDeclaration, ParameterEntity};
use super::entities::ExternalReference;
use super::input::{EntityKind, Scanner, dtd_driver_end};
use super::loads::Scan;

/// `MSG_MARKUP_NOT_RECOGNIZED_IN_DTD`.
pub(super) const MARKUP_NOT_RECOGNIZED: &str = "The markup declarations contained or pointed to by the document type declaration must be well-formed.";

/// `NameRequiredInPEReference`.
const PARAMETER_NAME_REQUIRED: &str =
    "The entity name must immediately follow the '%' in the parameter entity reference.";

fn text(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// `SemicolonRequiredInPEReference`.
fn parameter_semicolon(name: &[u16]) -> String {
    format!(
        "The parameter entity reference \"%{};\" must end with the ';' delimiter.",
        text(name)
    )
}

/// `MSG_OPEN_PAREN_OR_ELEMENT_TYPE_REQUIRED_IN_CHILDREN`.
fn open_paren(element: &[u16]) -> String {
    format!(
        "A '(' character or an element type is required in the declaration of element type \"{}\".",
        text(element)
    )
}

/// `MSG_CLOSE_PAREN_REQUIRED_IN_CHILDREN`.
fn close_paren(element: &[u16]) -> String {
    format!(
        "A ')' is required in the declaration of element type \"{}\".",
        text(element)
    )
}

impl Scanner<'_> {
    /// `scanDecls`: declarations, separators and, outside the internal
    /// subset, conditional sections — up to the internal subset's `]` or
    /// the external subset's end.
    pub(super) fn scan_declarations(&mut self) -> Result<(), XmlError> {
        self.declarations_depth = self.markup_depth;
        self.skip_separator()?;
        loop {
            let Some(unit) = self.peek()? else {
                if self.entity_kind() == EntityKind::Subset {
                    return Ok(());
                }
                return Err(dtd_driver_end());
            };
            if self.skip_char(b'<')? {
                self.markup_depth += 1;
                self.scan_markup_declaration()?;
            } else if self.include_depth > 0 && self.skip_char(b']')? {
                self.end_included_section()?;
            } else if unit == u16::from(b']') && self.scanning_internal_subset() {
                return Ok(());
            } else if !self.skip_spaces()? {
                return Err(self.fatal(MARKUP_NOT_RECOGNIZED));
            }
            self.skip_separator()?;
        }
    }

    /// `skipSeparator(spaceRequired, !scanningInternalSubset())` inside a
    /// declaration: spaces, and outside the internal subset parameter
    /// entity references, which are read. Whether a separator was there:
    /// spaces, a reference, or the end of a parameter entity.
    pub(super) fn skip_markup_separator(&mut self) -> Result<bool, XmlError> {
        let depth = self.parameter_depth();
        let saw_space = self.skip_spaces()?;
        if self.scanning_internal_subset() || !self.skip_char(b'%')? {
            return Ok(saw_space || depth != self.parameter_depth());
        }
        loop {
            let Some(name) = self.scan_name()? else {
                return Err(self.expected(PARAMETER_NAME_REQUIRED));
            };
            if !self.skip_char(b';')? {
                return Err(self.expected(parameter_semicolon(&name)));
            }
            self.start_parameter_entity(&name)?;
            self.skip_spaces()?;
            if !self.skip_char(b'%')? {
                return Ok(true);
            }
        }
    }

    /// `skipSeparator(false, true)`: spaces and parameter entity
    /// references.
    fn skip_separator(&mut self) -> Result<(), XmlError> {
        self.skip_spaces()?;
        while self.skip_char(b'%')? {
            let Some(name) = self.scan_name()? else {
                return Err(self.expected(PARAMETER_NAME_REQUIRED));
            };
            if !self.skip_char(b';')? {
                return Err(self.expected(parameter_semicolon(&name)));
            }
            self.start_parameter_entity(&name)?;
            self.skip_spaces()?;
        }
        Ok(())
    }

    /// `startPE`: an undeclared parameter entity is skipped; a declared one
    /// is read from its first character, an external one after its text
    /// declaration. A reference to an open one is `RecursiveReference`.
    pub(super) fn start_parameter_entity(&mut self, name: &[u16]) -> Result<(), XmlError> {
        self.note_external_markup();
        let display = |name: &[u16]| format!("%{}", text(name));
        let open: Vec<Vec<u16>> = self.parameter_entity_names();
        let found = open.iter().rposition(|entity| entity == name);
        if let Some((current, middle)) = found.and_then(|index| open[index..].split_last()) {
            let mut path = display(name);
            for entity in middle.iter().skip(1) {
                path.push_str(" -> ");
                path.push_str(&display(entity));
            }
            path.push_str(" -> ");
            path.push_str(&display(current));
            path.push_str(" -> ");
            path.push_str(&display(name));
            return Err(self.fatal(format!(
                "Recursive entity reference \"{}\". (Reference path: {path}),",
                display(name)
            )));
        }
        match self.grammar.parameter_entity(name) {
            None => Ok(()),
            Some(ParameterEntity::Internal(replacement)) => {
                let replacement = replacement.clone();
                self.push_parameter_entity(name.to_vec(), replacement);
                self.entity_started()
            }
            Some(ParameterEntity::External {
                public,
                system,
                base,
            }) => {
                let (public, system, base) = (public.clone(), system.clone(), base.clone());
                let reference = ExternalReference {
                    name: Some(name.to_vec()),
                    kind: EntityKind::Parameter,
                    public: public.as_deref(),
                    system: &system,
                    base: &base,
                };
                self.start_external_entity(reference, "parameter entity")?;
                self.scan_text_declaration(true)?;
                Ok(())
            }
        }
    }

    /// A declaration after its `<`.
    fn scan_markup_declaration(&mut self) -> Result<(), XmlError> {
        if self.skip_char(b'?')? {
            return self.scan_processing_instruction();
        }
        if !self.skip_char(b'!')? {
            self.markup_depth -= 1;
            return Err(self.fatal(MARKUP_NOT_RECOGNIZED));
        }
        if self.skip_char(b'-')? {
            if !self.skip_char(b'-')? {
                return Err(self.fatal(MARKUP_NOT_RECOGNIZED));
            }
            return self.scan_comment();
        }
        if self.skip_string("ELEMENT")? {
            return self.scan_element_declaration();
        }
        if self.skip_string("ATTLIST")? {
            return self.scan_attribute_list();
        }
        if self.skip_string("ENTITY")? {
            return self.scan_entity_declaration();
        }
        if self.skip_string("NOTATION")? {
            return self.scan_notation_declaration();
        }
        if self.skip_char(b'[')? && !self.scanning_internal_subset() {
            return self.scan_conditional_section();
        }
        self.markup_depth -= 1;
        Err(self.fatal(MARKUP_NOT_RECOGNIZED))
    }

    /// `scanElementDecl`: only whether the content is element-only.
    fn scan_element_declaration(&mut self) -> Result<(), XmlError> {
        if !self.skip_markup_separator()? {
            return Err(self.expected(
                "White space is required after \"<!ELEMENT\" in the element type declaration.",
            ));
        }
        let Some(name) = self.scan_name()? else {
            return Err(
                self.expected("The element type is required in the element type declaration.")
            );
        };
        if !self.skip_markup_separator()? {
            return Err(self.expected(format!(
                "White space is required after the element type \"{}\" in the element type declaration.",
                text(&name)
            )));
        }
        let children = if self.skip_string("EMPTY")? || self.skip_string("ANY")? {
            false
        } else {
            if !self.skip_char(b'(')? {
                return Err(self.expected(open_paren(&name)));
            }
            self.skip_markup_separator()?;
            if self.skip_string("#PCDATA")? {
                self.scan_mixed(&name)?;
                false
            } else {
                self.scan_children(&name)?;
                true
            }
        };
        self.skip_markup_separator()?;
        if !self.skip_char(b'>')? {
            return Err(self.expected(format!(
                "The declaration for element type \"{}\" must end with '>'.",
                text(&name)
            )));
        }
        self.markup_depth -= 1;
        self.grammar.declare_element(name, children);
        Ok(())
    }

    /// `scanMixed` after `#PCDATA`.
    fn scan_mixed(&mut self, element: &[u16]) -> Result<(), XmlError> {
        self.skip_markup_separator()?;
        let mut child = false;
        while self.skip_char(b'|')? {
            self.skip_markup_separator()?;
            if self.scan_name()?.is_none() {
                return Err(self.expected(format!(
                    "An element type is required in the declaration of element type \"{}\".",
                    text(element)
                )));
            }
            child = true;
            self.skip_markup_separator()?;
        }
        if self.skip_string(")*")? {
            return Ok(());
        }
        if child {
            return Err(self.expected(format!(
                "The mixed content model \"{}\" must end with \")*\" when the types of child elements are constrained.",
                text(element)
            )));
        }
        if self.skip_char(b')')? {
            return Ok(());
        }
        Err(self.expected(close_paren(element)))
    }

    /// `scanChildren`: a nest of choices and sequences.
    fn scan_children(&mut self, element: &[u16]) -> Result<(), XmlError> {
        let mut operators: Vec<u16> = vec![0];
        let mut operator = 0;
        loop {
            if self.skip_char(b'(')? {
                operators.push(operator);
                operator = 0;
                self.skip_markup_separator()?;
                continue;
            }
            self.skip_markup_separator()?;
            if self.scan_name()?.is_none() {
                return Err(self.expected(open_paren(element)));
            }
            if matches!(self.peek()?, Some(0x3F | 0x2A | 0x2B)) {
                self.advance();
            }
            loop {
                self.skip_markup_separator()?;
                let unit = self.require()?;
                let comma = u16::from(b',');
                let bar = u16::from(b'|');
                if unit == comma && operator != bar || unit == bar && operator != comma {
                    operator = unit;
                    self.advance();
                    break;
                }
                if unit != u16::from(b')') {
                    return Err(self.fatal(close_paren(element)));
                }
                operator = operators.pop().unwrap_or(0);
                let occurs =
                    self.skip_string(")?")? || self.skip_string(")+")? || self.skip_string(")*")?;
                if !occurs {
                    self.advance();
                }
                if operators.is_empty() {
                    return Ok(());
                }
            }
            self.skip_markup_separator()?;
        }
    }

    /// `scanAttlistDecl`.
    fn scan_attribute_list(&mut self) -> Result<(), XmlError> {
        if !self.skip_markup_separator()? {
            return Err(self.expected(
                "White space is required after \"<!ATTLIST\" in the attribute-list declaration.",
            ));
        }
        let Some(element) = self.scan_name()? else {
            return Err(
                self.expected("The element type is required in the attribute-list declaration.")
            );
        };
        if !self.skip_markup_separator()? {
            if self.skip_char(b'>')? {
                self.markup_depth -= 1;
                return Ok(());
            }
            return Err(self.expected(format!(
                "White space is required before the attribute name in the attribute-list declaration for element \"{}\".",
                text(&element)
            )));
        }
        while !self.skip_char(b'>')? {
            self.scan_attribute_definition(&element)?;
            self.skip_markup_separator()?;
        }
        self.markup_depth -= 1;
        Ok(())
    }

    /// One attribute of an attribute-list declaration.
    fn scan_attribute_definition(&mut self, element: &[u16]) -> Result<(), XmlError> {
        let Some(name) = self.scan_name()? else {
            return Err(self.expected(format!(
                "The attribute name must be specified in the attribute-list declaration for element \"{}\".",
                text(element)
            )));
        };
        if !self.skip_markup_separator()? {
            return Err(self.expected(format!(
                "White space is required before the attribute type in the declaration of attribute \"{}\" for element \"{}\".",
                text(&name),
                text(element)
            )));
        }
        let cdata = self.scan_attribute_type(element, &name)?;
        if !self.skip_markup_separator()? {
            return Err(self.expected(format!(
                "White space is required before the attribute default in the declaration of attribute \"{}\" for element \"{}\".",
                text(&name),
                text(element)
            )));
        }
        let default = if self.skip_string("#REQUIRED")? || self.skip_string("#IMPLIED")? {
            None
        } else {
            if self.skip_string("#FIXED")? && !self.skip_markup_separator()? {
                return Err(self.expected(format!(
                    "White space must appear after \"FIXED\" in the \"{}\" attribute declaration.",
                    text(&name)
                )));
            }
            Some(self.scan_attribute_value(element, &name, false)?)
        };
        self.grammar
            .declare_attribute(element, name, cdata, default);
        Ok(())
    }

    /// `scanAttType`: whether the type is CDATA.
    fn scan_attribute_type(&mut self, element: &[u16], name: &[u16]) -> Result<bool, XmlError> {
        let keywords = [
            "CDATA", "IDREFS", "IDREF", "ID", "ENTITY", "ENTITIES", "NMTOKENS", "NMTOKEN",
        ];
        for keyword in keywords {
            if self.skip_string(keyword)? {
                return Ok(keyword == "CDATA");
            }
        }
        let notation = self.skip_string("NOTATION")?;
        if notation && !self.skip_markup_separator()? {
            return Err(self.expected(format!(
                "White space must appear after \"NOTATION\" in the \"{}\" attribute declaration.",
                text(name)
            )));
        }
        if self.scan_char()? != u16::from(b'(') {
            return Err(self.fatal(if notation {
                format!(
                    "The '(' character must follow \"NOTATION\" in the \"{}\" attribute declaration.",
                    text(name)
                )
            } else {
                format!(
                    "The attribute type is required in the declaration of attribute \"{}\" for element \"{}\".",
                    text(name),
                    text(element)
                )
            }));
        }
        self.scan_enumeration(name, notation)?;
        Ok(false)
    }

    /// The names of a `NOTATION` type or the tokens of an enumeration,
    /// through `)`.
    fn scan_enumeration(&mut self, name: &[u16], notation: bool) -> Result<(), XmlError> {
        let (what, list) = if notation {
            ("The notation name", "notation type")
        } else {
            ("The name token", "enumerated type")
        };
        loop {
            self.skip_markup_separator()?;
            let token = if notation {
                self.scan_name()?
            } else {
                self.scan_name_token()?
            };
            if token.is_none() {
                return Err(self.expected(format!(
                    "{what} is required in the {list} list for the \"{}\" attribute declaration.",
                    text(name)
                )));
            }
            self.skip_markup_separator()?;
            let unit = self.scan_char()?;
            if unit == u16::from(b'|') {
                continue;
            }
            if unit != u16::from(b')') {
                return Err(self.fatal(format!(
                    "The {list} list must end with ')' in the \"{}\" attribute declaration.",
                    text(name)
                )));
            }
            return Ok(());
        }
    }

    /// `scanChar()`: the next character consumed, the end an error.
    fn scan_char(&mut self) -> Result<u16, XmlError> {
        self.require()?;
        Ok(self.advance().unwrap_or(0))
    }

    /// `scanNmtoken()`.
    fn scan_name_token(&mut self) -> Result<Option<Vec<u16>>, XmlError> {
        let previous = self.set_scan(Scan::Name(self.position()));
        let token = self.scan_name_token_units();
        self.set_scan(previous);
        token
    }

    /// [`Scanner::scan_name_token`] with the token's loads keeping it.
    fn scan_name_token_units(&mut self) -> Result<Option<Vec<u16>>, XmlError> {
        let mut token = Vec::new();
        while let Some(unit) = self.peek()? {
            let length = chars::name_length(unit, self.peek_at(1), self.xml11);
            if length == 0 || self.line_end_here() {
                break;
            }
            for _ in 0..length {
                if let Some(unit) = self.advance() {
                    token.push(unit);
                }
            }
            if self.at_parameter_end()? {
                break;
            }
        }
        Ok((!token.is_empty()).then_some(token))
    }

    /// `scanEntityDecl`; the internal subset allows no parameter entity
    /// reference in it.
    ///
    /// # Panics
    ///
    /// At a parameter entity reference after `<!ENTITY` outside the
    /// internal subset, which no grammar reaches
    /// ([`super::subset::EXTERNAL_TEXT`]).
    fn scan_entity_declaration(&mut self) -> Result<(), XmlError> {
        const SPACE: &str = "White space is required after \"<!ENTITY\" in the entity declaration.";
        let internal = self.scanning_internal_subset();
        let saw_space = self.skip_spaces()?;
        if !internal && self.peek()? == Some(u16::from(b'%')) {
            let declares = self.peek_at(1).is_some_and(super::input::is_space);
            if !saw_space || !declares {
                self.note_external_markup();
                unreachable!("{}", super::subset::EXTERNAL_TEXT);
            }
        }
        if !saw_space {
            return Err(self.expected(SPACE));
        }
        let parameter = self.skip_char(b'%')?;
        if parameter && !self.skip_markup_separator()? {
            return Err(self.expected(SPACE));
        }
        let Some(name) = self.scan_name()? else {
            return Err(
                self.expected("The name of the entity is required in the entity declaration.")
            );
        };
        if !self.skip_markup_separator()? {
            return Err(self.expected(format!(
                "White space is required between the entity name \"{}\" and the definition in the entity declaration.",
                text(&name)
            )));
        }
        let external = self.scan_external_id(false)?;
        let saw_space = self.skip_markup_separator()?;
        let notation = !parameter && self.skip_string("NDATA")?;
        if notation {
            self.scan_notation_reference(&name, saw_space)?;
        }
        let value = match &external {
            None => Some(self.scan_entity_value(parameter, &name)?),
            Some(_) => None,
        };
        self.skip_markup_separator()?;
        if !self.skip_char(b'>')? {
            return Err(self.expected(format!(
                "The declaration for the entity \"{}\" must end with '>'.",
                text(&name)
            )));
        }
        self.markup_depth -= 1;
        self.declare(name, parameter, notation, external, value);
        Ok(())
    }

    /// The declared entity into the grammar, an external one with the
    /// declaring entity's system identifier as its base.
    #[allow(clippy::type_complexity)]
    fn declare(
        &mut self,
        name: Vec<u16>,
        parameter: bool,
        notation: bool,
        external: Option<(Option<Vec<u16>>, Option<Vec<u16>>)>,
        value: Option<Vec<u16>>,
    ) {
        let identifiers = external.and_then(|(public, system)| Some((public, system?)));
        let base = self.base_system_id();
        let in_external_subset = self.in_external_subset();
        match (parameter, identifiers) {
            (true, Some((public, system))) => {
                self.doctype.external_parameter_entity = true;
                self.grammar.declare_parameter_entity(
                    name,
                    ParameterEntity::External {
                        public,
                        system,
                        base,
                    },
                );
            }
            (true, None) => self.grammar.declare_parameter_entity(
                name,
                ParameterEntity::Internal(Rc::new(value.unwrap_or_default())),
            ),
            (false, Some((public, system))) => self.grammar.declare_entity(
                name,
                EntityDeclaration::External {
                    public,
                    system,
                    base,
                    unparsed: notation,
                },
                in_external_subset,
            ),
            (false, None) => self.grammar.declare_entity(
                name,
                EntityDeclaration::Internal(Rc::new(value.unwrap_or_default())),
                in_external_subset,
            ),
        }
    }

    /// `NDATA` and the notation's name.
    fn scan_notation_reference(&mut self, name: &[u16], saw_space: bool) -> Result<(), XmlError> {
        if !saw_space {
            return Err(self.expected(format!(
                "White space is required before \"NDATA\" in the declaration for the entity \"{}\".",
                text(name)
            )));
        }
        if !self.skip_markup_separator()? {
            return Err(self.expected(format!(
                "White space is required between \"NDATA\" and the notation name in the declaration for the entity \"{}\".",
                text(name)
            )));
        }
        if self.scan_name()?.is_none() {
            return Err(self.expected(format!(
                "The notation name is required after \"NDATA\" in the declaration for the entity \"{}\".",
                text(name)
            )));
        }
        Ok(())
    }

    /// `scanNotationDecl`.
    fn scan_notation_declaration(&mut self) -> Result<(), XmlError> {
        if !self.skip_markup_separator()? {
            return Err(self.expected(
                "White space is required after \"<!NOTATION\" in the notation declaration.",
            ));
        }
        let Some(name) = self.scan_name()? else {
            return Err(
                self.expected("The name of the notation is required in the notation declaration.")
            );
        };
        if !self.skip_markup_separator()? {
            return Err(self.expected(format!(
                "White space is required after the notation name \"{}\" in the notation declaration.",
                text(&name)
            )));
        }
        if self.scan_external_id(true)?.is_none() {
            return Err(self.expected(format!(
                "The declaration for the notation \"{}\" must include a system or public identifier.",
                text(&name)
            )));
        }
        self.skip_markup_separator()?;
        if !self.skip_char(b'>')? {
            return Err(self.expected(format!(
                "The declaration for the notation \"{}\" must end with '>'.",
                text(&name)
            )));
        }
        self.markup_depth -= 1;
        Ok(())
    }

    /// `scanEntityValue`: character references resolved, general entity
    /// references kept for the expansion; a supplementary character goes
    /// only to the non-normalized copy, so the value loses it.
    fn scan_entity_value(&mut self, parameter: bool, name: &[u16]) -> Result<Vec<u16>, XmlError> {
        let quote = self.require()?;
        self.advance();
        if quote != 0x22 && quote != 0x27 {
            return Err(self.fatal("OpenQuoteMissingInDecl"));
        }
        let previous = self.set_scan(Scan::Text);
        let value = self.scan_entity_value_calls(quote, parameter, name);
        self.set_scan(previous);
        value
    }

    /// `scanLiteral` calls to the closing quote, and between them what
    /// stopped each: a reference, or one character `scanChar` takes. What
    /// each call and the step after it add to the value is counted against
    /// the entity size limits there (a surrogate pair, which the value
    /// loses, as one).
    fn scan_entity_value_calls(
        &mut self,
        quote: u16,
        parameter: bool,
        name: &[u16],
    ) -> Result<Vec<u16>, XmlError> {
        let mut value = Vec::new();
        loop {
            self.enter_text()?;
            let before = value.len();
            if self.scan_entity_literal(quote, &mut value)? == Some(quote) {
                self.entity_value_read(parameter, name, value.len() - before)?;
                self.advance();
                return Ok(value);
            }
            let unit = self.require()?;
            let pair = usize::from((0xD800..=0xDBFF).contains(&unit));
            self.scan_between_literals(quote, unit, &mut value)?;
            self.entity_value_read(parameter, name, value.len() - before + pair)?;
        }
    }

    /// What `scanEntityValue` takes between two `scanLiteral` calls.
    fn scan_between_literals(
        &mut self,
        quote: u16,
        unit: u16,
        value: &mut Vec<u16>,
    ) -> Result<(), XmlError> {
        let line_end = self.line_end_here();
        if line_end || (unit != quote && chars::is_content(unit, self.xml11) && unit != 0x25) {
            let previous = self.set_scan(Scan::Char);
            self.advance();
            self.set_scan(previous);
            if line_end && self.peek_at(0).is_some() {
                // `scanChar` takes a line end to column 1 and then counts
                // the character it read: column 2 (probe `c4fuzz`, cases
                // 734 and 1587, where the size check fails after it). A
                // line end the stream ends with leaves column 1 for the
                // premature end (local `hex` probe runs).
                self.top_mut().column += 1;
            }
            value.push(if line_end { 0x0A } else { unit });
        } else if unit != quote {
            self.scan_entity_value_markup(unit, value)?;
        }
        Ok(())
    }

    /// `XMLEntityScanner.scanLiteral` in an entity value: line ends, then
    /// content characters up to the buffer's end or the quote, `%` or
    /// another character, returned (`None` at the buffer's end, or after
    /// line ends stopping one short of it).
    fn scan_entity_literal(
        &mut self,
        quote: u16,
        value: &mut Vec<u16>,
    ) -> Result<Option<u16>, XmlError> {
        if self.peek()?.is_some() && self.line_end_here() && self.take_line_ends(value)? {
            return Ok(None);
        }
        loop {
            if self.buffered() == Some(0) {
                return Ok(None);
            }
            let Some(unit) = self.peek()? else {
                return Ok(None);
            };
            if unit == quote
                || unit == 0x25
                || self.line_end_here()
                || !chars::is_content(unit, self.xml11)
            {
                return Ok(Some(unit));
            }
            self.advance();
            value.push(unit);
        }
    }

    /// What stops `scanLiteral` in an entity value: a reference, a
    /// surrogate, an invalid character, or markup taken as it is.
    ///
    /// # Panics
    ///
    /// At a parameter entity reference in an entity value outside the
    /// internal subset, which no grammar reaches
    /// ([`super::subset::EXTERNAL_TEXT`]).
    fn scan_entity_value_markup(
        &mut self,
        unit: u16,
        value: &mut Vec<u16>,
    ) -> Result<(), XmlError> {
        if unit == u16::from(b'&') {
            self.advance();
            if self.skip_char(b'#')? {
                value.extend(self.scan_character_reference()?);
                return Ok(());
            }
            value.push(unit);
            let Some(name) = self.scan_name()? else {
                return Err(self.expected(
                    "The entity name must immediately follow the '&' in the entity reference.",
                ));
            };
            value.extend_from_slice(&name);
            if !self.skip_char(b';')? {
                return Err(self.expected(format!(
                    "The reference to entity \"{}\" must end with the ';' delimiter.",
                    text(&name)
                )));
            }
            value.push(u16::from(b';'));
            return Ok(());
        }
        if unit == u16::from(b'%') {
            self.advance();
            let Some(name) = self.scan_name()? else {
                return Err(self.expected(PARAMETER_NAME_REQUIRED));
            };
            if !self.skip_char(b';')? {
                return Err(self.expected(parameter_semicolon(&name)));
            }
            if !self.scanning_internal_subset() {
                self.note_external_markup();
                unreachable!("{}", super::subset::EXTERNAL_TEXT);
            }
            return Err(self.fatal(format!(
                "The parameter entity reference \"%{};\" cannot occur within markup in the internal subset of the DTD.",
                text(&name)
            )));
        }
        if (0xD800..=0xDBFF).contains(&unit) {
            self.advance();
            if !self
                .peek()?
                .is_some_and(|low| (0xDC00..=0xDFFF).contains(&low))
            {
                return Err(self.fatal(format!(
                    "An invalid XML character (Unicode: 0x{unit:x}) was found in the element content of the document."
                )));
            }
            self.advance();
            return Ok(());
        }
        if !chars::is_valid_literal(unit, self.xml11) {
            return Err(self.fatal("InvalidCharInLiteral"));
        }
        self.advance();
        value.push(unit);
        Ok(())
    }
}
