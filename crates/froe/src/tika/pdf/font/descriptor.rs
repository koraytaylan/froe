//! `PDFontDescriptor`: the entries the font classes read, resolved when
//! the font is loaded and each kept with the error reading it would throw
//! (the objects never change, so resolving early only moves the work).

use std::rc::Rc;

use super::values::{
    get_array, get_float, get_int, get_name, get_stream, lookup, normalised_rectangle, rectangle,
};
use crate::tika::pdf::cos::{Dictionary, Objects, PdfResult, Stream};
use crate::tika::pdf::font_data::afm::FontMetrics;

/// `PDFontDescriptor.FLAG_SYMBOLIC`.
const FLAG_SYMBOLIC: i32 = 4;
/// `PDFontDescriptor.FLAG_NON_SYMBOLIC`.
const FLAG_NON_SYMBOLIC: i32 = 32;

/// A `PDFontDescriptor`.
#[derive(Clone, Debug)]
pub(crate) struct Descriptor {
    /// `getFontName` (a name, else `null`).
    font_name: PdfResult<Option<String>>,
    /// `getFlags`.
    flags: PdfResult<i32>,
    /// `getFontBoundingBox`.
    font_bounding_box: PdfResult<Option<[f32; 4]>>,
    /// `getCapHeight` (the absolute value of a dictionary's entry).
    cap_height: PdfResult<f32>,
    /// `getAscent`.
    ascent: PdfResult<f32>,
    /// `getDescent`.
    descent: PdfResult<f32>,
    /// `getMissingWidth`.
    missing_width: PdfResult<f32>,
    /// `getFontFile`.
    font_file: PdfResult<Option<Rc<Stream>>>,
    /// `getFontFile2`.
    font_file_2: PdfResult<Option<Rc<Stream>>>,
    /// `getFontFile3`.
    font_file_3: PdfResult<Option<Rc<Stream>>>,
}

impl Descriptor {
    /// `new PDFontDescriptor(dictionary)`.
    pub(crate) fn from_dictionary(dictionary: &Dictionary, objects: &Objects) -> Self {
        let bounding_box = get_array(objects, dictionary, "FontBBox")
            .and_then(|array| array.map(|array| rectangle(objects, &array)).transpose());
        Self {
            font_name: get_name(objects, dictionary, "FontName")
                .map(|name| name.map(|name| name.to_string())),
            flags: get_int(objects, dictionary, "Flags", 0),
            font_bounding_box: bounding_box,
            cap_height: get_float(objects, dictionary, "CapHeight", 0.0).map(f32::abs),
            ascent: get_float(objects, dictionary, "Ascent", 0.0),
            descent: get_float(objects, dictionary, "Descent", 0.0),
            missing_width: get_float(objects, dictionary, "MissingWidth", 0.0),
            font_file: get_stream(objects, dictionary, "FontFile"),
            font_file_2: get_stream(objects, dictionary, "FontFile2"),
            font_file_3: get_stream(objects, dictionary, "FontFile3"),
        }
    }

    /// `PDType1FontEmbedder.buildFontDescriptor(FontMetrics)`, the
    /// descriptor of a standard 14 font without one.
    pub(crate) fn from_metrics(metrics: &FontMetrics) -> Self {
        let symbolic = metrics.encoding_scheme.as_deref() == Some("FontSpecific");
        // Stored as an array, read back by `new PDRectangle(COSArray)`.
        let bounding_box = metrics
            .font_bounding_box
            .map(|bounding_box| {
                normalised_rectangle([
                    bounding_box.lower_left_x,
                    bounding_box.lower_left_y,
                    bounding_box.upper_right_x,
                    bounding_box.upper_right_y,
                ])
            })
            .transpose();
        Self {
            font_name: Ok(metrics.font_name.clone()),
            flags: Ok(if symbolic {
                FLAG_SYMBOLIC
            } else {
                FLAG_NON_SYMBOLIC
            }),
            font_bounding_box: bounding_box,
            cap_height: Ok(metrics.cap_height.abs()),
            ascent: Ok(metrics.ascender),
            descent: Ok(metrics.descender),
            missing_width: Ok(0.0),
            font_file: Ok(None),
            font_file_2: Ok(None),
            font_file_3: Ok(None),
        }
    }

    /// `getFontName`.
    pub(crate) fn font_name(&self) -> PdfResult<Option<String>> {
        self.font_name.clone()
    }

    /// `getFlags`.
    pub(crate) fn flags(&self) -> PdfResult<i32> {
        self.flags.clone()
    }

    /// `isSymbolic`.
    pub(crate) fn is_symbolic(&self) -> PdfResult<bool> {
        Ok(self.flags.clone()? & FLAG_SYMBOLIC != 0)
    }

    /// `getFontBoundingBox` (llx, lly, urx, ury).
    pub(crate) fn font_bounding_box(&self) -> PdfResult<Option<[f32; 4]>> {
        self.font_bounding_box.clone()
    }

    /// `getCapHeight`.
    pub(crate) fn cap_height(&self) -> PdfResult<f32> {
        self.cap_height.clone()
    }

    /// `getAscent`.
    pub(crate) fn ascent(&self) -> PdfResult<f32> {
        self.ascent.clone()
    }

    /// `getDescent`.
    pub(crate) fn descent(&self) -> PdfResult<f32> {
        self.descent.clone()
    }

    /// `getMissingWidth`.
    pub(crate) fn missing_width(&self) -> PdfResult<f32> {
        self.missing_width.clone()
    }

    /// `getFontFile`.
    pub(crate) fn font_file(&self) -> PdfResult<Option<Rc<Stream>>> {
        self.font_file.clone()
    }

    /// `getFontFile2`.
    pub(crate) fn font_file_2(&self) -> PdfResult<Option<Rc<Stream>>> {
        self.font_file_2.clone()
    }

    /// `getFontFile3`.
    pub(crate) fn font_file_3(&self) -> PdfResult<Option<Rc<Stream>>> {
        self.font_file_3.clone()
    }
}

/// `getCOSDictionary(FONT_DESC)`: the descriptor dictionary, if any.
pub(crate) fn descriptor_dictionary(
    objects: &Objects,
    font: &Dictionary,
) -> PdfResult<Option<Dictionary>> {
    Ok(lookup(objects, font, "FontDescriptor")?.and_then(|object| object.as_dictionary().cloned()))
}
