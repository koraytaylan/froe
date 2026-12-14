//! The operator processors `LegacyPDFStreamEngine` and `PDFTextStripper`
//! register (`org.apache.pdfbox.contentstream.operator`). A processor
//! that throws `MissingOperandException` or `EmptyGraphicsStackException`
//! returns early here: `operatorException` swallows both at once.

use crate::tika::pdf::cos::{Object, PdfError, PdfResult, Real};
use crate::tika::pdf::page::XObject;

use super::engine::Engine;
use super::matrix::Matrix;

impl Engine<'_> {
    /// Runs the processor registered for `name`; an unregistered operator
    /// is `unsupportedOperator`, a no-op.
    pub(crate) fn run_operator(&mut self, name: &str, arguments: &[Object]) -> PdfResult<()> {
        match name {
            "BT" => {
                let state = self.state_mut();
                state.text_matrix = Some(Matrix::IDENTITY);
                state.text_line_matrix = Some(Matrix::IDENTITY);
                Ok(())
            }
            "ET" => {
                let state = self.state_mut();
                state.text_matrix = None;
                state.text_line_matrix = None;
                Ok(())
            }
            "cm" => self.concatenate(arguments),
            "Tm" => {
                self.set_matrix(arguments);
                Ok(())
            }
            "Do" => self.draw_object(arguments),
            "gs" => self.set_graphics_state(arguments),
            "q" => self.save(),
            "Q" => {
                self.restore();
                Ok(())
            }
            "Tf" => self.set_font(arguments),
            "Td" => self.move_text(arguments),
            _ => self.run_text_operator(name, arguments),
        }
    }

    /// The remaining text-state and text-showing operators.
    fn run_text_operator(&mut self, name: &str, arguments: &[Object]) -> PdfResult<()> {
        match name {
            "T*" => {
                let leading = self.state().text_state.leading;
                self.process_operator(
                    "Td",
                    &[
                        Object::Real(Real::from_f32(0.0)),
                        Object::Real(Real::from_f32(-leading)),
                    ],
                )
            }
            "TD" => {
                let Some(y) = arguments.get(1).and_then(number) else {
                    return Ok(());
                };
                self.process_operator("TL", &[Object::Real(Real::from_f32(-y))])?;
                self.process_operator("Td", arguments)
            }
            "Tc" => {
                if let Some(value) = arguments.last().and_then(number) {
                    self.state_mut().text_state.character_spacing = value;
                }
                Ok(())
            }
            "TL" | "Ts" | "Tw" | "Tz" => {
                if let Some(value) = arguments.first().and_then(number) {
                    let text_state = &mut self.state_mut().text_state;
                    match name {
                        "TL" => text_state.leading = value,
                        "Ts" => text_state.rise = value,
                        "Tw" => text_state.word_spacing = value,
                        _ => text_state.horizontal_scaling = value,
                    }
                }
                Ok(())
            }
            "Tj" => match arguments.first() {
                Some(Object::String(bytes)) if self.state().text_matrix.is_some() => {
                    self.show_text(bytes)
                }
                _ => Ok(()),
            },
            "TJ" => match arguments.first() {
                Some(Object::Array(array)) if self.state().text_matrix.is_some() => {
                    self.show_text_strings(array)
                }
                _ => Ok(()),
            },
            "'" => {
                self.process_operator("T*", &[])?;
                self.process_operator("Tj", arguments)
            }
            "\"" => {
                if arguments.len() < 3 {
                    return Ok(());
                }
                self.process_operator("Tw", &arguments[0..1])?;
                self.process_operator("Tc", &arguments[1..2])?;
                self.process_operator("'", &arguments[2..3])
            }
            "BDC" => self.begin_marked_content_with_properties(arguments),
            "BMC" => {
                let tag = arguments
                    .iter()
                    .rev()
                    .find_map(Object::as_name)
                    .map(str::to_owned);
                self.collector
                    .begin_marked_content(tag.as_deref(), None, self.objects)
            }
            "EMC" => {
                self.collector.end_marked_content();
                Ok(())
            }
            // Tr's only effect is the rendering mode, which no hook reads.
            _ => Ok(()),
        }
    }

    /// `Concatenate` (`cm`).
    fn concatenate(&mut self, arguments: &[Object]) -> PdfResult<()> {
        let Some(matrix) = six_numbers(arguments) else {
            return Ok(());
        };
        self.state_mut().ctm.concatenate(&matrix)
    }

    /// `SetMatrix` (`Tm`).
    fn set_matrix(&mut self, arguments: &[Object]) {
        if let Some(matrix) = six_numbers(arguments) {
            let state = self.state_mut();
            state.text_matrix = Some(matrix);
            state.text_line_matrix = Some(matrix);
        }
    }

    /// `MoveText` (`Td`): the line matrix moved, the text matrix a copy.
    fn move_text(&mut self, arguments: &[Object]) -> PdfResult<()> {
        if arguments.len() < 2 {
            return Ok(());
        }
        let state = self.state_mut();
        let Some(line) = state.text_line_matrix.as_mut() else {
            return Ok(());
        };
        let (Some(x), Some(y)) = (number(&arguments[0]), number(&arguments[1])) else {
            return Ok(());
        };
        line.concatenate(&Matrix::new(1.0, 0.0, 0.0, 1.0, x, y))?;
        state.text_matrix = Some(*line);
        Ok(())
    }

    /// `SetFontAndSize` (`Tf`): the size is set before the font is looked
    /// up, so it stays when the lookup throws.
    fn set_font(&mut self, arguments: &[Object]) -> PdfResult<()> {
        if arguments.len() < 2 {
            return Ok(());
        }
        let (Some(name), Some(size)) = (arguments[0].as_name(), number(&arguments[1])) else {
            return Ok(());
        };
        self.state_mut().text_state.font_size = size;
        let font = self.resources().font(name, self.objects, &self.cache)?;
        self.state_mut().text_state.font = font;
        Ok(())
    }

    /// The text `DrawObject` (`Do`): forms only, images skipped, nesting
    /// past 50 levels skipped.
    fn draw_object(&mut self, arguments: &[Object]) -> PdfResult<()> {
        let Some(first) = arguments.first() else {
            return Ok(());
        };
        let Some(name) = first.as_name() else {
            return Ok(());
        };
        let resources = self.resources();
        if resources.is_image_x_object(name, self.objects)? {
            return Ok(());
        }
        let Some(XObject::Form(stream, kind)) = resources.x_object(name, self.objects)? else {
            return Ok(());
        };
        let entered = self.enter_form()?;
        let result = if entered {
            self.show_form(&stream, kind)
        } else {
            Ok(())
        };
        self.leave_form();
        result
    }

    /// `SetGraphicsStateParameters` (`gs`): `copyIntoGraphicsState`, of
    /// which only `/Font` reaches text; the other entries are still read.
    fn set_graphics_state(&mut self, arguments: &[Object]) -> PdfResult<()> {
        let Some(first) = arguments.first() else {
            return Ok(());
        };
        let Some(name) = first.as_name() else {
            return Ok(());
        };
        let Some(state) = self.resources().ext_g_state(name, self.objects)? else {
            return Ok(());
        };
        let dictionary = state.as_dictionary().expect("a dictionary entry").clone();
        for (key, _) in dictionary.entries() {
            if key == "Font" {
                self.apply_font_setting(&dictionary)?;
            } else {
                self.objects.lookup(&dictionary, key)?;
            }
        }
        Ok(())
    }

    /// `PDFontSetting`: `getFont` (`getObject(0)`, a new font when a
    /// dictionary, else none) then `getFontSize` (`(COSNumber) get(1)`).
    fn apply_font_setting(&mut self, state: &crate::tika::pdf::cos::Dictionary) -> PdfResult<()> {
        let Some(Object::Array(setting)) = self.objects.lookup(state, "Font")? else {
            return Ok(());
        };
        if setting.is_empty() {
            return Err(index_out_of_bounds(0, 0));
        }
        let font = self.cache.font_for_entry(&setting[0], self.objects)?;
        self.state_mut().text_state.font = font;
        let size = match setting.get(1) {
            None => return Err(index_out_of_bounds(1, setting.len())),
            Some(size @ (Object::Integer(_) | Object::Real(_))) => size.as_f32().unwrap_or(0.0),
            Some(_) => {
                return Err(PdfError::Runtime(
                    "java.lang.ClassCastException: font size is not a COSNumber".into(),
                ));
            }
        };
        self.state_mut().text_state.font_size = size;
        Ok(())
    }

    /// `BeginMarkedContentSequenceWithProperties` (`BDC`).
    fn begin_marked_content_with_properties(&mut self, arguments: &[Object]) -> PdfResult<()> {
        if arguments.len() < 2 {
            return Ok(());
        }
        let Some(tag) = arguments[0].as_name() else {
            return Ok(());
        };
        let properties = match &arguments[1] {
            Object::Name(name) => self.resources().properties(name, self.objects)?,
            dictionary @ Object::Dictionary(_) => Some(dictionary.clone()),
            _ => None,
        };
        let Some(properties) = properties else {
            return Ok(());
        };
        let tag = tag.to_owned();
        self.collector
            .begin_marked_content(Some(&tag), Some(&properties), self.objects)
    }
}

