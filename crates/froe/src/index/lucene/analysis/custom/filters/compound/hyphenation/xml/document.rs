//! The document around the root element: the XML declaration, the prolog
//! with its DOCTYPE, comments and processing instructions, and the
//! trailing section — `XMLDocumentScannerImpl`'s drivers.

use super::super::super::super::super::jdk_character;
use super::XmlError;
use super::decode;
use super::input::Scanner;
use super::setup::{self, Declared};

/// `ReservedPITarget`.
const RESERVED_TARGET: &str =
    "The processing instruction target matching \"[xX][mM][lL]\" is not allowed.";
/// `MarkupNotRecognizedInProlog`.
const PROLOG_MARKUP: &str =
    "The markup in the document preceding the root element must be well-formed.";
/// `MarkupNotRecognizedInMisc`.
const MISC_MARKUP: &str =
    "The markup in the document following the root element must be well-formed.";
/// `InvalidCommentStart`.
const COMMENT_START: &str = "Comment must start with \"<!--\".";

impl Scanner<'_> {
    /// `scanDocument`: declaration, prolog, root element, trailing section.
    pub(super) fn scan_document(&mut self) -> Result<(), XmlError> {
        if self.skip_string("<?xml")? {
            if self
                .peek()?
                .is_some_and(|unit| matches!(unit, 0x20 | 0x09 | 0x0A))
            {
                self.markup_depth += 1;
                self.scan_xml_declaration()?;
            } else {
                self.rewind_document();
            }
        }
        self.scan_prolog()?;
        self.scan_root()?;
        self.scan_trailing_section()
    }

    /// `scanXMLDeclOrTextDecl(false)` after `<?xml`.
    fn scan_xml_declaration(&mut self) -> Result<(), XmlError> {
        let mut state = 0;
        let mut found = false;
        let mut declared = None;
        let mut saw_space = self.skip_spaces()?;
        while self.require()? != u16::from(b'?') {
            found = true;
            let (name, value) = self.scan_pseudo_attribute("XML")?;
            state = self.accept_pseudo_attribute(state, name, &value, saw_space)?;
            if name == "encoding" {
                declared = Some(String::from_utf16_lossy(&value));
            }
            saw_space = self.skip_spaces()?;
        }
        if !found {
            return Err(self.fatal("The version is required in the XML declaration."));
        }
        if !self.skip_char(b'?')? || !self.skip_char(b'>')? {
            return Err(self.expected("The XML declaration must end with \"?>\"."));
        }
        self.markup_depth -= 1;
        match declared {
            Some(name) if !self.source.external => self.switch_encoding(&name),
            _ => Ok(()),
        }
    }

    /// `setEncoding` at the declaration's end: the rest of the document
    /// read with the declared encoding's reader.
    fn switch_encoding(&mut self, name: &str) -> Result<(), XmlError> {
        let reader = match setup::declared_reader(&self.source.name, name, self.source.charsets)? {
            Declared::Keep => return Ok(()),
            Declared::Fatal(message) => return Err(self.fatal(message)),
            Declared::Switch(reader) => reader,
        };
        let Some(at) = self.document_position() else {
            return Ok(());
        };
        let byte = self.source.byte_of(at);
        let bytes = &self.source.bytes[byte..];
        let rest = decode::decode(bytes, &reader);
        let bytes = bytes.to_vec();
        self.switch_reader(&rest, &bytes, &reader);
        Ok(())
    }

    /// One pseudo attribute in the order the declaration allows.
    fn accept_pseudo_attribute(
        &mut self,
        state: i32,
        name: &str,
        value: &[u16],
        saw_space: bool,
    ) -> Result<i32, XmlError> {
        let text = String::from_utf16_lossy(value);
        let space = |which: &str| {
            format!(
                "White space is required before the {which} pseudo attribute in the XML declaration."
            )
        };
        match (state, name) {
            (0, "version") => {
                if !saw_space {
                    return Err(self.fatal(space("version")));
                }
                if text != "1.0" && text != "1.1" {
                    return Err(self.fatal(format!(
                        "XML version \"{text}\" is not supported, only XML 1.0 is supported."
                    )));
                }
                Ok(1)
            }
            (0, _) => Err(self.fatal("The version is required in the XML declaration.")),
            (1, "encoding") => {
                if !saw_space {
                    return Err(self.fatal(space("encoding")));
                }
                Ok(2)
            }
            (1 | 2, "standalone") => {
                if !saw_space {
                    return Err(self.fatal(space("encoding")));
                }
                if text != "yes" && text != "no" {
                    return Err(self.fatal(format!(
                        "The standalone document declaration value must be \"yes\" or \"no\", not \"{text}\"."
                    )));
                }
                self.standalone = text == "yes";
                Ok(3)
            }
            (1, _) => {
                Err(self.fatal("The encoding declaration is required in the text declaration."))
            }
            (2, _) => Err(self.fatal("The standalone name in XML declaration may be misspelled.")),
            _ => Err(self.fatal("No more pseudo attributes are allowed.")),
        }
    }

    /// `scanPseudoAttribute`: one of the three names, `=`, a quoted value;
    /// `kind` names the declaration (`XML` or `text`) in the messages.
    pub(super) fn scan_pseudo_attribute(
        &mut self,
        kind: &str,
    ) -> Result<(&'static str, Vec<u16>), XmlError> {
        let name = match self.require()? {
            0x65 if self.skip_string("encoding")? => "encoding",
            0x73 if self.skip_string("standalone")? => "standalone",
            0x76 if self.skip_string("version")? => "version",
            _ => return Err(self.fatal("A pseudo attribute name is expected.")),
        };
        self.skip_spaces()?;
        if !self.skip_char(b'=')? {
            return Err(self.expected(format!(
                "The ' = ' character must follow \"{name}\" in the {kind} declaration."
            )));
        }
        self.skip_spaces()?;
        let quote = self.require()?;
        if quote != u16::from(b'\'') && quote != u16::from(b'"') {
            return Err(self.fatal(format!(
                "The value following \"{name}\" in the {kind} declaration must be a quoted string."
            )));
        }
        self.advance();
        let mut value = Vec::new();
        while self.require()? != quote {
            self.take_valid(&mut value, |code| {
                format!(
                    "An invalid XML character (Unicode: 0x{code}) was found in the {kind} declaration."
                )
            })?;
        }
        self.advance();
        Ok((name, value))
    }

    /// The prolog up to the root element's name, its `<` consumed.
    fn scan_prolog(&mut self) -> Result<(), XmlError> {
        let mut seen_doctype = false;
        loop {
            self.skip_spaces()?;
            match self.peek()? {
                None => return Err(self.fatal("Premature end of file.")),
                Some(0x3C) => {
                    self.advance();
                    self.markup_depth += 1;
                    self.require()?;
                    if self.name_starts_here() {
                        return Ok(());
                    }
                    self.scan_prolog_markup(&mut seen_doctype)?;
                }
                Some(0x26) => {
                    self.advance();
                    return Err(self.fatal("Reference is not allowed in prolog."));
                }
                Some(_) => return Err(self.fatal("Content is not allowed in prolog.")),
            }
        }
    }

    fn scan_prolog_markup(&mut self, seen_doctype: &mut bool) -> Result<(), XmlError> {
        if self.skip_char(b'!')? {
            if self.skip_char(b'-')? {
                if !self.skip_char(b'-')? {
                    return Err(self.expected(COMMENT_START));
                }
                return self.scan_comment();
            }
            if self.skip_string("DOCTYPE")? {
                if *seen_doctype {
                    return Err(self.fatal("Already seen doctype."));
                }
                *seen_doctype = true;
                self.doctype.present = true;
                return self.scan_doctype();
            }
            return Err(self.expected(PROLOG_MARKUP));
        }
        if self.skip_char(b'?')? {
            return self.scan_processing_instruction();
        }
        Err(self.expected(PROLOG_MARKUP))
    }

    /// The trailing section: comments, processing instructions, spaces.
    fn scan_trailing_section(&mut self) -> Result<(), XmlError> {
        loop {
            self.skip_spaces()?;
            match self.peek()? {
                None => return Ok(()),
                Some(0x3C) => {
                    self.advance();
                    self.markup_depth += 1;
                    if self.skip_char(b'?')? {
                        self.scan_processing_instruction()?;
                    } else if self.skip_char(b'!')? {
                        if !self.skip_string("--")? {
                            return Err(self.expected(COMMENT_START));
                        }
                        self.scan_comment()?;
                    } else {
                        if self.at_end()? {
                            return Err(self.unexpected_end());
                        }
                        self.skip_char(b'/')?;
                        return Err(self.fatal(MISC_MARKUP));
                    }
                }
                Some(_) => return Err(self.fatal("Content is not allowed in trailing section.")),
            }
        }
    }

    /// `scanComment` after `<!--`.
    pub(super) fn scan_comment(&mut self) -> Result<(), XmlError> {
        let mut ignored = Vec::new();
        self.scan_delimited("--", &mut ignored, &|code| {
            format!("An invalid XML character (Unicode: 0x{code}) was found in the comment.")
        })?;
        if self.skip_char(b'>')? {
            self.markup_depth -= 1;
            return self.node_made();
        }
        Err(self.expected("The string \"--\" is not permitted within comments."))
    }

    /// `scanPI` after `<?`.
    pub(super) fn scan_processing_instruction(&mut self) -> Result<(), XmlError> {
        let Some(target) = self.scan_name()? else {
            return Err(
                self.expected("The processing instruction must begin with the name of the target.")
            );
        };
        self.scan_processing_instruction_data(&target)
    }

    /// `scanPIData`: the reserved target refused, then the data to `?>`.
    pub(super) fn scan_processing_instruction_data(
        &mut self,
        target: &[u16],
    ) -> Result<(), XmlError> {
        if target.len() == 3 {
            let lower: Vec<u16> = target.iter().map(|unit| unit | 0x20).collect();
            if lower == "xml".encode_utf16().collect::<Vec<_>>() {
                return Err(self.fatal(RESERVED_TARGET));
            }
        }
        if !self.skip_spaces()? {
            if self.skip_string("?>")? {
                self.markup_depth -= 1;
                return self.node_made();
            }
            return Err(self.expected(
                "White space is required between the processing instruction target and data.",
            ));
        }
        let mut ignored = Vec::new();
        self.scan_delimited("?>", &mut ignored, &|code| {
            format!("An invalid XML character (Unicode: 0x{code}) was found in the processing instruction.")
        })?;
        self.markup_depth -= 1;
        self.node_made()
    }

    /// `scanDoctypeDecl` after `<!DOCTYPE`, the internal subset, and then
    /// the external subset the system identifier names.
    fn scan_doctype(&mut self) -> Result<(), XmlError> {
        if !self.skip_spaces()? {
            return Err(self.expected(
                "White space is required after \"<!DOCTYPE\" in the document type declaration.",
            ));
        }
        let Some(name) = self.scan_name()? else {
            return Err(self.expected(
                "The root element type must appear after \"<!DOCTYPE\" in the document type declaration.",
            ));
        };
        let mut external = None;
        if self.skip_spaces()? {
            external = self.scan_external_id(false)?;
            self.skip_spaces()?;
        }
        self.has_external_dtd = external
            .as_ref()
            .is_some_and(|(_, system)| system.is_some());
        let root = String::from_utf16_lossy(&name);
        self.doctype.scanning = self.skip_char(b'[')?;
        if self.doctype.scanning {
            self.scan_declarations()?;
            self.internal_subset_scanned();
            if !self.skip_char(b']')? {
                return Err(self.dtd_driver_error(format!(
                    "The document type declaration for root element type \"{root}\" must be closed with ']'."
                )));
            }
        }
        self.skip_spaces()?;
        if !self.skip_char(b'>')? {
            let message = format!(
                "The document type declaration for root element type \"{root}\" must end with '>'."
            );
            return Err(if self.doctype.scanning {
                self.dtd_driver_error(message)
            } else {
                self.expected(message)
            });
        }
        self.doctype.scanning = false;
        self.markup_depth -= 1;
        if let Some((public, Some(system))) = external {
            let base = self.base_system_id();
            let expanded = super::system_id::expand_system_id(&system, &base)?;
            let expanded: Vec<u16> = expanded.encode_utf16().collect();
            if resolves_to_bundled_dtd(public.as_deref(), &expanded) {
                self.grammar.add_hyphenation_dtd();
            } else {
                self.scan_external_subset(public.as_deref(), &system)?;
            }
        }
        Ok(())
    }

    /// `scanExternalID`: `SYSTEM "s"` or `PUBLIC "p" "s"` (for a notation
    /// the system literal optional), or nothing.
    #[allow(clippy::type_complexity)]
    pub(super) fn scan_external_id(
        &mut self,
        optional_system: bool,
    ) -> Result<Option<(Option<Vec<u16>>, Option<Vec<u16>>)>, XmlError> {
        let mut public = None;
        if self.skip_string("PUBLIC")? {
            if !self.skip_spaces()? {
                return Err(self
                    .expected("White spaces are required after keyword PUBLIC in DOCTYPE decl."));
            }
            public = Some(self.scan_public_literal()?);
            if !self.skip_spaces()? && !optional_system {
                return Err(
                    self.expected("White spaces are required between publicId and systemId.")
                );
            }
        } else if !self.skip_string("SYSTEM")? {
            return Ok(None);
        } else if !self.skip_spaces()? {
            return Err(
                self.expected("White space is required after keyword SYSTEM in DOCTYPE decl.")
            );
        }
        let quote = self.peek()?;
        let Some(quote) = quote.filter(|&unit| unit == 0x22 || unit == 0x27) else {
            if public.is_some() && optional_system {
                return Ok(Some((public, None)));
            }
            return Err(self.expected(
                "The system identifier must begin with either a single or double quote character.",
            ));
        };
        self.advance();
        let mut system = Vec::new();
        loop {
            let unit = self.require()?;
            if unit == quote {
                self.advance();
                return Ok(Some((public, Some(system))));
            }
            if (0xD800..=0xDFFF).contains(&unit) {
                return Err(self.fatal(invalid_in("system", unit)));
            }
            self.take_valid(&mut system, |code| {
                format!("An invalid XML character (Unicode: 0x{code}) was found in the system identifier.")
            })?;
        }
    }

    /// `scanPubidLiteral`: the quote consumed whatever it is, runs of
    /// spaces collapsed, leading and trailing ones dropped.
    fn scan_public_literal(&mut self) -> Result<Vec<u16>, XmlError> {
        let quote = self.require()?;
        self.advance();
        if quote != 0x22 && quote != 0x27 {
            return Err(self.fatal(
                "The public identifier must begin with either a single or double quote character.",
            ));
        }
        let mut value = Vec::new();
        let mut skip_space = true;
        loop {
            let line_end = self.line_end_here();
            let unit = self.require()?;
            self.advance();
            if line_end || unit == 0x20 {
                if !skip_space {
                    value.push(0x20);
                    skip_space = true;
                }
            } else if unit == quote {
                if skip_space {
                    value.pop();
                }
                return Ok(value);
            } else if is_public_id_char(unit) {
                value.push(unit);
                skip_space = false;
            } else {
                return Err(self.fatal(invalid_in("public", unit)));
            }
        }
    }
}

