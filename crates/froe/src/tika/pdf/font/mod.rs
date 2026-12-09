//! `PDFBox` 2.0.35's `PDFontFactory` and `PDFont` hierarchy
//! (`org.apache.pdfbox.pdmodel.font`) as the text engine reads it: codes,
//! widths, displacements, Unicode, the space and average widths, the
//! bounding box and the descriptor's heights.
//!
//! - [`simple`]: `PDFont` and `PDSimpleFont`'s shared logic, used by
//! - [`type1`] (`PDType1Font`, `PDMMType1Font`), [`truetype`]
//!   (`PDTrueTypeFont`, over [`ttf`], `FontBox`'s TrueType parser) and
//!   [`type3`] (`PDType3Font`);
//! - [`composite`]: `PDType0Font`, over [`cid`] (`PDCIDFontType0`,
//!   `PDCIDFontType2`).
//!
//! The objects never change after parsing, so a font resolves what its
//! methods read when it is loaded and keeps each read's error for the
//! moment `PDFBox` would throw it.
//!
//! A font that is not embedded uses the substitute [`mapper`]
//! (`FontMapperImpl`) picks among the image's fonts.
//!
//! Embedded Type 1 programs (`FontFile` with both segments, or PFB) are
//! parsed by [`type1_program`], their glyphs' widths rendered by
//! [`charstring`] (shared with CFF); CFF programs
//! (`FontFile3`: `PDType1CFont`, an embedded `PDCIDFontType0`, an OpenType
//! font with a `CFF ` table) are parsed by [`cff`]; it refuses only
//! subroutines nested past 200 calls and an OpenType `CFF ` table
//! reaching more than 64 MiB past the program's end.

mod affine;
mod cff;
mod charstring;
mod cid;
mod cid_metrics;
mod composite;
mod descriptor;
pub(crate) mod java;
pub(crate) mod java_hash;
mod mapper;
mod simple;
#[cfg(test)]
mod tests;
mod truetype;
pub(crate) mod ttf;
mod type1;
mod type1_program;
mod type1c;
mod type3;
mod values;

use std::collections::HashMap;
use std::ops::Deref;
use std::rc::Rc;

use composite::Type0;
use descriptor::{Descriptor, descriptor_dictionary};
use truetype::TrueType;
use type1::Type1;
use type1c::Type1C;
use type3::Type3;
use values::{get_array, get_int, get_name, lookup, name_as_string};

use crate::tika::pdf::cos::{Dictionary, Object, Objects, PdfError, PdfResult};
use crate::tika::pdf::filter::decode_stream;
use crate::tika::pdf::font_data::afm::{FontMetrics, standard14_afm};
use crate::tika::pdf::font_data::cmap::{CMap, parse_cmap, predefined_cmap};

/// `PDFont.DEFAULT_FONT_MATRIX`.
const DEFAULT_FONT_MATRIX: [f32; 6] = [0.001, 0.0, 0.0, 0.001, 0.0, 0.0];

/// A `CMap`: predefined (shared, as `CMapManager` caches it) or parsed
/// from a stream.
#[derive(Clone, Debug)]
pub(crate) enum CMapHandle {
    /// `CMapManager.getPredefinedCMap`.
    Predefined(&'static CMap),
    /// `CMapManager.parseCMap`.
    Parsed(Rc<CMap>),
}

impl Deref for CMapHandle {
    type Target = CMap;

