//! `PDSimpleFont` (and the parts of `PDFont` the simple fonts share): the
//! encoding, the symbolic flag, Unicode by `ToUnicode` then glyph name,
//! explicit and standard 14 widths.

use super::values::{get_name, lookup};
use super::{Base, units};
use crate::tika::pdf::cos::{Object, Objects, PdfError, PdfResult};
use crate::tika::pdf::font_data::afm::{contains_name, mapped_font_name};
use crate::tika::pdf::font_data::encoding::{
    self, DictionaryEncoding, Encoding, mac_roman_encoding, standard_encoding, win_ansi_encoding,
    zapf_dingbats_encoding,
};
use crate::tika::pdf::font_data::glyph_list::{
    GlyphList, adobe_glyph_list, text_extraction_glyph_list, zapf_dingbats,
};

/// `GlyphList.codePointToName(' ')` in both the Adobe and the `ZapfDingbats`
/// list: `space`.
pub(crate) const SPACE_NAME: &str = "space";

/// The class of an encoding, where `PDFBox` tests one with `instanceof`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EncodingKind {
    /// `StandardEncoding`.
    Standard,
    /// `WinAnsiEncoding`.
    WinAnsi,
    /// `MacRomanEncoding`.
    MacRoman,
    /// Any other class.
    Other,
}

/// A simple font's `encoding`.
#[derive(Clone, Debug)]
pub(crate) enum SimpleEncoding {
    /// A shared instance, with its class.
    Shared(EncodingKind, &'static Encoding),
    /// A `Type1Encoding` or `BuiltInEncoding`.
    Owned(Encoding),
    /// A `DictionaryEncoding`.
    Dictionary(DictionaryEncoding),
}

impl SimpleEncoding {
    /// The code ↔ name maps.
    pub(crate) fn encoding(&self) -> &Encoding {
        match self {
            Self::Shared(_, encoding) => encoding,
            Self::Owned(encoding) => encoding,
            Self::Dictionary(dictionary) => dictionary.encoding(),
        }
    }

    /// The class `instanceof` would see.
    pub(crate) fn kind(&self) -> EncodingKind {
        match self {
            Self::Shared(kind, _) => *kind,
            Self::Owned(_) | Self::Dictionary(_) => EncodingKind::Other,
        }
    }

    /// `Encoding.getInstance(name)`, with its class.
    pub(crate) fn instance(name: &str) -> Option<Self> {
        let kind = match name {
            "StandardEncoding" => EncodingKind::Standard,
            "WinAnsiEncoding" => EncodingKind::WinAnsi,
            "MacRomanEncoding" => EncodingKind::MacRoman,
            _ => EncodingKind::Other,
        };
        encoding::instance(name).map(|encoding| Self::Shared(kind, encoding))
    }

    /// `StandardEncoding.INSTANCE`.
    pub(crate) fn standard() -> Self {
        Self::Shared(EncodingKind::Standard, standard_encoding())
    }
}

/// `PDSimpleFont`'s state.
#[derive(Debug)]
pub(crate) struct Simple {
    /// `encoding`.
    pub(crate) encoding: Option<SimpleEncoding>,
    /// Whether `glyphList` is the `ZapfDingbats` list (else the Adobe list).
    pub(crate) zapf_dingbats_list: bool,
    /// `isSymbolic`'s cache.
    pub(crate) symbolic: Option<bool>,
}

/// The facts about the subclass `PDSimpleFont` consults.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Subclass {
    /// `isEmbedded()`.
    pub(crate) embedded: bool,
    /// `this instanceof PDTrueTypeFont`.
    pub(crate) true_type: bool,
}

impl Simple {
    /// A font whose encoding is not read yet.
    pub(crate) fn new() -> Self {
        Self {
            encoding: None,
            zapf_dingbats_list: false,
            symbolic: None,
        }
    }

