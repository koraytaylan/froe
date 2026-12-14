//! `PDCIDFont` with `PDCIDFontType0` and `PDCIDFontType2`: the `W` /
//! `DW` widths, the `W2` / `DW2` vertical metrics, and the descendant's
//! program.
//!
//! A `PDCIDFontType0` parses `FontFile3` with [`cff`](super::cff) (a
//! `CFFCIDFont` or a `CFFType1Font`, whose widths it reads by CID); a
//! `PDCIDFontType2` reads its program with `OTFParser(true)`. Without a
//! program both take the substitute [`mapper`](super::mapper) picks (a
//! TrueType font, which a `PDCIDFontType0` reads by glyph name).

use std::cell::OnceCell;

use super::cff::CffFont;
use super::cid_metrics::{
    MAX_AVERAGE_WIDTH_EXPANSION, PositiveWidthSummary, RangeMap, add_repeated_f32, read_vertical,
    read_widths,
};
use super::descriptor::{Descriptor, descriptor_dictionary};
use super::is_io;
use super::java::{float_compare_equals, int_to_float};
use super::mapper::{self, Program, transformed_width};
use super::truetype::scaled_advance_width;
use super::ttf;
use super::values::{get_int, lookup, name_as_string};
use crate::tika::pdf::cos::{Dictionary, Object, Objects, PdfError, PdfResult};
use crate::tika::pdf::filter::decode_stream;

/// `PDCIDSystemInfo`'s three values.
#[derive(Clone, Debug)]
pub(crate) struct SystemInfo {
    /// `getRegistry()`.
    pub(crate) registry: Option<String>,
    /// `getOrdering()`.
    pub(crate) ordering: Option<String>,
    /// `getSupplement()`.
    pub(crate) supplement: i32,
}

/// The descendant's kind.
#[derive(Debug)]
pub(crate) enum CidKind {
    /// `PDCIDFontType0`.
    Type0 {
        /// The embedded program (`cidFont` or `t1Font`), if any.
        cff: Option<Box<CffFont>>,
    },
    /// `PDCIDFontType2`.
    Type2 {
        /// `cid2gid`.
        cid_to_gid: Option<Vec<i32>>,
    },
}

/// The descendant's TrueType program: `ttf`, or `t1Font` (a substitute);
/// none for an embedded CFF program.
#[derive(Debug)]
pub(crate) struct CidProgram {
    /// The program.
    program: Option<Program>,
    /// `isDamaged()`: an embedded program failed to read.
    damaged: bool,
    /// `getBaseFont()` when the program is a substitute.
    base_font: Option<String>,
}

/// A `PDCIDFont`.
#[derive(Debug)]
pub(crate) struct Cid {
    /// `widths`: CID → width.
    widths: RangeMap<f32>,
    /// `getDefaultWidth()`.
    default_width: PdfResult<f32>,
    /// `verticalDisplacementY`.
    vertical: RangeMap<f32>,
    /// `positionVectors`.
    positions: RangeMap<(f32, f32)>,
    /// `dw2`.
    dw2: [f32; 2],
    /// `getFontDescriptor()`.
    descriptor: Option<Descriptor>,
    /// `getCIDSystemInfo()`.
    system_info: PdfResult<Option<SystemInfo>>,
    /// The subclass.
    pub(crate) kind: CidKind,
    /// The program.
    program: CidProgram,
    /// Cached `getAverageFontWidth()`.
    average_width: OnceCell<PdfResult<f32>>,
}

/// `getCIDSystemInfo()`.
fn read_system_info(dictionary: &Dictionary, objects: &Objects) -> PdfResult<Option<SystemInfo>> {
    let Some(info) = lookup(objects, dictionary, "CIDSystemInfo")?
        .and_then(|info| info.as_dictionary().cloned())
    else {
        return Ok(None);
    };
    Ok(Some(SystemInfo {
        registry: name_as_string(objects, &info, "Registry")?,
        ordering: name_as_string(objects, &info, "Ordering")?,
        supplement: get_int(objects, &info, "Supplement", -1)?,
    }))
}

/// `getDefaultWidth()`: a number `DW`, else 1000.
fn read_default_width(dictionary: &Dictionary, objects: &Objects) -> PdfResult<f32> {
    Ok(lookup(objects, dictionary, "DW")?
        .and_then(|width| width.as_f32())
        .unwrap_or(1000.0))
}

