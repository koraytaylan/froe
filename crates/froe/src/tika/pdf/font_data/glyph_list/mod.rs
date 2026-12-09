//! `PDFBox` 2.0.35's `GlyphList`: PostScript glyph names to Unicode.
//!
//! The three lists are the files `PDFBox` ships, byte for byte (but two
//! comment lines of `additional.txt` lose a trailing space)
//! (`org/apache/pdfbox/resources/glyphlist/`, copied from the image's
//! `pdfbox-2.0.35.jar` by `tests/fixtures/tika/generator/PdfFontDataTables.java`):
//! the Adobe Glyph List, Zapf Dingbats' own list, and `additional.txt`,
//! which `LegacyPDFStreamEngine` (and so `PDFTextStripper`) lays over the
//! Adobe list for text extraction. The reverse maps (`codePointToName`,
//! `sequenceToName`) serve only to encode text and are not kept.

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::OnceLock;

use super::unicode::hex_digit;

/// `glyphlist.txt`, the Adobe Glyph List.
const ADOBE: &str = include_str!("glyphlist.txt");
/// `zapfdingbats.txt`.
const ZAPF_DINGBATS: &str = include_str!("zapfdingbats.txt");
/// `additional.txt`.
const ADDITIONAL: &str = include_str!("additional.txt");

/// A glyph list: name → Unicode string.
#[derive(Debug)]
pub(crate) struct GlyphList {
    /// `nameToUnicode`.
    name_to_unicode: HashMap<String, String>,
}

/// `GlyphList.getAdobeGlyphList()`.
pub(crate) fn adobe_glyph_list() -> &'static GlyphList {
    static LIST: OnceLock<GlyphList> = OnceLock::new();
    LIST.get_or_init(|| GlyphList::load(None, ADOBE))
}

/// `GlyphList.getZapfDingbats()`.
pub(crate) fn zapf_dingbats() -> &'static GlyphList {
    static LIST: OnceLock<GlyphList> = OnceLock::new();
    LIST.get_or_init(|| GlyphList::load(None, ZAPF_DINGBATS))
}

/// `LegacyPDFStreamEngine.GLYPHLIST`: the Adobe list with `additional.txt`
/// loaded over it (`new GlyphList(getAdobeGlyphList(), input)`), the list
/// `PDFTextStripper` hands `PDSimpleFont.toUnicode(code, glyphList)`.
pub(crate) fn text_extraction_glyph_list() -> &'static GlyphList {
    static LIST: OnceLock<GlyphList> = OnceLock::new();
    LIST.get_or_init(|| GlyphList::load(Some(adobe_glyph_list()), ADDITIONAL))
}

impl GlyphList {
    /// `loadList`: every line not starting with `#` is `name;hex[ hex…]`,
    /// a later line replacing an earlier one's name. (The shipped files
    /// are well-formed; the generator's vectors check the result.)
    fn load(base: Option<&GlyphList>, text: &str) -> Self {
        let mut name_to_unicode =
            base.map_or_else(HashMap::new, |base| base.name_to_unicode.clone());
        for line in text.lines() {
            if line.starts_with('#') {
                continue;
            }
            let mut parts = line.split(';');
            let (Some(name), Some(codes)) = (parts.next(), parts.next()) else {
                continue;
            };
            let unicode: String = codes
                .split(' ')
                .filter_map(|hex| u32::from_str_radix(hex, 16).ok().and_then(char::from_u32))
                .collect();
            name_to_unicode.insert(name.to_owned(), unicode);
        }
        Self { name_to_unicode }
    }

    /// `toUnicode(name)`: the list's entry; else, for a name with a `.`
    /// past its first character, the part before the first `.`; else
    /// `uniXXXX` (7 units) or `uXXXX` (5 units), the four units after the
    /// prefix read by `Integer.parseInt(s, 16)` (a leading sign and any
    /// Unicode hex digit included) and cast to a `char`, surrogates
    /// (0xD800–0xDFFF) refused.
    pub(crate) fn to_unicode(&self, name: &str) -> Option<String> {
        if let Some(unicode) = self.name_to_unicode.get(name) {
            return Some(unicode.clone());
        }
        if let Some(dot) = name.find('.')
            && dot > 0
        {
            return self.to_unicode(&name[..dot]);
        }
        let units: Vec<u16> = name.encode_utf16().collect();
        let digits = match units.len() {
            7 if name.starts_with("uni") => &units[3..],
            5 if name.starts_with('u') => &units[1..],
            _ => return None,
        };
        let code_point = parse_hex_int(digits)?;
        if code_point > 0xD7FF && code_point < 0xE000 {
            return None;
        }
        // `(char) codePoint`: a negative value wraps into U+F001–U+FFFF.
        char::from_u32(u32::from(code_point as u16)).map(String::from)
    }
}

/// `Integer.parseInt(s, 16)` of four UTF-16 units: an optional `+`/`-`
/// then `Character.digit(char, 16)` digits; `None` for a
/// `NumberFormatException`.
fn parse_hex_int(units: &[u16]) -> Option<i32> {
    let (negative, digits) = match units.first() {
        Some(0x2D) => (true, &units[1..]),
        Some(0x2B) => (false, &units[1..]),
        _ => (false, units),
    };
    if digits.is_empty() {
        return None;
    }
    let mut value = 0i32;
    for unit in digits {
        value = value * 16 + i32::from(hex_digit(*unit)?);
    }
    Some(if negative { -value } else { value })
}
