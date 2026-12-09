//! `FontBox`'s `CmapTable` and `CmapSubtable`: every subtable format
//! `initSubtable` reads (0, 2, 4, 6, 8, 10, 12, 13, 14), with its checks,
//! and the two lookups `PDFBox` makes (`getGlyphId`, `getCharCodes`).

use std::collections::HashMap;

use super::stream::DataStream;
use crate::tika::pdf::cos::{PdfError, PdfResult};

/// `CmapSubtable`.
#[derive(Debug, Default)]
pub(crate) struct CmapSubtable {
    /// `platformId`.
    pub(crate) platform: i32,
    /// `platformEncodingId`.
    pub(crate) encoding: i32,
    /// `subTableOffset`.
    offset: i64,
    /// `glyphIdToCharacterCode` (`null` until a format sets it; -1 unset,
    /// `Integer.MIN_VALUE` for several codes).
    glyph_to_code: Option<Vec<i32>>,
    /// `glyphIdToCharacterCodeMultiple`.
    glyph_to_codes: HashMap<i32, Vec<i32>>,
    /// `characterCodeToGlyphId`.
    code_to_glyph: HashMap<i32, i32>,
}

impl CmapSubtable {
    /// `getGlyphId`.
    pub(crate) fn glyph_id(&self, code: i32) -> i32 {
        self.code_to_glyph.get(&code).copied().unwrap_or(0)
    }

    /// `getCharCodes`: the codes for a glyph, sorted when several.
    pub(crate) fn char_codes(&self, glyph: i32) -> Option<Vec<i32>> {
        let code = usize::try_from(glyph)
            .ok()
            .and_then(|glyph| self.glyph_to_code.as_ref()?.get(glyph).copied())
            .unwrap_or(-1);
        match code {
            -1 => None,
            i32::MIN => self.glyph_to_codes.get(&glyph).map(|codes| {
                let mut codes = codes.clone();
                codes.sort_unstable();
                codes
            }),
            code => Some(vec![code]),
        }
    }
}

/// `CmapTable.read`.
pub(super) fn read_cmap(
    data: &mut DataStream<'_>,
    table_offset: i64,
    glyphs: &mut dyn FnMut() -> PdfResult<i32>,
) -> PdfResult<Vec<CmapSubtable>> {
    data.read_unsigned_short()?;
    let count = data.read_unsigned_short()?;
    let mut subtables = Vec::with_capacity(count as usize);
    for _ in 0..count {
        subtables.push(CmapSubtable {
            platform: data.read_unsigned_short()?,
            encoding: data.read_unsigned_short()?,
            offset: data.read_unsigned_int()?,
            ..CmapSubtable::default()
        });
    }
    let glyphs = glyphs()?;
    for subtable in &mut subtables {
        data.seek(table_offset + subtable.offset)?;
        read_subtable(subtable, data, glyphs)?;
    }
    Ok(subtables)
}

/// `CmapSubtable.initSubtable`.
fn read_subtable(
    subtable: &mut CmapSubtable,
    data: &mut DataStream<'_>,
    glyphs: i32,
) -> PdfResult<()> {
    let format = data.read_unsigned_short()?;
    if format < 8 {
        data.read_unsigned_short()?;
        data.read_unsigned_short()?;
    } else {
        data.read_unsigned_short()?;
        data.read_unsigned_int()?;
        data.read_unsigned_int()?;
    }
    match format {
        0 => read_format_0(subtable, data),
        2 => read_format_2(subtable, data, glyphs),
        4 => read_format_4(subtable, data),
        6 => read_format_6(subtable, data),
        8 => read_format_8(subtable, data, glyphs),
        10 => read_format_10(data),
        12 => read_format_12(subtable, data, glyphs),
        13 => read_format_13(subtable, data, glyphs),
        14 => Ok(()),
        _ => Err(PdfError::Io(format!("Unknown cmap format:{format}"))),
    }
}

/// `newGlyphIdToCharacterCode`.
fn unset(size: i32) -> Vec<i32> {
    vec![-1; size.max(0) as usize]
}