/// `PDFontFactory.createDescendantFont(dictionary, parent)`.
pub(crate) fn load_descendant(dictionary: &Dictionary, objects: &Objects) -> PdfResult<Cid> {
    let subtype = super::values::get_name(objects, dictionary, "Subtype")?;
    let type2 = match subtype.as_deref() {
        Some("CIDFontType0") => false,
        Some("CIDFontType2") => true,
        _ => return Err(PdfError::Io("Invalid font type: COSName{Font}".to_owned())),
    };
    let widths = read_widths(dictionary, objects)?;
    let vertical = read_vertical(dictionary, objects)?;
    let descriptor_entries = descriptor_dictionary(objects, dictionary)?;
    let descriptor = descriptor_entries
        .as_ref()
        .map(|descriptor| Descriptor::from_dictionary(descriptor, objects));
    let system_info = read_system_info(dictionary, objects);
    let substitute = |damaged: bool| -> PdfResult<CidProgram> {
        let base_font = name_as_string(objects, dictionary, "BaseFont")?;
        let info = lookup(objects, dictionary, "CIDSystemInfo")?
            .and_then(|info| info.as_dictionary().cloned());
        let mapping = mapper::cid_font(base_font.as_deref(), objects, info.as_ref())?;
        Ok(CidProgram {
            program: Some(Program::System(mapping)),
            damaged,
            base_font,
        })
    };
    let (kind, program) = if type2 {
        load_type2(dictionary, objects, descriptor.as_ref(), &substitute)?
    } else {
        load_type0(dictionary, objects, descriptor.as_ref(), &substitute)?
    };
    Ok(Cid {
        widths,
        default_width: read_default_width(dictionary, objects),
        vertical: vertical.displacements,
        positions: vertical.positions,
        dw2: vertical.dw2,
        descriptor,
        system_info,
        kind,
        program,
        average_width: OnceCell::new(),
    })
}

/// `new PDCIDFontType0`: `FontFile3` parsed by `CFFParser` (a program
/// starting `%` or an `IOException` is damaged), then `CIDToGIDMap` (read
/// for its exceptions: only outlines use it); without a program, the
/// substitute.
fn load_type0(
    dictionary: &Dictionary,
    objects: &Objects,
    descriptor: Option<&Descriptor>,
    substitute: &dyn Fn(bool) -> PdfResult<CidProgram>,
) -> PdfResult<(CidKind, CidProgram)> {
    let mut damaged = false;
    let mut cff = None;
    if let Some(descriptor) = descriptor
        && let Some(stream) = descriptor.font_file_3()?
    {
        let bytes = decode_stream(&stream, objects)?;
        if bytes.first() == Some(&b'%') {
            damaged = true;
        } else {
            match CffFont::parse(&bytes) {
                Ok(font) => cff = Some(Box::new(font)),
                Err(error) if is_io(&error) => damaged = true,
                Err(error) => return Err(error),
            }
        }
    }
    if cff.is_some() {
        read_cid_to_gid(dictionary, objects)?;
        let program = CidProgram {
            program: None,
            damaged: false,
            base_font: None,
        };
        return Ok((CidKind::Type0 { cff }, program));
    }
    Ok((CidKind::Type0 { cff: None }, substitute(damaged)?))
}

/// `readCIDToGIDMap()`: a stream's big-endian 16-bit GIDs.
fn read_cid_to_gid(dictionary: &Dictionary, objects: &Objects) -> PdfResult<Option<Vec<i32>>> {
    Ok(match lookup(objects, dictionary, "CIDToGIDMap")? {
        Some(Object::Stream(stream)) => {
            let bytes = decode_stream(&stream, objects)?;
            Some(
                bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| i32::from(u16::from_be_bytes(*pair)))
                    .collect(),
            )
        }
        _ => None,
    })
}

/// `new PDCIDFontType2`: `FontFile2`, else `FontFile3`, else `FontFile`,
/// read by `OTFParser(true)`; then `CIDToGIDMap`.
fn load_type2(
    dictionary: &Dictionary,
    objects: &Objects,
    descriptor: Option<&Descriptor>,
    substitute: &dyn Fn(bool) -> PdfResult<CidProgram>,
) -> PdfResult<(CidKind, CidProgram)> {
    let mut stream = None;
    if let Some(descriptor) = descriptor {
        stream = descriptor.font_file_2()?;
        if stream.is_none() {
            stream = descriptor.font_file_3()?;
        }
        if stream.is_none() {
            stream = descriptor.font_file()?;
        }
    }
    let mut embedded = None;
    let mut damaged = false;
    if let Some(stream) = stream {
        match decode_stream(&stream, objects).and_then(|data| ttf::parse(&data, true)) {
            Ok(font) => embedded = Some(font),
            Err(error) if is_io(&error) => damaged = true,
            Err(error) => return Err(error),
        }
    }
    let program = match embedded {
        Some(font) => CidProgram {
            program: Some(Program::Embedded(Box::new(font))),
            damaged,
            base_font: None,
        },
        None => substitute(damaged)?,
    };
    let cid_to_gid = read_cid_to_gid(dictionary, objects)?;
    Ok((CidKind::Type2 { cid_to_gid }, program))
}

