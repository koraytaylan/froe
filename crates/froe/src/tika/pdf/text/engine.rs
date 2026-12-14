//! `PDFStreamEngine` as `LegacyPDFStreamEngine` and `PDFTextStripper` use
//! it: page and form streams, resources, the graphics-state stack and
//! operator dispatch with `operatorException`.

use std::rc::Rc;

use crate::tika::pdf::cos::{Dictionary, Object, Objects, PdfError, PdfResult, Stream};
use crate::tika::pdf::filter::decode_stream;
use crate::tika::pdf::page::{
    FontHandle, FormKind, Page, Rectangle, ResourceCache, Resources, dictionary_entry,
};
use crate::tika::pdf::parser::{ContentParser, ContentToken};

use super::collect::Collector;
use super::matrix::Matrix;
use super::state::GraphicsState;

/// `DrawObject`'s nesting limit: deeper forms are skipped.
const MAX_FORM_LEVEL: i32 = 50;
/// Total Form `XObject` invocations across a document to bound exponential expansion.
const MAX_FORM_INVOCATIONS: usize = 4_096;
/// Maximum graphics-state stack depth (`q` nesting).
const MAX_GRAPHICS_STACK: usize = 4_096;

/// The stream engine's state for one document.
pub(crate) struct Engine<'a> {
    /// The document's objects.
    pub(crate) objects: &'a Objects,
    /// `PDDocument.getResourceCache()`.
    pub(crate) cache: ResourceCache,
    /// `graphicsStack`; the last element is the top.
    stack: Vec<GraphicsState>,
    /// `resources`: the current stream's.
    resources: Option<Rc<Resources>>,
    /// `level`: form nesting.
    level: i32,
    /// Total Form `XObject` invocations across the document.
    form_invocations: usize,
    /// `LegacyPDFStreamEngine.pageRotation`.
    pub(crate) page_rotation: i32,
    /// `LegacyPDFStreamEngine.pageSize`: the crop box.
    pub(crate) page_size: Rectangle,
    /// `LegacyPDFStreamEngine.translateMatrix`.
    pub(crate) translate_matrix: Option<Matrix>,
    /// `PDType1Font.HELVETICA`, once needed.
    default_font: Option<FontHandle>,
    /// What `PDFTextStripper` collects from the glyphs.
    pub(crate) collector: Collector,
}

impl<'a> Engine<'a> {
    /// A fresh engine over a document's objects.
    pub(crate) fn new(objects: &'a Objects) -> Self {
        Self {
            objects,
            cache: ResourceCache::new(),
            stack: vec![GraphicsState::new()],
            resources: None,
            level: 0,
            form_invocations: 0,
            page_rotation: 0,
            page_size: Rectangle::LETTER,
            translate_matrix: None,
            default_font: None,
            collector: Collector::new(),
        }
    }

    /// `LegacyPDFStreamEngine.processPage` then `PDFStreamEngine.processPage`.
    pub(crate) fn process_page(&mut self, page: &Page) -> PdfResult<()> {
        self.page_rotation = page.rotation(self.objects)?;
        self.page_size = page.crop_box(self.objects)?;
        self.translate_matrix =
            if self.page_size.lower_left_x == 0.0 && self.page_size.lower_left_y == 0.0 {
                None
            } else {
                Some(Matrix::translation(
                    -self.page_size.lower_left_x,
                    -self.page_size.lower_left_y,
                ))
            };
        // initPage: a fresh stack (the crop box only feeds the clip).
        page.crop_box(self.objects)?;
        self.stack = vec![GraphicsState::new()];
        self.resources = None;
        if !page.has_contents(self.objects)? {
            return Ok(());
        }
        // pushResources(page): the page's, else an empty uncached set.
        let resources = match page.resources(self.objects)? {
            Some(resources) => resources,
            None => Rc::new(Resources::empty()),
        };
        let parent = self.resources.replace(resources);
        let saved = self.save_stack();
        let result = self.page_stream(page);
        self.stack = saved;
        self.resources = parent;
        result
    }

    /// The page half of `processStream`: identity matrix, the
    /// concatenated contents.
    fn page_stream(&mut self, page: &Page) -> PdfResult<()> {
        self.state_mut().ctm.concatenate(&Matrix::IDENTITY)?;
        let contents = page.contents(self.objects)?;
        self.process_operators(contents.iter().map(Vec::as_slice).collect())
    }

    /// `showForm` (only when `/Length > 0`) or `showTransparencyGroup`.
    pub(crate) fn show_form(&mut self, stream: &Rc<Stream>, kind: FormKind) -> PdfResult<()> {
        if kind == FormKind::Form && length(&stream.dictionary, self.objects)? <= 0 {
            return Ok(());
        }
        let parent_cached = self.resources().is_cached();
        let form_resources = form_resources(&stream.dictionary, parent_cached, self.objects)?;
        let parent = self.resources.clone();
        if let Some(resources) = form_resources {
            self.resources = Some(resources);
        }
        let saved = self.save_stack();
        let result = self.form_stream(stream);
        self.stack = saved;
        self.resources = parent;
        result
    }