/// `InvalidCharInPublicID` / `InvalidCharInSystemID`.
fn invalid_in(identifier: &str, unit: u16) -> String {
    format!(
        "An invalid XML character (Unicode: 0x{unit:x}) was found in the {identifier} identifier."
    )
}

/// `PubidChar`.
fn is_public_id_char(unit: u16) -> bool {
    let Ok(byte) = u8::try_from(unit) else {
        return false;
    };
    byte.is_ascii_alphanumeric()
        || matches!(byte, 0x20 | 0x0A | 0x0D)
        || b"-'()+,./:=?;!*#@$_%".contains(&byte)
}

/// `PatternParser.resolveEntity`: a system identifier matching
/// `(?i).*\bhyphenation.dtd\b.*` or the public identifier
/// `hyphenation-info` resolve to the bundled DTD.
pub(super) fn resolves_to_bundled_dtd(public: Option<&[u16]>, system: &[u16]) -> bool {
    if public.is_some_and(|public| public == "hyphenation-info".encode_utf16().collect::<Vec<_>>())
    {
        return true;
    }
    let terminator = |unit: u16| matches!(unit, 0x0A | 0x0D | 0x85 | 0x2028 | 0x2029);
    if system.iter().any(|&unit| terminator(unit)) {
        return false;
    }
    let word = |unit: Option<&u16>| {
        unit.is_some_and(|&unit| {
            unit == u16::from(b'_') || jdk_character::is_letter_or_digit(u32::from(unit))
        })
    };
    let name: Vec<u16> = "hyphenation".encode_utf16().collect();
    (0..system.len()).any(|start| {
        let Some(window) = system.get(start..start + 15) else {
            return false;
        };
        let lower = |unit: u16| {
            if (0x41..=0x5A).contains(&unit) {
                unit + 0x20
            } else {
                unit
            }
        };
        let matches = window[..11]
            .iter()
            .zip(&name)
            .all(|(&unit, &expected)| lower(unit) == expected)
            && window[12..]
                .iter()
                .zip("dtd".encode_utf16())
                .all(|(&unit, expected)| lower(unit) == expected);
        let before = start.checked_sub(1).and_then(|at| system.get(at));
        matches && !word(before) && !word(system.get(start + 15))
    })
}
