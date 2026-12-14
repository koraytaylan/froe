//! Text showing: `PDFStreamEngine.showText`/`showTextStrings`,
//! `LegacyPDFStreamEngine.showGlyph` and `computeFontHeight`, and
//! `AbstractPDF2XHTML.showGlyph`'s character counters.

use std::rc::Rc;

use crate::tika::pdf::cos::{Object, PdfError, PdfResult};
use crate::tika::pdf::page::FontHandle;

use super::engine::Engine;
use super::matrix::Matrix;
use super::position::{Glyph, TextPosition};

/// Identity key for a font dictionary or stream (`Rc::as_ptr` address),
/// matching `same_object` in `O(1)` while the object stays pinned.
fn font_dictionary_identity(object: &Object) -> Option<(u8, usize)> {
    match object {
        Object::Dictionary(dictionary) => Some((0, Rc::as_ptr(dictionary) as usize)),
        Object::Stream(stream) => Some((1, Rc::as_ptr(stream) as usize)),
        _ => None,
    }
}

/// `Float.compare(value, 0) != 0`: true for `-0.0` and NaN too.
fn differs_from_zero(value: f32) -> bool {
    value.is_nan() || value.to_bits() != 0
}

impl Engine<'_> {
    /// `showTextStrings` (`TJ`): numbers adjust the text matrix, strings
    /// are shown, nested arrays and other objects (references included:
    /// the array is iterated unresolved) are ignored.
    pub(crate) fn show_text_strings(&mut self, array: &[Object]) -> PdfResult<()> {
        let text_state = &self.state().text_state;
        let font_size = text_state.font_size;
        let horizontal_scaling = text_state.horizontal_scaling / 100.0;
        let vertical = match &text_state.font {
            Some(font) => font.font.borrow().is_vertical(),
            None => false,
        };
        for element in array {
            match element {
                Object::Integer(_) | Object::Real(_) => {
                    let adjustment = element.as_f32().unwrap_or(0.0);
                    let (x, y) = if vertical {
                        (0.0, -adjustment / 1000.0 * font_size)
                    } else {
                        (-adjustment / 1000.0 * font_size * horizontal_scaling, 0.0)
                    };
                    self.text_matrix_mut()?.translate(x, y)?;
                }
                Object::String(bytes) => self.show_text(bytes)?,
                _ => {}
            }
        }
        Ok(())
    }

    /// The current text matrix, to move it.
    fn text_matrix_mut(&mut self) -> PdfResult<&mut Matrix> {
        self.state_mut().text_matrix.as_mut().ok_or_else(|| {
            PdfError::Runtime("java.lang.NullPointerException: no text matrix".into())
        })
    }

    /// `showText(string)`: each code read, shown, and the text matrix
    /// advanced.
    pub(crate) fn show_text(&mut self, bytes: &[u8]) -> PdfResult<()> {
        let font = self.current_font()?;
        let text_state = &self.state().text_state;
        let font_size = text_state.font_size;
        let horizontal_scaling = text_state.horizontal_scaling / 100.0;
        let character_spacing = text_state.character_spacing;
        let parameters = Matrix::new(
            font_size * horizontal_scaling,
            0.0,
            0.0,
            font_size,
            0.0,
            text_state.rise,
        );
        let mut offset = 0;
        while offset < bytes.len() {
            let (code, length) = font.font.borrow().read_code(bytes, offset)?;
            if length == 0 {
                // `showText` loops while the stream has bytes, and a code
                // that consumes none never advances it.
                return Err(PdfError::Undecidable(
                    crate::tika::Undecidable::Hang,
                    "PDF font read an empty code".into(),
                ));
            }
            offset += length;
            let mut word_spacing = 0.0_f32;
            if length == 1 && code == 32 {
                word_spacing += self.state().text_state.word_spacing;
            }
            let state = self.state();
            let text_matrix = state.text_matrix.ok_or_else(|| {
                PdfError::Runtime("java.lang.NullPointerException: no text matrix".into())
            })?;
            let mut rendering = parameters.multiply(&text_matrix)?.multiply(&state.ctm)?;
            let vertical = font.font.borrow().is_vertical();
            if vertical {
                let (x, y) = font.font.borrow().position_vector(code)?;
                rendering.translate(x, y)?;
            }
            let displacement = font.font.borrow_mut().displacement(code)?;
            self.show_glyph(&rendering, &font, code, displacement)?;
            let (x, y) = if vertical {
                (
                    0.0,
                    displacement.1 * font_size + character_spacing + word_spacing,
                )
            } else {
                (
                    (displacement.0 * font_size + character_spacing + word_spacing)
                        * horizontal_scaling,
                    0.0,
                )
            };
            self.text_matrix_mut()?.translate(x, y)?;
        }
        Ok(())
    }

    /// `PDFStreamEngine.showGlyph(trm, font, code, displacement)`, with
    /// `AbstractPDF2XHTML.showGlyph`'s counters after the legacy glyph.
    fn show_glyph(
        &mut self,
        rendering: &Matrix,
        font: &FontHandle,
        code: i32,
        displacement: (f32, f32),
    ) -> PdfResult<()> {
        let unicode = font.font.borrow().to_unicode(code)?;
        self.legacy_show_glyph(rendering, font, code, displacement)?;
        if unicode.as_deref().is_none_or(<[u16]>::is_empty) {
            self.collector.unmapped_characters += 1;
        }
        self.collector.total_characters += 1;
        Ok(())
    }

    /// `LegacyPDFStreamEngine.showGlyph`: the glyph's `TextPosition`.
    fn legacy_show_glyph(
        &mut self,
        rendering: &Matrix,
        font: &FontHandle,
        code: i32,
        displacement: (f32, f32),
    ) -> PdfResult<()> {
        let state = self.state();
        let ctm = state.ctm;
        let font_size = state.text_state.font_size;
        let horizontal_scaling = state.text_state.horizontal_scaling / 100.0;
        let text_matrix = state.text_matrix.ok_or_else(|| {
            PdfError::Runtime("java.lang.NullPointerException: no text matrix".into())
        })?;
        let displacement_x = horizontal_displacement(font, code, displacement.0)?;
        let next = Matrix::translation(
            displacement_x * font_size * horizontal_scaling,
            displacement.1 * font_size,
        )
        .multiply(&text_matrix)?
        .multiply(&ctm)?;
        let mut next_x = next.translate_x();
        let mut next_y = next.translate_y();
        let advance_display = next_x - rendering.translate_x();
        let font_height = self.font_height(font)?;
        let height_display = font_height * rendering.scaling_factor_y();
        let space_width_display = space_width(font)? * rendering.scaling_factor_x();
        let mapped = font.font.borrow().to_unicode_with_glyph_list(code)?;
        let unicode: Vec<u16> = match mapped {
            Some(text) => text,
            // `(char) code` for a simple font; nothing for a composite one.
            None if font.font.borrow().is_simple() => vec![code as u16],
            None => return Ok(()),
        };
        let translated = match &self.translate_matrix {
            None => *rendering,
            Some(translate) => {
                next_x -= self.page_size.lower_left_x;
                next_y -= self.page_size.lower_left_y;
                rendering.multiply(translate)?
            }
        };
        let position = TextPosition::new(Glyph {
            rotation: self.page_rotation,
            page_width: self.page_size.width(),
            page_height: self.page_size.height(),
            text_matrix: translated,
            end_x: next_x,
            end_y: next_y,
            max_height: height_display.abs(),
            individual_width: advance_display,
            space_width: space_width_display.abs(),
            unicode,
            font: font.clone(),
            font_size,
        });
        self.collector.process_text_position(position)
    }

    /// `fontHeightMap` over `computeFontHeight`, by font dictionary.
    fn font_height(&mut self, font: &FontHandle) -> PdfResult<f32> {
        if let Some(identity) = font_dictionary_identity(&font.dictionary) {
            if let Some((_, height)) = self.collector.font_heights.get(&identity) {
                return Ok(*height);
            }
            let height = compute_font_height(font)?;
            self.collector
                .font_heights
                .insert(identity, (font.dictionary.clone(), height));
            return Ok(height);
        }
        compute_font_height(font)
    }
}