    /// `PDSimpleFont.readEncoding`, with the subclass's
    /// `readEncodingFromFont`.
    pub(crate) fn read_encoding(
        &mut self,
        base: &Base,
        objects: &Objects,
        subclass: Subclass,
        from_font: &mut dyn FnMut(&mut Self) -> PdfResult<SimpleEncoding>,
    ) -> PdfResult<()> {
        let encoding = match lookup(objects, &base.dictionary, "Encoding")? {
            Some(Object::Name(name)) => {
                if base.name.as_deref() == Some("ZapfDingbats") && !subclass.embedded {
                    SimpleEncoding::Shared(EncodingKind::Other, zapf_dingbats_encoding())
                } else if let Some(encoding) = SimpleEncoding::instance(&name) {
                    encoding
                } else {
                    from_font(self)?
                }
            }
            Some(object) if object.as_dictionary().is_some() => {
                let dictionary = object.as_dictionary().cloned().unwrap_or_default();
                let symbolic = symbolic_flag(base)?;
                let base_name = get_name(objects, &dictionary, "BaseEncoding")?;
                let valid_base = base_name.is_some_and(|name| encoding::instance(&name).is_some());
                let built_in = if !valid_base && symbolic == Some(true) {
                    Some(from_font(self)?)
                } else {
                    None
                };
                let non_symbolic = !symbolic.unwrap_or(false);
                let built_in = built_in.as_ref().map(SimpleEncoding::encoding);
                SimpleEncoding::Dictionary(DictionaryEncoding::new(
                    &dictionary,
                    objects,
                    non_symbolic,
                    built_in,
                )?)
            }
            _ => from_font(self)?,
        };
        self.encoding = Some(encoding);
        self.zapf_dingbats_list =
            base.name.as_deref().and_then(mapped_font_name) == Some("ZapfDingbats");
        Ok(())
    }

    /// `PDSimpleFont.isStandard14()`: not when a difference renames a code
    /// of the base encoding (no base throws `NullPointerException`); then
    /// `PDFont.isStandard14()`.
    pub(crate) fn is_standard14(&self, base: &Base, embedded: bool) -> PdfResult<bool> {
        if let Some(SimpleEncoding::Dictionary(dictionary)) = &self.encoding
            && !dictionary.differences().is_empty()
        {
            let Some(base_encoding) = dictionary.base_encoding() else {
                return Err(PdfError::Runtime(
                    "NullPointerException: no base encoding".to_owned(),
                ));
            };
            if dictionary
                .differences()
                .iter()
                .any(|(code, name)| base_encoding.name(*code) != name)
            {
                return Ok(false);
            }
        }
        Ok(!embedded && base.name.as_deref().is_some_and(contains_name))
    }

    /// `PDSimpleFont.isSymbolic()` (cached), over `isFontSymbolic`.
    pub(crate) fn is_symbolic(&mut self, base: &Base, subclass: Subclass) -> PdfResult<bool> {
        if let Some(symbolic) = self.symbolic {
            return Ok(symbolic);
        }
        let symbolic = self.is_font_symbolic(base, subclass)?.unwrap_or(true);
        self.symbolic = Some(symbolic);
        Ok(symbolic)
    }

    /// `PDSimpleFont.isFontSymbolic`.
    fn is_font_symbolic(&self, base: &Base, subclass: Subclass) -> PdfResult<Option<bool>> {
        if let Some(flag) = symbolic_flag(base)? {
            return Ok(Some(flag));
        }
        if self.is_standard14(base, subclass.embedded)? {
            let mapped = base.name.as_deref().and_then(mapped_font_name);
            return Ok(Some(matches!(mapped, Some("Symbol" | "ZapfDingbats"))));
        }
        let Some(encoding) = &self.encoding else {
            if subclass.true_type {
                return Ok(Some(true));
            }
            return Err(PdfError::Runtime(
                "IllegalStateException: PDFBox bug: encoding should not be null!".to_owned(),
            ));
        };
        if encoding.kind() != EncodingKind::Other {
            return Ok(Some(false));
        }
        let SimpleEncoding::Dictionary(dictionary) = encoding else {
            return Ok(None);
        };
        let latin = |name: &str| {
            win_ansi_encoding().contains_name(name)
                && mac_roman_encoding().contains_name(name)
                && standard_encoding().contains_name(name)
        };
        Ok(Some(
            dictionary
                .differences()
                .values()
                .any(|name| name != ".notdef" && !latin(name)),
        ))
    }