impl Cid {
    /// `getFontDescriptor()`.
    pub(crate) fn descriptor(&self) -> Option<&Descriptor> {
        self.descriptor.as_ref()
    }

    /// `getCIDSystemInfo()`.
    pub(crate) fn system_info(&self) -> PdfResult<Option<SystemInfo>> {
        self.system_info.clone()
    }

    /// Whether this is a `PDCIDFontType2`.
    pub(crate) fn is_type2(&self) -> bool {
        matches!(self.kind, CidKind::Type2 { .. })
    }

    /// `isEmbedded()`.
    pub(crate) fn is_embedded(&self) -> bool {
        match &self.program.program {
            Some(program) => program.is_embedded(),
            None => true,
        }
    }

    /// The embedded CFF program of a `PDCIDFontType0`.
    fn cff(&self) -> Option<&CffFont> {
        match &self.kind {
            CidKind::Type0 { cff } => cff.as_deref(),
            CidKind::Type2 { .. } => None,
        }
    }

    /// The TrueType program (`ttf`, or the substitute `t1Font`); a
    /// `PDCIDFontType0` with an embedded CFF program has none (`t1Font`
    /// is `null`, or not a TrueType font).
    pub(crate) fn program(&self) -> PdfResult<&Program> {
        self.program.program.as_ref().ok_or_else(|| {
            PdfError::Runtime("NullPointerException: no TrueType program".to_owned())
        })
    }

    /// Whether a substitute `PDCIDFontType2` still maps CIDs through
    /// `CIDToGIDMap`: the font is not damaged and the substitute has the
    /// font's own name.
    pub(crate) fn substitute_uses_cid_to_gid(&self) -> bool {
        let CidKind::Type2 {
            cid_to_gid: Some(_),
        } = &self.kind
        else {
            return false;
        };
        let Some(Program::System(mapping)) = &self.program.program else {
            return false;
        };
        !self.program.damaged && self.program.base_font.as_deref() == Some(mapping.name)
    }

    /// `getFontMatrix()`: a `PDCIDFontType2`'s is fixed, a
    /// `PDCIDFontType0`'s the program's six numbers (else the default).
    pub(crate) fn font_matrix(&self) -> PdfResult<[f32; 6]> {
        const DEFAULT: [f32; 6] = [0.001, 0.0, 0.0, 0.001, 0.0, 0.0];
        if self.is_type2() {
            return Ok(DEFAULT);
        }
        if let Some(cff) = self.cff() {
            let numbers = cff.font_matrix();
            if numbers.len() == 6 {
                return Ok([0, 1, 2, 3, 4, 5].map(|index| numbers[index].float_value()));
            }
            return Ok(DEFAULT);
        }
        Ok(self.program()?.font_matrix())
    }

    /// An embedded `PDCIDFontType0`'s `getWidthFromFont` from the CID:
    /// `getType2CharString(cid).getWidth()` through the font matrix
    /// (`None` without an embedded program).
    pub(crate) fn cff_width(&self, cid: i32) -> Option<PdfResult<f32>> {
        let cff = self.cff()?;
        Some(
            cff.width_of_glyph(cid)
                .and_then(|width| Ok(transformed_width(width, &self.font_matrix()?))),
        )
    }

    /// `getWidthForCID(cid)`.
    pub(crate) fn width_for_cid(&self, cid: i32) -> PdfResult<f32> {
        match self.widths.get(cid) {
            Some(width) => Ok(width),
            None => self.default_width.clone(),
        }
    }

    /// `getPositionVector` for a CID (before the parent's scaling).
    pub(crate) fn position_vector(&self, cid: i32) -> PdfResult<(f32, f32)> {
        match self.positions.get(cid) {
            Some(vector) => Ok(vector),
            None => Ok((self.width_for_cid(cid)? / 2.0, self.dw2[0])),
        }
    }

    /// `getVerticalDisplacementVectorY` for a CID.
    pub(crate) fn vertical_displacement(&self, cid: i32) -> f32 {
        self.vertical.get(cid).unwrap_or(self.dw2[1])
    }