/// The horizontal displacement `showGlyph` uses: the font's width for
/// vertical text, scaled to 1000 units per em for TrueType.
fn horizontal_displacement(font: &FontHandle, code: i32, x: f32) -> PdfResult<f32> {
    if !font.font.borrow().is_vertical() {
        return Ok(x);
    }
    let mut displacement = font.font.borrow_mut().width(code)? / 1000.0;
    let units = font.font.borrow().true_type_units_per_em()?;
    if let Some(units) = units.filter(|&units| units != 1000) {
        #[expect(
            clippy::cast_precision_loss,
            reason = "Java divides a float by the int units per em"
        )]
        let units = units as f32;
        displacement *= 1000.0 / units;
    }
    Ok(displacement)
}

/// `computeFontHeight`: half the bounding box height (its lower left y
/// unwrapped when below `Short.MIN_VALUE`), lowered to the cap height or
/// half the ascent-descent span from the descriptor, in text space.
fn compute_font_height(font: &FontHandle) -> PdfResult<f32> {
    let font = font.font.borrow();
    let [_, mut lower_left_y, _, upper_right_y] = font.bounding_box()?;
    if lower_left_y < f32::from(i16::MIN) {
        lower_left_y = -(lower_left_y + 65536.0);
    }
    let mut glyph_height = (upper_right_y - lower_left_y) / 2.0;
    if let Some((cap_height, ascent, descent)) = font.descriptor_metrics()? {
        if differs_from_zero(cap_height)
            && (cap_height < glyph_height || !differs_from_zero(glyph_height))
        {
            glyph_height = cap_height;
        }
        if cap_height > ascent
            && ascent > 0.0
            && descent < 0.0
            && ((ascent - descent) / 2.0 < glyph_height || !differs_from_zero(glyph_height))
        {
            glyph_height = (ascent - descent) / 2.0;
        }
    }
    Ok(if font.is_type3() {
        Matrix::from_values(font.font_matrix()?)
            .transform_point(0.0, glyph_height)
            .1
    } else {
        glyph_height / 1000.0
    })
}

