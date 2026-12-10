//! `PDType0Font`: the `Encoding` `CMap` reads codes and maps them to CIDs,
//! the descendant ([`cid`](super::cid)) answers widths and metrics, and
//! Unicode comes from `ToUnicode`, the predefined UCS-2 `CMap` or the
//! TrueType program's `cmap`.

use super::cid::{Cid, load_descendant};
use super::descriptor::Descriptor;
use super::mapper::uni_name;
use super::values::{element, get_name, lookup};
use super::{
    Base, CMapHandle, Font, Kind, SpaceCode, base_font_name, char_string, is_io, read_cmap, units,
};
use crate::tika::pdf::cos::{Dictionary, Object, Objects, PdfError, PdfResult};
use crate::tika::pdf::font_data::cmap::{CMap, predefined_cmap};

/// A `PDType0Font`.
#[derive(Debug)]
pub(crate) struct Type0 {
    /// `cMap`.
    cmap: Option<CMapHandle>,
    /// `isCMapPredefined`.
    predefined: bool,
    /// `isDescendantCJK`.
    descendant_cjk: bool,
    /// `cMapUCS2`.
    ucs2: Option<&'static CMap>,
    /// `descendantFont`.
    descendant: Cid,
}

/// `getCOSName(TYPE, FONT)` is `Font`.
fn is_font_type(dictionary: &Dictionary, objects: &Objects) -> PdfResult<bool> {
    Ok(get_name(objects, dictionary, "Type")?.is_none_or(|name| &*name == "Font"))
}

/// `new PDType0Font(fontDictionary)`.
pub(super) fn load(dictionary: &Dictionary, objects: &Objects) -> PdfResult<Font> {
    let name = base_font_name(dictionary, objects)?;
    let base = Base::new(dictionary, objects, name)?;
    let Some(Object::Array(fonts)) = lookup(objects, dictionary, "DescendantFonts")? else {
        return Err(PdfError::Io("Missing descendant font array".to_owned()));
    };
    if fonts.is_empty() {
        return Err(PdfError::Io("Descendant font array is empty".to_owned()));
    }
    let Some(descendant) =
        element(objects, &fonts, 0)?.and_then(|font| font.as_dictionary().cloned())
    else {
        return Err(PdfError::Io(
            "Missing descendant font dictionary".to_owned(),
        ));
    };
    if !is_font_type(&descendant, objects)? {
        return Err(PdfError::Io(
            "Missing or wrong type in descendant font dictionary".to_owned(),
        ));
    }
    let descendant = load_descendant(&descendant, objects)?;
    let (cmap, predefined) = match lookup(objects, dictionary, "Encoding")? {
        Some(Object::Name(name)) => (Some(CMapHandle::Predefined(predefined_cmap(&name)?)), true),
        Some(object) => (Some(read_cmap(&object, objects)?), false),
        None => (None, false),
    };
    let descendant_cjk = descendant.system_info()?.is_some_and(|info| {
        info.registry.as_deref() == Some("Adobe")
            && matches!(
                info.ordering.as_deref(),
                Some("GB1" | "CNS1" | "Japan1" | "Korea1")
            )
    });
    let mut font = Type0 {
        cmap,
        predefined,
        descendant_cjk,
        ucs2: None,
        descendant,
    };
    font.ucs2 = font.fetch_ucs2(dictionary, objects)?;
    Ok(Font {
        base,
        kind: Kind::Type0(Box::new(font)),
    })
}

