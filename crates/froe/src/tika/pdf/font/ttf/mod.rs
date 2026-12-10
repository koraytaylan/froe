//! `FontBox` 2.0.35's TrueType parser (`org.apache.fontbox.ttf`), as far as
//! `PDFBox`'s fonts read an embedded program: `TTFParser.parse` and
//! `OTFParser.parse` with `isEmbedded` true, which read every table the
//! directory lists (in `HashMap` order, each pulling in the tables it
//! depends on) and fail the whole font on any table's exception; then the
//! `TrueTypeFont` accessors `PDTrueTypeFont` and `PDCIDFontType2` call.
//!
//! A table whose contents the port does not need is still read, for its
//! exceptions; an OpenType font's `CFF ` table is parsed by
//! [`cff`](super::cff).

mod cmap;
mod gsub;
mod names;
mod stream;
mod tables;

use std::collections::HashMap;

pub(crate) use cmap::CmapSubtable;
use stream::DataStream;
pub(crate) use tables::Header;

use super::cff::CffFont;
use super::java::int_to_float;
use crate::java_hash::JavaHashSet;
use crate::tika::pdf::cos::{PdfError, PdfResult};

/// `CmapTable.PLATFORM_UNICODE`.
pub(crate) const PLATFORM_UNICODE: i32 = 0;
/// `CmapTable.PLATFORM_MACINTOSH`.
pub(crate) const PLATFORM_MACINTOSH: i32 = 1;
/// `CmapTable.PLATFORM_WINDOWS`.
pub(crate) const PLATFORM_WINDOWS: i32 = 3;

/// `Float.intBitsToFloat(0x469EA8A9)`: the version `OTTO` reads as.
const OPEN_TYPE_VERSION_BITS: u32 = 0x469E_A8A9;

/// A parsed TrueType (or OpenType) font program.
#[derive(Debug, Default)]
pub(crate) struct TrueTypeFont {
    /// Whether `OTFParser` read it (an `OpenTypeFont`).
    open_type: bool,
    /// `OpenTypeFont.isPostScript`.
    post_script: bool,
    /// `head`.
    header: Option<Header>,
    /// `maxp`'s `numGlyphs`, when there is a `maxp`.
    maximum_profile_glyphs: Option<i32>,
    /// `getNumberOfGlyphs`' cache (-1 until asked).
    number_of_glyphs: i32,
    /// `hmtx`'s advance widths, when there is an `hmtx`.
    advance_widths: Option<Vec<i32>>,
    /// `post`'s glyph names (`None` without a `post` or names).
    glyph_names: Option<Vec<Option<String>>>,
    /// `cmap`'s subtables, when there is a `cmap`.
    cmaps: Option<Vec<CmapSubtable>>,
    /// `readPostScriptNames`: name → glyph, the last glyph of a name.
    post_script_names: Option<HashMap<String, i32>>,
}

/// A table directory entry.
#[derive(Clone, Copy, Debug)]
struct Record {
    /// The table's offset.
    offset: i64,
    /// The table's length.
    length: i64,
    /// Whether its `read` has run (`TTFTable.initialized`; a table with
    /// no reader never sets it).
    read: bool,
}

/// `TTFParser.parse` in progress: the program, its directory and the
/// font being filled.
pub(super) struct Loader<'a> {
    /// The program.
    data: &'a [u8],
    /// The tables, by tag.
    directory: HashMap<String, Record>,
    /// The font.
    font: TrueTypeFont,
    /// `hhea`'s `numberOfHMetrics`, once read.
    horizontal_metrics_count: Option<i32>,
    /// `vhea`'s `numberOfVMetrics`, once read.
    vertical_metrics_count: Option<i32>,
}

/// `TTFParser(true).parse` (`open_type` false) or `OTFParser(true).parse`.
pub(crate) fn parse(data: &[u8], open_type: bool) -> PdfResult<TrueTypeFont> {
    parse_tables(data, open_type, true)
}

