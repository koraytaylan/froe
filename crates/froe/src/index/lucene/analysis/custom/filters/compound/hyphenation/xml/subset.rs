//! What only the DTD's external parts hold: the external subset
//! (`scanDTDExternalSubset`) and conditional sections
//! (`scanConditionalSect`).

use super::XmlError;
use super::declarations::MARKUP_NOT_RECOGNIZED;
use super::entities::ExternalReference;
use super::input::{EntityKind, Scanner};

/// Why the scanner meets no parameter entity reference, conditional
/// section or entity reference outside the internal subset, and no
/// external subset ending inside markup. Outside the internal subset it
/// reads only external DTD text — the external subset, an external
/// parameter entity — or an internal parameter entity a reference in that
/// text names. That text is a resource of the image (a file of its JDK or
/// bundles, a directory listing, a module image resource, the bundled
/// `hyphenation.dtd`); every other load is refused before its text is
/// read. None holds such a reference or section before its parse stops,
/// and each that parses to its end ends outside markup:
/// `sweep::external_dtd_text_meets_no_reference` reads them all in every
/// context. So no grammar steers that text, and no reference in it names
/// a grammar's parameter entity.
pub(super) const EXTERNAL_TEXT: &str = "external DTD text is the image's own, holding no reference, conditional section or open markup at its end (sweep::external_dtd_text_meets_no_reference)";

thread_local! {
    /// Whether a parse met a parameter entity reference, conditional
    /// section or entity reference outside the internal subset, for
    /// `sweep::external_dtd_text_meets_no_reference`.
    pub(super) static EXTERNAL_MARKUP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `IncludeSectUnterminated`.
const INCLUDE_UNTERMINATED: &str = "The included conditional section must end with \"]]>\".";

impl Scanner<'_> {
    /// Notes, in tests, a parameter entity reference, conditional section
    /// or entity reference met outside the internal subset ([`EXTERNAL_TEXT`]).
    pub(super) fn note_external_markup(&self) {
        if cfg!(test) && !self.scanning_internal_subset() {
            EXTERNAL_MARKUP.with(|seen| seen.set(true));
        }
    }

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
        self.note_external_markup();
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
    ///
    /// # Panics
    ///
    /// At the external subset's end inside the section, which no grammar
    /// reaches: no conditional section is read at all
    /// ([`EXTERNAL_TEXT`]).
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
                assert!(self.peek()?.is_some(), "{}", EXTERNAL_TEXT);
                self.advance();
            }
        }
    }
}