/// The text-space space width `showGlyph` computes: `getSpaceWidth`
/// (whose throwables are logged and leave 0), else 80% of
/// `getAverageFontWidth`, else 1.
fn space_width(font: &FontHandle) -> PdfResult<f32> {
    let mut font = font.font.borrow_mut();
    let factor = if font.is_type3() {
        font.font_matrix()?[0]
    } else {
        1.0 / 1000.0
    };
    let mut width = match font.space_width() {
        Ok(width) => width * factor,
        Err(PdfError::Io(_) | PdfError::Runtime(_)) => 0.0,
        Err(error) => return Err(error),
    };
    if width == 0.0 {
        width = font.average_font_width()? * factor;
        width *= 0.80;
    }
    if width == 0.0 {
        width = 1.0;
    }
    Ok(width)
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::{Engine, font_dictionary_identity};
    use crate::tika::pdf::cos::{Dictionary, Object, Objects};
    use crate::tika::pdf::page::FontHandle;

    fn helvetica_handle(objects: &Objects) -> (Rc<Dictionary>, FontHandle) {
        let mut dict = Dictionary::new();
        dict.set("Subtype", Object::Name(Rc::from("Type1")));
        dict.set("BaseFont", Object::Name(Rc::from("Helvetica")));
        let rc = Rc::new(dict);
        let obj = Object::Dictionary(Rc::clone(&rc));
        let handle = FontHandle::load(&obj, objects).expect("load font");
        (rc, handle)
    }

    #[test]
    fn caches_ten_thousand_distinct_font_dictionaries_by_identity_in_o1() {
        let objects = Objects::default();
        let mut engine = Engine::new(&objects);
        let mut handles = Vec::with_capacity(10_000);
        for _ in 0..10_000 {
            let (_rc, handle) = helvetica_handle(&objects);
            let height = engine.font_height(&handle).expect("font height");
            assert!(height > 0.0);
            handles.push(handle);
        }
        assert_eq!(engine.collector.font_heights.len(), 10_000);

        // Verify exact cached reuse by sentinel value for the same Rc identity,
        // and distinct cache slot for an identical-content different Rc.
        let target = &handles[5_000];
        let target_id = font_dictionary_identity(&target.dictionary).expect("dict identity");
        engine
            .collector
            .font_heights
            .get_mut(&target_id)
            .expect("cached entry")
            .1 = 42.5;
        assert!(
            (engine.font_height(target).expect("cached hit") - 42.5).abs() < f32::EPSILON,
            "expected cached sentinel value for identical font dictionary"
        );

        let (fresh_rc, fresh_handle) = helvetica_handle(&objects);
        let fresh_height = engine.font_height(&fresh_handle).expect("fresh height");
        assert!((fresh_height - 42.5).abs() > 1.0);
        assert_eq!(engine.collector.font_heights.len(), 10_001);

        // Collector retains the Object so dropping the handle keeps the Rc live.
        drop(fresh_handle);
        assert_eq!(Rc::strong_count(&fresh_rc), 2);
    }
}