    fn deref(&self) -> &CMap {
        match self {
            Self::Predefined(cmap) => cmap,
            Self::Parsed(cmap) => cmap,
        }
    }
}

/// `PDFont.readCMap`: a name is predefined, a stream is parsed.
fn read_cmap(object: &Object, objects: &Objects) -> PdfResult<CMapHandle> {
    match object {
        Object::Name(name) => Ok(CMapHandle::Predefined(predefined_cmap(name)?)),
        Object::Stream(stream) => Ok(CMapHandle::Parsed(Rc::new(parse_cmap(&decode_stream(
            stream, objects,
        )?)?))),
        _ => Err(PdfError::Io("Expected Name or Stream".to_owned())),
    }
}

/// Whether an error is one a Java `catch (IOException)` takes.
fn is_io(error: &PdfError) -> bool {
    matches!(error, PdfError::Io(_))
}

/// Whether an error is one a Java `catch (Exception)` takes (not the
/// port's refusals, nor the content handler's halt).
fn is_exception(error: &PdfError) -> bool {
    matches!(error, PdfError::Io(_) | PdfError::Runtime(_))
}

/// Whether an error is an `IllegalArgumentException` (with its subclass
/// `NumberFormatException`) or an `UnsupportedOperationException`, which
/// `getSpaceWidth` swallows around `getStringWidth`.
fn is_argument_or_unsupported(error: &PdfError) -> bool {
    let PdfError::Runtime(message) = error else {
        return false;
    };
    let class = message.split(':').next().unwrap_or_default();
    [
        "IllegalArgumentException",
        "NumberFormatException",
        "UnsupportedOperationException",
    ]
    .iter()
    .any(|name| class.ends_with(name))
}

/// `new String(new char[] { (char) code })`: a lone surrogate has no
/// `String`, which the port refuses.
fn char_string(code: i32) -> PdfResult<String> {
    let bytes = code.to_le_bytes();
    char::from_u32(u32::from(u16::from_le_bytes([bytes[0], bytes[1]])))
        .map(String::from)
        .ok_or_else(|| PdfError::Unsupported("a Unicode mapping to a lone surrogate".to_owned()))
}

/// The name a font is known by: `BaseFont` (`getNameAsString`).
fn base_font_name(dictionary: &Dictionary, objects: &Objects) -> PdfResult<Option<String>> {
    name_as_string(objects, dictionary, "BaseFont")
}

/// `PDFont`'s state: the fields its constructor sets, the entries its
/// methods read, and its caches.
#[derive(Debug)]
pub(crate) struct Base {
    /// The font dictionary.
    dictionary: Dictionary,
    /// `getName()`.
    name: Option<String>,
    /// `afmStandard14`.
    afm: Option<&'static FontMetrics>,
    /// `fontDescriptor`.
    descriptor: Option<Descriptor>,
    /// `toUnicodeCMap`.
    to_unicode: Option<CMapHandle>,
    /// `dict.getDictionaryObject(TO_UNICODE) instanceof COSName`.
    to_unicode_is_name: PdfResult<bool>,
    /// `dict.containsKey(TO_UNICODE)`.
    has_to_unicode: bool,
    /// `dict.getDictionaryObject(WIDTHS) != null`.
    has_widths: PdfResult<bool>,
    /// `dict.containsKey(MISSING_WIDTH)`.
    has_missing_width: bool,
    /// `getInt(FIRST_CHAR, -1)`.
    first_char: PdfResult<i32>,
    /// `getInt(LAST_CHAR, -1)`.
    last_char: PdfResult<i32>,
    /// `getWidths()`: the `Widths` array's numbers (`null` for others).
    widths: PdfResult<Vec<Option<f32>>>,
    /// `fontWidthOfSpace`.
    space_width: f32,
    /// `codeToWidthMap`.
    width_cache: HashMap<i32, f32>,
}

impl Base {
    /// `new PDFont(fontDictionary)`, with the subclass's `getName`.
    fn new(dictionary: &Dictionary, objects: &Objects, name: Option<String>) -> PdfResult<Self> {
        let afm = name.as_deref().and_then(standard14_afm);
        let descriptor_entries = descriptor_dictionary(objects, dictionary)?;
        let descriptor = match &descriptor_entries {
            Some(entries) => Some(Descriptor::from_dictionary(entries, objects)),
            None => afm.map(Descriptor::from_metrics),
        };
        let widths = get_array(objects, dictionary, "Widths").and_then(|array| {
            let Some(array) = array else {
                return Ok(Vec::new());
            };
            (0..array.len())
                .map(|index| {
                    Ok(values::element(objects, &array, index)?.and_then(|object| object.as_f32()))
                })
                .collect()
        });
        let mut base = Self {
            dictionary: dictionary.clone(),
            name,
            afm,
            descriptor,
            to_unicode: None,
            to_unicode_is_name: lookup(objects, dictionary, "ToUnicode")
                .map(|object| matches!(object, Some(Object::Name(_)))),
            has_to_unicode: dictionary.contains("ToUnicode"),
            has_widths: lookup(objects, dictionary, "Widths").map(|object| object.is_some()),
            has_missing_width: dictionary.contains("MissingWidth"),
            first_char: get_int(objects, dictionary, "FirstChar", -1),
            last_char: get_int(objects, dictionary, "LastChar", -1),
            widths,
            space_width: -1.0,
            width_cache: HashMap::new(),
        };
        base.to_unicode = base.load_unicode_cmap(objects)?;
        Ok(base)
    }