/// Java's `ArrayIndexOutOfBoundsException` for a store into an array.
fn store(array: &mut [i32], index: i64, value: i32) -> PdfResult<()> {
    match usize::try_from(index)
        .ok()
        .and_then(|index| array.get_mut(index))
    {
        Some(slot) => {
            *slot = value;
            Ok(())
        }
        None => Err(PdfError::Runtime(format!(
            "ArrayIndexOutOfBoundsException: Index {index} out of bounds for length {}",
            array.len()
        ))),
    }
}

/// `processSubtype0`.
fn read_format_0(subtable: &mut CmapSubtable, data: &mut DataStream<'_>) -> PdfResult<()> {
    let mapping = data.read_bytes(256)?;
    let mut glyph_to_code = unset(256);
    for (code, &glyph) in mapping.iter().enumerate() {
        glyph_to_code[usize::from(glyph)] = code as i32;
        subtable.code_to_glyph.insert(code as i32, i32::from(glyph));
    }
    subtable.glyph_to_code = Some(glyph_to_code);
    Ok(())
}

/// `processSubtype2`.
fn read_format_2(
    subtable: &mut CmapSubtable,
    data: &mut DataStream<'_>,
    glyphs: i32,
) -> PdfResult<()> {
    let mut maximum = 0;
    for _ in 0..256 {
        maximum = maximum.max(data.read_unsigned_short()? / 8);
    }
    let mut headers = Vec::with_capacity(maximum as usize + 1);
    for index in 0..=maximum {
        let first = data.read_unsigned_short()?;
        let count = data.read_unsigned_short()?;
        let delta = i32::from(data.read_signed_short()?);
        let range = data.read_unsigned_short()? - (maximum + 1 - index - 1) * 8 - 2;
        headers.push((first, count, delta, range));
    }
    let start = data.position();
    let mut glyph_to_code = unset(glyphs);
    if glyphs == 0 {
        subtable.glyph_to_code = Some(glyph_to_code);
        return Ok(());
    }
    for (index, (first, count, delta, range)) in headers.into_iter().enumerate() {
        data.seek(start + i64::from(range))?;
        for entry in 0..count {
            let code = ((index as i32) << 8) + (first + entry);
            let mut glyph = data.read_unsigned_short()?;
            if glyph > 0 {
                glyph = (glyph + delta) % 65536;
                if glyph < 0 {
                    glyph += 65536;
                }
            }
            if glyph >= glyphs {
                continue;
            }
            glyph_to_code[glyph as usize] = code;
            subtable.code_to_glyph.insert(code, glyph);
        }
    }
    subtable.glyph_to_code = Some(glyph_to_code);
    Ok(())
}

/// `processSubtype4`.
fn read_format_4(subtable: &mut CmapSubtable, data: &mut DataStream<'_>) -> PdfResult<()> {
    let segments = (data.read_unsigned_short()? / 2) as usize;
    for _ in 0..3 {
        data.read_unsigned_short()?;
    }
    let ends = data.read_unsigned_shorts(segments)?;
    data.read_unsigned_short()?;
    let starts = data.read_unsigned_shorts(segments)?;
    let deltas = data.read_unsigned_shorts(segments)?;
    let range_position = data.position();
    let ranges = data.read_unsigned_shorts(segments)?;
    let mut maximum = 0;
    for index in 0..segments {
        let (start, end, delta, range) = (starts[index], ends[index], deltas[index], ranges[index]);
        let segment_range = range_position + index as i64 * 2 + i64::from(range);
        if start == 65535 || end == 65535 {
            continue;
        }
        for code in start..=end {
            if range == 0 {
                let glyph = (code + delta) & 0xffff;
                maximum = maximum.max(glyph);
                subtable.code_to_glyph.insert(code, glyph);
            } else {
                data.seek(segment_range + i64::from(code - start) * 2)?;
                let mut glyph = data.read_unsigned_short()?;
                if glyph != 0 {
                    glyph = (glyph + delta) & 0xffff;
                    maximum = maximum.max(glyph);
                    subtable.code_to_glyph.insert(code, glyph);
                }
            }
        }
    }
    if !subtable.code_to_glyph.is_empty() {
        build_reverse_lookup(subtable, maximum);
    }
    Ok(())
}