/// `COSNumber.floatValue`, for a number operand.
fn number(object: &Object) -> Option<f32> {
    match object {
        Object::Integer(_) | Object::Real(_) => object.as_f32(),
        _ => None,
    }
}

/// Six or more operands, all numbers (`checkArrayTypesClass` over every
/// operand): the matrix of the first six.
fn six_numbers(arguments: &[Object]) -> Option<Matrix> {
    if arguments.len() < 6 {
        return None;
    }
    let values: Vec<f32> = arguments.iter().map(number).collect::<Option<_>>()?;
    Some(Matrix::from_values([
        values[0], values[1], values[2], values[3], values[4], values[5],
    ]))
}

/// `ArrayList.get` past the end: `IndexOutOfBoundsException`.
fn index_out_of_bounds(index: usize, length: usize) -> PdfError {
    PdfError::Runtime(format!(
        "java.lang.IndexOutOfBoundsException: Index {index} out of bounds for length {length}"
    ))
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use crate::tika::pdf::cos::{Dictionary, Object, ObjectKey, Objects, Stream};
    use crate::tika::pdf::page::Page;
    use crate::tika::pdf::text::engine::Engine;

    fn helvetica_dict() -> Dictionary {
        let mut dict = Dictionary::new();
        dict.set("Type", Object::Name(Rc::from("Font")));
        dict.set("Subtype", Object::Name(Rc::from("Type1")));
        dict.set("BaseFont", Object::Name(Rc::from("Helvetica")));
        dict
    }

    #[test]
    fn repeated_ext_g_state_font_settings_reuse_cached_font_handle() {
        let mut objects = Objects::default();
        let indirect_font_key = ObjectKey {
            number: 10,
            generation: 0,
        };
        objects.table.insert(
            indirect_font_key,
            Ok(Object::Dictionary(Rc::new(helvetica_dict()))),
        );

        let mut gs1 = Dictionary::new();
        gs1.set(
            "Font",
            Object::Array(Rc::new(vec![
                Object::Dictionary(Rc::new(helvetica_dict())),
                Object::Integer(12),
            ])),
        );
        let mut gs2 = Dictionary::new();
        gs2.set(
            "Font",
            Object::Array(Rc::new(vec![
                Object::Reference(indirect_font_key),
                Object::Integer(14),
            ])),
        );

        let mut ext_g_states = Dictionary::new();
        ext_g_states.set("GS1", Object::Dictionary(Rc::new(gs1)));
        ext_g_states.set("GS2", Object::Dictionary(Rc::new(gs2)));

        let mut resources = Dictionary::new();
        resources.set("ExtGState", Object::Dictionary(Rc::new(ext_g_states)));

        let content = b"BT /GS1 gs (A) Tj /GS2 gs (B) Tj /GS1 gs (C) Tj /GS2 gs (D) Tj ET";
        let mut stream_dict = Dictionary::new();
        stream_dict.set("Length", Object::Integer(content.len() as i64));
        let contents = Stream {
            dictionary: stream_dict,
            data: Rc::from(&content[..]),
        };

        let mut page_dict = Dictionary::new();
        page_dict.set("Resources", Object::Dictionary(Rc::new(resources)));
        page_dict.set("Contents", Object::Stream(Rc::new(contents)));
        let page = Page::new(Object::Dictionary(Rc::new(page_dict)));

        let mut engine = Engine::new(&objects);
        engine.collector.start_page(&page, &objects).unwrap();
        engine.process_page(&page).unwrap();

        let positions = &engine.collector.characters_by_article[0];
        assert_eq!(positions.len(), 4);
        assert!(positions[0].font.same_instance(&positions[2].font));
        assert!(positions[1].font.same_instance(&positions[3].font));
        assert!(!positions[0].font.same_instance(&positions[1].font));
    }
}