    /// `loadUnicodeCmap`: an `IOException` leaves what was read; a `CMap`
    /// without Unicode mappings is replaced by `Identity-H` when it looks
    /// like an identity mapping and the encoding has no differences.
    fn load_unicode_cmap(&self, objects: &Objects) -> PdfResult<Option<CMapHandle>> {
        let Some(object) = lookup(objects, &self.dictionary, "ToUnicode")? else {
            return Ok(None);
        };
        let cmap = match read_cmap(&object, objects) {
            Ok(cmap) => cmap,
            Err(error) if is_io(&error) => return Ok(None),
            Err(error) => return Err(error),
        };
        if cmap.has_unicode_mappings() {
            return Ok(Some(cmap));
        }
        let encoding = match lookup(objects, &self.dictionary, "Encoding") {
            Ok(encoding) => encoding,
            Err(error) if is_io(&error) => return Ok(Some(cmap)),
            Err(error) => return Err(error),
        };
        let identity_encoding = matches!(&encoding, Some(Object::Name(name)) if &**name == "Identity-H" || &**name == "Identity-V");
        let identity = cmap.name().unwrap_or("").contains("Identity")
            || cmap.ordering().unwrap_or("").contains("Identity")
            || identity_encoding;
        let differences = encoding
            .as_ref()
            .and_then(Object::as_dictionary)
            .is_some_and(|encoding| encoding.contains("Differences"));
        if !identity || differences {
            return Ok(Some(cmap));
        }
        match predefined_cmap("Identity-H") {
            Ok(identity) => Ok(Some(CMapHandle::Predefined(identity))),
            Err(error) if is_io(&error) => Ok(Some(cmap)),
            Err(error) => Err(error),
        }
    }

    /// `PDFont.toUnicode(code)`: the `ToUnicode` `CMap`, an identity one
    /// answering the code itself.
    fn to_unicode(&self, code: i32) -> PdfResult<Option<String>> {
        let Some(cmap) = &self.to_unicode else {
            return Ok(None);
        };
        if cmap
            .name()
            .is_some_and(|name| name.starts_with("Identity-"))
            && (self.to_unicode_is_name.clone()? || !cmap.has_unicode_mappings())
        {
            return char_string(code).map(Some);
        }
        Ok(cmap.to_unicode(code).map(str::to_owned))
    }

    /// `PDFont.getAverageFontWidth`: the mean of the positive `Widths`.
    fn average_font_width(&self) -> PdfResult<f32> {
        let (mut total, mut count) = (0.0_f32, 0.0_f32);
        for width in self.widths.clone()?.into_iter().flatten() {
            if width > 0.0 {
                total += width;
                count += 1.0;
            }
        }
        Ok(if total > 0.0 { total / count } else { 0.0 })
    }
}

/// What `encode(' ')` gives `getStringWidth`.
pub(crate) enum SpaceCode {
    /// The encoded bytes.
    Bytes(Vec<u8>),
    /// An `IllegalArgumentException` or `UnsupportedOperationException`.
    Rejected,
}

/// The kinds of font `PDFontFactory` makes.
#[derive(Debug)]
enum Kind {
    /// `PDType1Font` / `PDMMType1Font`.
    Type1(Type1),
    /// `PDType1CFont`.
    Type1C(Type1C),
    /// `PDTrueTypeFont`.
    TrueType(TrueType),
    /// `PDType3Font`.
    Type3(Type3),
    /// `PDType0Font`.
    Type0(Box<Type0>),
}

/// A loaded `PDFont`.
#[derive(Debug)]
pub(crate) struct Font {
    /// `PDFont`'s part.
    base: Base,
    /// The subclass's part.
    kind: Kind,
}

/// `PDFontFactory.createFont(dictionary)`.
pub(crate) fn load_font(dictionary: &Dictionary, objects: &Objects) -> PdfResult<Font> {
    lookup(objects, dictionary, "Type")?;
    let subtype = get_name(objects, dictionary, "Subtype")?;
    match subtype.as_deref() {
        Some("Type1" | "MMType1") => {
            let descriptor = lookup(objects, dictionary, "FontDescriptor")?;
            if descriptor
                .as_ref()
                .and_then(Object::as_dictionary)
                .is_some_and(|descriptor| descriptor.contains("FontFile3"))
            {
                return type1c::load(dictionary, objects);
            }
            type1::load(dictionary, objects)
        }
        Some("TrueType") => truetype::load(dictionary, objects),
        Some("Type3") => type3::load(dictionary, objects),
        Some("Type0") => composite::load(dictionary, objects),
        Some("CIDFontType0") => Err(PdfError::Io(
            "Type 0 descendant font not allowed".to_owned(),
        )),
        Some("CIDFontType2") => Err(PdfError::Io(
            "Type 2 descendant font not allowed".to_owned(),
        )),
        _ => type1::load(dictionary, objects),
    }
}

impl Font {
    /// The font dictionary (`getCOSObject`).
    #[cfg(test)]
    pub(crate) fn dictionary(&self) -> &Dictionary {
        &self.base.dictionary
    }