    /// The form half of `processStream`/`processTransparencyGroup`:
    /// `/Matrix` concatenated to the CTM, the decoded stream run.
    fn form_stream(&mut self, stream: &Stream) -> PdfResult<()> {
        let matrix = Matrix::from_object(
            self.objects.lookup(&stream.dictionary, "Matrix")?.as_ref(),
            self.objects,
        )?;
        self.state_mut().ctm.concatenate(&matrix)?;
        let contents = decode_stream(stream, self.objects)?;
        self.process_operators(vec![&contents])
    }

    /// `processStreamOperators`: tokens pulled one at a time, operands
    /// collected, each operator run as it arrives (a parse error ends the
    /// stream after the operators before it).
    fn process_operators(&mut self, segments: Vec<&[u8]>) -> PdfResult<()> {
        let mut parser = ContentParser::new(segments);
        let mut arguments: Vec<Object> = Vec::new();
        while let Some(token) = parser.next_token()? {
            match token {
                ContentToken::Operand(operand) => arguments.push(operand),
                ContentToken::Operator(name) => {
                    self.process_operator(&name, &arguments)?;
                    arguments.clear();
                }
                ContentToken::InlineImage { .. } => {
                    self.process_operator("BI", &arguments)?;
                    arguments.clear();
                }
            }
        }
        Ok(())
    }

    /// `processOperator(operator, operands)`: the registered processor,
    /// its `IOException` through `operatorException`.
    pub(crate) fn process_operator(&mut self, name: &str, arguments: &[Object]) -> PdfResult<()> {
        match self.run_operator(name, arguments) {
            Err(PdfError::Io(message)) => operator_exception(name, message),
            other => other,
        }
    }

    /// `saveGraphicsStack`: a new stack holding a copy of the top.
    fn save_stack(&mut self) -> Vec<GraphicsState> {
        let top = self.state().clone();
        std::mem::replace(&mut self.stack, vec![top])
    }

    /// `getGraphicsState`.
    pub(crate) fn state(&self) -> &GraphicsState {
        self.stack
            .last()
            .expect("the graphics stack is never empty")
    }

    /// `getGraphicsState`, to change it.
    pub(crate) fn state_mut(&mut self) -> &mut GraphicsState {
        self.stack
            .last_mut()
            .expect("the graphics stack is never empty")
    }

    /// `saveGraphicsState` (`q`).
    pub(crate) fn save(&mut self) -> PdfResult<()> {
        if self.stack.len() >= MAX_GRAPHICS_STACK {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::Heap,
                "graphics state stack exceeds limit".to_owned(),
            ));
        }
        let top = self.state().clone();
        self.stack.push(top);
        Ok(())
    }

    /// `Restore` (`Q`): pops unless only one state is left (then
    /// `EmptyGraphicsStackException`, which `operatorException` swallows).
    pub(crate) fn restore(&mut self) {
        if self.stack.len() > 1 {
            self.stack.pop();
        }
    }

    /// `getResources`: set by every stream before its operators run.
    pub(crate) fn resources(&self) -> Rc<Resources> {
        self.resources
            .clone()
            .expect("resources are set while operators run")
    }

    /// `increaseLevel` and the depth/invocation checks; `false` past `MAX_FORM_LEVEL`.
    pub(crate) fn enter_form(&mut self) -> PdfResult<bool> {
        if self.form_invocations >= MAX_FORM_INVOCATIONS {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::Hang,
                "Form XObject invocations exceed limit".into(),
            ));
        }
        self.form_invocations += 1;
        self.level += 1;
        Ok(self.level <= MAX_FORM_LEVEL)
    }

    /// `decreaseLevel`.
    pub(crate) fn leave_form(&mut self) {
        self.level -= 1;
    }

    /// The font `showText` uses: the text state's, else
    /// `PDType1Font.HELVETICA`.
    pub(crate) fn current_font(&mut self) -> PdfResult<FontHandle> {
        if let Some(font) = &self.state().text_state.font {
            return Ok(font.clone());
        }
        if let Some(font) = &self.default_font {
            return Ok(font.clone());
        }
        let font = FontHandle::load(&default_font_dictionary(), self.objects)?;
        self.default_font = Some(font.clone());
        Ok(font)
    }
}

