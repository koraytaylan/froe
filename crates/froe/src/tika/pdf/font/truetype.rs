//! `PDTrueTypeFont`: an embedded `FontFile2` read by `TTFParser(true)`,
//! code → glyph through the `cmap` subtables, widths from `hmtx`, and the
//! built-in encoding from `post`. Without a (readable) program, the same
//! over the substitute [`mapper`](super::mapper) picks.

use std::collections::HashMap;
use std::sync::OnceLock;

use super::java::{float_equals, int_to_float};
use super::java_hash::{JavaHashOrder, integer_hash};
use super::mapper::{self, Program};
use super::simple::{SPACE_NAME, Simple, SimpleEncoding, Subclass, symbolic_flag};
use super::ttf::{self, PLATFORM_MACINTOSH, PLATFORM_UNICODE, PLATFORM_WINDOWS, TrueTypeFont};
use super::{Base, Font, Kind, SpaceCode, base_font_name, is_io};
use crate::tika::pdf::cos::{Dictionary, Objects, PdfResult};
use crate::tika::pdf::filter::decode_stream;
use crate::tika::pdf::font_data::afm::mapped_font_name;
use crate::tika::pdf::font_data::encoding::{Encoding, mac_os_roman_encoding, type1_encoding};
use crate::tika::pdf::font_data::glyph_list::adobe_glyph_list;

/// `START_RANGE_F000`, `F100` and `F200`: where symbol fonts put codes.
const SYMBOL_RANGES: [i32; 3] = [0xF000, 0xF100, 0xF200];

/// A `PDTrueTypeFont`.
#[derive(Debug)]
pub(crate) struct TrueType {
    /// `PDSimpleFont`'s part.
    pub(crate) simple: Simple,
    /// `ttf`: the embedded program or the substitute.
    program: Program,
}

/// `new PDTrueTypeFont(fontDictionary)`.
pub(super) fn load(dictionary: &Dictionary, objects: &Objects) -> PdfResult<Font> {
    let name = base_font_name(dictionary, objects)?;
    let base = Base::new(dictionary, objects, name)?;
    let mut program = None;
    if let Some(descriptor) = &base.descriptor
        && let Some(stream) = descriptor.font_file_2()?
    {
        match decode_stream(&stream, objects).and_then(|data| ttf::parse(&data, false)) {
            Ok(font) => program = Some(font),
            Err(error) if is_io(&error) => {}
            Err(error) => return Err(error),
        }
    }
    let program = match program {
        Some(font) => Program::Embedded(Box::new(font)),
        None => Program::System(mapper::true_type_font(
            base.name.as_deref(),
            base.descriptor.as_ref(),
        )?),
    };
    let subclass = Subclass {
        embedded: program.is_embedded(),
        true_type: true,
    };
    let mut simple = Simple::new();
    simple.read_encoding(&base, objects, subclass, &mut |simple| {
        encoding_from_font(simple, &base, &program, subclass)
    })?;
    Ok(Font {
        base,
        kind: Kind::TrueType(TrueType { simple, program }),
    })
}

/// `readEncodingFromFont()`.
fn encoding_from_font(
    simple: &mut Simple,
    base: &Base,
    program: &TrueTypeFont,
    subclass: Subclass,
) -> PdfResult<SimpleEncoding> {
    if !subclass.embedded
        && let Some(metrics) = base.afm
    {
        return Ok(SimpleEncoding::Owned(type1_encoding(metrics)));
    }
    if symbolic_flag(base)? == Some(false) {
        return Ok(SimpleEncoding::standard());
    }
    if simple.is_standard14(base, subclass.embedded)?
        && !matches!(
            base.name.as_deref().and_then(mapped_font_name),
            Some("Symbol" | "ZapfDingbats")
        )
    {
        return Ok(SimpleEncoding::standard());
    }
    let mut order = JavaHashOrder::new();
    let mut names = HashMap::new();
    for code in 0..=256 {
        let glyph = code_to_glyph(simple, base, program, subclass, code)?;
        if glyph > 0 {
            let name = program
                .post_script_name(glyph)
                .map_or_else(|| glyph.to_string(), str::to_owned);
            order.put(code, integer_hash(code))?;
            names.insert(code, name);
        }
    }
    let mut encoding = Encoding::new("built-in (TTF)");
    for code in order.keys() {
        if let Some(name) = names.get(code) {
            encoding.add(*code, name);
        }
    }
    Ok(SimpleEncoding::Owned(encoding))
}

/// `INVERTED_MACOS_ROMAN`: name → the first code (`codeToName` iterates
/// in code order) of `MacOSRomanEncoding`.
fn inverted_mac_os_roman() -> &'static HashMap<String, i32> {
    static MAP: OnceLock<HashMap<String, i32>> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut entries: Vec<(&i32, &String)> =
            mac_os_roman_encoding().code_to_name_map().iter().collect();
        entries.sort_unstable();
        let mut map = HashMap::new();
        for (code, name) in entries {
            map.entry(name.clone()).or_insert(*code);
        }
        map
    })
}

/// The subtables `extractCmapTable` picks (the last of each kind).
struct Selection<'a> {
    /// `cmapWinUnicode`.
    unicode: Option<&'a ttf::CmapSubtable>,
    /// `cmapWinSymbol`.
    symbol: Option<&'a ttf::CmapSubtable>,
    /// `cmapMacRoman`.
    mac_roman: Option<&'a ttf::CmapSubtable>,
}