/// `TTFParser(false, true).parse` of one of the image's fonts, from the
/// tables the port ships of it (`cmap`, `head`, `hhea`, `hmtx`, `maxp`,
/// `post`, byte for byte): the same reads, without the check for the
/// outline tables left out.
pub(crate) fn parse_system(data: &[u8]) -> PdfResult<TrueTypeFont> {
    parse_tables(data, false, false)
}

/// Reads the directory and every table; `check` runs the check for the
/// mandatory tables.
fn parse_tables(data: &[u8], open_type: bool, check: bool) -> PdfResult<TrueTypeFont> {
    let mut stream = DataStream::new(data);
    let version = stream.read_32_fixed()?;
    let count = stream.read_unsigned_short()?;
    for _ in 0..3 {
        stream.read_unsigned_short()?;
    }
    let mut order = JavaHashSet::new();
    let mut directory = HashMap::new();
    for _ in 0..count {
        let tag: String = stream
            .read_bytes(4)?
            .iter()
            .map(|&byte| char::from(byte))
            .collect();
        stream.read_unsigned_int()?;
        let offset = stream.read_unsigned_int()?;
        let length = stream.read_unsigned_int()?;
        if length == 0 && tag != "glyf" || offset + length > stream.size() {
            continue;
        }
        order.insert(tag.clone());
        directory.insert(
            tag,
            Record {
                offset,
                length,
                read: false,
            },
        );
    }
    let font = TrueTypeFont {
        open_type,
        post_script: open_type && version.to_bits() == OPEN_TYPE_VERSION_BITS,
        number_of_glyphs: -1,
        ..TrueTypeFont::default()
    };
    let mut loader = Loader {
        data,
        directory,
        font,
        horizontal_metrics_count: None,
        vertical_metrics_count: None,
    };
    let tags: Vec<String> = order.iter().map(str::to_owned).collect();
    for tag in &tags {
        loader.read_table(tag)?;
    }
    if check {
        loader.check_mandatory_tables()?;
    }
    let mut font = loader.font;
    font.post_script_names = font.glyph_names.as_ref().map(|names| {
        let mut map = HashMap::new();
        for (glyph, name) in names.iter().enumerate() {
            if let Some(name) = name {
                map.insert(name.clone(), glyph as i32);
            }
        }
        map
    });
    Ok(font)
}

