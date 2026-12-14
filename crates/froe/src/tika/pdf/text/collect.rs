//! `PDFTextStripper`'s collection side: `processTextPosition` (actual
//! text, article division by thread beads, diacritic merging), the marked
//! content stack and `fillBeadRectangles`.

use std::collections::HashMap;

use crate::tika::pdf::cos::{Object, Objects, PdfError, PdfResult};
use crate::tika::pdf::page::{Page, Rectangle};

use super::position::TextPosition;
use super::strings::cos_string_text;

/// Maximum total UTF-16 code units retained for `ActualText` across
/// `marked_contents` and collected `TextPosition`s.
const MAX_ACTUAL_TEXT_UNITS: usize = 32 * 1024 * 1024;

/// The stripper state that outlives a page: `PDFBox` never resets the
/// marked-content stack, the actual text or the article lists' count.
pub(crate) struct Collector {
    /// `charactersByArticle`: grows to the most sections any page needed,
    /// never shrinks.
    pub(crate) characters_by_article: Vec<Vec<TextPosition>>,
    /// `beadRectangles`: `None` for a bead without a rectangle.
    bead_rectangles: Vec<Option<Rectangle>>,
    /// `currentMarkedContents`: each entry's actual text.
    marked_contents: Vec<Option<Vec<u16>>>,
    /// `actualText`.
    actual_text: Option<Vec<u16>>,
    /// Total UTF-16 units retained in `marked_contents` and `actual_text`.
    marked_actual_text_units: usize,
    /// Total UTF-16 units copied into `TextPosition`s on the current page.
    position_actual_text_units: usize,
    /// `firstActualTextPosition`.
    first_actual_text_position: bool,
    /// `AbstractPDF2XHTML.totalCharsPerPage`.
    pub(crate) total_characters: usize,
    /// `AbstractPDF2XHTML.unmappedUnicodeCharsPerPage`.
    pub(crate) unmapped_characters: usize,
    /// `LegacyPDFStreamEngine.fontHeightMap`, by font dictionary identity.
    pub(crate) font_heights: HashMap<(u8, usize), (Object, f32)>,
}

impl Collector {
    /// The state of a new stripper.
    pub(crate) fn new() -> Self {
        Self {
            characters_by_article: Vec::new(),
            bead_rectangles: Vec::new(),
            marked_contents: Vec::new(),
            actual_text: None,
            marked_actual_text_units: 0,
            position_actual_text_units: 0,
            first_actual_text_position: false,
            total_characters: 0,
            unmapped_characters: 0,
            font_heights: HashMap::new(),
        }
    }

    /// `processPage`'s set-up: `fillBeadRectangles` and the article lists
    /// cleared (and grown, never shrunk) to `1 + 2 × beads` sections.
    pub(crate) fn start_page(&mut self, page: &Page, objects: &Objects) -> PdfResult<()> {
        self.fill_bead_rectangles(page, objects)?;
        self.position_actual_text_units = 0;
        let sections = 1 + self.bead_rectangles.len() * 2;
        for list in &mut self.characters_by_article {
            list.clear();
        }
        while self.characters_by_article.len() < sections {
            self.characters_by_article.push(Vec::new());
        }
        Ok(())
    }

    /// `fillBeadRectangles`: each bead's `/R` flipped to a top-left origin
    /// against the media box and shifted by the crop box's lower left.
    fn fill_bead_rectangles(&mut self, page: &Page, objects: &Objects) -> PdfResult<()> {
        self.bead_rectangles.clear();
        for bead in page.thread_beads(objects)? {
            let Some(bead) = bead else {
                self.bead_rectangles.push(None);
                continue;
            };
            let Some(mut rectangle) = bead_rectangle(&bead, objects)? else {
                self.bead_rectangles.push(None);
                continue;
            };
            let media_box = page.media_box(objects)?;
            let upper_right_y = media_box.upper_right_y - rectangle.lower_left_y;
            let lower_left_y = media_box.upper_right_y - rectangle.upper_right_y;
            rectangle.lower_left_y = lower_left_y;
            rectangle.upper_right_y = upper_right_y;
            let crop_box = page.crop_box(objects)?;
            if crop_box.lower_left_x != 0.0 || crop_box.lower_left_y != 0.0 {
                rectangle.lower_left_x -= crop_box.lower_left_x;
                rectangle.lower_left_y -= crop_box.lower_left_y;
                rectangle.upper_right_x -= crop_box.lower_left_x;
                rectangle.upper_right_y -= crop_box.lower_left_y;
            }
            self.bead_rectangles.push(Some(rectangle));
        }
        Ok(())
    }

