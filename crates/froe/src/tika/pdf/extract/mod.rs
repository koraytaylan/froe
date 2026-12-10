//! Tika 1.28.5's `PDFParser` layer (`org.apache.tika.parser.pdf`) as the
//! image runs it: the default `PDFParserConfig` (no OCR, annotation,
//! bookmark and `AcroForm` text on, actions and font names off,
//! `catchIntermediateIOExceptions` on, no access check), over the ported
//! `PDFBox` 2.0.35.
//!
//! `PDFParser.parse` loads the document with the password "", writes its
//! metadata ([`information`]) and hands it to `PDF2XHTML`, a
//! `PDFTextStripper` whose hooks write XHTML: a `div class=page` per page
//! holding `p` paragraphs, the page's annotations at `endPage`, then the
//! bookmarks and the form fields at `endDocument`. An `IOException` met
//! while processing a page or ending the document is recorded
//! (`handleCatchableIOE`) and the parse goes on; the first one is thrown at
//! the end, so Oak indexes `TextExtractionError` unless the write limit
//! stops the parse first.

mod actions;
mod annotations;
mod dates;
mod driver;
mod embedded;
mod fixup;
mod form;
mod information;
mod lookup;
mod outline;
mod properties;
mod strings;
#[cfg(test)]
mod tests;
mod utf8;
mod values;
mod xfa;
mod xmp;

use crate::tika::pdf::cos::{Dictionary, Objects, PdfError, PdfResult};
use crate::tika::pdf::crypt::SecurityHandler;
use crate::tika::pdf::parser;
use crate::tika::sink::{Document, Halt, Step};
use crate::tika::{Options, Undecidable};
use lookup::Node;

/// `PDFParser.parse` into `document`.
pub(crate) fn parse(content: &[u8], document: &mut Document<'_>, options: Options<'_>) -> Step {
    // `PDDocument.load` reads the whole stream before anything is written.
    document.bytes_read = content.len() as u64;
    let mut loaded = parser::load(content).map_err(halt)?;
    // `extractMetadata`'s `getAcroForm(new TikaAcroFormFixup(document))`,
    // before anything it changes is read.
    fixup::apply(&mut loaded).map_err(halt)?;
    let permissions = loaded.security.as_ref().map(SecurityHandler::permissions);
    let pdf = Pdf::new(
        &loaded.objects,
        &loaded.trailer,
        loaded.header_version,
        permissions,
    )
    .map_err(halt)?;
    let acro_form = form::acro_form(&pdf).map_err(halt)?;
    information::extract(
        &pdf,
        acro_form.as_ref(),
        document.metadata,
        options.charsets,
    )
    .map_err(halt)?;
    let mut extraction = Extraction::new(&pdf, document, acro_form, options);
    let outcome = extraction.write_text(&loaded);
    let recorded = !extraction.exceptions.is_empty();
    match outcome {
        Ok(()) if !recorded => Ok(()),
        // `PDF2XHTML.process` throws the first recorded exception.
        Ok(()) => Err(Halt::failed("TikaException: Unable to extract PDF content")),
        // Once an exception is recorded the parse can only end in an
        // exception, unless the write limit stops it first.
        // So does a parse whose stack or heap runs out; one that never
        // returns does not end at all.
        Err(PdfError::Unsupported(_)) if recorded && options.write_limit.is_none() => {
            Err(Halt::failed("TikaException: Unable to extract PDF content"))
        }
        Err(PdfError::Undecidable(cause, _))
            if recorded && options.write_limit.is_none() && cause != Undecidable::Hang =>
        {
            Err(Halt::failed("TikaException: Unable to extract PDF content"))
        }
        Err(error) => Err(halt(error)),
    }
}

/// What the Tika layer reads of the loaded document.
pub(super) struct Pdf<'a> {
    /// The document's objects.
    objects: &'a Objects,
    /// The trailer.
    trailer: &'a Dictionary,
    /// `getDocumentCatalog()`: the trailer's `/Root`, or a new empty
    /// catalog.
    catalog: Node,
    /// `COSDocument.getVersion()`: the header's version.
    version: f32,
    /// `isEncrypted()`: the trailer's `/Encrypt` is a dictionary.
    encrypted: bool,
    /// The `AccessPermission` bits; every bit for the owner.
    permissions: i32,
}

impl<'a> Pdf<'a> {
    /// The parts of a loaded document the Tika layer reads.
    fn new(
        objects: &'a Objects,
        trailer: &'a Dictionary,
        version: f32,
        permissions: Option<i32>,
    ) -> PdfResult<Self> {
        let catalog = lookup::dictionary(objects, trailer, "Root")?.unwrap_or_else(Node::empty);
        let encrypted = lookup::item(objects, trailer, "Encrypt")?
            .is_some_and(|encrypt| encrypt.as_dictionary().is_some());
        Ok(Self {
            objects,
            trailer,
            catalog,
            version,
            encrypted,
            permissions: permissions.unwrap_or(-1),
        })
    }
}

