//! The "standard 14" fonts: `PDFBox` 2.0.35's `Standard14Fonts` (names and
//! aliases) and the `FontMetrics` `FontBox`'s `AFMParser.parse(true)` makes
//! of each AFM file — the parts `PDFont`, `PDSimpleFont`, `PDType1Font`,
//! `Type1Encoding` and `PDType1FontEmbedder.buildFontDescriptor` read.
//!
//! The metrics come from `standard14.txt`, which
//! `tests/fixtures/tika/generator/PdfFontDataTables.java` wrote from the
//! image's own parse (`tests/fixtures/tika/pdf-font-data/README.md`); its
//! format is described there and in the generator.

use std::collections::HashMap;
use std::sync::OnceLock;

/// The derived metrics.
const DATA: &str = include_str!("standard14.txt");

/// `Standard14Fonts.ALIASES` in source order: (name, base name).
const ALIASES: &[(&str, &str)] = &[
    ("Courier-Bold", "Courier-Bold"),
    ("Courier-BoldOblique", "Courier-BoldOblique"),
    ("Courier", "Courier"),
    ("Courier-Oblique", "Courier-Oblique"),
    ("Helvetica", "Helvetica"),
    ("Helvetica-Bold", "Helvetica-Bold"),
    ("Helvetica-BoldOblique", "Helvetica-BoldOblique"),
    ("Helvetica-Oblique", "Helvetica-Oblique"),
    ("Symbol", "Symbol"),
    ("Times-Bold", "Times-Bold"),
    ("Times-BoldItalic", "Times-BoldItalic"),
    ("Times-Italic", "Times-Italic"),
    ("Times-Roman", "Times-Roman"),
    ("ZapfDingbats", "ZapfDingbats"),
    ("CourierCourierNew", "Courier"),
    ("CourierNew", "Courier"),
    ("CourierNew,Italic", "Courier-Oblique"),
    ("CourierNew,Bold", "Courier-Bold"),
    ("CourierNew,BoldItalic", "Courier-BoldOblique"),
    ("Arial", "Helvetica"),
    ("Arial,Italic", "Helvetica-Oblique"),
    ("Arial,Bold", "Helvetica-Bold"),
    ("Arial,BoldItalic", "Helvetica-BoldOblique"),
    ("TimesNewRoman", "Times-Roman"),
    ("TimesNewRoman,Italic", "Times-Italic"),
    ("TimesNewRoman,Bold", "Times-Bold"),
    ("TimesNewRoman,BoldItalic", "Times-BoldItalic"),
    ("Symbol,Italic", "Symbol"),
    ("Symbol,Bold", "Symbol"),
    ("Symbol,BoldItalic", "Symbol"),
    ("Times", "Times-Roman"),
    ("Times,Italic", "Times-Italic"),
    ("Times,Bold", "Times-Bold"),
    ("Times,BoldItalic", "Times-BoldItalic"),
    ("ArialMT", "Helvetica"),
    ("Arial-ItalicMT", "Helvetica-Oblique"),
    ("Arial-BoldMT", "Helvetica-Bold"),
    ("Arial-BoldItalicMT", "Helvetica-BoldOblique"),
];

/// `org.apache.fontbox.util.BoundingBox`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BoundingBox {
    /// `lowerLeftX`.
    pub(crate) lower_left_x: f32,
    /// `lowerLeftY`.
    pub(crate) lower_left_y: f32,
    /// `upperRightX`.
    pub(crate) upper_right_x: f32,
    /// `upperRightY`.
    pub(crate) upper_right_y: f32,
}

impl BoundingBox {
    /// `getHeight`.
    #[cfg(test)]
    pub(crate) fn height(&self) -> f32 {
        self.upper_right_y - self.lower_left_y
    }
}

/// `CharMetric`: the parts of a `C` line `PDFBox` reads.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CharMetric {
    /// `getCharacterCode` (-1 for unencoded glyphs).
    pub(crate) code: i32,
    /// `getName`.
    pub(crate) name: String,
    /// `getWx`.
    pub(crate) wx: f32,
    /// `getWy`.
    pub(crate) wy: f32,
    /// `getBoundingBox` (every shipped glyph has one).
    pub(crate) bounding_box: Option<BoundingBox>,
}