impl<'a> Loader<'a> {
    /// A stream at the table's offset.
    fn stream(&self, tag: &str) -> DataStream<'a> {
        let mut stream = DataStream::new(self.data);
        let offset = self.offset(tag);
        // An offset in the directory is within the program.
        let _ = stream.seek(offset);
        stream
    }

    /// The table's offset.
    fn offset(&self, tag: &str) -> i64 {
        self.directory.get(tag).map_or(0, |record| record.offset)
    }

    /// The table's length.
    fn length(&self, tag: &str) -> i64 {
        self.directory.get(tag).map_or(0, |record| record.length)
    }

    /// `getTable`: whether the table exists, reading it first if needed.
    fn table(&mut self, tag: &str) -> PdfResult<bool> {
        let Some(record) = self.directory.get(tag) else {
            return Ok(false);
        };
        if !record.read {
            self.read_table(tag)?;
        }
        Ok(true)
    }

    /// `getNumberOfGlyphs`.
    fn number_of_glyphs(&mut self) -> PdfResult<i32> {
        if self.font.number_of_glyphs == -1 {
            self.table("maxp")?;
            self.font.number_of_glyphs = self.font.maximum_profile_glyphs.unwrap_or(0);
        }
        Ok(self.font.number_of_glyphs)
    }

    /// `getHeader`.
    fn header(&mut self) -> PdfResult<Option<Header>> {
        self.table("head")?;
        Ok(self.font.header)
    }

    /// `getHorizontalHeader`: its `numberOfHMetrics`.
    fn horizontal_header(&mut self) -> PdfResult<Option<i32>> {
        self.table("hhea")?;
        Ok(self.horizontal_metrics_count)
    }

    /// `getVerticalHeader`: its `numberOfVMetrics`.
    fn vertical_header(&mut self) -> PdfResult<Option<i32>> {
        self.table("vhea")?;
        Ok(self.vertical_metrics_count)
    }

    /// `getHorizontalMetrics`.
    fn horizontal_metrics(&mut self) -> PdfResult<bool> {
        self.table("hmtx")
    }

    /// `getIndexToLocation`.
    fn index_to_location(&mut self) -> PdfResult<bool> {
        self.table("loca")
    }

    /// `getMaximumProfile`.
    fn maximum_profile(&mut self) -> PdfResult<bool> {
        self.table("maxp")
    }

    /// `TrueTypeFont.readTable`: the table's `read`.
    fn read_table(&mut self, tag: &str) -> PdfResult<()> {
        if self.directory.get(tag).is_none_or(|record| record.read) {
            return Ok(());
        }
        let has_reader = self.read_known_table(tag)?;
        if has_reader && let Some(record) = self.directory.get_mut(tag) {
            record.read = true;
        }
        Ok(())
    }

    /// Runs the reader of a table `TTFParser` (or `OTFParser`) knows;
    /// false for a plain `TTFTable`, whose `read` does nothing.
    fn read_known_table(&mut self, tag: &str) -> PdfResult<bool> {
        match tag {
            "head" => self.font.header = Some(tables::read_header(&mut self.stream(tag))?),
            "hhea" => {
                self.horizontal_metrics_count =
                    Some(tables::read_metrics_header(&mut self.stream(tag))?);
            }
            "vhea" => {
                self.vertical_metrics_count =
                    Some(tables::read_metrics_header(&mut self.stream(tag))?);
            }
            "maxp" => {
                self.font.maximum_profile_glyphs =
                    Some(tables::read_maximum_profile(&mut self.stream(tag))?);
            }
            "hmtx" => self.font.advance_widths = Some(tables::read_horizontal_metrics(self)?),
            "vmtx" => tables::read_vertical_metrics(self)?,
            "loca" => tables::read_index_to_location(self)?,
            "glyf" => tables::read_glyph_table(self)?,
            "post" => self.font.glyph_names = tables::read_post_script(self)?,
            "name" => tables::read_naming(self)?,
            "OS/2" => tables::read_os2(&mut self.stream(tag))?,
            "kern" => tables::read_kerning(&mut self.stream(tag))?,
            "VORG" => tables::read_vertical_origin(&mut self.stream(tag))?,
            "cmap" => self.read_cmap()?,
            "GSUB" if !self.font.open_type => gsub::read_glyph_substitution(&mut self.stream(tag))?,
            "CFF " if self.font.open_type => {
                // `CFFTable.read`: the table's bytes, parsed by `CFFParser`
                // for its exceptions (only outlines read the program).
                let length = usize::try_from(self.length(tag)).unwrap_or(usize::MAX);
                let bytes = self.stream(tag).read_bytes(length)?;
                CffFont::parse(bytes)?;
            }
            // DSIG, the OpenType layout tables and unknown tags: no reader.
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// `CmapTable.read`.
    fn read_cmap(&mut self) -> PdfResult<()> {
        let offset = self.offset("cmap");
        let mut stream = self.stream("cmap");
        let mut count = || self.number_of_glyphs();
        let subtables = cmap::read_cmap(&mut stream, offset, &mut count)?;
        self.font.cmaps = Some(subtables);
        Ok(())
    }

    /// The end of `parseTables`: the tables an embedded font must have.
    fn check_mandatory_tables(&mut self) -> PdfResult<()> {
        let has = |tag: &str| self.directory.contains_key(tag);
        let post_script = if self.font.open_type {
            self.font.post_script || has("CFF ") || has("CFF2")
        } else {
            has("CFF ")
        };
        self.font.post_script = post_script && self.font.open_type;
        let missing = |what: &str| Err(PdfError::Io(format!("'{what}' table is mandatory")));
        if !has("head") {
            return missing("head");
        }
        if !has("hhea") {
            return missing("hhea");
        }
        if !has("maxp") {
            return missing("maxp");
        }
        if !post_script {
            if !has("loca") {
                return missing("loca");
            }
            if !has("glyf") {
                return missing("glyf");
            }
        } else if !self.font.open_type {
            return Err(PdfError::Io(
                "True Type fonts using CFF outlines are not supported".to_owned(),
            ));
        }
        if !has("hmtx") {
            return missing("hmtx");
        }
        Ok(())
    }
}

impl TrueTypeFont {
    /// `OpenTypeFont.isPostScript` (false for a plain `TrueTypeFont`).
    pub(crate) fn is_post_script(&self) -> bool {
        self.post_script
    }

    /// `getNumberOfGlyphs` after parsing.
    pub(crate) fn number_of_glyphs(&self) -> i32 {
        if self.number_of_glyphs == -1 {
            self.maximum_profile_glyphs.unwrap_or(0)
        } else {
            self.number_of_glyphs
        }
    }

    /// `getUnitsPerEm` (the parse guarantees a `head`).
    pub(crate) fn units_per_em(&self) -> i32 {
        self.header.map_or(0, |header| header.units_per_em)
    }

    /// `getAdvanceWidth`: Java's array index rules included.
    pub(crate) fn advance_width(&self, glyph: i32) -> PdfResult<i32> {
        let Some(widths) = &self.advance_widths else {
            return Ok(250);
        };
        let Some(&last) = widths.last() else {
            return Ok(250);
        };
        if glyph < widths.len() as i32 {
            usize::try_from(glyph)
                .ok()
                .and_then(|glyph| widths.get(glyph).copied())
                .ok_or_else(|| {
                    PdfError::Runtime(format!(
                        "ArrayIndexOutOfBoundsException: Index {glyph} out of bounds for length {}",
                        widths.len()
                    ))
                })
        } else {
            Ok(last)
        }
    }

    /// `getFontBBox`: the `head` box scaled to 1000 units per em, in
    /// `float` arithmetic.
    pub(crate) fn font_bounding_box(&self) -> [f32; 4] {
        let header = self.header.unwrap_or(Header {
            units_per_em: 0,
            x_min: 0,
            y_min: 0,
            x_max: 0,
            y_max: 0,
            index_to_location_format: 0,
        });
        let scale = 1000_f32 / int_to_float(header.units_per_em);
        [
            f32::from(header.x_min) * scale,
            f32::from(header.y_min) * scale,
            f32::from(header.x_max) * scale,
            f32::from(header.y_max) * scale,
        ]
    }

    /// `hasGlyph(name)`: `nameToGID(name) != 0`.
    pub(crate) fn has_glyph(&self, name: &str) -> PdfResult<bool> {
        Ok(self.name_to_glyph(name)? != 0)
    }

    /// `getWidth(name)`: the advance width of `nameToGID(name)`, in font
    /// units.
    pub(crate) fn width(&self, name: &str) -> PdfResult<f32> {
        Ok(int_to_float(self.advance_width(self.name_to_glyph(name)?)?))
    }

    /// `getFontMatrix()`: 1000 units per em scaled to the font's, in
    /// `float` arithmetic.
    pub(crate) fn font_matrix(&self) -> [f32; 6] {
        let scale = 1000_f32 / int_to_float(self.units_per_em());
        [0.001 * scale, 0.0, 0.0, 0.001 * scale, 0.0, 0.0]
    }

    /// `getPostScript().getName(glyph)`, `None` also without a `post`.
    pub(crate) fn post_script_name(&self, glyph: i32) -> Option<&str> {
        self.glyph_names
            .as_ref()?
            .get(usize::try_from(glyph).ok()?)?
            .as_deref()
    }

    /// `getCmap().getCmaps()`, when there is a `cmap` table.
    pub(crate) fn cmaps(&self) -> Option<&[CmapSubtable]> {
        self.cmaps.as_deref()
    }

    /// `CmapTable.getSubtable`.
    fn subtable(&self, platform: i32, encoding: i32) -> Option<&CmapSubtable> {
        self.cmaps()?
            .iter()
            .find(|subtable| subtable.platform == platform && subtable.encoding == encoding)
    }

    /// `getUnicodeCmapLookup(false)` (no GSUB features are enabled on a
    /// parsed font, so the subtable itself).
    pub(crate) fn unicode_cmap(&self) -> Option<&CmapSubtable> {
        let cmaps = self.cmaps()?;
        [(0, 4), (3, 10), (0, 3), (3, 1), (3, 0), (0, 1)]
            .iter()
            .find_map(|&(platform, encoding)| self.subtable(platform, encoding))
            .or_else(|| cmaps.first())
    }

    /// `nameToGID`.
    pub(crate) fn name_to_glyph(&self, name: &str) -> PdfResult<i32> {
        if let Some(&glyph) = self
            .post_script_names
            .as_ref()
            .and_then(|names| names.get(name))
            && glyph > 0
            && glyph < self.maximum_profile_glyphs.unwrap_or(0)
        {
            return Ok(glyph);
        }
        if let Some(unicode) = parse_uni_name(name) {
            return match self.unicode_cmap() {
                Some(cmap) => Ok(cmap.glyph_id(unicode)),
                None => Err(PdfError::Runtime(
                    "NullPointerException: no cmap".to_owned(),
                )),
            };
        }
        if let Some(digits) = name.strip_prefix('g')
            && !digits.is_empty()
            && digits.bytes().all(|byte| byte.is_ascii_digit())
        {
            {
                return digits.parse().map_err(|_| {
                    PdfError::Runtime(format!(
                        "NumberFormatException: For input string: \"{digits}\""
                    ))
                });
            }
        }
        Ok(0)
    }
}

/// `TrueTypeFont.parseUniName`: `uniXXXX` (seven UTF-16 units, the last
/// four read by `Integer.parseInt(_, 16)`) outside the surrogates, as the
/// `char` Java appends; `None` for Java's -1.
fn parse_uni_name(name: &str) -> Option<i32> {
    let units: Vec<u16> = name.encode_utf16().collect();
    if !name.starts_with("uni") || units.len() != 7 {
        return None;
    }
    let point = parse_hex_int(&units[3..])?;
    (point <= 0xD7FF || point >= 0xE000).then(|| i32::from(point as u16))
}

/// `Integer.parseInt(text, 16)` of at most four units (no overflow): an
/// optional sign then at least one `Character.digit(unit, 16)` digit;
/// `None` for `NumberFormatException`.
fn parse_hex_int(text: &[u16]) -> Option<i32> {
    let (negative, digits) = match text.split_first()? {
        (&0x2D, rest) => (true, rest),
        (&0x2B, rest) => (false, rest),
        _ => (false, text),
    };
    if digits.is_empty() {
        return None;
    }
    let mut value = 0_i32;
    for &unit in digits {
        value = value * 16 + i32::from(crate::tika::pdf::font_data::unicode::hex_digit(unit)?);
    }
    Some(if negative { -value } else { value })
}

#[cfg(test)]
mod tests {
    /// `TrueTypeFont.parseUniName` as the image answers it (`UniName.java`,
    /// reflection on fontbox 2.0.35): signs, every `Nd` and fullwidth hex
    /// digit, and a negative value cast to `char`.
    #[test]
    fn uni_names_parse_as_java_does() {
        for (name, expected) in [
            ("uni0041", 65),
            ("uni00e9", 233),
            ("uniD800", -1),
            ("uniE000", 57_344),
            ("uni-FFF", 61_441),
            ("uni+FFF", 4095),
            ("uni-2800", -1),
            ("uni+041", 65),
            ("uni-000", 0),
            ("uni\u{661}\u{662}\u{663}\u{664}", 4660),
            ("uni\u{FF21}\u{FF22}\u{FF23}\u{FF24}", 43_981),
            ("uni0\u{FF41}\u{E51}A", 2586),
            ("uni--12", -1),
            ("uni+-12", -1),
            ("uni 041", -1),
            ("uni004G", -1),
            ("uni\u{1F600}AB", -1),
            ("uni-\u{660}\u{661}\u{662}", 65_518),
            ("uni-2001", -1),
            ("uni0041A", -1),
        ] {
            assert_eq!(
                super::parse_uni_name(name).unwrap_or(-1),
                expected,
                "{name}"
            );
        }
    }
}