    /// `beginMarkedContentSequence`: the entry pushed, and `actualText`
    /// replaced by its `/ActualText` (soft hyphens removed) — cleared when
    /// it has none.
    pub(crate) fn begin_marked_content(
        &mut self,
        _tag: Option<&str>,
        properties: Option<&Object>,
        objects: &Objects,
    ) -> PdfResult<()> {
        let actual_text = match properties.and_then(Object::as_dictionary) {
            Some(properties) => match objects.lookup(properties, "ActualText")? {
                Some(Object::String(bytes)) => Some(cos_string_text(&bytes)),
                _ => None,
            },
            None => None,
        };
        let pushed_len = actual_text.as_ref().map_or(0, Vec::len);
        let next_active = actual_text.as_ref().map(|text| {
            let mut filtered = text.clone();
            filtered.retain(|&unit| unit != 0x00AD);
            filtered
        });
        let next_active_len = next_active.as_ref().map_or(0, Vec::len);
        let prev_active_len = self.actual_text.as_ref().map_or(0, Vec::len);
        let new_marked_units = self
            .marked_actual_text_units
            .saturating_sub(prev_active_len)
            .saturating_add(pushed_len)
            .saturating_add(next_active_len);
        if new_marked_units.saturating_add(self.position_actual_text_units) > MAX_ACTUAL_TEXT_UNITS
        {
            return Err(PdfError::Undecidable(
                crate::tika::Undecidable::Heap,
                "ActualText accumulation exceeds memory limit".to_owned(),
            ));
        }
        self.marked_actual_text_units = new_marked_units;
        self.marked_contents.push(actual_text);
        self.actual_text = next_active;
        if self.actual_text.is_some() {
            self.first_actual_text_position = true;
        }
        Ok(())
    }

    /// `endMarkedContentSequence`: the top entry popped, `actualText`
    /// cleared when that entry had one.
    pub(crate) fn end_marked_content(&mut self) {
        if let Some(Some(popped)) = self.marked_contents.pop() {
            self.marked_actual_text_units =
                self.marked_actual_text_units.saturating_sub(popped.len());
            if let Some(active) = self.actual_text.take() {
                self.marked_actual_text_units =
                    self.marked_actual_text_units.saturating_sub(active.len());
            }
        }
    }

    /// `processTextPosition` with `suppressDuplicateOverlappingText` off.
    pub(crate) fn process_text_position(&mut self, mut text: TextPosition) -> PdfResult<()> {
        if let Some(actual_text) = &self.actual_text {
            if self.first_actual_text_position {
                if self
                    .marked_actual_text_units
                    .saturating_add(self.position_actual_text_units)
                    .saturating_add(actual_text.len())
                    > MAX_ACTUAL_TEXT_UNITS
                {
                    return Err(PdfError::Undecidable(
                        crate::tika::Undecidable::Heap,
                        "ActualText accumulation exceeds memory limit".to_owned(),
                    ));
                }
                self.position_actual_text_units += actual_text.len();
                text.unicode.clone_from(actual_text);
                self.first_actual_text_position = false;
            } else {
                text.unicode.clear();
            }
        }
        let index = self.article_index(text.x, text.y);
        let Some(list) = self.characters_by_article.get_mut(index) else {
            return Err(PdfError::Runtime(
                "java.lang.IndexOutOfBoundsException: article index".into(),
            ));
        };
        let Some(previous) = list.last_mut() else {
            list.push(text);
            return Ok(());
        };
        if text.is_diacritic() && previous.contains(&text) {
            previous.merge_diacritic(&text)?;
        } else if previous.is_diacritic() && text.contains(previous) {
            text.merge_diacritic(previous)?;
            list.pop();
            list.push(text);
        } else {
            list.push(text);
        }
        Ok(())
    }