/// `operatorException`: `Do` swallows every `IOException`, and so does any
/// operator for one caused by a `DataFormatException` (an `IOException`
/// wrapping it carries the cause's `toString` as its message). Missing
/// operands and an empty graphics stack never reach here: the operators
/// return early instead, which is what swallowing them at once amounts to.
fn operator_exception(name: &str, message: String) -> PdfResult<()> {
    if name == "Do" || message.starts_with("java.util.zip.DataFormatException") {
        Ok(())
    } else {
        Err(PdfError::Io(message))
    }
}

/// `COSStream.getLength()`: `getInt(/Length, 0)`.
fn length(dictionary: &Dictionary, objects: &Objects) -> PdfResult<i32> {
    Ok(match objects.lookup(dictionary, "Length")? {
        Some(number @ (Object::Integer(_) | Object::Real(_))) => number.as_i32().unwrap_or(0),
        _ => 0,
    })
}

/// `PDFormXObject.getResources()`: a dictionary over the parent's cache,
/// an empty set when `/Resources` is present but not a dictionary, else
/// none (the parent's stay).
fn form_resources(
    dictionary: &Dictionary,
    cached: bool,
    objects: &Objects,
) -> PdfResult<Option<Rc<Resources>>> {
    if let Some(resources) = dictionary_entry(dictionary, "Resources", objects)? {
        let entries = resources
            .as_dictionary()
            .expect("a dictionary entry")
            .clone();
        return Ok(Some(Rc::new(Resources::new(entries, cached))));
    }
    if dictionary.contains("Resources") {
        return Ok(Some(Rc::new(Resources::empty())));
    }
    Ok(None)
}

/// `PDType1Font.HELVETICA`'s dictionary.
fn default_font_dictionary() -> Object {
    let mut dictionary = Dictionary::new();
    dictionary.set("Type", Object::Name(Rc::from("Font")));
    dictionary.set("Subtype", Object::Name(Rc::from("Type1")));
    dictionary.set("BaseFont", Object::Name(Rc::from("Helvetica")));
    dictionary.set("Encoding", Object::Name(Rc::from("WinAnsiEncoding")));
    Object::Dictionary(Rc::new(dictionary))
}

#[cfg(test)]
mod tests {
    use crate::java_charset::JdkCharsets;
    use crate::tika::{ExtractionError, Metadata, Options, Undecidable, parse};

    fn minimal_self_referencing_form_pdf() -> Vec<u8> {
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();

        let page_contents = b"/F1 Do";
        let form_contents = b"/F1 Do /F1 Do";
        let objects = [
            b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
            b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
            b"3 0 obj\n<< /Type /Page /Parent 2 0 R /Resources << /XObject << /F1 5 0 R >> >> /Contents 4 0 R >>\nendobj\n".to_vec(),
            format!(
                "4 0 obj\n<< /Length {} >>\nstream\n{}\nendstream\nendobj\n",
                page_contents.len(),
                std::str::from_utf8(page_contents).unwrap(),
            )
            .into_bytes(),
            format!(
                "5 0 obj\n<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << /F1 5 0 R >> >> /Length {} >>\nstream\n{}\nendstream\nendobj\n",
                form_contents.len(),
                std::str::from_utf8(form_contents).unwrap(),
            )
            .into_bytes(),
        ];
        for obj in &objects {
            offsets.push(pdf.len());
            pdf.extend_from_slice(obj);
        }
        let xref_offset = pdf.len();
        pdf.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
        );
        for off in offsets {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        pdf
    }

    #[test]
    fn exponential_form_xobject_recursion_hits_hang_limit() {
        let pdf = minimal_self_referencing_form_pdf();
        let mut metadata = Metadata::new();
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        let err = parse(&pdf, "application/pdf", &mut metadata, options).unwrap_err();
        assert!(
            matches!(
                err,
                ExtractionError::Undecidable {
                    cause: Undecidable::Hang,
                    ..
                }
            ),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn deep_q_operator_stream_hits_heap_limit() {
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        let contents = "q ".repeat(4_200);
        let objects = [
            b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_vec(),
            b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_vec(),
            b"3 0 obj\n<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>\nendobj\n".to_vec(),
            format!(
                "4 0 obj\n<< /Length {} >>\nstream\n{contents}\nendstream\nendobj\n",
                contents.len(),
            )
            .into_bytes(),
        ];
        for obj in &objects {
            offsets.push(pdf.len());
            pdf.extend_from_slice(obj);
        }
        let xref_offset = pdf.len();
        pdf.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
        );
        for off in offsets {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        let mut metadata = Metadata::new();
        let options = Options {
            write_limit: None,
            charsets: &JdkCharsets,
        };
        let err = parse(&pdf, "application/pdf", &mut metadata, options).unwrap_err();
        assert!(
            matches!(
                err,
                ExtractionError::Undecidable {
                    cause: Undecidable::Heap,
                    ..
                }
            ),
            "unexpected error: {err:?}"
        );
    }
}