/// `processSubtype6`.
fn read_format_6(subtable: &mut CmapSubtable, data: &mut DataStream<'_>) -> PdfResult<()> {
    let first = data.read_unsigned_short()?;
    let count = data.read_unsigned_short()?;
    if count == 0 {
        return Ok(());
    }
    let glyph_ids = data.read_unsigned_shorts(count as usize)?;
    let mut maximum = 0;
    for (index, &glyph) in glyph_ids.iter().enumerate() {
        maximum = maximum.max(glyph);
        subtable.code_to_glyph.insert(first + index as i32, glyph);
    }
    build_reverse_lookup(subtable, maximum);
    Ok(())
}

/// `LEAD_OFFSET`.
const LEAD_OFFSET: i64 = 0xD800 - (0x10000 >> 10);
/// `SURROGATE_OFFSET`.
const SURROGATE_OFFSET: i64 = 0x10000 - (0xD800 << 10) - 0xDC00;

/// `processSubtype8`.
fn read_format_8(
    subtable: &mut CmapSubtable,
    data: &mut DataStream<'_>,
    glyphs: i32,
) -> PdfResult<()> {
    let is32: Vec<i32> = (0..8192).map(|_| data.read()).collect();
    let groups = data.read_unsigned_int()?;
    if groups > 65536 {
        return Err(PdfError::Io("CMap ( Subtype8 ) is invalid".to_owned()));
    }
    let mut glyph_to_code = unset(glyphs);
    if glyphs == 0 {
        subtable.glyph_to_code = Some(glyph_to_code);
        return Ok(());
    }
    let result = read_format_8_groups(subtable, data, glyphs, groups, &is32, &mut glyph_to_code);
    subtable.glyph_to_code = Some(glyph_to_code);
    result
}

/// The groups of `processSubtype8`.
fn read_format_8_groups(
    subtable: &mut CmapSubtable,
    data: &mut DataStream<'_>,
    glyphs: i32,
    groups: i64,
    is32: &[i32],
    glyph_to_code: &mut [i32],
) -> PdfResult<()> {
    for _ in 0..groups {
        let first = data.read_unsigned_int()?;
        let end = data.read_unsigned_int()?;
        let start_glyph = data.read_unsigned_int()?;
        if first > end {
            return Err(PdfError::Io("Range invalid".to_owned()));
        }
        for code in first..=end {
            let invalid = || PdfError::Io(format!("[Sub Format 8] Invalid character code {code}"));
            if code > i64::from(i32::MAX) || code / 8 >= is32.len() as i64 {
                return Err(invalid());
            }
            let current = if is32[(code / 8) as usize] & (1 << (code % 8)) == 0 {
                code
            } else {
                let lead = LEAD_OFFSET + (code >> 10);
                let trail = 0xDC00 + (code & 0x3FF);
                let point = (lead << 10) + trail + SURROGATE_OFFSET;
                if point > i64::from(i32::MAX) {
                    return Err(PdfError::Io(format!(
                        "[Sub Format 8] Invalid character code {point}"
                    )));
                }
                point
            } as i32;
            let glyph = start_glyph + (code - first);
            if glyph > i64::from(glyphs) || glyph > i64::from(i32::MAX) {
                return Err(PdfError::Io(
                    "CMap contains an invalid glyph index".to_owned(),
                ));
            }
            store(glyph_to_code, glyph, current)?;
            subtable.code_to_glyph.insert(current, glyph as i32);
        }
    }
    Ok(())
}

