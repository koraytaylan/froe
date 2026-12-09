//! `PDType1Font` (and `PDMMType1Font`, and the fallback for an unknown
//! subtype) as far as it is decided by its input.
//!
//! An embedded program (`FontFile` with both segments, or PFB) is parsed
//! by [`type1_program`](super::type1_program); a damaged one (an
//! `IOException`) leaves the font without it. Without one, `PDFBox` takes
//! a substitute from [`mapper`](super::mapper), which in the image is
//! always a TrueType font (it has only TrueType files, and the last resort
//! is `LiberationSans`), so never an `EncodedFont`: its glyphs, widths,
//! matrix and box serve the font.

use super::mapper::{self, Mapping, transformed_width, uni_name};
use super::simple::{SPACE_NAME, Simple, SimpleEncoding, Subclass};
use super::truetype::is_zero_box;
use super::type1_program::Type1Program;
use super::values::get_int;
use super::{Base, DEFAULT_FONT_MATRIX, Font, Kind, SpaceCode, base_font_name, is_io};
use crate::tika::pdf::cos::{Dictionary, Objects, PdfError, PdfResult, Stream};
use crate::tika::pdf::filter::decode_stream;
use crate::tika::pdf::font_data::encoding::type1_encoding;

/// `PFB_START_MARKER`.
const PFB_START_MARKER: u8 = 0x80;

/// `ALT_NAMES`: names a substitute may give a glyph instead.
const ALTERNATIVE_NAMES: [(&str, &str); 9] = [
    ("ff", "f_f"),
    ("ffi", "f_f_i"),
    ("ffl", "f_f_l"),
    ("fi", "f_i"),
    ("fl", "f_l"),
    ("st", "s_t"),
    ("IJ", "I_J"),
    ("ij", "i_j"),
    ("ellipsis", "elipsis"),
];

/// `genericFont`: the embedded program or the substitute.
#[derive(Debug)]
enum Generic {
    /// `type1font`, parsed from `FontFile`.
    Embedded(Box<Type1Program>),
    /// The mapper's pick.
    Substitute(Mapping),
}

/// A `PDType1Font`.
#[derive(Debug)]
pub(crate) struct Type1 {
    /// `PDSimpleFont`'s part.
    pub(crate) simple: Simple,
    /// `genericFont`.
    generic: Generic,
}

/// `new PDType1Font(fontDictionary)`.
pub(super) fn load(dictionary: &Dictionary, objects: &Objects) -> PdfResult<Font> {
    let name = base_font_name(dictionary, objects)?;
    let base = Base::new(dictionary, objects, name)?;
    let mut program = None;
    if let Some(descriptor) = &base.descriptor {
        descriptor.font_file_3()?;
        if let Some(stream) = descriptor.font_file()? {
            match read_font_file(&stream, objects) {
                Ok(parsed) => program = parsed,
                Err(error) if is_io(&error) => {}
                Err(error) => return Err(error),
            }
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
            (Generic::Embedded(program), _) => SimpleEncoding::Owned(program.encoding()?),
            (Generic::Substitute(_), Some(metrics)) => {
                SimpleEncoding::Owned(type1_encoding(metrics))
            }
            (Generic::Substitute(_), None) => SimpleEncoding::standard(),
        })
    })?;
    Ok(Font {
        base,
        kind: Kind::Type1(Type1 { simple, generic }),
    })
}

/// The `try` block over `FontFile`: the parsed program, `None` when it is
/// not embedded after all (a segment is empty), an `IOException` when it
/// is damaged.
fn read_font_file(stream: &Stream, objects: &Objects) -> PdfResult<Option<Type1Program>> {
    let length1 = get_int(objects, &stream.dictionary, "Length1", -1)?;
    let length2 = get_int(objects, &stream.dictionary, "Length2", -1)?;
    let bytes = decode_stream(stream, objects)?;
    if bytes.is_empty() {
        return Err(PdfError::Io("Font data unavailable".to_owned()));
    }
    let size = i64::try_from(bytes.len()).unwrap_or(i64::MAX);
    let length1 = repair_length1(&bytes, length1);
    let length2 = repair_length2(size, length1, length2);
    if bytes[0] == PFB_START_MARKER {
        return Type1Program::from_pfb(&bytes).map(Some);
    }
    if length1 < 0 || length1 > length1.wrapping_add(length2) {
        return Err(PdfError::Io(format!(
            "Invalid length data, actual length: {size}, /Length1: {length1}, /Length2: {length2}"
        )));
    }
    if i64::from(length1) > size {
        return Err(PdfError::Runtime(format!(
            "ArrayIndexOutOfBoundsException: arraycopy: last source index {} out of bounds for byte[{size}]",
            length1.wrapping_add(length2)
        )));
    }
    let first = copy_of_range(&bytes, 0, length1);
    let second = copy_of_range(&bytes, length1, length1.wrapping_add(length2));
    if length1 > 0 && length2 > 0 {
        return Type1Program::from_segments(first, &second).map(Some);
    }
    Ok(None)
}

/// `Arrays.copyOfRange(bytes, from, to)` within the checks above: past the
/// end it pads with zeros.
fn copy_of_range(bytes: &[u8], from: i32, to: i32) -> Vec<u8> {
    let from = usize::try_from(from).unwrap_or(0);
    let to = usize::try_from(to).unwrap_or(0).max(from);
    let mut copy = bytes
        .get(from..to.min(bytes.len()))
        .unwrap_or_default()
        .to_vec();
    copy.resize(to - from, 0);
    copy
}

