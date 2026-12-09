//! `FontMapperImpl` over the image's `FileSystemFontProvider`: the font
//! `PDFBox` uses for a font that is not embedded.
//!
//! The provider scans `~/.fonts`, `/usr/local/fonts`,
//! `/usr/local/share/fonts`, `/usr/share/fonts`, `/usr/X11R6/lib/X11/fonts`
//! and `/usr/share/X11/fonts`; in the pinned image only
//! `/usr/share/fonts/truetype/dejavu` holds fonts: eight `DejaVu`
//! TrueType files with distinct PostScript names. The last resort is the
//! `LiberationSans-Regular.ttf` `PDFBox` bundles. `system/` holds, for each,
//! the tables the port reads, and `system/catalog.txt` the provider's
//! `FontInfo` list, both written in the image by
//! `tests/fixtures/tika/generator/PdfFontSubstitutes.java`.
//!
//! Which font a lookup picks does not depend on the order the provider
//! lists its fonts (the scan's directory order, or the `.pdfbox.cache` a
//! previous run wrote), because no two fonts share a name and no font
//! matches a CJK character collection, the only place the order counts
//! (`getFontMatches`' priority queue). A collection match would be scored
//! by PANOSE and weight; the port refuses it, and the catalog test checks
//! that the image has none.

use std::collections::HashMap;
use std::ops::Deref;
use std::sync::OnceLock;

use super::descriptor::Descriptor;
use super::ttf::{self, TrueTypeFont};
use super::values::name_as_string;
use crate::tika::pdf::cos::{Dictionary, Objects, PdfError, PdfResult};
use crate::tika::pdf::font_data::afm::{mapped_font_name, names};

/// `FontFormat`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Format {
    /// `TTF`.
    TrueType,
    /// `OTF`.
    OpenType,
    /// `PFB`.
    Type1,
}

/// One of the fonts `FontMapperImpl` can pick: a provider `FontInfo` or
/// the last resort.
pub(crate) struct SystemFont {
    /// `FontInfo.getPostScriptName()` (also the program's `getName()`).
    post_script_name: &'static str,
    /// `FontInfo.getFormat()`.
    format: Format,
    /// `FontInfo.getCodePageRange()`: `ulCodePageRange2 << 32 |
    /// ulCodePageRange1` from `OS/2`.
    code_page_range: u64,
    /// The tables the port reads.
    data: &'static [u8],
    /// The parsed program.
    program: OnceLock<PdfResult<TrueTypeFont>>,
}

/// A font of the image: its PostScript name, `OS/2` code page ranges
/// (1, 2) and data.
macro_rules! system_font {
    ($name:literal, $range1:literal, $range2:literal) => {
        SystemFont {
            post_script_name: $name,
            format: Format::TrueType,
            code_page_range: ($range2 << 32) | $range1,
            data: include_bytes!(concat!("system/", $name, ".sfnt")),
            program: OnceLock::new(),
        }
    };
}

/// The provider's `FontInfo` list (`system/catalog.txt`), in its order.
static FONTS: [SystemFont; 8] = [
    system_font!("DejaVuSans-Bold", 0x6000_01ff_u64, 0xffff_0000_u64),
    system_font!("DejaVuSans", 0x6000_01ff_u64, 0xdfff_0000_u64),
    system_font!("DejaVuSansMono-Bold", 0x6000_01df_u64, 0xffdf_0000_u64),
    system_font!(
        "DejaVuSansMono-BoldOblique",
        0x6000_019f_u64,
        0xdfd7_0000_u64
    ),
    system_font!("DejaVuSansMono-Oblique", 0x6000_019f_u64, 0xdfd7_0000_u64),
    system_font!("DejaVuSansMono", 0x6000_01df_u64, 0xffdf_0000_u64),
    system_font!("DejaVuSerif-Bold", 0x6000_009f_u64, 0xdfd7_0000_u64),
    system_font!("DejaVuSerif", 0x6000_009f_u64, 0xdfd7_0000_u64),
];