/// `CMapManager.getPredefinedCMap(name)` with its `IOException` caught.
fn predefined_or_none(name: &str) -> PdfResult<Option<&'static CMap>> {
    match predefined_cmap(name) {
        Ok(cmap) => Ok(Some(cmap)),
        Err(error) if is_io(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Java's string concatenation of a possibly `null` string.
fn or_null(value: Option<&str>) -> &str {
    value.unwrap_or("null")
}

impl Type0 {
    /// `fetchCMapUCS2`.
    fn fetch_ucs2(
        &self,
        dictionary: &Dictionary,
        objects: &Objects,
    ) -> PdfResult<Option<&'static CMap>> {
        let name = get_name(objects, dictionary, "Encoding")?;
        let identity = matches!(name.as_deref(), Some("Identity-H" | "Identity-V"));
        if !(self.predefined && !identity || self.descendant_cjk) {
            return Ok(None);
        }
        let collection = if self.descendant_cjk {
            self.descendant.system_info()?.map(|info| {
                format!(
                    "{}-{}-{}",
                    or_null(info.registry.as_deref()),
                    or_null(info.ordering.as_deref()),
                    info.supplement
                )
            })
        } else {
            name.map(|name| name.to_string())
        };
        let Some(collection) = collection else {
            return Ok(None);
        };
        let Some(cmap) = predefined_or_none(&collection)? else {
            return Ok(None);
        };
        predefined_or_none(&format!(
            "{}-{}-UCS2",
            or_null(cmap.registry()),
            or_null(cmap.ordering())
        ))
    }

    /// `parent.getCMap()`, which throws when used without one.
    fn required_cmap(&self) -> PdfResult<&CMap> {
        self.cmap
            .as_deref()
            .ok_or_else(|| PdfError::Runtime("NullPointerException: no CMap".to_owned()))
    }

    /// `isVertical()`.
    pub(crate) fn is_vertical(&self) -> bool {
        self.cmap.as_ref().is_some_and(|cmap| cmap.wmode() == 1)
    }

    /// `readCode(in)` from `offset`: the code and the bytes it took.
    pub(crate) fn read_code(&self, bytes: &[u8], offset: usize) -> PdfResult<(i32, usize)> {
        let Some(cmap) = &self.cmap else {
            return Err(PdfError::Io("required cmap is null".to_owned()));
        };
        let mut position = offset;
        let code = cmap.read_code(bytes, &mut position)?;
        Ok((code, position - offset))
    }

    /// `codeToCID(code)`.
    pub(crate) fn code_to_cid(&self, code: i32) -> PdfResult<i32> {
        let cmap = self.required_cmap()?;
        if self.descendant.is_type2()
            && !cmap.has_cid_mappings()
            && cmap.has_unicode_mappings()
            && let Some(unicode) = cmap.to_unicode(code)
        {
            return Ok(unicode
                .chars()
                .next()
                .map_or(0, |character| u32::from(character).cast_signed()));
        }
        Ok(cmap.to_cid(code))
    }

    /// `getFontMatrix()`.
    pub(crate) fn font_matrix(&self) -> PdfResult<[f32; 6]> {
        self.descendant.font_matrix()
    }

    /// `getWidth(code)`.
    pub(crate) fn width(&self, code: i32) -> PdfResult<f32> {
        self.descendant.width_for_cid(self.code_to_cid(code)?)
    }

    /// `getWidthFromFont(code)`.
    pub(crate) fn width_from_font(&self, base: &Base, code: i32) -> PdfResult<f32> {
        if self.descendant.is_type2() {
            let glyph = self.code_to_glyph(base, code)?;
            return self.descendant.glyph_width(glyph);
        }
        // `PDCIDFontType0`: with an embedded program, the width of the
        // CID's charstring; over a substitute, `codeToCID`, then the width
        // of `getGlyphName(code)`.
        let cid = self.code_to_cid(code)?;
        if let Some(width) = self.descendant.cff_width(cid) {
            return width;
        }
        let name = match self.to_unicode(base, code)? {
            Some(unicode) => uni_name(first_code_point(&unicode)?),
            None => ".notdef".to_owned(),
        };
        self.descendant.named_width(&name)
    }

    /// The descendant `PDCIDFontType2`'s `codeToGID(code)`: through the
    /// CID when embedded (or a substitute of the same name keeping
    /// `CIDToGIDMap`), else the substitute's Unicode `cmap` over
    /// `toUnicode` (the CID without one).
    fn code_to_glyph(&self, base: &Base, code: i32) -> PdfResult<i32> {
        if self.descendant.is_embedded() || self.descendant.substitute_uses_cid_to_gid() {
            return self.descendant.embedded_glyph(self.code_to_cid(code)?);
        }
        let Some(unicode) = self.to_unicode(base, code)? else {
            return self.code_to_cid(code);
        };
        let point = first_code_point(&unicode)?;
        match self.descendant.program()?.unicode_cmap() {
            Some(cmap) => Ok(cmap.glyph_id(point.cast_signed())),
            None => Err(PdfError::Runtime(
                "NullPointerException: no Unicode cmap".to_owned(),
            )),
        }
    }

    /// `getVerticalDisplacementVectorY(code)`.
    pub(crate) fn vertical_displacement(&self, code: i32) -> PdfResult<f32> {
        Ok(self
            .descendant
            .vertical_displacement(self.code_to_cid(code)?))
    }

    /// The descendant's `getPositionVector(code)`.
    pub(crate) fn position_vector(&self, code: i32) -> PdfResult<(f32, f32)> {
        self.descendant.position_vector(self.code_to_cid(code)?)
    }

    /// `getAverageFontWidth()`.
    pub(crate) fn average_font_width(&self) -> PdfResult<f32> {
        self.descendant.average_font_width()
    }

    /// `getBoundingBox()`.
    pub(crate) fn bounding_box(&self) -> PdfResult<[f32; 4]> {
        self.descendant.bounding_box()
    }

    /// `getFontDescriptor()`: the descendant's.
    pub(crate) fn descriptor(&self) -> Option<&Descriptor> {
        self.descendant.descriptor()
    }

    /// The descendant `PDCIDFontType2`'s `getTrueTypeFont().getUnitsPerEm()`.
    pub(crate) fn true_type_units_per_em(&self) -> Option<i32> {
        if !self.descendant.is_type2() {
            return None;
        }
        // A `PDCIDFontType2` always has a TrueType program.
        self.descendant
            .program()
            .ok()
            .map(|program| program.units_per_em())
    }

    /// `toUnicode(code)`.
    pub(crate) fn to_unicode(&self, base: &Base, code: i32) -> PdfResult<Option<Vec<u16>>> {
        if let Some(unicode) = base.to_unicode(code)? {
            return Ok(Some(unicode));
        }
        if base.to_unicode.is_some() && !self.predefined {
            return Ok(Some(char_string(code)));
        }
        if (self.predefined || self.descendant_cjk)
            && let Some(ucs2) = self.ucs2
        {
            let cid = self.code_to_cid(code)?;
            return Ok(ucs2.to_unicode(cid).map(units));
        }
        if self.descendant.is_type2()
            && let Some(cmap) = self.descendant.program()?.unicode_cmap()
        {
            // Not `codeToGID` for a substitute (PDFBOX-5331): the CID.
            let cid = self.code_to_cid(code)?;
            let glyph = if self.descendant.is_embedded() {
                self.descendant.embedded_glyph(cid)?
            } else {
                cid
            };
            if let Some(&first) = cmap.char_codes(glyph).as_deref().and_then(<[i32]>::first) {
                return Ok(Some(char_string(first)));
            }
        }
        // The warning names `codeToCID(code)`, which throws without a CMap.
        self.code_to_cid(code)?;
        Ok(None)
    }

    /// `encode(' ')` through the descendant (only reached without a
    /// `ToUnicode` `CMap`).
    pub(crate) fn encode_space(&self, base: &Base) -> PdfResult<SpaceCode> {
        if !self.descendant.is_type2() {
            return Ok(SpaceCode::Rejected);
        }
        let program = self.descendant.program()?;
        if !program.is_embedded() {
            let Some(cmap) = program.unicode_cmap() else {
                return Err(PdfError::Runtime(
                    "NullPointerException: no Unicode cmap".to_owned(),
                ));
            };
            return Ok(match cmap.glyph_id(i32::from(b' ')) {
                0 => SpaceCode::Rejected,
                cid => {
                    let [_, _, high, low] = cid.to_be_bytes();
                    SpaceCode::Bytes(vec![high, low])
                }
            });
        }
        let name = self.required_cmap()?.name().ok_or_else(|| {
            PdfError::Runtime("NullPointerException: CMap without a name".to_owned())
        })?;
        let mut cid = -1;
        if name.starts_with("Identity-") {
            if let Some(cmap) = program.unicode_cmap() {
                cid = cmap.glyph_id(i32::from(b' '));
            }
        } else if let Some(ucs2) = self.ucs2 {
            cid = ucs2.to_cid(i32::from(b' '));
        }
        if cid == -1 {
            // `toUnicodeCMap.getCodesFromUnicode(" ")`.
            if let Some(codes) = base
                .to_unicode
                .as_ref()
                .and_then(|cmap| cmap.codes_for_space())
            {
                return Ok(SpaceCode::Bytes(codes.to_vec()));
            }
            cid = 0;
        }
        if cid == 0 {
            return Ok(SpaceCode::Rejected);
        }
        let [_, _, high, low] = cid.to_be_bytes();
        Ok(SpaceCode::Bytes(vec![high, low]))
    }
}

/// `unicode.codePointAt(0)`.
fn first_code_point(unicode: &[u16]) -> PdfResult<u32> {
    match unicode {
        [] => Err(PdfError::Runtime(
            "StringIndexOutOfBoundsException: Index 0 out of bounds for length 0".to_owned(),
        )),
        [high @ 0xD800..=0xDBFF, low @ 0xDC00..=0xDFFF, ..] => {
            Ok(0x1_0000 + ((u32::from(*high) - 0xD800) << 10) + (u32::from(*low) - 0xDC00))
        }
        [unit, ..] => Ok(u32::from(*unit)),
    }
}