    /// `getName()`.
    pub(crate) fn name(&self) -> Option<&str> {
        self.base.name.as_deref()
    }

    /// Whether this is a `PDSimpleFont`.
    pub(crate) fn is_simple(&self) -> bool {
        !matches!(self.kind, Kind::Type0(_))
    }

    /// Whether this is a `PDType3Font`.
    pub(crate) fn is_type3(&self) -> bool {
        matches!(self.kind, Kind::Type3(_))
    }

    /// `isVertical()`.
    pub(crate) fn is_vertical(&self) -> bool {
        match &self.kind {
            Kind::Type0(font) => font.is_vertical(),
            _ => false,
        }
    }

    /// `readCode(in)` over `bytes` from `offset`: the code and the bytes
    /// it took. A simple font reads one byte (-1 and none at the end).
    pub(crate) fn read_code(&self, bytes: &[u8], offset: usize) -> PdfResult<(i32, usize)> {
        match &self.kind {
            Kind::Type0(font) => font.read_code(bytes, offset),
            _ => Ok(bytes
                .get(offset)
                .map_or((-1, 0), |&byte| (i32::from(byte), 1))),
        }
    }

    /// `getFontMatrix()` (a, b, c, d, e, f).
    pub(crate) fn font_matrix(&self) -> PdfResult<[f32; 6]> {
        match &self.kind {
            Kind::Type1(font) => Ok(font.font_matrix()),
            Kind::Type1C(font) => Ok(font.font_matrix()),
            Kind::TrueType(_) => Ok(DEFAULT_FONT_MATRIX),
            Kind::Type3(font) => font.font_matrix(),
            Kind::Type0(font) => font.font_matrix(),
        }
    }

    /// `getWidth(code)`.
    pub(crate) fn width(&mut self, code: i32) -> PdfResult<f32> {
        match &mut self.kind {
            Kind::Type3(font) => font.width(&self.base, code),
            Kind::Type0(font) => font.width(code),
            Kind::Type1(_) | Kind::Type1C(_) | Kind::TrueType(_) => self.simple_width(code),
        }
    }

    /// `getDisplacement(code)`.
    pub(crate) fn displacement(&mut self, code: i32) -> PdfResult<(f32, f32)> {
        match &mut self.kind {
            Kind::Type3(font) => {
                let width = font.width(&self.base, code)?;
                let [scale_x, shear_y, shear_x, scale_y, translate_x, translate_y] =
                    font.font_matrix()?;
                Ok((
                    width * scale_x + 0.0 * shear_x + translate_x,
                    width * shear_y + 0.0 * scale_y + translate_y,
                ))
            }
            Kind::Type0(font) if font.is_vertical() => {
                Ok((0.0, font.vertical_displacement(code)? / 1000.0))
            }
            _ => Ok((self.width(code)? / 1000.0, 0.0)),
        }
    }

    /// `getPositionVector(code)`: horizontal fonts throw.
    pub(crate) fn position_vector(&self, code: i32) -> PdfResult<(f32, f32)> {
        match &self.kind {
            Kind::Type0(font) => {
                let (x, y) = font.position_vector(code)?;
                let scale = -1.0 / 1000.0_f32;
                Ok((x * scale, y * scale))
            }
            _ => Err(PdfError::Runtime(
                "UnsupportedOperationException: Horizontal fonts have no position vector"
                    .to_owned(),
            )),
        }
    }

    /// `toUnicode(code)`.
    pub(crate) fn to_unicode(&self, code: i32) -> PdfResult<Option<String>> {
        self.unicode(code, false)
    }

    /// `toUnicode(code, LegacyPDFStreamEngine.GLYPHLIST)`.
    pub(crate) fn to_unicode_with_glyph_list(&self, code: i32) -> PdfResult<Option<String>> {
        self.unicode(code, true)
    }