    /// `getAverageFontWidth()` (cached per font).
    pub(crate) fn average_font_width(&self) -> PdfResult<f32> {
        if let Some(cached) = self.average_width.get() {
            return cached.clone();
        }
        let computed = self.compute_average_font_width();
        let _ = self.average_width.set(computed.clone());
        computed
    }

    /// Computes `getAverageFontWidth()` without caching.
    fn compute_average_font_width(&self) -> PdfResult<f32> {
        if !self.is_type2() {
            return Ok(500.0);
        }
        let (total, count) = match self.widths.positive_width_summary() {
            PositiveWidthSummary::None => return self.default_width.clone(),
            PositiveWidthSummary::Uniform { width, count } => {
                (add_repeated_f32(0.0, width, count), count)
            }
            PositiveWidthSummary::Mixed => {
                if self.widths.distinct() > MAX_AVERAGE_WIDTH_EXPANSION {
                    self.widths.sum_positive_bijective_hash_order().ok_or_else(|| {
                        PdfError::Undecidable(
                            crate::tika::Undecidable::Heap,
                            "CID average_font_width hash_order expansion exceeds MAX_AVERAGE_WIDTH_EXPANSION"
                                .to_owned(),
                        )
                    })?
                } else {
                    let order = self.widths.hash_order()?;
                    let (mut total, mut count) = (0.0_f32, 0_i32);
                    for cid in order {
                        let width = self.widths.get(cid).unwrap_or(0.0);
                        if width > 0.0 {
                            total += width;
                            count += 1;
                        }
                    }
                    (total, count)
                }
            }
        };
        let mut average = 0.0_f32;
        if count != 0 {
            average = total / int_to_float(count);
        }
        if average <= 0.0 || average.is_nan() {
            average = self.default_width.clone()?;
        }
        Ok(average)
    }

    /// `cid2gid[cid]` (0 past its end), for a `PDCIDFontType2` with a
    /// `CIDToGIDMap` stream.
    fn mapped_glyph(&self, cid: i32) -> Option<PdfResult<i32>> {
        let CidKind::Type2 {
            cid_to_gid: Some(map),
        } = &self.kind
        else {
            return None;
        };
        let size = i32::try_from(map.len()).unwrap_or(i32::MAX);
        if cid >= size {
            return Some(Ok(0));
        }
        Some(
            usize::try_from(cid)
                .ok()
                .and_then(|cid| map.get(cid).copied())
                .ok_or_else(|| {
                    PdfError::Runtime(format!(
                        "ArrayIndexOutOfBoundsException: Index {cid} out of bounds"
                    ))
                }),
        )
    }

    /// `codeToGID` of an embedded `PDCIDFontType2` (or a substitute that
    /// keeps `CIDToGIDMap`), from the CID.
    pub(crate) fn embedded_glyph(&self, cid: i32) -> PdfResult<i32> {
        if let Some(glyph) = self.mapped_glyph(cid) {
            return glyph;
        }
        let program = self.program()?;
        if program.is_post_script() {
            return Ok(cid);
        }
        Ok(if cid < program.number_of_glyphs() {
            cid
        } else {
            0
        })
    }

    /// A `PDCIDFontType2`'s `getWidthFromFont` from the glyph.
    pub(crate) fn glyph_width(&self, glyph: i32) -> PdfResult<f32> {
        scaled_advance_width(self.program()?, glyph)
    }

    /// A substitute `PDCIDFontType0`'s `getWidthFromFont` from the
    /// glyph name: the program's width through the font matrix.
    pub(crate) fn named_width(&self, name: &str) -> PdfResult<f32> {
        let width = self.program()?.width(name)?;
        Ok(transformed_width(width, &self.font_matrix()?))
    }

