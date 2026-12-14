//! `TextPosition`: one glyph's geometry and text, with the diacritic
//! merging `PDFTextStripper.processTextPosition` applies.

#![expect(clippy::float_cmp, reason = "Java compares the floats exactly")]

use std::borrow::Cow;

use crate::tika::Undecidable;
use crate::tika::pdf::cos::{PdfError, PdfResult};
use crate::tika::pdf::page::FontHandle;

use super::matrix::Matrix;
use super::strings::trim;
use super::unicode::{diacritic_nfkc, is_diacritic_type};

/// Maximum diacritics merged into a single [`TextPosition`] before refusing
/// an unbounded diacritic-stacking input.
const MAX_DIACRITICS_PER_POSITION: usize = 4_096;

/// `TextPosition`'s fields as `LegacyPDFStreamEngine.showGlyph` sets them.
#[derive(Clone, Debug)]
pub(crate) struct TextPosition {
    /// `textMatrix`: the text rendering matrix, translated by the crop box.
    pub(crate) text_matrix: Matrix,
    /// `endX`.
    pub(crate) end_x: f32,
    /// `endY`.
    pub(crate) end_y: f32,
    /// `maxHeight`.
    pub(crate) max_height: f32,
    /// `rotation`: the page rotation.
    pub(crate) rotation: i32,
    /// `x`.
    pub(crate) x: f32,
    /// `y`.
    pub(crate) y: f32,
    /// `pageHeight`.
    pub(crate) page_height: f32,
    /// `pageWidth`.
    pub(crate) page_width: f32,
    /// `widthOfSpace`.
    pub(crate) width_of_space: f32,
    /// `font`.
    pub(crate) font: FontHandle,
    /// `fontSize`.
    pub(crate) font_size: f32,
    /// `widths`: one per glyph, grown by diacritic merges.
    pub(crate) widths: Vec<f32>,
    /// `unicode`, as UTF-16 units.
    pub(crate) unicode: Vec<u16>,
    /// Number of diacritics merged into this position so far.
    merged_diacritics: usize,
}

/// What `TextPosition`'s constructor takes, `charCodes` and
/// `fontSizeInPt` aside (no hook reads them).
pub(crate) struct Glyph {
    /// `pageRotation`.
    pub(crate) rotation: i32,
    /// `pageWidth`.
    pub(crate) page_width: f32,
    /// `pageHeight`.
    pub(crate) page_height: f32,
    /// `textMatrix`.
    pub(crate) text_matrix: Matrix,
    /// `endX`.
    pub(crate) end_x: f32,
    /// `endY`.
    pub(crate) end_y: f32,
    /// `maxHeight`.
    pub(crate) max_height: f32,
    /// `individualWidth`.
    pub(crate) individual_width: f32,
    /// `spaceWidth`.
    pub(crate) space_width: f32,
    /// `unicode`.
    pub(crate) unicode: Vec<u16>,
    /// `font`.
    pub(crate) font: FontHandle,
    /// `fontSize`.
    pub(crate) font_size: f32,
}

/// `TextPosition.DIACRITICS`: spacing marks and their combining forms.
const DIACRITICS: [(u16, u16); 31] = [
    (0x0060, 0x0300),
    (0x02CB, 0x0300),
    (0x0027, 0x0301),
    (0x02B9, 0x0301),
    (0x02CA, 0x0301),
    (0x005E, 0x0302),
    (0x02C6, 0x0302),
    (0x007E, 0x0303),
    (0x02C9, 0x0304),
    (0x00B0, 0x030A),
    (0x02BA, 0x030B),
    (0x02C7, 0x030C),
    (0x02C8, 0x030D),
    (0x0022, 0x030E),
    (0x02BB, 0x0312),
    (0x02BC, 0x0313),
    (0x0486, 0x0313),
    (0x055A, 0x0313),
    (0x02BD, 0x0314),
    (0x0485, 0x0314),
    (0x0559, 0x0314),
    (0x02D4, 0x031D),
    (0x02D5, 0x031E),
    (0x02D6, 0x031F),
    (0x02D7, 0x0320),
    (0x02B2, 0x0321),
    (0x02CC, 0x0329),
    (0x02B7, 0x032B),
    (0x02CD, 0x0331),
    (0x005F, 0x0332),
    (0x204E, 0x0359),
];