/// `FontMetrics`: header values and the char metrics in file order.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FontMetrics {
    /// `getFontName`.
    pub(crate) font_name: Option<String>,
    /// `getFullName`.
    pub(crate) full_name: Option<String>,
    /// `getFamilyName`.
    pub(crate) family_name: Option<String>,
    /// `getWeight`.
    pub(crate) weight: Option<String>,
    /// `getEncodingScheme`.
    pub(crate) encoding_scheme: Option<String>,
    /// `getCharacterSet`.
    pub(crate) character_set: Option<String>,
    /// `getFontBBox`.
    pub(crate) font_bounding_box: Option<BoundingBox>,
    /// `getItalicAngle`.
    pub(crate) italic_angle: f32,
    /// `getAscender`.
    pub(crate) ascender: f32,
    /// `getDescender`.
    pub(crate) descender: f32,
    /// `getCapHeight`.
    pub(crate) cap_height: f32,
    /// `getXHeight`.
    pub(crate) x_height: f32,
    /// `getUnderlinePosition`.
    pub(crate) underline_position: f32,
    /// `getUnderlineThickness`.
    pub(crate) underline_thickness: f32,
    /// `isFixedPitch`.
    pub(crate) fixed_pitch: bool,
    /// `getCharMetrics`, in file order.
    pub(crate) char_metrics: Vec<CharMetric>,
    /// `charMetricsMap`: name → index (the last metric of a name wins).
    by_name: HashMap<String, usize>,
}

impl FontMetrics {
    /// `getCharacterWidth(name)`: the glyph's WX, or 0.
    pub(crate) fn character_width(&self, name: &str) -> f32 {
        self.metric(name).map_or(0.0, |metric| metric.wx)
    }

    /// `getCharacterHeight(name)`: the glyph's WY, or when that is 0 its
    /// bounding box's height; 0 for an unknown name.
    #[cfg(test)]
    pub(crate) fn character_height(&self, name: &str) -> f32 {
        let Some(metric) = self.metric(name) else {
            return 0.0;
        };
        if metric.wy != 0.0 {
            return metric.wy;
        }
        // The Java throws NullPointerException without a box; every shipped
        // glyph has one.
        metric
            .bounding_box
            .map_or(0.0, |bounding_box| bounding_box.height())
    }

    /// `getAverageCharacterWidth()`: the float mean of the positive widths.
    pub(crate) fn average_character_width(&self) -> f32 {
        let (mut total, mut count) = (0.0f32, 0.0f32);
        for metric in &self.char_metrics {
            if metric.wx > 0.0 {
                total += metric.wx;
                count += 1.0;
            }
        }
        if total > 0.0 { total / count } else { 0.0 }
    }

    /// `charMetricsMap.get(name)`.
    pub(crate) fn metric(&self, name: &str) -> Option<&CharMetric> {
        self.by_name
            .get(name)
            .map(|index| &self.char_metrics[*index])
    }
}

/// `Standard14Fonts.getMappedFontName(name)`: the base name of a standard
/// name or alias.
pub(crate) fn mapped_font_name(name: &str) -> Option<&'static str> {
    ALIASES
        .iter()
        .find(|(alias, _)| *alias == name)
        .map(|(_, base)| *base)
}

/// `Standard14Fonts.containsName(name)`.
pub(crate) fn contains_name(name: &str) -> bool {
    mapped_font_name(name).is_some()
}

/// The names `Standard14Fonts.getNames()` holds, in the order they were
/// added (a Java `HashMap` key set iterates in its own order).
pub(crate) fn names() -> impl Iterator<Item = &'static str> {
    ALIASES.iter().map(|(alias, _)| *alias)
}

/// `Standard14Fonts.getAFM(name)`: the metrics of a standard name or
/// alias.
pub(crate) fn standard14_afm(name: &str) -> Option<&'static FontMetrics> {
    let base = mapped_font_name(name)?;
    fonts()
        .iter()
        .find(|(font, _)| font == base)
        .map(|(_, metrics)| metrics)
}

/// The 14 fonts' metrics, parsed once.
fn fonts() -> &'static [(String, FontMetrics)] {
    static FONTS: OnceLock<Vec<(String, FontMetrics)>> = OnceLock::new();
    FONTS.get_or_init(|| parse(DATA))
}

/// A float as `Float.toString` wrote it.
fn float(text: &str) -> f32 {
    text.parse().unwrap_or(0.0)
}