    /// `getBoundingBox()`.
    pub(crate) fn bounding_box(&self) -> PdfResult<[f32; 4]> {
        if let Some(descriptor) = &self.descriptor {
            let bounding_box = descriptor.font_bounding_box()?;
            if !self.is_type2() && bounding_box.is_none() {
                return Err(PdfError::Runtime(
                    "NullPointerException: no FontBBox".to_owned(),
                ));
            }
            if let Some(bounding_box) = bounding_box
                && bounding_box
                    .iter()
                    .any(|&value| !float_compare_equals(value, 0.0))
            {
                return Ok(bounding_box);
            }
        }
        if let Some(cff) = self.cff() {
            return cff.font_bounding_box();
        }
        Ok(self.program()?.font_bounding_box())
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;
    use std::time::Instant;

    use super::load_descendant;
    use crate::tika::pdf::cos::{Dictionary, Object, Objects};

    #[test]
    #[allow(
        clippy::float_cmp,
        reason = "regression checks exact Java float parity"
    )]
    fn overlapping_w_ranges_compute_average_and_widths_in_milliseconds() {
        let mut w_entries = Vec::with_capacity(3 + 50_000 * 3);
        w_entries.extend([
            Object::Integer(0),
            Object::Integer(100_000),
            Object::Integer(500),
        ]);
        for _ in 0..50_000 {
            w_entries.extend([
                Object::Integer(0),
                Object::Integer(100),
                Object::Integer(500),
            ]);
        }

        let mut dictionary = Dictionary::new();
        dictionary.set("Subtype", Object::Name(Rc::from("CIDFontType2")));
        dictionary.set("W", Object::Array(Rc::new(w_entries)));

        let start = Instant::now();
        let cid = load_descendant(&dictionary, &Objects::default()).expect("load_descendant");
        for _ in 0..10_000 {
            let average = cid.average_font_width().expect("average_font_width");
            assert_eq!(average, 500.0);
        }
        assert_eq!(cid.width_for_cid(0).unwrap(), 500.0);
        assert_eq!(cid.width_for_cid(100).unwrap(), 500.0);
        assert_eq!(cid.width_for_cid(50_000).unwrap(), 500.0);
        assert_eq!(cid.width_for_cid(100_000).unwrap(), 500.0);
        assert_eq!(cid.width_for_cid(100_001).unwrap(), 1000.0);
        assert!(
            start.elapsed().as_secs() < 2,
            "unexpectedly slow: {:?}",
            start.elapsed()
        );
    }

    #[test]
    #[allow(
        clippy::float_cmp,
        reason = "regression checks exact Java float parity"
    )]
    fn four_million_zero_widths_with_zero_dw_are_fast_and_cached() {
        let mut dictionary = Dictionary::new();
        dictionary.set("Subtype", Object::Name(Rc::from("CIDFontType2")));
        dictionary.set("DW", Object::Integer(0));
        dictionary.set(
            "W",
            Object::Array(Rc::new(vec![
                Object::Integer(0),
                Object::Integer(4_000_000),
                Object::Integer(0),
            ])),
        );

        let start = Instant::now();
        let cid = load_descendant(&dictionary, &Objects::default()).expect("load_descendant");
        for _ in 0..50_000 {
            assert_eq!(cid.average_font_width().unwrap(), 0.0);
        }
        assert!(cid.average_width.get().is_some());
        assert!(
            start.elapsed().as_secs() < 2,
            "unexpectedly slow: {:?}",
            start.elapsed()
        );
    }

    #[test]
    #[allow(
        clippy::float_cmp,
        reason = "regression checks exact Java float parity"
    )]
    fn big_identity_h_mixed_large_w_matches_pdfbox_bits_and_caches() {
        let mut dictionary = Dictionary::new();
        dictionary.set("Subtype", Object::Name(Rc::from("CIDFontType2")));
        dictionary.set("DW", Object::Integer(0));
        dictionary.set(
            "W",
            Object::Array(Rc::new(vec![
                Object::Integer(0),
                Object::Integer(1_000_000),
                Object::Integer(250),
                Object::Integer(32),
                Object::Integer(32),
                Object::Integer(0),
                Object::Integer(40),
                Object::Array(Rc::new(vec![
                    Object::Integer(300),
                    Object::Integer(0),
                    Object::Integer(-5),
                ])),
            ])),
        );

        let start = Instant::now();
        let cid = load_descendant(&dictionary, &Objects::default()).expect("load_descendant");
        for _ in 0..10_000 {
            let average = cid.average_font_width().expect("average_font_width");
            assert_eq!(average.to_bits(), 0x437b_f292);
        }
        assert!(cid.average_width.get().is_some());
        assert!(
            start.elapsed().as_secs() < 2,
            "unexpectedly slow: {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn out_of_range_mixed_large_w_returns_heap_undecidable() {
        let mut dictionary = Dictionary::new();
        dictionary.set("Subtype", Object::Name(Rc::from("CIDFontType2")));
        dictionary.set(
            "W",
            Object::Array(Rc::new(vec![
                Object::Integer(10_000_000),
                Object::Integer(10_100_000),
                Object::Integer(250),
                Object::Integer(10_000_005),
                Object::Integer(10_000_005),
                Object::Integer(300),
            ])),
        );

        let cid = load_descendant(&dictionary, &Objects::default()).expect("load_descendant");
        assert!(matches!(
            cid.average_font_width(),
            Err(crate::tika::pdf::cos::PdfError::Undecidable(
                crate::tika::Undecidable::Heap,
                _
            ))
        ));
    }
}