impl TextPosition {
    /// The constructor: `x` and `y` from the page rotation.
    pub(crate) fn new(glyph: Glyph) -> Self {
        let mut position = Self {
            text_matrix: glyph.text_matrix,
            end_x: glyph.end_x,
            end_y: glyph.end_y,
            max_height: glyph.max_height,
            rotation: glyph.rotation,
            x: 0.0,
            y: 0.0,
            page_height: glyph.page_height,
            page_width: glyph.page_width,
            width_of_space: glyph.space_width,
            font: glyph.font,
            font_size: glyph.font_size,
            widths: vec![glyph.individual_width],
            unicode: glyph.unicode,
            merged_diacritics: 0,
        };
        #[expect(
            clippy::cast_precision_loss,
            reason = "Java widens the int rotation to float"
        )]
        let rotation = position.rotation as f32;
        position.x = position.x_rotated(rotation);
        let lower_left = position.y_lower_left_rotated(rotation);
        position.y = if position.rotation == 0 || position.rotation == 180 {
            position.page_height - lower_left
        } else {
            position.page_width - lower_left
        };
        position
    }

    /// `getDir`: the text direction from the matrix, in degrees.
    pub(crate) fn direction(&self) -> f32 {
        let a = self.text_matrix.scale_y();
        let b = self.text_matrix.shear_y();
        let c = self.text_matrix.shear_x();
        let d = self.text_matrix.scale_x();
        if a > 0.0 && b.abs() < d && c.abs() < a && d > 0.0 {
            0.0
        } else if a < 0.0 && b.abs() < d.abs() && c.abs() < a.abs() && d < 0.0 {
            180.0
        } else if a.abs() < c.abs() && b > 0.0 && c < 0.0 && d.abs() < b {
            90.0
        } else if a.abs() < c && b < 0.0 && c > 0.0 && d.abs() < b.abs() {
            270.0
        } else {
            0.0
        }
    }

    /// `getXRot(rotation)`.
    fn x_rotated(&self, rotation: f32) -> f32 {
        if rotation == 0.0 {
            self.text_matrix.translate_x()
        } else if rotation == 90.0 {
            self.text_matrix.translate_y()
        } else if rotation == 180.0 {
            self.page_width - self.text_matrix.translate_x()
        } else if rotation == 270.0 {
            self.page_height - self.text_matrix.translate_y()
        } else {
            0.0
        }
    }

    /// `getYLowerLeftRot(rotation)`.
    fn y_lower_left_rotated(&self, rotation: f32) -> f32 {
        if rotation == 0.0 {
            self.text_matrix.translate_y()
        } else if rotation == 90.0 {
            self.page_width - self.text_matrix.translate_x()
        } else if rotation == 180.0 {
            self.page_height - self.text_matrix.translate_y()
        } else if rotation == 270.0 {
            self.text_matrix.translate_x()
        } else {
            0.0
        }
    }

    /// `getWidthRot(rotation)`.
    fn width_rotated(&self, rotation: f32) -> f32 {
        if rotation == 90.0 || rotation == 270.0 {
            (self.end_y - self.text_matrix.translate_y()).abs()
        } else {
            (self.end_x - self.text_matrix.translate_x()).abs()
        }
    }

    /// `getXDirAdj`.
    pub(crate) fn x_direction_adjusted(&self) -> f32 {
        self.x_rotated(self.direction())
    }

    /// `getYDirAdj`.
    pub(crate) fn y_direction_adjusted(&self) -> f32 {
        let direction = self.direction();
        if direction == 0.0 || direction == 180.0 {
            self.page_height - self.y_lower_left_rotated(direction)
        } else {
            self.page_width - self.y_lower_left_rotated(direction)
        }
    }

    /// `getWidth`.
    pub(crate) fn width(&self) -> f32 {
        #[expect(
            clippy::cast_precision_loss,
            reason = "Java widens the int rotation to float"
        )]
        let rotation = self.rotation as f32;
        self.width_rotated(rotation)
    }

    /// `getWidthDirAdj`.
    pub(crate) fn width_direction_adjusted(&self) -> f32 {
        self.width_rotated(self.direction())
    }

    /// `contains(tp2)`, in `double`.
    pub(crate) fn contains(&self, other: &Self) -> bool {
        let this_start = f64::from(self.x_direction_adjusted());
        let this_width = f64::from(self.width_direction_adjusted());
        let this_end = this_start + this_width;
        let other_start = f64::from(other.x_direction_adjusted());
        let other_end = other_start + f64::from(other.width_direction_adjusted());
        if other_end <= this_start || other_start >= this_end {
            return false;
        }
        let this_y = f64::from(self.y_direction_adjusted());
        let other_y = f64::from(other.y_direction_adjusted());
        if other_y + f64::from(other.max_height) < this_y
            || other_y > this_y + f64::from(self.max_height)
        {
            false
        } else if other_start > this_start && other_end > this_end {
            (this_end - other_start) / this_width > 0.15
        } else if other_start < this_start && other_end < this_end {
            (other_end - this_start) / this_width > 0.15
        } else {
            true
        }
    }

    /// `isDiacritic`: one unit, not U+30FC, of type `NON_SPACING_MARK`,
    /// `MODIFIER_SYMBOL` or `MODIFIER_LETTER`.
    pub(crate) fn is_diacritic(&self) -> bool {
        match self.unicode.as_slice() {
            [unit] => *unit != 0x30FC && is_diacritic_type(*unit),
            _ => false,
        }
    }

    /// `mergeDiacritic(diacritic)`: inserts the combining form after the
    /// glyph it overlaps most.
    pub(crate) fn merge_diacritic(&mut self, diacritic: &Self) -> PdfResult<()> {
        if diacritic.unicode.len() > 1 {
            return Ok(());
        }
        let start = diacritic.x_direction_adjusted();
        let end = start + diacritic.widths[0];
        let mut current_start = self.x_direction_adjusted();
        let length = self.unicode.len();
        for index in 0..length {
            if index >= self.widths.len() {
                break;
            }
            let current_end = current_start + self.widths[index];
            if start < current_start && end <= current_end {
                if index == 0 {
                    self.insert_diacritic(index, diacritic)?;
                } else {
                    let overlap_next = (end - current_start) / self.widths[index];
                    let overlap_previous = (current_start - start) / self.widths[index - 1];
                    let at = if overlap_next >= overlap_previous {
                        index
                    } else {
                        index - 1
                    };
                    self.insert_diacritic(at, diacritic)?;
                }
                return Ok(());
            } else if start < current_start || end <= current_end || index == length - 1 {
                self.insert_diacritic(index, diacritic)?;
                return Ok(());
            }
            current_start += self.widths[index];
        }
        Ok(())
    }

    /// `insertDiacritic(i, diacritic)`.
    fn insert_diacritic(&mut self, index: usize, diacritic: &Self) -> PdfResult<()> {
        if self.merged_diacritics >= MAX_DIACRITICS_PER_POSITION {
            return Err(PdfError::Undecidable(
                Undecidable::Heap,
                "TextPosition diacritic merge count exceeds limit".to_owned(),
            ));
        }
        self.merged_diacritics += 1;
        if index + 1 == self.widths.len() {
            self.widths.push(0.0);
        } else {
            self.widths.insert(index + 1, 0.0);
        }
        let mut insert_at = index + 1;
        if insert_at < self.unicode.len()
            && (0xD800..=0xDBFF).contains(&self.unicode[index])
            && (0xDC00..=0xDFFF).contains(&self.unicode[insert_at])
        {
            insert_at += 1;
        }
        let combining = combine_diacritic(diacritic.unicode[0]);
        if insert_at == self.unicode.len() {
            self.unicode.extend_from_slice(&combining);
        } else if combining.len() == 1 {
            self.unicode.insert(insert_at, combining[0]);
        } else {
            self.unicode
                .splice(insert_at..insert_at, combining.iter().copied());
        }
        Ok(())
    }
}