/// Four floats, or `None` for `null`.
fn bounding_box(text: &str) -> Option<BoundingBox> {
    let values: Vec<f32> = text.split(' ').map(float).collect();
    match values[..] {
        [lower_left_x, lower_left_y, upper_right_x, upper_right_y] => Some(BoundingBox {
            lower_left_x,
            lower_left_y,
            upper_right_x,
            upper_right_y,
        }),
        _ => None,
    }
}

/// An empty `FontMetrics`, as `new FontMetrics()` starts.
fn empty_metrics() -> FontMetrics {
    FontMetrics {
        font_name: None,
        full_name: None,
        family_name: None,
        weight: None,
        encoding_scheme: None,
        character_set: None,
        font_bounding_box: None,
        italic_angle: 0.0,
        ascender: 0.0,
        descender: 0.0,
        cap_height: 0.0,
        x_height: 0.0,
        underline_position: 0.0,
        underline_thickness: 0.0,
        fixed_pitch: false,
        char_metrics: Vec::new(),
        by_name: HashMap::new(),
    }
}

/// Reads `standard14.txt`.
fn parse(data: &str) -> Vec<(String, FontMetrics)> {
    let mut fonts: Vec<(String, FontMetrics)> = Vec::new();
    for line in data.lines().filter(|line| !line.starts_with('#')) {
        let fields: Vec<&str> = line.split('\t').collect();
        if fields[0] == "font" {
            fonts.push((fields[1].to_owned(), empty_metrics()));
            continue;
        }
        let Some((_, metrics)) = fonts.last_mut() else {
            continue;
        };
        apply(metrics, &fields);
    }
    fonts
}

/// One line of a font's section.
fn apply(metrics: &mut FontMetrics, fields: &[&str]) {
    let value = fields.get(1).copied().unwrap_or("");
    match fields[0] {
        "FontName" => metrics.font_name = Some(value.to_owned()),
        "FullName" => metrics.full_name = Some(value.to_owned()),
        "FamilyName" => metrics.family_name = Some(value.to_owned()),
        "Weight" => metrics.weight = Some(value.to_owned()),
        "EncodingScheme" => metrics.encoding_scheme = Some(value.to_owned()),
        "CharacterSet" => metrics.character_set = Some(value.to_owned()),
        "FontBBox" => metrics.font_bounding_box = bounding_box(value),
        "ItalicAngle" => metrics.italic_angle = float(value),
        "Ascender" => metrics.ascender = float(value),
        "Descender" => metrics.descender = float(value),
        "CapHeight" => metrics.cap_height = float(value),
        "XHeight" => metrics.x_height = float(value),
        "UnderlinePosition" => metrics.underline_position = float(value),
        "UnderlineThickness" => metrics.underline_thickness = float(value),
        "IsFixedPitch" => metrics.fixed_pitch = value == "true",
        "C" if fields.len() == 6 => {
            let name = fields[2].to_owned();
            metrics
                .by_name
                .insert(name.clone(), metrics.char_metrics.len());
            metrics.char_metrics.push(CharMetric {
                code: fields[1].parse().unwrap_or(-1),
                name,
                wx: float(fields[3]),
                wy: float(fields[4]),
                bounding_box: bounding_box(fields[5]),
            });
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::{ALIASES, DATA, fonts, standard14_afm};

    /// The average width each section records matches the port's.
    #[test]
    fn averages_match_the_image() {
        let recorded: Vec<f32> = DATA
            .lines()
            .filter_map(|line| line.strip_prefix("average\t"))
            .map(|value| value.parse().unwrap())
            .collect();
        assert_eq!(recorded.len(), 14);
        for ((_, metrics), average) in fonts().iter().zip(recorded) {
            assert_eq!(
                metrics.average_character_width().to_bits(),
                average.to_bits()
            );
        }
    }

    /// Every alias reaches metrics; unknown names do not.
    #[test]
    fn aliases_resolve() {
        for (alias, base) in ALIASES {
            let metrics = standard14_afm(alias).unwrap();
            assert_eq!(metrics.font_name.as_deref(), Some(*base));
        }
        assert!(standard14_afm("Helvetica-Narrow").is_none());
        let helvetica = standard14_afm("Arial").unwrap();
        assert_eq!(helvetica.character_width("A").to_bits(), 667f32.to_bits());
        assert_eq!(
            helvetica.character_width("nonesuch").to_bits(),
            0f32.to_bits()
        );
        assert_eq!(helvetica.character_height("A").to_bits(), 718f32.to_bits());
        assert_eq!(helvetica.char_metrics.len(), 315);
    }
}