/// `processSubtype10`: checks, maps nothing.
fn read_format_10(data: &mut DataStream<'_>) -> PdfResult<()> {
    let start = data.read_unsigned_int()?;
    let count = data.read_unsigned_int()?;
    if count > i64::from(i32::MAX) {
        return Err(PdfError::Io("Invalid number of Characters".to_owned()));
    }
    let end = start + count;
    if start > 0x0010_FFFF || end > 0x0010_FFFF || (0xD800..=0xDFFF).contains(&end) {
        return Err(PdfError::Io(format!(
            "Invalid character codes, startCode: 0x{start:X}, numChars: {count}"
        )));
    }
    Ok(())
}

/// The range checks formats 12 and 13 make on a group.
fn check_group(first: i64, end: i64) -> PdfResult<()> {
    if first > 0x0010_FFFF || (0xD800..=0xDFFF).contains(&first) {
        return Err(PdfError::Io(format!("Invalid character code 0x{first:X}")));
    }
    if end > 0 && end < first || end > 0x0010_FFFF || (0xD800..=0xDFFF).contains(&end) {
        return Err(PdfError::Io(format!("Invalid character code 0x{end:X}")));
    }
    Ok(())
}

/// `processSubtype12`.
fn read_format_12(
    subtable: &mut CmapSubtable,
    data: &mut DataStream<'_>,
    glyphs: i32,
) -> PdfResult<()> {
    let groups = data.read_unsigned_int()?;
    subtable.glyph_to_code = Some(unset(glyphs));
    if glyphs == 0 {
        return Ok(());
    }
    let mut maximum = 0;
    for _ in 0..groups {
        let first = data.read_unsigned_int()?;
        let end = data.read_unsigned_int()?;
        let start_glyph = data.read_unsigned_int()?;
        check_group(first, end)?;
        for offset in 0..=(end - first) {
            let glyph = start_glyph + offset;
            if glyph >= i64::from(glyphs) {
                break;
            }
            maximum = maximum.max(glyph as i32);
            subtable
                .code_to_glyph
                .insert((first + offset) as i32, glyph as i32);
        }
    }
    build_reverse_lookup(subtable, maximum);
    Ok(())
}

/// `processSubtype13`.
fn read_format_13(
    subtable: &mut CmapSubtable,
    data: &mut DataStream<'_>,
    glyphs: i32,
) -> PdfResult<()> {
    let groups = data.read_unsigned_int()?;
    let mut glyph_to_code = unset(glyphs);
    let mut result = Ok(());
    if glyphs != 0 {
        result = read_format_13_groups(subtable, data, glyphs, groups, &mut glyph_to_code);
    }
    subtable.glyph_to_code = Some(glyph_to_code);
    result
}

/// The groups of `processSubtype13`.
fn read_format_13_groups(
    subtable: &mut CmapSubtable,
    data: &mut DataStream<'_>,
    glyphs: i32,
    groups: i64,
    glyph_to_code: &mut [i32],
) -> PdfResult<()> {
    for _ in 0..groups {
        let first = data.read_unsigned_int()?;
        let end = data.read_unsigned_int()?;
        let glyph = data.read_unsigned_int()?;
        if glyph > i64::from(glyphs) {
            break;
        }
        check_group(first, end)?;
        for offset in 0..=(end - first) {
            let code = (first + offset) as i32;
            store(glyph_to_code, glyph, code)?;
            subtable.code_to_glyph.insert(code, glyph as i32);
        }
    }
    Ok(())
}

/// `buildGlyphIdToCharacterCodeLookup`: one code per glyph, or
/// `Integer.MIN_VALUE` and the list (sorted when read, so the order the
/// map yields its entries in does not show).
fn build_reverse_lookup(subtable: &mut CmapSubtable, maximum: i32) {
    let mut glyph_to_code = unset(maximum + 1);
    for (&code, &glyph) in &subtable.code_to_glyph {
        let slot = &mut glyph_to_code[glyph as usize];
        if *slot == -1 {
            *slot = code;
        } else {
            let codes = subtable.glyph_to_codes.entry(glyph).or_default();
            if codes.is_empty() {
                codes.push(*slot);
                *slot = i32::MIN;
            }
            codes.push(code);
        }
    }
    subtable.glyph_to_code = Some(glyph_to_code);
}