/// `AbstractPDF2XHTML`'s state: the handler, the recorded exceptions, and
/// `PDFTextStripper`'s paragraph flag.
pub(super) struct Extraction<'p, 'd, 'm> {
    /// The document.
    pdf: &'p Pdf<'p>,
    /// The XHTML handler chain and its metadata.
    document: &'d mut Document<'m>,
    /// `getAcroForm(null)` after the fixup.
    acro_form: Option<Node>,
    /// The parse's options, which embedded documents are parsed with.
    options: Options<'p>,
    /// `exceptions`: the messages of the recorded `IOException`s.
    exceptions: Vec<String>,
    /// `PDFTextStripper.inParagraph`.
    in_paragraph: bool,
    /// Whether `AbstractPDF2XHTML.endPage` ran for the current page, which
    /// is when it adds the page's character counts.
    end_page_ran: bool,
    /// `totalCharsPerPage`: glyphs shown since the counts were last added.
    pending_characters: usize,
    /// `unmappedUnicodeCharsPerPage`: those without Unicode.
    pending_unmapped: usize,
}

impl<'p, 'd, 'm> Extraction<'p, 'd, 'm> {
    /// A fresh `PDF2XHTML`.
    fn new(
        pdf: &'p Pdf<'p>,
        document: &'d mut Document<'m>,
        acro_form: Option<Node>,
        options: Options<'p>,
    ) -> Self {
        Self {
            pdf,
            document,
            acro_form,
            options,
            exceptions: Vec::new(),
            in_paragraph: false,
            end_page_ran: false,
            pending_characters: 0,
            pending_unmapped: 0,
        }
    }

    /// `xhtml.startElement(name)`.
    fn start(&mut self, name: &str) -> PdfResult<()> {
        Ok(self.document.start(name)?)
    }

    /// `xhtml.startElement(name, "class", class)`.
    fn start_with_class(&mut self, name: &str, class: &str) -> PdfResult<()> {
        Ok(self.document.start_with_class(name, Some(class))?)
    }

    /// `xhtml.endElement(name)`.
    fn end(&mut self, name: &str) -> PdfResult<()> {
        Ok(self.document.end(name)?)
    }

    /// `xhtml.characters(String)`, which writes nothing for "".
    fn characters(&mut self, text: &str) -> PdfResult<()> {
        if text.is_empty() {
            return Ok(());
        }
        Ok(self.document.characters_str(text)?)
    }

    /// `handleCatchableIOE` of what reaches a `catch (IOException)`: an
    /// `IOException`, or a handler exception wrapped in one, is recorded as
    /// a warning and the parse goes on; the write limit, runtime
    /// exceptions and paths froe lacks go up.
    fn catchable(&mut self, error: PdfError) -> PdfResult<()> {
        let message = match error {
            PdfError::Io(message) => message,
            PdfError::Handler(Halt::Error(error))
                if matches!(error, crate::tika::ExtractionError::Failed { .. }) =>
            {
                format!("{error:?}")
            }
            other => return Err(other),
        };
        self.document
            .metadata
            .add(&properties::EXCEPTION_WARNING, &message)
            .map_err(|error| PdfError::Runtime(format!("PropertyTypeException: {}", error.name)))?;
        self.exceptions.push(message);
        Ok(())
    }

    /// `PDF2XHTML.writeParagraphStart` over `PDFTextStripper`'s.
    fn paragraph_start(&mut self) -> PdfResult<()> {
        if self.in_paragraph {
            self.paragraph_end()?;
            self.in_paragraph = false;
        }
        self.in_paragraph = true;
        self.start("p")
    }

    /// `PDF2XHTML.writeParagraphEnd` over `PDFTextStripper`'s.
    fn paragraph_end(&mut self) -> PdfResult<()> {
        if !self.in_paragraph {
            self.paragraph_start()?;
        }
        self.in_paragraph = false;
        self.end("p")
    }

    /// `AbstractPDF2XHTML.startPage`.
    fn page_start(&mut self) -> PdfResult<()> {
        self.start_with_class("div", "page")?;
        self.paragraph_start()
    }

    /// `PDF2XHTML.endPage` over `AbstractPDF2XHTML.endPage`; `page` is the
    /// page dictionary. Only the write limit and what is not an
    /// `IOException` leave it.
    fn page_end(&mut self, page: &Dictionary) -> PdfResult<()> {
        if let Err(error) = self.paragraph_end() {
            return self.catchable(error);
        }
        // `AbstractPDF2XHTML.endPage`: the counts are added first.
        self.end_page_ran = true;
        match self.end_page_body(page) {
            Ok(()) => Ok(()),
            Err(error) => self.catchable(error),
        }
    }

    /// `AbstractPDF2XHTML.endDocument`: bookmarks, embedded files, form
    /// fields, the document's actions and the end of the XHTML document.
    fn end_document(&mut self) -> PdfResult<()> {
        self.extract_bookmarks()?;
        match self.extract_embedded_documents() {
            Ok(()) => {}
            Err(error @ PdfError::Io(_)) => self.catchable(error)?,
            Err(error) => return Err(error),
        }
        // `extractXMPXFA` does nothing: Oak's parser supports neither
        // `application/rdf+xml` nor `application/vnd.adobe.xdp+xml`.
        match self.extract_acro_form() {
            Ok(()) => {}
            Err(error @ PdfError::Io(_)) => self.catchable(error)?,
            Err(error) => return Err(error),
        }
        actions::document_actions(self.pdf)?;
        Ok(self.document.end_document()?)
    }
}

/// Maps a PDF error to how the parse ends: `IOException`s and runtime
/// exceptions fail it, a handler exception ends it as the handler says.
fn halt(error: PdfError) -> Halt {
    match error {
        PdfError::Io(message) | PdfError::Runtime(message) => Halt::failed(message),
        PdfError::Unsupported(message) => Halt::unsupported(message),
        PdfError::Undecidable(cause, message) => Halt::undecidable(cause, message),
        PdfError::Handler(halt) => halt,
    }
}
