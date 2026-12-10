//! `PDFBox` 2.0.35's text extraction as Tika 1.28.5's `PDF2XHTML` runs it:
//! `PDFStreamEngine` ([`engine`], the operators `LegacyPDFStreamEngine` and
//! `PDFTextStripper` register, Form `XObject`s, `operatorException`),
//! `LegacyPDFStreamEngine.showGlyph` ([`show`]), `TextPosition`
//! ([`position`]), `PDFTextStripper.processTextPosition` ([`collect`]) and
//! `writePage` ([`write`]) with `normalizeWord`/`handleDirection`
//! ([`normalize`]).
//!
//! The stripper is configured as `PDFParserConfig.configure(PDF2XHTML)`
//! does with the default config: `sortByPosition` and
//! `suppressDuplicateOverlappingText` off, word separator `" "`, spacing
//! tolerance 0.5, average-character tolerance 0.3, drop threshold 2.5;
//! `shouldSeparateByBeads` stays on and the indent threshold at 2.0.
//! Text stays Java strings (UTF-16 units, unpaired surrogates included)
//! up to the handler.

mod bidi;
mod collect;
mod engine;
mod matrix;
mod normalize;
mod operators;
mod position;
mod show;
mod state;
mod strings;
mod unicode;
mod write;

#[cfg(test)]
mod tests;

use crate::tika::pdf::cos::PdfResult;
use crate::tika::pdf::page::Page;
use crate::tika::pdf::parser::LoadedDocument;

use engine::Engine;

pub(crate) use strings::cos_string_text;

/// `PDFTextStripper`'s protected hooks, as `PDF2XHTML` overrides them.
///
/// Each hook is the whole overriding method, its `super` call included.
/// In particular `PDFTextStripper.inParagraph` lives with the implementor:
/// `writeParagraphStart` is "if in a paragraph, `writeParagraphEnd()` (the
/// override) and leave it; enter one; then the override's own output", and
/// `writeParagraphEnd` is "if not in a paragraph, `writeParagraphStart()`;
/// leave it; then the override's own output" — the flag changes before the
/// override's output, as `super` runs first. `PDF2XHTML`'s
/// `startPage`/`endPage` call those two themselves.
///
/// `endPage` is not a hook here: it reads the page's character counts,
/// so the caller runs it after [`TextStripper::process_page`] returns.
pub(crate) trait TextOutput {
    /// `startPage(page)`.
    fn start_page(&mut self, page: &Page) -> PdfResult<()>;
    /// `writePageStart()`.
    fn write_page_start(&mut self) -> PdfResult<()>;
    /// `writePageEnd()`.
    fn write_page_end(&mut self) -> PdfResult<()>;
    /// `startArticle(isLTR)`.
    fn start_article(&mut self, left_to_right: bool) -> PdfResult<()>;
    /// `endArticle()`.
    fn end_article(&mut self) -> PdfResult<()>;
    /// `writeParagraphStart()`.
    fn write_paragraph_start(&mut self) -> PdfResult<()>;
    /// `writeParagraphEnd()`.
    fn write_paragraph_end(&mut self) -> PdfResult<()>;
    /// `writeString(text)`: the Java string's UTF-16 units (an unpaired
    /// surrogate included).
    fn write_string(&mut self, text: &[u16]) -> PdfResult<()>;
    /// `writeWordSeparator()`.
    fn write_word_separator(&mut self) -> PdfResult<()>;
    /// `writeLineSeparator()`.
    fn write_line_separator(&mut self) -> PdfResult<()>;
}

/// `PDF2XHTML`'s `PDFTextStripper` over one document: the stream engine,
/// the document's resource cache and the state `PDFBox` carries from page
/// to page.
pub(crate) struct TextStripper<'a> {
    /// The engine and collector.
    engine: Engine<'a>,
}

impl<'a> TextStripper<'a> {
    /// A stripper for the document, as `PDF2XHTML`'s constructor and
    /// `PDFParserConfig.configure` leave it.
    pub(crate) fn new(document: &'a LoadedDocument) -> Self {
        Self {
            engine: Engine::new(&document.objects),
        }
    }

    /// `PDFTextStripper.processPage` as Tika's `processPages` calls it
    /// (every page, contents or not), up to `endPage`: `startPage`, the
    /// article lists set up from the thread beads, the stream engine over
    /// the page, `writePage`. The caller then runs `endPage` — on success,
    /// and as `PDF2XHTML.processPage` does after catching an
    /// [`PdfError::Io`](crate::tika::pdf::cos::PdfError::Io) — with
    /// [`Self::page_character_counts`].
    pub(crate) fn process_page(
        &mut self,
        page: &Page,
        output: &mut dyn TextOutput,
    ) -> PdfResult<()> {
        self.engine.collector.total_characters = 0;
        self.engine.collector.unmapped_characters = 0;
        output.start_page(page)?;
        self.engine
            .collector
            .start_page(page, self.engine.objects)?;
        self.engine.process_page(page)?;
        write::write_page(&self.engine.collector.characters_by_article, output)
    }

    /// `AbstractPDF2XHTML`'s `totalCharsPerPage` and
    /// `unmappedUnicodeCharsPerPage` for the page just processed (the
    /// glyphs shown before an error, if one ended it).
    pub(crate) fn page_character_counts(&self) -> (usize, usize) {
        (
            self.engine.collector.total_characters,
            self.engine.collector.unmapped_characters,
        )
    }
}