    /// `toUnicode` with the Adobe list or `GLYPHLIST` as the custom list.
    fn unicode(&self, code: i32, legacy: bool) -> PdfResult<Option<String>> {
        match &self.kind {
            Kind::Type0(font) => font.to_unicode(&self.base, code),
            Kind::Type1(font) => font.simple.to_unicode(&self.base, code, legacy),
            Kind::Type1C(font) => font.simple.to_unicode(&self.base, code, legacy),
            Kind::TrueType(font) => font.simple.to_unicode(&self.base, code, legacy),
            Kind::Type3(font) => font.simple.to_unicode(&self.base, code, legacy),
        }
    }

    /// `getAverageFontWidth()`.
    pub(crate) fn average_font_width(&self) -> PdfResult<f32> {
        match (&self.kind, self.base.afm) {
            (Kind::Type1(_), Some(metrics)) => Ok(metrics.average_character_width()),
            (Kind::Type1C(_), _) => Ok(500.0),
            (Kind::Type0(font), _) => font.average_font_width(),
            _ => self.base.average_font_width(),
        }
    }

    /// `getBoundingBox()` (llx, lly, urx, ury).
    pub(crate) fn bounding_box(&self) -> PdfResult<[f32; 4]> {
        match &self.kind {
            Kind::Type1(font) => font.bounding_box(&self.base),
            Kind::Type1C(font) => font.bounding_box(&self.base),
            Kind::TrueType(font) => font.bounding_box(&self.base),
            Kind::Type3(font) => font.bounding_box(),
            Kind::Type0(font) => font.bounding_box(),
        }
    }

    /// `getFontDescriptor()`'s cap height, ascent and descent.
    pub(crate) fn descriptor_metrics(&self) -> PdfResult<Option<(f32, f32, f32)>> {
        let descriptor = match &self.kind {
            Kind::Type0(font) => font.descriptor(),
            _ => self.base.descriptor.as_ref(),
        };
        descriptor
            .map(|descriptor| {
                Ok((
                    descriptor.cap_height()?,
                    descriptor.ascent()?,
                    descriptor.descent()?,
                ))
            })
            .transpose()
    }