/// `combineDiacritic(str)`: the table's combining mark, else NFKC trimmed.
/// `str` is a diacritic's text, which `isDiacritic` and `mergeDiacritic`
/// make one unit of a diacritic type, so the NFKC table has it.
fn combine_diacritic(unit: u16) -> Cow<'static, [u16]> {
    if let Some((_, combining)) = DIACRITICS.iter().find(|(spacing, _)| *spacing == unit) {
        return Cow::Borrowed(std::slice::from_ref(combining));
    }
    Cow::Owned(trim(&diacritic_nfkc(unit)).to_vec())
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::{Glyph, MAX_DIACRITICS_PER_POSITION, TextPosition};
    use crate::tika::Undecidable;
    use crate::tika::pdf::cos::{Dictionary, Object, Objects, PdfError};
    use crate::tika::pdf::page::FontHandle;
    use crate::tika::pdf::text::matrix::Matrix;

    fn test_font() -> FontHandle {
        let mut dict = Dictionary::new();
        dict.set("Subtype", Object::Name("Type1".into()));
        dict.set("BaseFont", Object::Name("Helvetica".into()));
        FontHandle::load(&Object::Dictionary(Rc::new(dict)), &Objects::default()).unwrap()
    }

    fn make_position(font: &FontHandle, x: f32, width: f32, units: Vec<u16>) -> TextPosition {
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
            unicode: units,
            font: font.clone(),
            font_size: 12.0,
        })
    }

    #[test]
    fn merges_spacing_diacritic_and_preserves_surrogate_pairs() {
        let font = test_font();
        let mut base = make_position(&font, 10.0, 10.0, vec![0xD83D, 0xDE00]);
        // Spacing circumflex `^` (U+005E) maps to combining U+0302.
        let diacritic = make_position(&font, 12.0, 0.0, vec![0x005E]);
        base.merge_diacritic(&diacritic).unwrap();
        assert_eq!(base.unicode, vec![0xD83D, 0xDE00, 0x0302]);
        assert_eq!(base.widths, vec![10.0, 0.0]);
    }

    #[test]
    fn merging_past_diacritic_cap_returns_undecidable_heap() {
        let font = test_font();
        let mut base = make_position(&font, 10.0, 10.0, vec![u16::from(b'a')]);
        let diacritic = make_position(&font, 12.0, 0.0, vec![0x0301]);
        for _ in 0..MAX_DIACRITICS_PER_POSITION {
            base.merge_diacritic(&diacritic).unwrap();
        }
        assert_eq!(base.unicode.len(), 1 + MAX_DIACRITICS_PER_POSITION);
        let err = base.merge_diacritic(&diacritic).unwrap_err();
        assert!(matches!(err, PdfError::Undecidable(Undecidable::Heap, _)));
    }
}