/// `repairLength1`: the offset after the last `exec` before `/Length1`
/// (or the end), when that differs.
fn repair_length1(bytes: &[u8], length1: i32) -> i32 {
    let size = i64::try_from(bytes.len()).unwrap_or(i64::MAX);
    let mut offset = i64::from(length1.wrapping_sub(4).max(0));
    if offset <= 0 || offset > size - 4 {
        offset = size - 4;
    }
    offset = binary_offset_after_exec(bytes, offset);
    if offset == 0 && length1 > 0 {
        offset = binary_offset_after_exec(bytes, size - 4);
    }
    if i64::from(length1) != offset && offset > 0 {
        return i32::try_from(offset).unwrap_or(i32::MAX);
    }
    length1
}

/// `findBinaryOffsetAfterExec`: searching back from `start`, the offset
/// after `exec` and its trailing whitespace (0 when there is none).
fn binary_offset_after_exec(bytes: &[u8], start: i64) -> i64 {
    let mut offset = start;
    while offset > 0 {
        let index = usize::try_from(offset).unwrap_or(usize::MAX);
        if bytes.get(index..index + 4) == Some(b"exec".as_slice()) {
            offset += 4;
            while let Some(byte) = usize::try_from(offset)
                .ok()
                .and_then(|index| bytes.get(index))
                && matches!(byte, b'\r' | b'\n' | b' ' | b'\t')
            {
                offset += 1;
            }
            break;
        }
        offset -= 1;
    }
    offset
}

/// `repairLength2`.
fn repair_length2(size: i64, length1: i32, length2: i32) -> i32 {
    if length2 < 0 || i64::from(length2) > size - i64::from(length1) {
        return i32::try_from(size - i64::from(length1)).unwrap_or(i32::MAX);
    }
    length2
}

impl Type1 {
    /// `isEmbedded()`.
    pub(crate) fn is_embedded(&self) -> bool {
        matches!(self.generic, Generic::Embedded(_))
    }

    /// `genericFont.hasGlyph(name)`.
    fn has_glyph(&self, name: &str) -> PdfResult<bool> {
        match &self.generic {
            Generic::Embedded(program) => Ok(program.has_glyph(name)),
            Generic::Substitute(mapping) => mapping.font().has_glyph(name),
        }
    }

    /// `encode(' ')`.
    pub(crate) fn encode_space(&self, base: &Base) -> PdfResult<SpaceCode> {
        let standard14 = self.simple.is_standard14(base, self.is_embedded())?;
        let Some(code) = self.simple.code_of(SPACE_NAME)? else {
            return Ok(SpaceCode::Rejected);
        };
        if !standard14 {
            let in_font = self.name_in_font(SPACE_NAME)?;
            if in_font == ".notdef" || !self.has_glyph(&in_font)? {
                return Ok(SpaceCode::Rejected);
            }
        }
        if code < 0 {
            return Ok(SpaceCode::Rejected);
        }
        Ok(SpaceCode::Bytes(vec![code.to_le_bytes()[0]]))
    }

    /// `getNameInFont(name)`: the name when embedded, else the name, an
    /// alternative name or the `uni` name the substitute has a glyph for,
    /// else `.notdef`. (The `SymbolMT` case never applies: no font of the
    /// image has the name.)
    fn name_in_font(&self, name: &str) -> PdfResult<String> {
        let font = match &self.generic {
            Generic::Embedded(_) => return Ok(name.to_owned()),
            Generic::Substitute(mapping) => mapping.font(),
        };
        if font.has_glyph(name)? {
            return Ok(name.to_owned());
        }
        if let Some((_, alternative)) = ALTERNATIVE_NAMES
            .iter()
            .find(|(original, _)| *original == name)
            && font.has_glyph(alternative)?
        {
            return Ok((*alternative).to_owned());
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

    /// `getFontMatrix()`: the program's six numbers (else the default),
    /// or the substitute's.
    pub(crate) fn font_matrix(&self) -> [f32; 6] {
        match &self.generic {
            Generic::Embedded(program) => program.font_matrix().unwrap_or(DEFAULT_FONT_MATRIX),
            Generic::Substitute(mapping) => mapping.font().font_matrix(),
        }
    }

    /// `getWidthFromFont(code)`: 250 for `.notdef` (after `codeToName`)
    /// when not embedded, else the generic font's width through the font
    /// matrix.
    pub(crate) fn width_from_font(&self, code: i32) -> PdfResult<f32> {
        let name = self.name_in_font(self.simple.encoding_name(code)?)?;
        let width = match &self.generic {
            Generic::Embedded(program) => program.width(&name)?,
            Generic::Substitute(_) if name == ".notdef" => return Ok(250.0),
            Generic::Substitute(mapping) => mapping.font().width(&name)?,
        };
        Ok(transformed_width(width, &self.font_matrix()))
    }

    /// `getBoundingBox()`: the descriptor's box unless all zero, else the
    /// substitute's.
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

#[cfg(test)]
mod tests {
    use super::{binary_offset_after_exec, repair_length1, repair_length2};

    #[test]
    fn length1_moves_to_the_byte_after_exec() {
        let bytes = b"%!PS currentfile eexec\r\n\x01\x02\x03\x04\x05\x06";
        assert_eq!(binary_offset_after_exec(bytes, 20), 24);
        assert_eq!(repair_length1(bytes, 10), 24);
        assert_eq!(repair_length1(bytes, 24), 24);
        assert_eq!(repair_length1(b"abc", 2), 2);
        assert_eq!(repair_length2(30, 24, 100), 6);
        assert_eq!(repair_length2(30, 24, 3), 3);
    }
}