/// `extractCmapTable`.
fn select(program: &TrueTypeFont) -> Selection<'_> {
    let mut selection = Selection {
        unicode: None,
        symbol: None,
        mac_roman: None,
    };
    for cmap in program.cmaps().unwrap_or_default() {
        match (cmap.platform, cmap.encoding) {
            (PLATFORM_WINDOWS, 1) | (PLATFORM_UNICODE, 0 | 3) => selection.unicode = Some(cmap),
            (PLATFORM_WINDOWS, 0) => selection.symbol = Some(cmap),
            (PLATFORM_MACINTOSH, 0) => selection.mac_roman = Some(cmap),
            _ => {}
        }
    }
    selection
}

/// The first code point of the Adobe glyph list's Unicode for a name.
fn adobe_code_point(name: &str) -> Option<i32> {
    let unicode = adobe_glyph_list().to_unicode(name)?;
    unicode
        .chars()
        .next()
        .map(|character| u32::from(character).cast_signed())
}

/// `codeToGID(code)`.
fn code_to_glyph(
    simple: &mut Simple,
    base: &Base,
    program: &TrueTypeFont,
    subclass: Subclass,
    code: i32,
) -> PdfResult<i32> {
    let selection = select(program);
    let mut glyph = 0;
    if !simple.is_symbolic(base, subclass)? {
        let name = simple.encoding_name(code)?;
        if name == ".notdef" {
            return Ok(0);
        }
        if let Some(cmap) = selection.unicode
            && let Some(point) = adobe_code_point(name)
        {
            glyph = cmap.glyph_id(point);
        }
        if glyph == 0
            && let Some(cmap) = selection.mac_roman
            && let Some(&mac_code) = inverted_mac_os_roman().get(name)
        {
            glyph = cmap.glyph_id(mac_code);
        }
        if glyph == 0 {
            glyph = program.name_to_glyph(name)?;
        }
        return Ok(glyph);
    }
    if let Some(cmap) = selection.unicode {
        let latin = simple.encoding.as_ref().is_some_and(|encoding| {
            encoding.kind() == super::simple::EncodingKind::WinAnsi
                || encoding.kind() == super::simple::EncodingKind::MacRoman
        });
        if latin {
            let name = simple.encoding_name(code)?;
            if name == ".notdef" {
                return Ok(0);
            }
            if let Some(point) = adobe_code_point(name) {
                glyph = cmap.glyph_id(point);
            }
        } else {
            glyph = cmap.glyph_id(code);
        }
    }
    if let Some(cmap) = selection.symbol {
        glyph = cmap.glyph_id(code);
        if (0..=0xFF).contains(&code) {
            for start in SYMBOL_RANGES {
                if glyph == 0 {
                    glyph = cmap.glyph_id(code + start);
                }
            }
        }
    }
    if glyph == 0
        && let Some(cmap) = selection.mac_roman
    {
        glyph = cmap.glyph_id(code);
    }
    Ok(glyph)
}

/// `getAdvanceWidth(glyph)` scaled to 1000 units per em, as
/// `PDTrueTypeFont` and `PDCIDFontType2` compute it.
pub(crate) fn scaled_advance_width(program: &TrueTypeFont, glyph: i32) -> PdfResult<f32> {
    let mut width = int_to_float(program.advance_width(glyph)?);
    let units_per_em = program.units_per_em();
    if units_per_em != 1000 {
        width *= 1000.0 / int_to_float(units_per_em);
    }
    Ok(width)
}

impl TrueType {
    /// `isEmbedded()`.
    pub(crate) fn is_embedded(&self) -> bool {
        self.program.is_embedded()
    }

    /// The subclass facts.
    fn subclass(&self) -> Subclass {
        Subclass {
            embedded: self.is_embedded(),
            true_type: true,
        }
    }

    /// `getWidthFromFont(code)`.
    pub(crate) fn width_from_font(&mut self, base: &Base, code: i32) -> PdfResult<f32> {
        let subclass = self.subclass();
        let glyph = code_to_glyph(&mut self.simple, base, &self.program, subclass, code)?;
        scaled_advance_width(&self.program, glyph)
    }

    /// `encode(' ')` (the encoding is never `null` once read).
    pub(crate) fn encode_space(&self) -> PdfResult<SpaceCode> {
        let Some(code) = self.simple.code_of(SPACE_NAME)? else {
            return Ok(SpaceCode::Rejected);
        };
        if !self.program.has_glyph(SPACE_NAME)? && !self.program.has_glyph("uni0020")? {
            return Ok(SpaceCode::Rejected);
        }
        Ok(SpaceCode::Bytes(vec![code.to_le_bytes()[0]]))
    }

    /// `getBoundingBox()`: the descriptor's box, else the program's.
    pub(crate) fn bounding_box(&self, base: &Base) -> PdfResult<[f32; 4]> {
        if let Some(descriptor) = &base.descriptor
            && let Some(bounding_box) = descriptor.font_bounding_box()?
        {
            return Ok(bounding_box);
        }
        Ok(self.program.font_bounding_box())
    }

    /// `getTrueTypeFont().getUnitsPerEm()`.
    pub(crate) fn units_per_em(&self) -> i32 {
        self.program.units_per_em()
    }
}

/// Whether a box is all zero (`== 0`, so -0 too).
pub(crate) fn is_zero_box(bounding_box: &[f32; 4]) -> bool {
    bounding_box.iter().all(|&value| float_equals(value, 0.0))
}
