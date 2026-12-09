//! What only the DTD's external parts hold: the external subset
//! (`scanDTDExternalSubset`) and conditional sections
//! (`scanConditionalSect`).

use super::declarations::MARKUP_NOT_RECOGNIZED;
use super::entities::ExternalReference;
use super::input::{EntityKind, Scanner};
use super::{Unsupported, XmlError};

/// `IncludeSectUnterminated`.
const INCLUDE_UNTERMINATED: &str = "The included conditional section must end with \"]]>\".";

impl Scanner<'_> {
    /// The external subset the DOCTYPE names, after its `>`: opened on top
    /// of the document, its text declaration and declarations read to its
    /// end. An included section still open there is reported where the
    /// document stands.
    pub(super) fn scan_external_subset(
        &mut self,
        public: Option<&[u16]>,
        system: &[u16],
    ) -> Result<(), XmlError> {
        let base = self.base_system_id();
        let reference = ExternalReference {
            name: None,
            kind: EntityKind::Subset,
            public,
            system,
            base: &base,
        };
        self.start_external_entity(reference, "DTD")?;
        self.scan_text_declaration(true)?;
        self.scan_declarations()?;
        self.pop_entity();
        if self.include_depth > 0 {
            return Err(self.fatal(INCLUDE_UNTERMINATED));
        }
        Ok(())
    }

    /// `]` of an included section, the first consumed.
    pub(super) fn end_included_section(&mut self) -> Result<(), XmlError> {
        if !self.skip_char(b']')? || !self.skip_char(b'>')? {
            return Err(self.fatal(INCLUDE_UNTERMINATED));
        }
        self.include_depth -= 1;
        self.markup_depth -= 1;
        Ok(())
    }

    /// `scanConditionalSect` after `<![`: `INCLUDE [` opens a section whose
    /// declarations are read on; `IGNORE [` skips to its matching `]]>`.
    pub(super) fn scan_conditional_section(&mut self) -> Result<(), XmlError> {
        self.skip_markup_separator()?;
        let include = if self.skip_string("INCLUDE")? {
            true
        } else if self.skip_string("IGNORE")? {
            false
        } else {
            return Err(self.fatal(MARKUP_NOT_RECOGNIZED));
        };
        self.skip_markup_separator()?;
        if !self.skip_char(b'[')? {
            return Err(self.fatal(MARKUP_NOT_RECOGNIZED));
        }
        self.include_depth += 1;
        if include {
            return Ok(());
        }
        self.skip_ignored_section()
    }

    /// The ignored section's characters, nested `<![` counted, up to the
    /// `]]>` that closes it; they are not checked.
    fn skip_ignored_section(&mut self) -> Result<(), XmlError> {
        let initial = self.include_depth;
        loop {
            if self.skip_char(b'<')? {
                if self.skip_char(b'!')? && self.skip_char(b'[')? {
                    self.include_depth += 1;
                }
            } else if self.skip_char(b']')? {
                if !self.skip_char(b']')? {
                    continue;
                }
                while self.skip_char(b']')? {}
                if self.skip_char(b'>')? {
                    let depth = self.include_depth;
                    self.include_depth -= 1;
                    if depth == initial {
                        self.markup_depth -= 1;
                        return Ok(());
                    }
                }
            } else {
                if self.peek()?.is_none() {
                    return Err(Unsupported(
                        "an ignored section the external subset's end leaves open, where Xerces reads on in the document"
                            .to_owned(),
                    )
                    .into());
                }
                self.advance();
            }
        }
    }
}