/// `lastResortFont`: `LiberationSans-Regular.ttf`.
static LAST_RESORT: SystemFont = system_font!("LiberationSans", 0_u64, 0_u64);

/// `substitutes` for the standard 14 fonts, keys lower case, in priority
/// order.
const SUBSTITUTES: &[(&str, &[&str])] = &[
    (
        "courier",
        &[
            "CourierNew",
            "CourierNewPSMT",
            "LiberationMono",
            "NimbusMonL-Regu",
        ],
    ),
    (
        "courier-bold",
        &[
            "CourierNewPS-BoldMT",
            "CourierNew-Bold",
            "LiberationMono-Bold",
            "NimbusMonL-Bold",
        ],
    ),
    (
        "courier-oblique",
        &[
            "CourierNewPS-ItalicMT",
            "CourierNew-Italic",
            "LiberationMono-Italic",
            "NimbusMonL-ReguObli",
        ],
    ),
    (
        "courier-boldoblique",
        &[
            "CourierNewPS-BoldItalicMT",
            "CourierNew-BoldItalic",
            "LiberationMono-BoldItalic",
            "NimbusMonL-BoldObli",
        ],
    ),
    (
        "helvetica",
        &["ArialMT", "Arial", "LiberationSans", "NimbusSanL-Regu"],
    ),
    (
        "helvetica-bold",
        &[
            "Arial-BoldMT",
            "Arial-Bold",
            "LiberationSans-Bold",
            "NimbusSanL-Bold",
        ],
    ),
    (
        "helvetica-oblique",
        &[
            "Arial-ItalicMT",
            "Arial-Italic",
            "Helvetica-Italic",
            "LiberationSans-Italic",
            "NimbusSanL-ReguItal",
        ],
    ),
    (
        "helvetica-boldoblique",
        &[
            "Arial-BoldItalicMT",
            "Helvetica-BoldItalic",
            "LiberationSans-BoldItalic",
            "NimbusSanL-BoldItal",
        ],
    ),
    (
        "times-roman",
        &[
            "TimesNewRomanPSMT",
            "TimesNewRoman",
            "TimesNewRomanPS",
            "LiberationSerif",
            "NimbusRomNo9L-Regu",
        ],
    ),
    (
        "times-bold",
        &[
            "TimesNewRomanPS-BoldMT",
            "TimesNewRomanPS-Bold",
            "TimesNewRoman-Bold",
            "LiberationSerif-Bold",
            "NimbusRomNo9L-Medi",
        ],
    ),
    (
        "times-italic",
        &[
            "TimesNewRomanPS-ItalicMT",
            "TimesNewRomanPS-Italic",
            "TimesNewRoman-Italic",
            "LiberationSerif-Italic",
            "NimbusRomNo9L-ReguItal",
        ],
    ),
    (
        "times-bolditalic",
        &[
            "TimesNewRomanPS-BoldItalicMT",
            "TimesNewRomanPS-BoldItalic",
            "TimesNewRoman-BoldItalic",
            "LiberationSerif-BoldItalic",
            "NimbusRomNo9L-MediItal",
        ],
    ),
    ("symbol", &["Symbol", "SymbolMT", "StandardSymL"]),
    (
        "zapfdingbats",
        &[
            "ZapfDingbatsITCbyBT-Regular",
            "ZapfDingbatsITC",
            "Dingbats",
            "MS-Gothic",
            "DejaVuSans",
        ],
    ),
];

/// `PDFontDescriptor.FLAG_FIXED_PITCH`.
const FLAG_FIXED_PITCH: i32 = 1;
/// `PDFontDescriptor.FLAG_SERIF`.
const FLAG_SERIF: i32 = 2;
/// `PDFontDescriptor.FLAG_ITALIC`.
const FLAG_ITALIC: i32 = 64;

/// A font the mapper picked: its program and `getName()`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Mapping {
    /// The program.
    font: &'static TrueTypeFont,
    /// `getName()`: the `name` table's PostScript name.
    pub(crate) name: &'static str,
}

/// A TrueType program: embedded, or the substitute the mapper picked.
#[derive(Debug)]
pub(crate) enum Program {
    /// Read from the PDF.
    Embedded(Box<TrueTypeFont>),
    /// One of the image's fonts.
    System(Mapping),
}