    /// `getGlyphList()`.
    pub(crate) fn glyph_list(&self) -> &'static GlyphList {
        self.unicode_glyph_list(false)
    }

    /// The glyph list `toUnicode(code, custom)` reads names with.
    fn unicode_glyph_list(&self, legacy: bool) -> &'static GlyphList {
        if self.zapf_dingbats_list {
            zapf_dingbats()
        } else if legacy {
            text_extraction_glyph_list()
        } else {
            adobe_glyph_list()
        }
    }

    /// `PDSimpleFont.toUnicode(code, customGlyphList)`: `ToUnicode`, else
    /// the glyph name through the font's list (or the custom one in place
    /// of the Adobe list).
    pub(crate) fn to_unicode(
        &self,
        base: &Base,
        code: i32,
        legacy: bool,
    ) -> PdfResult<Option<Vec<u16>>> {
        if let Some(unicode) = base.to_unicode(code)? {
            return Ok(Some(unicode));
        }
        let list = self.unicode_glyph_list(legacy);
        Ok(self
            .encoding
            .as_ref()
            .and_then(|encoding| list.to_unicode(encoding.encoding().name(code)))
            .map(|text| units(&text)))
    }

    /// `PDSimpleFont.getStandard14Width(code)`.
    pub(crate) fn standard14_width(&self, base: &Base, code: i32) -> PdfResult<f32> {
        let Some(metrics) = base.afm else {
            return Err(PdfError::Runtime(
                "IllegalStateException: No AFM".to_owned(),
            ));
        };
        Ok(match self.encoding_name(code)? {
            ".notdef" => 250.0,
            "nbspace" => metrics.character_width("space"),
            "sfthyphen" => metrics.character_width("hyphen"),
            name => metrics.character_width(name),
        })
    }

    /// `getEncoding().getName(code)`: `NullPointerException` without one.
    pub(crate) fn encoding_name(&self, code: i32) -> PdfResult<&str> {
        match &self.encoding {
            Some(encoding) => Ok(encoding.encoding().name(code)),
            None => Err(PdfError::Runtime(
                "NullPointerException: no encoding".to_owned(),
            )),
        }
    }

    /// `encoding.contains(name)` then `getNameToCodeMap().get(name)`: the
    /// code a name encodes as, `None` when the encoding lacks it.
    pub(crate) fn code_of(&self, name: &str) -> PdfResult<Option<i32>> {
        let Some(encoding) = &self.encoding else {
            return Err(PdfError::Runtime(
                "NullPointerException: no encoding".to_owned(),
            ));
        };
        let encoding = encoding.encoding();
        if !encoding.contains_name(name) {
            return Ok(None);
        }
        Ok(encoding.name_to_code_map().get(name).copied())
    }
}

/// `getSymbolicFlag()`: the descriptor's flag, `null` without one.
pub(crate) fn symbolic_flag(base: &Base) -> PdfResult<Option<bool>> {
    base.descriptor
        .as_ref()
        .map(super::Descriptor::is_symbolic)
        .transpose()
}

/// The `Widths` / `MissingWidth` part of `PDFont.getWidth`: `None` when
/// it does not answer.
pub(crate) fn explicit_width(base: &Base, code: i32) -> PdfResult<Option<f32>> {
    if !(base.has_widths.clone()? || base.has_missing_width) {
        return Ok(None);
    }
    let first = base.first_char.clone()?;
    let last = base.last_char.clone()?;
    let widths = base.widths.clone()?;
    let index = code.wrapping_sub(first);
    let size = i32::try_from(widths.len()).unwrap_or(i32::MAX);
    if size > 0 && code >= first && code <= last && index < size {
        let width = usize::try_from(index)
            .ok()
            .and_then(|index| widths.get(index))
            .ok_or_else(|| {
                PdfError::Runtime(format!(
                    "IndexOutOfBoundsException: Index {index} out of bounds for length {size}"
                ))
            })?;
        return Ok(Some(width.unwrap_or(0.0)));
    }
    match &base.descriptor {
        Some(descriptor) => Ok(Some(descriptor.missing_width()?)),
        None => Ok(None),
    }
}