    /// `ttf.getUnitsPerEm()` of a `PDTrueTypeFont` or a Type 0 font over a
    /// `PDCIDFontType2` (`LegacyPDFStreamEngine.showGlyph`'s vertical
    /// case); `None` for other fonts.
    #[expect(
        clippy::unnecessary_wraps,
        reason = "the text engine's contract: a program's tables may yet fail to read"
    )]
    pub(crate) fn true_type_units_per_em(&self) -> PdfResult<Option<i32>> {
        match &self.kind {
            Kind::TrueType(font) => Ok(Some(font.units_per_em())),
            Kind::Type0(font) => Ok(font.true_type_units_per_em()),
            Kind::Type1(_) | Kind::Type1C(_) | Kind::Type3(_) => Ok(None),
        }
    }

    /// `getSpaceWidth()`, its `catch (Exception)` included.
    pub(crate) fn space_width(&mut self) -> PdfResult<f32> {
        if !java::float_equals(self.base.space_width, -1.0) {
            return Ok(self.base.space_width);
        }
        let width = if self.base.to_unicode.is_some() && self.base.has_to_unicode {
            let mapping = self
                .base
                .to_unicode
                .as_ref()
                .map_or(-1, |cmap| cmap.space_mapping());
            let width = if mapping > -1 {
                self.width(mapping)
            } else {
                Ok(-1.0)
            };
            caught(width.and_then(|width| self.space_fallback(width)))?
        } else {
            self.space_width_by_encoding()?
        };
        self.base.space_width = width;
        Ok(width)
    }

    /// `getSpaceWidth` without a `ToUnicode` `CMap`: through `encode(' ')`.
    fn space_width_by_encoding(&mut self) -> PdfResult<f32> {
        if let Kind::Type1C(font) = &self.kind {
            // `PDType1CFont.getStringWidth` does not encode.
            let string_width = font.space_string_width();
            return caught(self.space_after_string_width(string_width));
        }
        match self.encode_space() {
            Ok(SpaceCode::Bytes(bytes)) => caught(self.space_after_encoding(Some(&bytes))),
            Ok(SpaceCode::Rejected) => caught(self.space_after_encoding(None)),
            Err(error) if is_argument_or_unsupported(&error) => {
                caught(self.space_after_encoding(None))
            }
            Err(error) => caught(Err(error)),
        }
    }

    /// `encode(' ')`.
    fn encode_space(&self) -> PdfResult<SpaceCode> {
        match &self.kind {
            Kind::Type1(font) => font.encode_space(&self.base),
            Kind::TrueType(font) => font.encode_space(),
            Kind::Type3(_) | Kind::Type1C(_) => Ok(SpaceCode::Rejected),
            Kind::Type0(font) => font.encode_space(&self.base),
        }
    }

    /// `getSpaceWidth` after `encode`: `getStringWidth` over the bytes
    /// (its `IllegalArgumentException` and `UnsupportedOperationException`
    /// swallowed), then `getWidth(32)`, then the fallbacks.
    fn space_after_encoding(&mut self, bytes: Option<&[u8]>) -> PdfResult<f32> {
        let string_width = match bytes {
            Some(bytes) => self.string_width(bytes),
            None => Ok(-1.0),
        };
        self.space_after_string_width(string_width)
    }

    /// `getSpaceWidth` after `getStringWidth(" ")` (its
    /// `IllegalArgumentException` and `UnsupportedOperationException`
    /// swallowed): `getWidth(32)` unless positive, then the fallbacks.
    fn space_after_string_width(&mut self, string_width: PdfResult<f32>) -> PdfResult<f32> {
        let mut width = match string_width {
            Ok(width) => width,
            Err(error) if is_argument_or_unsupported(&error) => -1.0,
            Err(error) => return Err(error),
        };
        if width <= 0.0 {
            width = self.width(32)?;
        }
        self.space_fallback(width)
    }

    /// The end of `getSpaceWidth`'s `try`: `getWidthFromFont(32)`, then
    /// the average width.
    fn space_fallback(&mut self, mut width: f32) -> PdfResult<f32> {
        if width <= 0.0 {
            width = self.width_from_font(32)?;
            if width <= 0.0 {
                width = self.average_font_width()?;
            }
        }
        Ok(width)
    }

    /// `getStringWidth`'s loop over encoded bytes.
    fn string_width(&mut self, bytes: &[u8]) -> PdfResult<f32> {
        let mut width = 0.0_f32;
        let mut offset = 0;
        while offset < bytes.len() {
            let (code, length) = self.read_code(bytes, offset)?;
            offset += length.max(1);
            width += self.width(code)?;
        }
        Ok(width)
    }

    /// `getWidthFromFont(code)`.
    fn width_from_font(&mut self, code: i32) -> PdfResult<f32> {
        match &mut self.kind {
            Kind::Type1(font) => font.width_from_font(code),
            Kind::Type1C(font) => font.width_from_font(code),
            Kind::TrueType(font) => font.width_from_font(&self.base, code),
            Kind::Type3(font) => font.width_from_font(code),
            Kind::Type0(font) => font.width_from_font(&self.base, code),
        }
    }

    /// `PDFont.getWidth` for the simple fonts that do not override it.
    fn simple_width(&mut self, code: i32) -> PdfResult<f32> {
        if let Some(&width) = self.base.width_cache.get(&code) {
            return Ok(width);
        }
        let width = match simple::explicit_width(&self.base, code)? {
            Some(width) => width,
            None if self.is_standard14()? => self.standard14_width(code)?,
            None => self.width_from_font(code)?,
        };
        self.base.width_cache.insert(code, width);
        Ok(width)
    }

    /// `isStandard14()`.
    fn is_standard14(&self) -> PdfResult<bool> {
        match &self.kind {
            Kind::Type1(font) => font.simple.is_standard14(&self.base, font.is_embedded()),
            Kind::Type1C(font) => font.simple.is_standard14(&self.base, font.is_embedded()),
            Kind::TrueType(font) => font.simple.is_standard14(&self.base, font.is_embedded()),
            Kind::Type3(_) | Kind::Type0(_) => Ok(false),
        }
    }

    /// `PDSimpleFont.getStandard14Width(code)`.
    fn standard14_width(&self, code: i32) -> PdfResult<f32> {
        match &self.kind {
            Kind::Type1(font) => font.simple.standard14_width(&self.base, code),
            Kind::Type1C(font) => font.simple.standard14_width(&self.base, code),
            Kind::TrueType(font) => font.simple.standard14_width(&self.base, code),
            Kind::Type3(_) | Kind::Type0(_) => Err(PdfError::Runtime(
                "UnsupportedOperationException: not supported".to_owned(),
            )),
        }
    }
}

/// `getSpaceWidth`'s `catch (Exception)`: 250.
fn caught(result: PdfResult<f32>) -> PdfResult<f32> {
    match result {
        Err(error) if is_exception(&error) => Ok(250.0),
        other => other,
    }
}