impl Deref for Program {
    type Target = TrueTypeFont;

    fn deref(&self) -> &TrueTypeFont {
        match self {
            Self::Embedded(font) => font,
            Self::System(mapping) => mapping.font,
        }
    }
}

impl Program {
    /// Whether the program was read from the PDF.
    pub(crate) fn is_embedded(&self) -> bool {
        matches!(self, Self::Embedded(_))
    }
}

impl Mapping {
    /// The program.
    pub(crate) fn font(&self) -> &'static TrueTypeFont {
        self.font
    }
}

/// `UniUtil.getUniNameOfCodePoint`: `uni` and at least four upper-case
/// hex digits.
pub(crate) fn uni_name(code_point: u32) -> String {
    format!("uni{code_point:04X}")
}

pub(crate) use super::affine::transformed_width;

impl SystemFont {
    /// `info.getFont()`: the parsed program.
    fn mapping(&'static self) -> PdfResult<Mapping> {
        let font = self
            .program
            .get_or_init(|| ttf::parse_system(self.data))
            .as_ref()
            .map_err(Clone::clone)?;
        Ok(Mapping {
            font,
            name: self.post_script_name,
        })
    }
}

/// `fontInfoByName`: each font under its PostScript name and that name
/// without hyphens, lower case (a later font replaces an earlier one).
fn fonts_by_name() -> &'static HashMap<String, &'static SystemFont> {
    static MAP: OnceLock<HashMap<String, &'static SystemFont>> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut map = HashMap::new();
        for font in &FONTS {
            for name in [
                font.post_script_name.to_owned(),
                font.post_script_name.replace('-', ""),
            ] {
                map.insert(name.to_lowercase(), font);
            }
        }
        map
    })
}

/// The `substitutes` map once the constructor has run: the standard 14
/// fonts' lists, then each other `Standard14Fonts` name (an alias) with
/// a copy of its base font's list.
fn substitute_map() -> &'static HashMap<String, Vec<&'static str>> {
    static MAP: OnceLock<HashMap<String, Vec<&'static str>>> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut map: HashMap<String, Vec<&'static str>> = SUBSTITUTES
            .iter()
            .map(|(name, list)| ((*name).to_owned(), list.to_vec()))
            .collect();
        for alias in names() {
            if map.contains_key(&substitute_key(alias)) {
                continue;
            }
            let mapped = mapped_font_name(alias).unwrap_or(alias).to_lowercase();
            let list = map.get(&mapped).cloned().unwrap_or_default();
            map.insert(alias.to_lowercase(), list);
        }
        map
    })
}

/// `getSubstitutes`' key: spaces removed, lower case.
fn substitute_key(name: &str) -> String {
    name.replace(' ', "").to_lowercase()
}

/// `getSubstitutes(postScriptName)`.
fn substitutes(name: &str) -> &'static [&'static str] {
    substitute_map()
        .get(&substitute_key(name))
        .map_or(&[], Vec::as_slice)
}

/// `getFont(format, postScriptName)`: after a subset tag, by lower-case
/// name, of the format.
fn get_font(format: Format, name: &str) -> Option<&'static SystemFont> {
    let name = name.find('+').map_or(name, |index| &name[index + 1..]);
    fonts_by_name()
        .get(&name.to_lowercase())
        .copied()
        .filter(|font| font.format == format)
}

/// `findFont(format, postScriptName)`.
fn find_font(format: Format, name: Option<&str>) -> Option<&'static SystemFont> {
    let name = name?;
    if let Some(font) = get_font(format, name)
        .or_else(|| get_font(format, &name.replace('-', "")))
        .or_else(|| {
            substitutes(name)
                .iter()
                .find_map(|substitute| get_font(format, substitute))
        })
        .or_else(|| get_font(format, &name.replace(',', "-")))
    {
        return Some(font);
    }
    let mut name = name;
    if let Some(index) = name.find(',') {
        name = &name[..index];
        if let Some(font) = get_font(format, name) {
            return Some(font);
        }
    }
    get_font(format, &format!("{name}-Regular"))
}