    /// The article division a glyph at (x, y) belongs to.
    fn article_index(&self, x: f32, y: f32) -> usize {
        let mut found = None;
        let mut left_and_above = None;
        let mut left = None;
        let mut above = None;
        for (index, rectangle) in self.bead_rectangles.iter().enumerate() {
            let Some(rectangle) = rectangle else {
                found = Some(0);
                break;
            };
            if rectangle.contains(x, y) {
                found = Some(index * 2 + 1);
                break;
            } else if (x < rectangle.lower_left_x || y < rectangle.upper_right_y)
                && left_and_above.is_none()
            {
                left_and_above = Some(index * 2);
            } else if x < rectangle.lower_left_x && left.is_none() {
                left = Some(index * 2);
            } else if y < rectangle.upper_right_y && above.is_none() {
                above = Some(index * 2);
            }
        }
        found
            .or(left_and_above)
            .or(left)
            .or(above)
            .unwrap_or_else(|| self.characters_by_article.len().wrapping_sub(1))
    }
}

/// `PDThreadBead.getRectangle`: `(COSArray) /R` as a rectangle; a non-array
/// `/R` is a `ClassCastException`.
fn bead_rectangle(bead: &Object, objects: &Objects) -> PdfResult<Option<Rectangle>> {
    let dictionary = bead.as_dictionary().expect("a bead dictionary");
    match objects.lookup(dictionary, "R")? {
        None => Ok(None),
        Some(Object::Array(array)) => Ok(Some(Rectangle::from_array(&array, objects)?)),
        Some(_) => Err(PdfError::Runtime(
            "java.lang.ClassCastException: bead /R is not a COSArray".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::Collector;
    use crate::tika::pdf::cos::{Dictionary, Object, Objects, PdfError};

    #[test]
    fn repeated_actual_text_bdc_hits_heap_limit() {
        let objects = Objects::default();
        let mut dict = Dictionary::new();
        dict.set(
            "ActualText",
            Object::String(Rc::from(vec![b'A'; 65_536].into_boxed_slice())),
        );
        let properties = Object::Dictionary(Rc::new(dict));
        let mut collector = Collector::new();
        let mut hit = None;
        for _ in 0..600 {
            if let Err(err) =
                collector.begin_marked_content(Some("Span"), Some(&properties), &objects)
            {
                hit = Some(err);
                break;
            }
        }
        assert!(matches!(
            hit,
            Some(PdfError::Undecidable(crate::tika::Undecidable::Heap, _))
        ));
    }

    #[test]
    fn tens_of_thousands_of_overlapping_diacritics_hit_heap_limit() {
        use crate::tika::pdf::page::{FontHandle, Page};
        use crate::tika::pdf::text::matrix::Matrix;
        use crate::tika::pdf::text::position::{Glyph, TextPosition};

        let objects = Objects::default();
        let mut font_dict = Dictionary::new();
        font_dict.set("Subtype", Object::Name("Type1".into()));
        font_dict.set("BaseFont", Object::Name("Helvetica".into()));
        let font = FontHandle::load(&Object::Dictionary(Rc::new(font_dict)), &objects).unwrap();

        let make = |x: f32, width: f32, unit: u16| {
            TextPosition::new(Glyph {
                rotation: 0,
                page_width: 612.0,
                page_height: 792.0,
                text_matrix: Matrix::new(12.0, 0.0, 0.0, 12.0, x, 700.0),
                end_x: x + width,
                end_y: 700.0,
                max_height: 12.0,
                individual_width: width,
                space_width: 3.0,
                unicode: vec![unit],
                font: font.clone(),
                font_size: 12.0,
            })
        };

        let mut collector = Collector::new();
        let page = Page::new(Object::Dictionary(Rc::new(Dictionary::new())));
        collector.start_page(&page, &objects).unwrap();
        collector
            .process_text_position(make(10.0, 10.0, u16::from(b'a')))
            .unwrap();

        let mut hit = None;
        for _ in 0..50_000 {
            if let Err(err) = collector.process_text_position(make(12.0, 0.0, 0x0301)) {
                hit = Some(err);
                break;
            }
        }
        assert!(matches!(
            hit,
            Some(PdfError::Undecidable(crate::tika::Undecidable::Heap, _))
        ));
    }
}
