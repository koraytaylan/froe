//! `PDType1CFont`: a Type 1 (or `MMType1`) font whose descriptor has a
//! `FontFile3` entry. The program is parsed by [`cff`](super::cff); one
//! that fails with an `IOException`, or that is CID-keyed, is damaged and
//! the font takes the substitute [`mapper`](super::mapper) picks (in the
//! image always a TrueType font).

use super::affine::transformed_width;
use super::cff::CffFont;
use super::mapper::{self, Mapping, uni_name};
use super::simple::{SPACE_NAME, Simple, SimpleEncoding, Subclass};
use super::truetype::is_zero_box;
use super::{Base, DEFAULT_FONT_MATRIX, Font, Kind, base_font_name, is_io};
use crate::tika::pdf::cos::{Dictionary, Objects, PdfError, PdfResult};
use crate::tika::pdf::filter::decode_stream;
use crate::tika::pdf::font_data::encoding::type1_encoding;

/// `genericFont`: the embedded program or the substitute.
#[derive(Debug)]
enum Generic {
    /// `cffFont`, parsed from `FontFile3`.
    Embedded(Box<CffFont>),
    /// The mapper's pick.
    Substitute(Mapping),
}

/// A `PDType1CFont`.
#[derive(Debug)]
pub(crate) struct Type1C {
    /// `PDSimpleFont`'s part.
    pub(crate) simple: Simple,
    /// `genericFont`.
    generic: Generic,
}

/// `new PDType1CFont(fontDictionary)`.
pub(super) fn load(dictionary: &Dictionary, objects: &Objects) -> PdfResult<Font> {
    let name = base_font_name(dictionary, objects)?;
    let base = Base::new(dictionary, objects, name)?;
    let mut bytes = None;
    if let Some(descriptor) = &base.descriptor
        && let Some(stream) = descriptor.font_file_3()?
    {
        let data = decode_stream(&stream, objects)?;
        if !data.is_empty() {
            bytes = Some(data);
        }
    }
    let mut program = None;
    if let Some(bytes) = bytes {
        match CffFont::parse(&bytes) {
            Ok(font) if !font.is_cid() => program = Some(font),
            Ok(_) => {}
            Err(error) if is_io(&error) => {}
            Err(error) => return Err(error),
        }
    }
    let generic = match program {
        Some(program) => Generic::Embedded(Box::new(program)),
        None => Generic::Substitute(mapper::font_box_font(
            base.name.as_deref(),
            base.descriptor.as_ref(),
        )?),
    };
    let mut simple = Simple::new();
    let afm = base.afm;
    let subclass = Subclass {
        embedded: matches!(generic, Generic::Embedded(_)),
        true_type: false,
    };
    simple.read_encoding(&base, objects, subclass, &mut |_| {
        Ok(match (&generic, afm) {
            (Generic::Embedded(program), _) => match program.type1_encoding()? {
                Some(encoding) => SimpleEncoding::Owned(encoding),
                None => SimpleEncoding::standard(),
            },
            (Generic::Substitute(_), Some(metrics)) => {
                SimpleEncoding::Owned(type1_encoding(metrics))
            }
            (Generic::Substitute(_), None) => SimpleEncoding::standard(),
        })
    })?;
    Ok(Font {
        base,
        kind: Kind::Type1C(Type1C { simple, generic }),
    })
}

impl Type1C {
    /// `isEmbedded()`.
    pub(crate) fn is_embedded(&self) -> bool {
        matches!(self.generic, Generic::Embedded(_))
    }

    /// `getNameInFont(name)`: the name when embedded or the substitute has
    /// it, else the `uni` name the substitute has a glyph for, else
    /// `.notdef`.
    fn name_in_font(&self, name: &str) -> PdfResult<String> {
        let font = match &self.generic {
            Generic::Embedded(_) => return Ok(name.to_owned()),
            Generic::Substitute(mapping) => mapping.font(),
        };
        if font.has_glyph(name)? {
            return Ok(name.to_owned());
        }
        if let Some(unicode) = self.simple.glyph_list().to_unicode(name)
            && unicode.encode_utf16().count() == 1
            && let Some(character) = unicode.chars().next()
        {
            let uni = uni_name(u32::from(character));
            if font.has_glyph(&uni)? {
                return Ok(uni);
            }
        }
        Ok(".notdef".to_owned())
    }

    /// `getFontMatrix()`: the generic font's six numbers, else the
    /// default.
    pub(crate) fn font_matrix(&self) -> [f32; 6] {
        match &self.generic {
            Generic::Embedded(program) => {
                let numbers = program.font_matrix();
                if numbers.len() == 6 {
                    [0, 1, 2, 3, 4, 5].map(|index| numbers[index].float_value())
                } else {
                    DEFAULT_FONT_MATRIX
                }
            }
            Generic::Substitute(mapping) => mapping.font().font_matrix(),
        }
    }

    /// `getWidthFromFont(code)`: the generic font's width of
    /// `getNameInFont(codeToName(code))` through the font matrix.
    pub(crate) fn width_from_font(&self, code: i32) -> PdfResult<f32> {
        let name = self.name_in_font(self.simple.encoding_name(code)?)?;
        let width = match &self.generic {
            Generic::Embedded(program) => program.width_of_name(&name)?,
            Generic::Substitute(mapping) => mapping.font().width(&name)?,
        };
        Ok(transformed_width(width, &self.font_matrix()))
    }

    /// `getStringWidth(" ")`, which `PDType1CFont` overrides: 0 without
    /// an embedded program, else the program's (unscaled) width of the
    /// `space` glyph, an `IllegalArgumentException` when it has none.
    pub(crate) fn space_string_width(&self) -> PdfResult<f32> {
        let Generic::Embedded(program) = &self.generic else {
            return Ok(0.0);
        };
        if !program.has_glyph(SPACE_NAME) {
            return Err(PdfError::Runtime(format!(
                "IllegalArgumentException: U+0020 ('{SPACE_NAME}') is not available in font {}",
                program.name()
            )));
        }
        program.width_of_name(SPACE_NAME)
    }

    /// `getBoundingBox()`: the descriptor's box unless all zero, else the
    /// generic font's.
    pub(crate) fn bounding_box(&self, base: &Base) -> PdfResult<[f32; 4]> {
        if let Some(descriptor) = &base.descriptor
            && let Some(bounding_box) = descriptor.font_bounding_box()?
            && !is_zero_box(&bounding_box)
        {
            return Ok(bounding_box);
        }
        match &self.generic {
            Generic::Embedded(program) => program.font_bounding_box(),
            Generic::Substitute(mapping) => Ok(mapping.font().font_bounding_box()),
        }
    }
}