/// `findFontBoxFont(postScriptName)`: PFB, then TTF, then OTF.
fn find_font_box_font(name: Option<&str>) -> Option<&'static SystemFont> {
    find_font(Format::Type1, name)
        .or_else(|| find_font(Format::TrueType, name))
        .or_else(|| find_font(Format::OpenType, name))
}

/// `getFallbackFontName(fontDescriptor)`: a standard 14 name for the
/// descriptor's style (`Times-Roman` without one).
fn fallback_font_name(descriptor: Option<&Descriptor>) -> PdfResult<String> {
    let Some(descriptor) = descriptor else {
        return Ok("Times-Roman".to_owned());
    };
    let bold = descriptor.font_name()?.is_some_and(|name| {
        let lower = name.to_lowercase();
        lower.contains("bold") || lower.contains("black") || lower.contains("heavy")
    });
    let flags = descriptor.flags()?;
    let italic = flags & FLAG_ITALIC != 0;
    let (family, bold_italic, bold_only, italic_only, plain) = if flags & FLAG_FIXED_PITCH != 0 {
        ("Courier", "-BoldOblique", "-Bold", "-Oblique", "")
    } else if flags & FLAG_SERIF != 0 {
        ("Times", "-BoldItalic", "-Bold", "-Italic", "-Roman")
    } else {
        ("Helvetica", "-BoldOblique", "-Bold", "-Oblique", "")
    };
    let style = match (bold, italic) {
        (true, true) => bold_italic,
        (true, false) => bold_only,
        (false, true) => italic_only,
        (false, false) => plain,
    };
    Ok(format!("{family}{style}"))
}

/// The font found by name, else the one for the fallback name, else the
/// last resort.
fn with_fallback(
    find: fn(Option<&str>) -> Option<&'static SystemFont>,
    base_font: Option<&str>,
    descriptor: Option<&Descriptor>,
) -> PdfResult<Mapping> {
    if let Some(font) = find(base_font) {
        return font.mapping();
    }
    let fallback = fallback_font_name(descriptor)?;
    find(Some(&fallback)).unwrap_or(&LAST_RESORT).mapping()
}

/// `getTrueTypeFont(baseFont, fontDescriptor)`.
pub(crate) fn true_type_font(
    base_font: Option<&str>,
    descriptor: Option<&Descriptor>,
) -> PdfResult<Mapping> {
    with_fallback(
        |name| find_font(Format::TrueType, name),
        base_font,
        descriptor,
    )
}

/// `getFontBoxFont(baseFont, fontDescriptor)`.
pub(crate) fn font_box_font(
    base_font: Option<&str>,
    descriptor: Option<&Descriptor>,
) -> PdfResult<Mapping> {
    with_fallback(find_font_box_font, base_font, descriptor)
}

/// `getCIDFont(baseFont, fontDescriptor, cidSystemInfo)`: a font by name
/// (an OpenType one would be a CFF font, unsupported), else for one of
/// the four CJK collections the best font of the collection, else the
/// last resort. `system_info` is the `CIDSystemInfo` dictionary.
pub(crate) fn cid_font(
    base_font: Option<&str>,
    objects: &Objects,
    system_info: Option<&Dictionary>,
) -> PdfResult<Mapping> {
    if find_font(Format::OpenType, base_font).is_some() {
        return Err(PdfError::Unsupported(
            "a CFF OpenType substitute for a CID font".to_owned(),
        ));
    }
    if let Some(font) = find_font(Format::TrueType, base_font) {
        return font.mapping();
    }
    if let Some(info) = system_info {
        let registry = name_as_string(objects, info, "Registry")?;
        let collection = format!(
            "{}-{}",
            registry.as_deref().unwrap_or("null"),
            name_as_string(objects, info, "Ordering")?
                .as_deref()
                .unwrap_or("null")
        );
        if matches!(
            collection.as_str(),
            "Adobe-GB1" | "Adobe-CNS1" | "Adobe-Japan1" | "Adobe-Korea1"
        ) {
            let ordering = collection.trim_start_matches("Adobe-");
            if FONTS
                .iter()
                .any(|font| is_char_set_match(ordering, font.code_page_range))
            {
                return Err(PdfError::Unsupported(
                    "a CJK substitute scored by PANOSE".to_owned(),
                ));
            }
        }
    }
    LAST_RESORT.mapping()
}

