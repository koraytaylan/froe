//! `PDF2XHTML.process` over the text engine: `writeText`'s page loop,
//! `PDF2XHTML.processPage`'s recovery, and the `PDFTextStripper` hooks
//! `PDF2XHTML` overrides.

use super::{Extraction, properties};
use crate::tika::pdf::cos::{PdfError, PdfResult};
use crate::tika::pdf::page::{self, Page};
use crate::tika::pdf::parser::LoadedDocument;
use crate::tika::pdf::text::{TextOutput, TextStripper};

impl Extraction<'_, '_, '_> {
    /// `writeText`: `startDocument` (nothing reaches the handler: the
    /// document actions are not extracted), every page, `endDocument`.
    pub(super) fn write_text(&mut self, loaded: &LoadedDocument) -> PdfResult<()> {
        let pages = page::pages(loaded)?;
        let mut stripper = TextStripper::new(loaded);
        for page in &pages {
            self.process_page(&mut stripper, page)?;
        }
        self.end_document()
    }

    /// `PDF2XHTML.processPage`: an `IOException` from the page is recorded
    /// and the page ended by hand.
    fn process_page(&mut self, stripper: &mut TextStripper<'_>, page: &Page) -> PdfResult<()> {
        self.end_page_ran = false;
        let result = stripper.process_page(page, self);
        let (total, unmapped) = stripper.page_character_counts();
        self.pending_characters += total;
        self.pending_unmapped += unmapped;
        // `processPage` ends the page itself; `PDF2XHTML.processPage` ends
        // it after recording an `IOException`.
        let result = match result {
            Ok(()) => self.page_end(page.dictionary()),
            Err(error) => match self.catchable(error) {
                Ok(()) => self.page_end(page.dictionary()),
                Err(error) => Err(error),
            },
        };
        if self.end_page_ran {
            self.add_page_counts()?;
        }
        result
    }

    /// `AbstractPDF2XHTML.endPage`'s counts, then its `finally` reset.
    fn add_page_counts(&mut self) -> PdfResult<()> {
        let counts = [
            (&properties::CHARACTERS_PER_PAGE, self.pending_characters),
            (
                &properties::UNMAPPED_CHARACTERS_PER_PAGE,
                self.pending_unmapped,
            ),
        ];
        for (property, count) in counts {
            self.document
                .metadata
                .add(property, &count.to_string())
                .map_err(|error| {
                    PdfError::Runtime(format!("PropertyTypeException: {}", error.name))
                })?;
        }
        self.pending_characters = 0;
        self.pending_unmapped = 0;
        Ok(())
    }
}

impl TextOutput for Extraction<'_, '_, '_> {
    fn start_page(&mut self, _page: &Page) -> PdfResult<()> {
        self.page_start()
    }

    fn write_page_start(&mut self) -> PdfResult<()> {
        Ok(())
    }

    fn write_page_end(&mut self) -> PdfResult<()> {
        Ok(())
    }

    fn start_article(&mut self, _left_to_right: bool) -> PdfResult<()> {
        Ok(())
    }

    fn end_article(&mut self) -> PdfResult<()> {
        Ok(())
    }

    fn write_paragraph_start(&mut self) -> PdfResult<()> {
        self.paragraph_start()
    }

    fn write_paragraph_end(&mut self) -> PdfResult<()> {
        self.paragraph_end()
    }

    fn write_string(&mut self, text: &[u16]) -> PdfResult<()> {
        // `xhtml.characters(text)`: nothing for an empty string.
        if text.is_empty() {
            return Ok(());
        }
        Ok(self.document.characters(text)?)
    }

    fn write_word_separator(&mut self) -> PdfResult<()> {
        self.characters(" ")
    }

    fn write_line_separator(&mut self) -> PdfResult<()> {
        Ok(self.document.newline()?)
    }
}