/// `isCharSetMatch` for a font without a `CIDSystemInfo`: its code page
/// ranges cover the collection.
fn is_char_set_match(ordering: &str, code_page_range: u64) -> bool {
    const JIS_JAPAN: u64 = 1 << 17;
    const CHINESE_SIMPLIFIED: u64 = 1 << 18;
    const KOREAN_WANSUNG: u64 = 1 << 19;
    const CHINESE_TRADITIONAL: u64 = 1 << 20;
    const KOREAN_JOHAB: u64 = 1 << 21;
    let covers = |bit: u64| code_page_range & bit == bit;
    match ordering {
        "GB1" => covers(CHINESE_SIMPLIFIED),
        "CNS1" => covers(CHINESE_TRADITIONAL),
        "Japan1" => covers(JIS_JAPAN),
        "Korea1" => covers(KOREAN_WANSUNG) || covers(KOREAN_JOHAB),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{FONTS, LAST_RESORT, find_font, find_font_box_font, is_char_set_match};
    use crate::tika::pdf::font_data::afm::{mapped_font_name, names};

    /// The Rust catalog is the image's (`system/catalog.txt`), and every
    /// program parses.
    #[test]
    fn catalog_matches_the_image() {
        let catalog = include_str!("system/catalog.txt");
        let mut lines = catalog.lines();
        for font in &FONTS {
            let fields: Vec<&str> = lines.next().unwrap_or_default().split('|').collect();
            assert_eq!(fields[0], font.post_script_name);
            assert_eq!(fields[1], "TTF");
            assert_eq!(fields[2], "null");
            let range1 = u64::from_str_radix(fields[5], 16).unwrap_or_default();
            let range2 = u64::from_str_radix(fields[6], 16).unwrap_or_default();
            assert_eq!(font.code_page_range, range2 << 32 | range1);
            assert_eq!(fields[9], font.post_script_name);
            assert!(font.mapping().is_ok());
            for ordering in ["GB1", "CNS1", "Japan1", "Korea1"] {
                assert!(!is_char_set_match(ordering, font.code_page_range));
            }
        }
        assert_eq!(lines.next(), Some("last resort|LiberationSans"));
        assert!(LAST_RESORT.mapping().is_ok());
    }

    /// No two `Standard14Fonts` names differ only in case with different
    /// base fonts, so the order the constructor adds them in is moot.
    #[test]
    fn aliases_do_not_collide() {
        let mut seen: HashMap<String, &str> = HashMap::new();
        for name in names() {
            let mapped = mapped_font_name(name).unwrap_or(name);
            let previous = seen.insert(name.to_lowercase(), mapped);
            assert!(previous.is_none_or(|previous| previous == mapped), "{name}");
            assert!(!name.contains(' '));
        }
    }

    #[test]
    fn lookups() {
        let name = |found: Option<&super::SystemFont>| found.map(|font| font.post_script_name);
        assert_eq!(
            name(find_font_box_font(Some("ZapfDingbats"))),
            Some("DejaVuSans")
        );
        assert_eq!(
            name(find_font_box_font(Some("ABCDEF+dejavusans-bold"))),
            Some("DejaVuSans-Bold")
        );
        assert_eq!(
            name(find_font_box_font(Some("DejaVuSansMono,Bold"))),
            Some("DejaVuSansMono-Bold")
        );
        assert_eq!(
            name(find_font_box_font(Some("DejaVuSerif,Italic"))),
            Some("DejaVuSerif")
        );
        assert_eq!(name(find_font_box_font(Some("Helvetica"))), None);
        assert_eq!(
            name(find_font(super::Format::Type1, Some("DejaVuSans"))),
            None
        );
    }
}
